//! From one value per rendering to one binding on the args (§4.3).

use crate::Severity;
use crate::capture::ArgKind;
use crate::expr::{Lit, format_number, paren};

/// One arg as the bindings use it.
#[derive(Debug, Clone)]
pub(crate) struct ArgInfo {
    pub name: String,
    pub kind: ArgKind,
    /// `root.variant`: how a binding reads it.
    pub reference: String,
    /// The base rendering's value.
    pub base: Lit,
}

/// How a rendering differs from the base: `None` for the base itself.
#[derive(Debug, Clone)]
pub(crate) struct Variation {
    pub arg: usize,
    pub value: Lit,
}

pub(crate) struct Binder<'a> {
    pub args: &'a [ArgInfo],
    /// Indexed by rendering; the base is rendering 0.
    pub variations: &'a [Option<Variation>],
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Bound {
    /// The same in every rendering given.
    Same(Lit),
    /// A binding; `args` are the args it depends on, in argTypes order.
    Expr { js: String, args: Vec<usize> },
}

/// What a binding could not express, said without the object and property
/// it is about (the caller knows those).
pub(crate) type Note = (Severity, String);

enum Piece {
    /// A value of the arg, as an expression (a template, a linear fit).
    Continuous(String),
    /// Values for some of the arg's values; the rest fall through.
    Discrete(Vec<(Lit, Lit)>),
}

