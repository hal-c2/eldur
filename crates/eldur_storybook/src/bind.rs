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
    /// A pair sample's second arg (after `arg` in argTypes order) and its
    /// value: the rendering has both set away from their bases.
    pub also: Option<(usize, Lit)>,
}

impl Variation {
    /// Whether `other` sets the same args to the same values.
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.arg == other.arg
            && self.value.same(&other.value)
            && match (&self.also, &other.also) {
                (None, None) => true,
                (Some((a, x)), Some((b, y))) => a == b && x.same(y),
                _ => false,
            }
    }
}

/// A pair sample's value where it is not what the one-arg binding gives.
struct Override {
    a: Lit,
    b: Lit,
    value: Lit,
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
        // Points per arg, in argTypes order; pair samples apart, as they
        // only correct what the one-arg points give.
        let mut points: Vec<Vec<(Lit, Lit)>> = vec![Vec::new(); self.args.len()];
        let mut pair_points: Vec<(&Variation, &Lit)> = Vec::new();
        for (r, v) in values {
            if let Some(Some(var)) = self.variations.get(*r) {
                if var.also.is_some() {
                    pair_points.push((var, v));
                } else {
                    points[var.arg].push((var.value.clone(), v.clone()));
                }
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
        let overrides = self.overrides(&pair_points, &continuous, &discrete, v0);
        if continuous.is_empty() && discrete.is_empty() && overrides.is_empty() {
            return Bound::Same(v0.clone());
        }
        let mut args: Vec<usize> = continuous
            .iter()
            .map(|(a, _)| *a)
            .chain(discrete.iter().map(|(a, _)| *a))
            .chain(overrides.iter().flat_map(|((a, b), _)| [*a, *b]))
            .collect();
        args.sort_unstable();
        args.dedup();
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
        // A sampled combination knows better than the guess, so it decides
        // over every one-arg piece.
        for ((a, b), entries) in &overrides {
            js = self.wrap_pair(*a, *b, entries, js, all_bool);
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

    /// The pair points whose value is not the one the one-arg pieces give,
    /// grouped by pair in argTypes order. A point is kept when a template or
    /// fit of one of its args would have to be evaluated to tell.
    fn overrides(
        &self,
        pair_points: &[(&Variation, &Lit)],
        continuous: &[(usize, String)],
        discrete: &[(usize, Vec<(Lit, Lit)>)],
        v0: &Lit,
    ) -> Vec<((usize, usize), Vec<Override>)> {
        let mut out: Vec<((usize, usize), Vec<Override>)> = Vec::new();
        for (var, v) in pair_points {
            let Some((b, vb)) = &var.also else { continue };
            let (a, va) = (var.arg, &var.value);
            let at = |d: usize| {
                if d == a {
                    Some(va)
                } else if d == *b {
                    Some(vb)
                } else {
                    None
                }
            };
            // The later discrete arg decides, as `wrap` nests them.
            let from_discrete = discrete.iter().rev().find_map(|(d, entries)| {
                let x = at(*d)?;
                entries
                    .iter()
                    .find(|(k, _)| k.key() == x.key())
                    .map(|(_, y)| y)
            });
            let guess = match from_discrete {
                Some(y) => Some(y),
                None => match continuous.last() {
                    Some((d, _)) if at(*d).is_some() => None,
                    _ => Some(v0),
                },
            };
            if guess.is_some_and(|g| g.same(v)) {
                continue;
            }
            let group = match out.iter().position(|(k, _)| *k == (a, *b)) {
                Some(i) => &mut out[i].1,
                None => {
                    out.push(((a, *b), Vec::new()));
                    &mut out.last_mut().expect("just pushed").1
                }
            };
            if !group
                .iter()
                .any(|o| o.a.key() == va.key() && o.b.key() == vb.key())
            {
                group.push(Override {
                    a: va.clone(),
                    b: vb.clone(),
                    value: (*v).clone(),
                });
            }
        }
        out.sort_by_key(|(k, _)| *k);
        out
    }

    /// `prev`, overridden where `a` and `b` take one of `entries`' pairs of
    /// values: a lookup keyed by both when the values differ.
    fn wrap_pair(
        &self,
        a: usize,
        b: usize,
        entries: &[Override],
        prev: Expr,
        all_bool: bool,
    ) -> Expr {
        let (arg_a, arg_b) = (&self.args[a], &self.args[b]);
        let any = |os: &[&Override]| self.pairs_condition(arg_a, arg_b, os);
        if all_bool {
            let trues: Vec<&Override> = entries
                .iter()
                .filter(|o| o.value == Lit::Bool(true))
                .collect();
            let falses: Vec<&Override> = entries
                .iter()
                .filter(|o| o.value == Lit::Bool(false))
                .collect();
            let mut out = prev;
            if !falses.is_empty() {
                out = Expr::and(Expr::not(any(&falses)), out);
            }
            if !trues.is_empty() {
                out = Expr::or(any(&trues), out);
            }
            return out;
        }
        let mut distinct: Vec<&Lit> = Vec::new();
        for o in entries {
            if !distinct.iter().any(|d| d.same(&o.value)) {
                distinct.push(&o.value);
            }
        }
        // A separator no key holds, so that two pairs never share a key.
        let keys: Vec<String> = entries
            .iter()
            .flat_map(|o| [o.a.key(), o.b.key()])
            .collect();
        let separator = ["|", "/", ";", "~"]
            .into_iter()
            .find(|s| !keys.iter().any(|k| k.contains(s)));
        let (Some(sep), false) = (separator, distinct.len() == 1) else {
            // One value, or no separator: a ternary per value.
            let mut out = prev;
            for value in distinct.iter().rev() {
                let with: Vec<&Override> = entries.iter().filter(|o| o.value.same(value)).collect();
                out = Expr::Js(format!(
                    "{} ? {} : {}",
                    any(&with).into_operand(),
                    ternary_branch(&value.to_js()),
                    ternary_branch(&out.into_js())
                ));
            }
            return out;
        };
        let pairs: Vec<String> = entries
            .iter()
            .map(|o| {
                format!(
                    "{}: {}",
                    eldur_qml::quote_string(&format!("{}{sep}{}", o.a.key(), o.b.key())),
                    o.value.to_js()
                )
            })
            .collect();
        Expr::Js(format!(
            "({{ {} }})[{} + {} + {}] ?? {}",
            pairs.join(", "),
            arg_a.reference,
            eldur_qml::quote_string(sep),
            arg_b.reference,
            paren(&prev.into_js())
        ))
    }

    /// True exactly when `a` and `b` take one of the pairs of `os`, as few
    /// terms of the form `a in A && b in B` as grouping by either arg gives:
    /// `root.loading && (root.count === 1 || root.count === 3)`.
    fn pairs_condition(&self, arg_a: &ArgInfo, arg_b: &ArgInfo, os: &[&Override]) -> Expr {
        // Terms grouping by the first of each pair: (firsts, seconds).
        fn terms<'l>(pairs: &[(&'l Lit, &'l Lit)]) -> Vec<(Vec<&'l Lit>, Vec<&'l Lit>)> {
            let mut by_first: Vec<(&Lit, Vec<&Lit>)> = Vec::new();
            for (x, y) in pairs {
                match by_first.iter_mut().find(|(k, _)| k.key() == x.key()) {
                    Some((_, ys)) => {
                        if !ys.iter().any(|v| v.key() == y.key()) {
                            ys.push(y);
                        }
                    }
                    None => by_first.push((x, vec![y])),
                }
            }
            let mut out: Vec<(Vec<&Lit>, Vec<&Lit>)> = Vec::new();
            for (x, ys) in by_first {
                let same = |zs: &Vec<&Lit>| {
                    zs.len() == ys.len() && zs.iter().all(|z| ys.iter().any(|y| y.key() == z.key()))
                };
                match out.iter_mut().find(|(_, zs)| same(zs)) {
                    Some((xs, _)) => xs.push(x),
                    None => out.push((vec![x], ys)),
                }
            }
            out
        }
        let ab: Vec<(&Lit, &Lit)> = os.iter().map(|o| (&o.a, &o.b)).collect();
        let ba: Vec<(&Lit, &Lit)> = os.iter().map(|o| (&o.b, &o.a)).collect();
        let (by_a, by_b) = (terms(&ab), terms(&ba));
        let exprs: Vec<Expr> = if by_b.len() < by_a.len() {
            by_b.iter()
                .map(|(bs, as_)| Expr::and(self.condition(arg_a, as_), self.condition(arg_b, bs)))
                .collect()
        } else {
            by_a.iter()
                .map(|(as_, bs)| Expr::and(self.condition(arg_a, as_), self.condition(arg_b, bs)))
                .collect()
        };
        exprs
            .into_iter()
            .reduce(Expr::or)
            .unwrap_or(Expr::Lit(Lit::Bool(false)))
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
        let v = |arg, value| {
            Some(Variation {
                arg,
                value,
                also: None,
            })
        };
        let pair = |value: &str, count: f64| {
            Some(Variation {
                arg: 0,
                value: Lit::Bool(true),
                also: Some((
                    if value.is_empty() { 3 } else { 1 },
                    if value.is_empty() {
                        Lit::Num(count)
                    } else {
                        Lit::Str(value.into())
                    },
                )),
            })
        };
        vec![
            None,
            v(0, Lit::Bool(true)),
            v(1, Lit::Str("small".into())),
            v(1, Lit::Str("large".into())),
            v(2, Lit::Str(probe_text("label"))),
            v(3, Lit::Num(3.0)),
            v(3, Lit::Num(7.0)),
            // Pair samples: primary with size, and primary with count.
            pair("large", 0.0),
            pair("small", 0.0),
            pair("", 7.0),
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

    /// The one-arg renderings and the pair ones.
    fn with_pairs(f: impl Fn(usize) -> Lit) -> Vec<(usize, Lit)> {
        (0..10).map(|r| (r, f(r))).collect()
    }

    fn colour(r: usize, pairs: [&str; 3]) -> Lit {
        Lit::Str(
            match r {
                1 => "blue",
                3 => "red",
                7..=9 => pairs[r - 7],
                _ => "white",
            }
            .into(),
        )
    }

    #[test]
    fn a_sampled_pair_that_differs_from_the_guess_overrides_it() {
        // primary and large together are purple, not the red the later
        // arg would give.
        let (b, notes) = bind(&with_pairs(|r| colour(r, ["purple", "blue", "blue"])));
        assert_eq!(
            b,
            Bound::Expr {
                js: "(root.primary && root.size === \"large\") ? \"purple\" : \
                     (root.size === \"large\" ? \"red\" : (root.primary ? \"blue\" : \"white\"))"
                    .into(),
                args: vec![0, 1]
            }
        );
        assert!(notes.is_empty(), "{notes:?}");
    }

    #[test]
    fn a_sampled_pair_the_guess_gets_right_adds_nothing() {
        // red where size is large, blue where primary and size is small or
        // count is 7: what the one-arg binding gives.
        let (b, _) = bind(&with_pairs(|r| colour(r, ["red", "blue", "blue"])));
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
    fn several_pair_values_are_a_lookup_keyed_by_both_args() {
        let (b, _) = bind(&with_pairs(|r| colour(r, ["purple", "teal", "blue"])));
        assert_eq!(
            b,
            Bound::Expr {
                js: "({ \"true|large\": \"purple\", \"true|small\": \"teal\" })\
                     [root.primary + \"|\" + root.size] ?? \
                     (root.size === \"large\" ? \"red\" : (root.primary ? \"blue\" : \"white\"))"
                    .into(),
                args: vec![0, 1]
            }
        );
    }

    #[test]
    fn a_pair_alone_binds_both_args() {
        // Only primary with count 7 changes it: neither arg does alone.
        let (b, _) = bind(&with_pairs(|r| Lit::Num(if r == 9 { 1.0 } else { 0.0 })));
        assert_eq!(
            b,
            Bound::Expr {
                js: "(root.primary && root.count === 7) ? 1 : 0".into(),
                args: vec![0, 3]
            }
        );
        let (b, _) = bind(&with_pairs(|r| Lit::Bool(r == 7)));
        assert_eq!(
            b,
            Bound::Expr {
                js: "root.primary && root.size === \"large\"".into(),
                args: vec![0, 1]
            }
        );
    }

    #[test]
    fn pairs_with_one_value_are_factored_by_arg() {
        // primary with small and with large: one condition on primary and
        // one on size, not one per pair.
        let (b, _) = bind(&with_pairs(|r| {
            Lit::Num(if r == 7 || r == 8 { 1.0 } else { 0.0 })
        }));
        assert_eq!(
            b,
            Bound::Expr {
                js:
                    "(root.primary && (root.size === \"large\" || root.size === \"small\")) ? 1 : 0"
                        .into(),
                args: vec![0, 1]
            }
        );
    }

    #[test]
    fn a_pair_with_a_template_arg_is_kept_as_sampled() {
        // count is fitted (y = x + 6 through 2, 3, 7); primary with count 7
        // is not predictable from the fit and primary together, so it is
        // written down.
        let (b, _) = bind(&with_pairs(|r| {
            Lit::Num(match r {
                5 => 9.0,
                6 => 13.0,
                9 => 20.0,
                _ => 8.0,
            })
        }));
        assert_eq!(
            b,
            Bound::Expr {
                js: "(root.primary && root.count === 7) ? 20 : root.count + 6".into(),
                args: vec![0, 3]
            }
        );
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
