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
    /// An enum's options, which a condition on it must tell apart even
    /// where no sample set them; empty for other kinds.
    pub options: Vec<Lit>,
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
                let c = self.condition_not(a, &falses);
                out = Expr::and(c, out);
            }
            if !trues.is_empty() {
                let c = self.condition(a, &trues);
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
            let c = self.condition(a, &keys);
            if let Expr::Lit(Lit::Bool(holds)) = c {
                return if holds {
                    Expr::Lit((*only).clone())
                } else {
                    prev
                };
            }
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
        let any = |os: &[&Override]| self.pairs_condition(a, b, os);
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
                let c = any(&with);
                if let Expr::Lit(Lit::Bool(holds)) = c {
                    if holds {
                        out = Expr::Lit((*value).clone());
                    }
                    continue;
                }
                out = Expr::Js(format!(
                    "{} ? {} : {}",
                    c.into_operand(),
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
    fn pairs_condition(&self, a: usize, b: usize, os: &[&Override]) -> Expr {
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
                .map(|(bs, as_)| Expr::and(self.condition(a, as_), self.condition(b, bs)))
                .collect()
        } else {
            by_a.iter()
                .map(|(as_, bs)| Expr::and(self.condition(a, as_), self.condition(b, bs)))
                .collect()
        };
        exprs
            .into_iter()
            .reduce(Expr::or)
            .unwrap_or(Expr::Lit(Lit::Bool(false)))
    }

    /// The values `a` is known to take: its base, each sample's, and an
    /// enum's options, in that order.
    fn domain(&self, a: usize) -> Vec<Lit> {
        let arg = &self.args[a];
        let sampled = self.variations.iter().flatten().flat_map(|v| {
            std::iter::once((v.arg, &v.value)).chain(v.also.as_ref().map(|(b, x)| (*b, x)))
        });
        let mut out = vec![arg.base.clone()];
        for x in sampled
            .filter(|(b, _)| *b == a)
            .map(|(_, x)| x)
            .chain(&arg.options)
        {
            if !out.iter().any(|d| d.same(x)) {
                out.push(x.clone());
            }
        }
        out
    }

    /// True when `a` is one of `values` and false at every other value of
    /// its [`domain`](Self::domain): what is not known is not told apart,
    /// so the shortest such condition is written (§4.3).
    fn condition(&self, a: usize, values: &[&Lit]) -> Expr {
        let (yes, no) = self.split(a, values);
        set_condition(&self.args[a], &yes, &no)
    }

    /// [`condition`](Self::condition)'s negation, in its own shortest form.
    fn condition_not(&self, a: usize, values: &[&Lit]) -> Expr {
        let (yes, no) = self.split(a, values);
        set_condition(&self.args[a], &no, &yes)
    }

    /// `values`, and the rest of `a`'s domain.
    fn split(&self, a: usize, values: &[&Lit]) -> (Vec<Lit>, Vec<Lit>) {
        let domain = self.domain(a);
        let within = |x: &Lit| values.iter().any(|v| v.same(x));
        let (mut yes, mut no): (Vec<Lit>, Vec<Lit>) = (Vec::new(), Vec::new());
        for x in values.iter().copied().chain(&domain) {
            let side = if within(x) { &mut yes } else { &mut no };
            if !side.iter().any(|d| d.same(x)) {
                side.push(x.clone());
            }
        }
        (yes, no)
    }
}

/// True at each of `yes` and false at each of `no`, the values of `arg`.
fn set_condition(arg: &ArgInfo, yes: &[Lit], no: &[Lit]) -> Expr {
    let r = &arg.reference;
    if no.is_empty() {
        return Expr::Lit(Lit::Bool(true));
    }
    if yes.is_empty() {
        return Expr::Lit(Lit::Bool(false));
    }
    if let ([Lit::Bool(b)], [Lit::Bool(_)]) = (yes, no) {
        return Expr::Js(if *b { r.clone() } else { format!("!{r}") });
    }
    // Loosely, so that an unset (`undefined`) arg reads as `null` does.
    let null = Lit::Js("null".to_owned());
    if let [only] = no
        && only.same(&null)
    {
        return Expr::Js(format!("{r} != null"));
    }
    if let [only] = yes
        && only.same(&null)
    {
        return Expr::Js(format!("{r} == null"));
    }
    // A threshold where two sampled values or more lie past every other:
    // `root.count > 0` for 1 and 3, not for one value alone.
    let nums = |xs: &[Lit]| -> Option<Vec<f64>> {
        xs.iter()
            .map(|x| match x {
                Lit::Num(n) => Some(*n),
                _ => None,
            })
            .collect()
    };
    if let (Some(ys), Some(ns)) = (nums(yes), nums(no))
        && ys.len() >= 2
    {
        let fold = |xs: &[f64], f: fn(f64, f64) -> f64, from: f64| xs.iter().copied().fold(from, f);
        let (y_min, y_max) = (
            fold(&ys, f64::min, f64::INFINITY),
            fold(&ys, f64::max, f64::NEG_INFINITY),
        );
        let (n_min, n_max) = (
            fold(&ns, f64::min, f64::INFINITY),
            fold(&ns, f64::max, f64::NEG_INFINITY),
        );
        if y_min > n_max {
            return Expr::Js(format!("{r} > {}", format_number(n_max)));
        }
        if y_max < n_min {
            return Expr::Js(format!("{r} < {}", format_number(n_min)));
        }
    }
    // The fewer terms: what it is, or what it is not.
    let (parts, joint) = if no.len() < yes.len() {
        let parts: Vec<String> = no
            .iter()
            .map(|x| {
                if x.same(&null) {
                    format!("{r} != null")
                } else {
                    format!("{r} !== {}", x.to_js())
                }
            })
            .collect();
        (parts, " && ")
    } else {
        let parts: Vec<String> = yes
            .iter()
            .map(|x| {
                if x.same(&null) {
                    format!("{r} == null")
                } else {
                    format!("{r} === {}", x.to_js())
                }
            })
            .collect();
        (parts, " || ")
    };
    match parts.as_slice() {
        [one] => Expr::Js(one.clone()),
        _ => Expr::Js(format!("({})", parts.join(joint))),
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
        if let Self::Lit(Lit::Bool(b)) = c {
            return Self::Lit(Lit::Bool(!b));
        }
        let js = c.into_js();
        match js.strip_prefix('!') {
            Some(inner) if !needs_parens_not(inner) => Self::Js(inner.to_owned()),
            _ => Self::Js(format!("!{}", paren(&js))),
        }
    }

    fn and(a: Self, b: Self) -> Self {
        match (a, b) {
            (Self::Lit(Lit::Bool(true)), x) | (x, Self::Lit(Lit::Bool(true))) => x,
            (Self::Lit(Lit::Bool(false)), _) | (_, Self::Lit(Lit::Bool(false))) => {
                Self::Lit(Lit::Bool(false))
            }
            (a, b) => Self::Js(format!("{} && {}", a.into_operand(), b.into_operand())),
        }
    }

    fn or(a: Self, b: Self) -> Self {
        match (a, b) {
            (Self::Lit(Lit::Bool(false)), x) | (x, Self::Lit(Lit::Bool(false))) => x,
            (Self::Lit(Lit::Bool(true)), _) | (_, Self::Lit(Lit::Bool(true))) => {
                Self::Lit(Lit::Bool(true))
            }
            (a, b) => Self::Js(format!("{} || {}", a.into_operand(), b.into_operand())),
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
                options: Vec::new(),
            },
            ArgInfo {
                name: "size".into(),
                kind: ArgKind::Enum,
                reference: "root.size".into(),
                base: Lit::Str("medium".into()),
                options: Vec::new(),
            },
            ArgInfo {
                name: "label".into(),
                kind: ArgKind::String,
                reference: "root.label".into(),
                base: Lit::Str("Button".into()),
                options: Vec::new(),
            },
            ArgInfo {
                name: "count".into(),
                kind: ArgKind::Number,
                reference: "root.count".into(),
                base: Lit::Num(2.0),
                options: Vec::new(),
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
                // Small and large are every sampled size but medium.
                js: "(root.primary && root.size !== \"medium\") ? 1 : 0".into(),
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
                js: "root.size !== \"small\"".into(),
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

    /// Evaluates a condition as JavaScript would, for the forms the binder
    /// writes: `===`, `!==`, `==`/`!=` against `null`, `<`, `>`, `!`, `&&`,
    /// `||` and parentheses over `root.*` references and literals. `env`
    /// gives each reference's value.
    fn eval(js: &str, env: &[(&str, &Lit)]) -> bool {
        #[derive(Debug, Clone, PartialEq)]
        enum V {
            B(bool),
            N(f64),
            S(String),
            Null,
        }
        fn of(l: &Lit) -> V {
            match l {
                Lit::Bool(b) => V::B(*b),
                Lit::Num(n) => V::N(*n),
                Lit::Str(s) => V::S(s.clone()),
                Lit::Js(j) if j == "null" => V::Null,
                Lit::Js(j) => panic!("no value for {j}"),
            }
        }
        struct P<'s> {
            t: Vec<String>,
            i: usize,
            env: &'s [(&'s str, &'s Lit)],
        }
        impl P<'_> {
            fn peek(&self) -> Option<&str> {
                self.t.get(self.i).map(String::as_str)
            }
            fn next(&mut self) -> String {
                self.i += 1;
                self.t[self.i - 1].clone()
            }
            fn or(&mut self) -> V {
                let mut v = self.and();
                while self.peek() == Some("||") {
                    self.next();
                    let w = self.and();
                    v = V::B(v == V::B(true) || w == V::B(true));
                }
                v
            }
            fn and(&mut self) -> V {
                let mut v = self.unary();
                while self.peek() == Some("&&") {
                    self.next();
                    let w = self.unary();
                    v = V::B(v == V::B(true) && w == V::B(true));
                }
                v
            }
            fn unary(&mut self) -> V {
                if self.peek() == Some("!") {
                    self.next();
                    return V::B(self.unary() != V::B(true));
                }
                let a = self.operand();
                let Some(op) = self.peek().map(str::to_owned) else {
                    return a;
                };
                if !["===", "!==", "==", "!=", "<", ">"].contains(&op.as_str()) {
                    return a;
                }
                self.next();
                let b = self.operand();
                V::B(match op.as_str() {
                    "===" => a == b,
                    "!==" => a != b,
                    "==" | "!=" => {
                        assert!(b == V::Null, "loose comparison with {b:?}");
                        (a == V::Null) == (op == "==")
                    }
                    _ => match (&a, &b) {
                        (V::N(x), V::N(y)) => {
                            if op == "<" {
                                x < y
                            } else {
                                x > y
                            }
                        }
                        _ => panic!("{a:?} {op} {b:?}"),
                    },
                })
            }
            fn operand(&mut self) -> V {
                let t = self.next();
                if t == "(" {
                    let v = self.or();
                    assert_eq!(self.next(), ")");
                    return v;
                }
                if let Some(s) = t.strip_prefix('"') {
                    return V::S(s.trim_end_matches('"').to_owned());
                }
                match t.as_str() {
                    "true" => V::B(true),
                    "false" => V::B(false),
                    "null" => V::Null,
                    _ => {
                        if let Ok(n) = t.parse() {
                            return V::N(n);
                        }
                        let (_, l) = self
                            .env
                            .iter()
                            .find(|(r, _)| *r == t)
                            .unwrap_or_else(|| panic!("{t} is not given"));
                        of(l)
                    }
                }
            }
        }
        let mut t = Vec::new();
        let cs: Vec<char> = js.chars().collect();
        let mut i = 0;
        while i < cs.len() {
            let c = cs[i];
            if c == ' ' {
                i += 1;
            } else if c == '"' {
                let end = (i + 1..cs.len()).find(|&j| cs[j] == '"').expect("closed");
                t.push(cs[i..=end].iter().collect());
                i = end + 1;
            } else if "()".contains(c) {
                t.push(c.to_string());
                i += 1;
            } else if "!=<>&|".contains(c) {
                let end = (i..cs.len())
                    .find(|&j| !"!=<>&|".contains(cs[j]))
                    .unwrap_or(cs.len());
                let op: String = cs[i..end].iter().collect();
                // `!root.x` and `!(…)`: a lone `!` is a prefix.
                if op == "!" || (op.starts_with('!') && !op.contains('=')) {
                    t.extend(op.chars().map(|c| c.to_string()));
                } else {
                    t.push(op);
                }
                i = end;
            } else {
                let end = (i..cs.len())
                    .find(|&j| " ()!=<>&|".contains(cs[j]))
                    .unwrap_or(cs.len());
                t.push(cs[i..end].iter().collect());
                i = end;
            }
        }
        let mut p = P { t, i: 0, env };
        let v = p.or();
        assert_eq!(p.i, p.t.len(), "{js}: not all read");
        v == V::B(true)
    }

    fn arg(name: &str, kind: ArgKind) -> ArgInfo {
        ArgInfo {
            name: name.into(),
            kind,
            reference: format!("root.{name}"),
            base: Lit::Bool(false),
            options: Vec::new(),
        }
    }

    /// The domains of Primer's and Carbon's args, and a few more.
    fn domains() -> Vec<(ArgInfo, Vec<Lit>)> {
        let strs = |xs: &[&str]| xs.iter().map(|x| Lit::Str((*x).into())).collect::<Vec<_>>();
        let null = Lit::Js("null".into());
        let icons = std::iter::once(null.clone())
            .chain(strs(&[
                "EyeClosedIcon",
                "EyeIcon",
                "SearchIcon",
                "XIcon",
                "HeartIcon",
            ]))
            .collect();
        vec![
            (
                arg("loading", ArgKind::Boolean),
                vec![Lit::Bool(false), Lit::Bool(true)],
            ),
            (
                arg("variant", ArgKind::Enum),
                strs(&["default", "primary", "danger", "invisible", "link"]),
            ),
            (arg("leadingVisual", ArgKind::Enum), icons),
            (
                arg("renderIcon", ArgKind::Enum),
                vec![null, Lit::Str("Add".into()), Lit::Str("None".into())],
            ),
            (
                arg("count", ArgKind::Number),
                vec![Lit::Num(0.0), Lit::Num(1.0), Lit::Num(3.0)],
            ),
            (
                arg("count", ArgKind::Number),
                vec![
                    Lit::Num(2.0),
                    Lit::Num(3.0),
                    Lit::Num(7.0),
                    Lit::Num(0.0),
                    Lit::Num(-1.5),
                ],
            ),
        ]
    }

    type Split<'a> = (Vec<(usize, &'a Lit)>, Vec<(usize, &'a Lit)>);

    #[test]
    fn every_condition_holds_at_every_sampled_point() {
        // Every subset of every domain: the condition written is true at
        // each value in it and false at each other value of the domain.
        for (arg, domain) in domains() {
            for mask in 0..(1u32 << domain.len()) {
                let (yes, no): Split<'_> = domain
                    .iter()
                    .enumerate()
                    .partition(|(i, _)| mask & (1 << i) != 0);
                let yes: Vec<Lit> = yes.into_iter().map(|(_, x)| x.clone()).collect();
                let no: Vec<Lit> = no.into_iter().map(|(_, x)| x.clone()).collect();
                let js = set_condition(&arg, &yes, &no).into_js();
                for x in &domain {
                    let want = yes.iter().any(|y| y.same(x));
                    assert_eq!(
                        eval(&js, &[(arg.reference.as_str(), x)]),
                        want,
                        "{js} at {} = {}",
                        arg.reference,
                        x.to_js()
                    );
                }
            }
        }
    }

    #[test]
    fn conditions_read_as_thresholds_null_checks_and_what_is_left_out() {
        let cond = |a: &ArgInfo, yes: &[Lit], no: &[Lit]| set_condition(a, yes, no).into_js();
        let n = Lit::Num;
        let s = |x: &str| Lit::Str(x.into());
        let null = Lit::Js("null".into());
        let count = arg("count", ArgKind::Number);
        assert_eq!(cond(&count, &[n(1.0), n(3.0)], &[n(0.0)]), "root.count > 0");
        assert_eq!(cond(&count, &[n(0.0), n(1.0)], &[n(3.0)]), "root.count < 3");
        // One value is no threshold.
        assert_eq!(
            cond(&count, &[n(7.0)], &[n(2.0), n(3.0)]),
            "root.count === 7"
        );
        // Nor are values on both sides.
        assert_eq!(
            cond(&count, &[n(0.0), n(7.0)], &[n(2.0), n(3.0)]),
            "(root.count === 0 || root.count === 7)"
        );
        let icon = arg("leadingVisual", ArgKind::Enum);
        let icons = [s("EyeIcon"), s("XIcon"), s("HeartIcon")];
        assert_eq!(
            cond(&icon, &icons, std::slice::from_ref(&null)),
            "root.leadingVisual != null"
        );
        assert_eq!(
            cond(&icon, std::slice::from_ref(&null), &icons),
            "root.leadingVisual == null"
        );
        let variant = arg("variant", ArgKind::Enum);
        assert_eq!(
            cond(
                &variant,
                &[s("primary"), s("danger"), s("invisible")],
                &[s("default"), s("link")]
            ),
            "(root.variant !== \"default\" && root.variant !== \"link\")"
        );
        assert_eq!(
            cond(
                &variant,
                &[s("primary"), s("danger")],
                &[s("default"), s("link")]
            ),
            "(root.variant === \"primary\" || root.variant === \"danger\")"
        );
        assert_eq!(
            cond(&icon, &[s("EyeIcon"), s("XIcon")], &[null, s("HeartIcon")]),
            "(root.leadingVisual === \"EyeIcon\" || root.leadingVisual === \"XIcon\")"
        );
        assert_eq!(cond(&variant, &[s("primary")], &[]), "true");
    }

    #[test]
    fn an_enum_s_options_are_told_apart_though_not_sampled() {
        // Large and small sampled, extra-large an option no sample set: it
        // is not taken to be large or small.
        let mut args = args();
        args[1].options = ["small", "medium", "large", "xlarge"]
            .map(|o| Lit::Str(o.into()))
            .to_vec();
        let variations = variations();
        let binder = Binder {
            args: &args,
            variations: &variations,
        };
        let (large, small) = (Lit::Str("large".into()), Lit::Str("small".into()));
        assert_eq!(
            binder.condition(1, &[&large, &small]).into_js(),
            "(root.size === \"large\" || root.size === \"small\")"
        );
        let args = self::args();
        let binder = Binder {
            args: &args,
            variations: &variations,
        };
        assert_eq!(
            binder.condition(1, &[&large, &small]).into_js(),
            "root.size !== \"medium\""
        );
    }

    #[test]
    fn a_pair_condition_holds_at_every_sampled_pair() {
        // Each set of primary/size pairs the binder may be asked about, at
        // every combination of their sampled values.
        let args = args();
        let variations = variations();
        let binder = Binder {
            args: &args,
            variations: &variations,
        };
        let (da, db) = (binder.domain(0), binder.domain(1));
        let all: Vec<(Lit, Lit)> = da
            .iter()
            .flat_map(|x| db.iter().map(move |y| (x.clone(), y.clone())))
            .filter(|(x, y)| !x.same(&args[0].base) && !y.same(&args[1].base))
            .collect();
        for mask in 1..(1u32 << all.len()) {
            let os: Vec<Override> = all
                .iter()
                .enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .map(|(_, (x, y))| Override {
                    a: x.clone(),
                    b: y.clone(),
                    value: Lit::Bool(true),
                })
                .collect();
            let refs: Vec<&Override> = os.iter().collect();
            let js = binder.pairs_condition(0, 1, &refs).into_js();
            for x in &da {
                for y in &db {
                    let want = os.iter().any(|o| o.a.same(x) && o.b.same(y));
                    assert_eq!(
                        eval(&js, &[("root.primary", x), ("root.size", y)]),
                        want,
                        "{js} at primary = {}, size = {}",
                        x.to_js(),
                        y.to_js()
                    );
                }
            }
        }
    }
}