impl Binder<'_> {
    /// `values` holds one value per rendering in which the object exists, in
    /// rendering order (the base first when it is there). The first is the
    /// reference: what the binding gives when no arg that matters is set
    /// away from its base.
    pub(crate) fn bind(&self, values: &[(usize, Lit)], notes: &mut Vec<Note>) -> Bound {
        let Some((_, v0)) = values.first() else {
            return Bound::Same(Lit::Js("undefined".to_owned()));
        };
        if values.iter().all(|(_, v)| v.same(v0)) {
            return Bound::Same(v0.clone());
        }
        // Points per arg, in argTypes order.
        let mut points: Vec<Vec<(Lit, Lit)>> = vec![Vec::new(); self.args.len()];
        for (r, v) in values {
            if let Some(Some(var)) = self.variations.get(*r) {
                points[var.arg].push((var.value.clone(), v.clone()));
            }
        }
        let mut continuous: Vec<(usize, String)> = Vec::new();
        let mut discrete: Vec<(usize, Vec<(Lit, Lit)>)> = Vec::new();
        for (a, pts) in points.iter().enumerate() {
            if !pts.iter().any(|(_, v)| !v.same(v0)) {
                continue;
            }
            match self.piece(a, pts, v0, notes) {
                Some(Piece::Continuous(js)) => continuous.push((a, js)),
                Some(Piece::Discrete(entries)) => discrete.push((a, entries)),
                None => {}
            }
        }
        if continuous.is_empty() && discrete.is_empty() {
            return Bound::Same(v0.clone());
        }
        let mut args: Vec<usize> = continuous
            .iter()
            .map(|(a, _)| *a)
            .chain(discrete.iter().map(|(a, _)| *a))
            .collect();
        args.sort_unstable();
        // A template or a fit gives the value for every value of its arg, so
        // it is the fallback the discrete args override. Of two, the later
        // decides (§3), and the caller reports the pair.
        let all_bool = values.iter().all(|(_, v)| matches!(v, Lit::Bool(_)));
        let mut js = match continuous.last() {
            Some((_, js)) => Expr::Js(js.clone()),
            None => Expr::Lit(v0.clone()),
        };
        for (a, entries) in &discrete {
            js = self.wrap(*a, entries, js, all_bool);
        }
        Bound::Expr {
            js: js.into_js(),
            args,
        }
    }

    fn piece(
        &self,
        a: usize,
        pts: &[(Lit, Lit)],
        v0: &Lit,
        notes: &mut Vec<Note>,
    ) -> Option<Piece> {
        let arg = &self.args[a];
        match arg.kind {
            ArgKind::String => {
                let probe = probe_text(&arg.name);
                for (_, v) in pts {
                    if let Lit::Str(s) = v
                        && let Some(js) = template(s, &probe, &arg.reference)
                    {
                        return Some(Piece::Continuous(js));
                    }
                }
                notes.push((
                    Severity::Warning,
                    format!(
                        "changes with {} without containing its probe text, so it is not a \
                         template of it; the base value is kept",
                        arg.name
                    ),
                ));
                None
            }
            ArgKind::Number => {
                let mut xy = Vec::new();
                if let (Lit::Num(x), Lit::Num(y)) = (&arg.base, v0) {
                    xy.push((*x, *y));
                }
                for (x, y) in pts {
                    if let (Lit::Num(x), Lit::Num(y)) = (x, y) {
                        xy.push((*x, *y));
                    }
                }
                if xy.len() == pts.len() + 1
                    && let Some((m, b)) = linear_fit(&xy)
                {
                    if xy.len() == 2 {
                        notes.push((
                            Severity::Info,
                            format!(
                                "is fitted as linear in {} through two points only",
                                arg.name
                            ),
                        ));
                    }
                    return Some(Piece::Continuous(linear_js(m, b, &arg.reference)));
                }
                notes.push((
                    Severity::Warning,
                    format!(
                        "is not linear in {}: only the sampled values are mapped, and any \
                         other value gives the base value",
                        arg.name
                    ),
                ));
                Some(Piece::Discrete(differing(pts, v0)))
            }
            ArgKind::Boolean | ArgKind::Enum => Some(Piece::Discrete(differing(pts, v0))),
            ArgKind::Action | ArgKind::Unsupported => None,
        }
    }

    /// `prev`, overridden where `a` takes one of `entries`' values.
    fn wrap(&self, a: usize, entries: &[(Lit, Lit)], prev: Expr, all_bool: bool) -> Expr {
        let arg = &self.args[a];
        if all_bool {
            // Booleans read better as conditions than as ternaries of
            // literals: `root.loading` rather than `root.loading ? true : false`.
            let trues: Vec<&Lit> = entries
                .iter()
                .filter(|(_, v)| *v == Lit::Bool(true))
                .map(|(x, _)| x)
                .collect();
            let falses: Vec<&Lit> = entries
                .iter()
                .filter(|(_, v)| *v == Lit::Bool(false))
                .map(|(x, _)| x)
                .collect();
            let mut out = prev;
            if !falses.is_empty() {
                let c = self.condition(arg, &falses);
                out = Expr::and(Expr::not(c), out);
            }
            if !trues.is_empty() {
                let c = self.condition(arg, &trues);
                out = Expr::or(c, out);
            }
            return out;
        }
        let mut distinct: Vec<&Lit> = Vec::new();
        for (_, v) in entries {
            if !distinct.iter().any(|d| d.same(v)) {
                distinct.push(v);
            }
        }
        if let [only] = distinct.as_slice() {
            let keys: Vec<&Lit> = entries.iter().map(|(x, _)| x).collect();
            let c = self.condition(arg, &keys);
            return Expr::Js(format!(
                "{} ? {} : {}",
                c.into_operand(),
                ternary_branch(&only.to_js()),
                ternary_branch(&prev.into_js())
            ));
        }
        let pairs: Vec<String> = entries
            .iter()
            .map(|(x, v)| format!("{}: {}", eldur_qml::quote_string(&x.key()), v.to_js()))
            .collect();
        Expr::Js(format!(
            "({{ {} }})[{}] ?? {}",
            pairs.join(", "),
            arg.reference,
            paren(&prev.into_js())
        ))
    }

    /// True exactly when `arg` is one of `values`.
    fn condition(&self, arg: &ArgInfo, values: &[&Lit]) -> Expr {
        if arg.kind == ArgKind::Boolean
            && let [Lit::Bool(b)] = values
        {
            return if *b {
                Expr::Js(arg.reference.clone())
            } else {
                Expr::Js(format!("!{}", arg.reference))
            };
        }
        let parts: Vec<String> = values
            .iter()
            .map(|v| format!("{} === {}", arg.reference, v.to_js()))
            .collect();
        if parts.len() == 1 {
            Expr::Js(parts.into_iter().next().unwrap_or_default())
        } else {
            Expr::Js(format!("({})", parts.join(" || ")))
        }
    }
}

/// The text the capture writes into a string arg (§2.2).
pub(crate) fn probe_text(arg: &str) -> String {
    format!("Eldur\u{b7}probe\u{b7}{arg}")
}

fn differing(pts: &[(Lit, Lit)], v0: &Lit) -> Vec<(Lit, Lit)> {
    let mut out: Vec<(Lit, Lit)> = Vec::new();
    for (x, v) in pts {
        if !v.same(v0) && !out.iter().any(|(k, _)| k.key() == x.key()) {
            out.push((x.clone(), v.clone()));
        }
    }
    out
}

/// `s` as a template of `reference` when it holds the probe: as written, or
/// as `text-transform` upper- or lower-cased it.
fn template(s: &str, probe: &str, reference: &str) -> Option<String> {
    let variants = [
        (probe.to_owned(), reference.to_owned()),
        (probe.to_uppercase(), format!("{reference}.toUpperCase()")),
        (probe.to_lowercase(), format!("{reference}.toLowerCase()")),
    ];
    for (needle, with) in variants {
        if !s.contains(&needle) {
            continue;
        }
        let mut parts: Vec<String> = Vec::new();
        for (i, chunk) in s.split(needle.as_str()).enumerate() {
            if i > 0 {
                parts.push(with.clone());
            }
            if !chunk.is_empty() {
                parts.push(eldur_qml::quote_string(chunk));
            }
        }
        return Some(parts.join(" + "));
    }
    None
}

/// The line through every point, when there is one: two or more distinct x
/// and every point on it (to the writer's six decimals).
fn linear_fit(points: &[(f64, f64)]) -> Option<(f64, f64)> {
    let (x0, y0) = points[0];
    let (x1, y1) = *points.iter().find(|(x, _)| (x - x0).abs() > 1e-9)?;
    let m = (y1 - y0) / (x1 - x0);
    let b = y0 - m * x0;
    let tolerance = 1e-6 * points.iter().map(|(_, y)| y.abs()).fold(1.0, f64::max);
    points
        .iter()
        .all(|(x, y)| (m * x + b - y).abs() <= tolerance)
        .then_some((m, b))
}

fn linear_js(m: f64, b: f64, reference: &str) -> String {
    let scaled = if format_number(m) == "1" {
        reference.to_owned()
    } else if format_number(m) == "-1" {
        format!("-{reference}")
    } else {
        format!("{} * {reference}", format_number(m))
    };
    match format_number(b).as_str() {
        "0" => scaled,
        s if s.starts_with('-') => format!("{scaled} - {}", &s[1..]),
        s => format!("{scaled} + {s}"),
    }
}

fn ternary_branch(js: &str) -> String {
    if js.contains('?') {
        format!("({js})")
    } else {
        js.to_owned()
    }
}

/// A boolean-aware expression under construction, so that `c || false`
/// and `!c && true` simplify.
enum Expr {
    Lit(Lit),
    Js(String),
}

impl Expr {
    fn into_js(self) -> String {
        match self {
            Self::Lit(l) => l.to_js(),
            Self::Js(s) => s,
        }
    }

    fn into_operand(self) -> String {
        let js = self.into_js();
        if js.contains("||") || js.contains("&&") || js.contains('?') {
            if js.starts_with('(') && js.ends_with(')') && balanced_outer(&js) {
                js
            } else {
                format!("({js})")
            }
        } else {
            js
        }
    }

    fn not(c: Self) -> Self {
        let js = c.into_js();
        match js.strip_prefix('!') {
            Some(inner) if !needs_parens_not(inner) => Self::Js(inner.to_owned()),
            _ => Self::Js(format!("!{}", paren(&js))),
        }
    }

    fn and(a: Self, b: Self) -> Self {
        match b {
            Self::Lit(Lit::Bool(true)) => a,
            Self::Lit(Lit::Bool(false)) => Self::Lit(Lit::Bool(false)),
            b => Self::Js(format!("{} && {}", a.into_operand(), b.into_operand())),
        }
    }

    fn or(a: Self, b: Self) -> Self {
        match b {
            Self::Lit(Lit::Bool(false)) => a,
            Self::Lit(Lit::Bool(true)) => Self::Lit(Lit::Bool(true)),
            b => Self::Js(format!("{} || {}", a.into_operand(), b.into_operand())),
        }
    }
}

fn needs_parens_not(inner: &str) -> bool {
    !inner
        .chars()
        .all(|c| c.is_alphanumeric() || c == '_' || c == '.')
}

/// `(a) || (b)` starts and ends with parentheses that are not one pair.
fn balanced_outer(js: &str) -> bool {
    let mut depth = 0i32;
    for (i, c) in js.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 && i + 1 < js.len() {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args() -> Vec<ArgInfo> {
        vec![
            ArgInfo {
                name: "primary".into(),
                kind: ArgKind::Boolean,
                reference: "root.primary".into(),
                base: Lit::Bool(false),
            },
            ArgInfo {
                name: "size".into(),
                kind: ArgKind::Enum,
                reference: "root.size".into(),
                base: Lit::Str("medium".into()),
            },
            ArgInfo {
                name: "label".into(),
                kind: ArgKind::String,
                reference: "root.label".into(),
                base: Lit::Str("Button".into()),
            },
            ArgInfo {
                name: "count".into(),
                kind: ArgKind::Number,
                reference: "root.count".into(),
                base: Lit::Num(2.0),
            },
        ]
    }

    fn variations() -> Vec<Option<Variation>> {
        let v = |arg, value| Some(Variation { arg, value });
        vec![
            None,
            v(0, Lit::Bool(true)),
            v(1, Lit::Str("small".into())),
            v(1, Lit::Str("large".into())),
            v(2, Lit::Str(probe_text("label"))),
            v(3, Lit::Num(3.0)),
            v(3, Lit::Num(7.0)),
        ]
    }

    fn bind(values: &[(usize, Lit)]) -> (Bound, Vec<Note>) {
        let args = args();
        let variations = variations();
        let binder = Binder {
            args: &args,
            variations: &variations,
        };
        let mut notes = Vec::new();
        (binder.bind(values, &mut notes), notes)
    }

    fn all(f: impl Fn(usize) -> Lit) -> Vec<(usize, Lit)> {
        (0..7).map(|r| (r, f(r))).collect()
    }

    #[test]
    fn same_everywhere_is_unchanged() {
        assert_eq!(bind(&all(|_| Lit::Num(4.0))).0, Bound::Same(Lit::Num(4.0)));
    }

    #[test]
    fn boolean_becomes_a_ternary() {
        let (b, _) = bind(&all(|r| {
            Lit::Str(if r == 1 { "#1ea7fd" } else { "#ffffff" }.into())
        }));
        assert_eq!(
            b,
            Bound::Expr {
                js: "root.primary ? \"#1ea7fd\" : \"#ffffff\"".into(),
                args: vec![0]
            }
        );
    }

    #[test]
    fn enum_with_two_values_is_a_ternary_and_with_more_a_lookup() {
        let (b, _) = bind(&all(|r| Lit::Num(if r == 2 { 12.0 } else { 14.0 })));
        assert_eq!(
            b,
            Bound::Expr {
                js: "root.size === \"small\" ? 12 : 14".into(),
                args: vec![1]
            }
        );
        let (b, _) = bind(&all(|r| {
            Lit::Num(match r {
                2 => 12.0,
                3 => 16.0,
                _ => 14.0,
            })
        }));
        assert_eq!(
            b,
            Bound::Expr {
                js: "({ \"small\": 12, \"large\": 16 })[root.size] ?? 14".into(),
                args: vec![1]
            }
        );
    }

    #[test]
    fn probe_text_becomes_a_template() {
        let (b, _) = bind(&all(|r| {
            Lit::Str(if r == 4 {
                format!("Say {}!", probe_text("label"))
            } else {
                "Say Button!".into()
            })
        }));
        assert_eq!(
            b,
            Bound::Expr {
                js: "\"Say \" + root.label + \"!\"".into(),
                args: vec![2]
            }
        );
        let (b, _) = bind(&all(|r| {
            Lit::Str(if r == 4 {
                probe_text("label").to_uppercase()
            } else {
                "BUTTON".into()
            })
        }));
        assert_eq!(
            b,
            Bound::Expr {
                js: "root.label.toUpperCase()".into(),
                args: vec![2]
            }
        );
    }

    #[test]
    fn number_is_fitted_when_collinear_and_looked_up_otherwise() {
        // y = 4x + 1 at x = 2, 3, 7.
        let (b, notes) = bind(&all(|r| {
            Lit::Num(match r {
                5 => 13.0,
                6 => 29.0,
                _ => 9.0,
            })
        }));
        assert_eq!(
            b,
            Bound::Expr {
                js: "4 * root.count + 1".into(),
                args: vec![3]
            }
        );
        assert!(notes.is_empty());
        let (b, notes) = bind(&all(|r| {
            Lit::Num(match r {
                5 => 13.0,
                6 => 20.0,
                _ => 9.0,
            })
        }));
        assert_eq!(
            b,
            Bound::Expr {
                js: "({ \"3\": 13, \"7\": 20 })[root.count] ?? 9".into(),
                args: vec![3]
            }
        );
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].0, Severity::Warning);
    }

    #[test]
    fn later_arg_decides_over_earlier() {
        let (b, _) = bind(&all(|r| {
            Lit::Str(
                match r {
                    1 => "blue",
                    3 => "red",
                    _ => "white",
                }
                .into(),
            )
        }));
        assert_eq!(
            b,
            Bound::Expr {
                js: "root.size === \"large\" ? \"red\" : (root.primary ? \"blue\" : \"white\")"
                    .into(),
                args: vec![0, 1]
            }
        );
    }

    #[test]
    fn booleans_simplify_to_conditions() {
        let (b, _) = bind(&all(|r| Lit::Bool(r == 1)));
        assert_eq!(
            b,
            Bound::Expr {
                js: "root.primary".into(),
                args: vec![0]
            }
        );
        let (b, _) = bind(&all(|r| Lit::Bool(r != 2)));
        assert_eq!(
            b,
            Bound::Expr {
                js: "!(root.size === \"small\")".into(),
                args: vec![1]
            }
        );
    }

    #[test]
    fn missing_renderings_are_dont_care() {
        // Present only where size is small or large: the reference is the
        // first of those.
        let (b, _) = bind(&[(2, Lit::Num(1.0)), (3, Lit::Num(2.0))]);
        assert_eq!(
            b,
            Bound::Expr {
                js: "root.size === \"large\" ? 2 : 1".into(),
                args: vec![1]
            }
        );
    }
}
