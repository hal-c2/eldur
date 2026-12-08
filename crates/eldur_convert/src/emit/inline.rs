//! An inline formatting context with atomic inline-level boxes (replaced
//! elements, controls, `inline-block`, `inline-flex`, …) → `EldurLines`.
//!
//! One `Text` cannot hold a box, so the content is cut at the boxes only: each
//! run of text stays one `Text`, shaped whole, its inline elements its nodes. The
//! one line layouter, `EldurLines.qml`, is written beside `Main.qml`: it knows the
//! real measures, follows the viewport, and also places what a script changes.

use eldur_css::{
    BoxSizing, ComputedStyle, Length, LengthAuto, LineHeight, Overflow, Size, TextAlign,
    TextDecorationLine, VerticalAlign, WhiteSpace,
};
use eldur_dom::NodeId;
use eldur_qml::{Member, Object, Value};

use super::controls::{line_box, normal_line, text_scale};
use super::decoration::{border_width, is_visible};
use super::units::{bound, fmt_number, has_percentage, length_expr, number, round};
use super::{Emitter, Level};
use crate::boxes::{BoxKind, Inline, LayoutBox, Span, node_line};

/// The layouter, written beside `Main.qml` when anything may use it.
pub(crate) const ELDUR_LINES_QML: &str = include_str!("EldurLines.qml");
pub(crate) const ELDUR_RUN_QML: &str = include_str!("EldurRun.qml");

/// Every direct `Text` of an `EldurLines` under `obj` becomes an `EldurRun`,
/// without the properties that type already has. Done last, since the emitters
/// recognise a run by being a `Text`.
pub(crate) fn name_runs(obj: &mut Object) {
    let lines = obj.type_name == "EldurLines";
    for child in obj.children_mut() {
        if lines && child.type_name == "Text" {
            child.type_name = "EldurRun".to_owned();
            // `EldurLines` resolves a run's stack, for the same cost as an enum.
            if let Some(Value::Expr(e)) = child.get("font.family")
                && let Some(literal) = e
                    .strip_prefix("EldurFonts.family(")
                    .and_then(|e| e.strip_suffix(')'))
                && let Ok(stack) = serde_json::from_str::<String>(literal)
            {
                child.set("font.family", Value::string(stack));
            }
            // What a `Text` left unset stays Qt's default, not the run's.
            for (name, common, unset) in [
                ("textFormat", "Text.PlainText", "Text.AutoText"),
                ("wrapMode", "Text.WordWrap", "Text.NoWrap"),
                ("renderType", "Text.NativeRendering", "Text.QtRendering"),
            ] {
                match child.get(name) {
                    None => {
                        child.set(name, Value::expr(unset));
                    }
                    Some(Value::Expr(e)) if e == common => {
                        child.members.retain(
                            |m| !matches!(m, Member::Property { name: n, .. } if n == name),
                        );
                    }
                    Some(_) => {}
                }
            }
        }
        name_runs(child);
    }
}
/// What an inline element paints of its own box, beside it when used.
pub(crate) const ELDUR_INLINE_BOX_QML: &str = include_str!("EldurInlineBox.qml");

/// The width of a created inline element or text run on an `EldurLines`
/// line: its natural width, no wider than the line.
const OWN_WIDTH: &str = "parent ? Math.min(implicitWidth, parent.width) : implicitWidth";

/// Whether `items` hold an atomic inline-level box, at any depth.
pub(crate) fn has_atomic(items: &[Inline<'_>]) -> bool {
    items.iter().any(|item| match item {
        Inline::Atomic(_) => true,
        Inline::Span(span) => has_atomic(&span.children),
        Inline::Text(_) | Inline::LineBreak | Inline::FloatAnchor(_) => false,
    })
}

/// Whether a span's box on the line differs from its parent's: its own font,
/// line height or alignment. One `Text` has one of each, so such a span is a run
/// of its own, and `EldurLines` makes the line box from all of them (layout.md §1.3).
/// A bold face of the same extents changes nothing and stays a tag.
fn own_box(parent: &ComputedStyle, span: &ComputedStyle) -> bool {
    span.vertical_align != VerticalAlign::Baseline
        || (span.font_size - parent.font_size).abs() > 1e-3
        || super::fonts::expected_face(&span.font_family)
            != super::fonts::expected_face(&parent.font_family)
        || super::fonts::extents(span) != super::fonts::extents(parent)
        || (line_height(span) - line_height(parent)).abs() > 1e-3
        || relative_offset(span) != (0.0, 0.0)
}

/// How far `position: relative` moves an inline element from where its line has it.
/// A `%` has nothing to resolve against here, and left and top win as in CSS 2.2 §9.4.3.
pub(super) fn relative_offset(style: &ComputedStyle) -> (f32, f32) {
    if style.position != eldur_css::Position::Relative {
        return (0.0, 0.0);
    }
    let axis = |near: &LengthAuto, far: &LengthAuto| match (near, far) {
        (LengthAuto::Length(l), _) => l.as_px().unwrap_or(0.0),
        (LengthAuto::Auto, LengthAuto::Length(l)) => -l.as_px().unwrap_or(0.0),
        (LengthAuto::Auto, LengthAuto::Auto) => 0.0,
    };
    (
        axis(&style.left, &style.right),
        axis(&style.top, &style.bottom),
    )
}

fn holds_own_box(parent: &ComputedStyle, items: &[Inline<'_>]) -> bool {
    items.iter().any(|item| match item {
        Inline::Span(span) => {
            own_box(parent, span.style) || holds_own_box(span.style, &span.children)
        }
        Inline::Text(_) | Inline::Atomic(_) | Inline::LineBreak | Inline::FloatAnchor(_) => false,
    })
}

/// Whether a run must be cut at this span for the box it paints: on a line of
/// runs nothing is RichText, so any background or side space is drawn beside the text.
fn paints_on_line(style: &ComputedStyle) -> bool {
    paints_box(style)
        || !style.background_color.is_transparent()
        || super::text::inline_space(style, super::text::Side::Left) > 0.0
        || super::text::inline_space(style, super::text::Side::Right) > 0.0
        || has_side_margin(style)
}

/// Whether an inline element's margins push its neighbours apart. A `Text` has
/// no room for space between its runs, so the element is a run of its own and
/// its margins are that run's (`run_margins`).
fn has_side_margin(style: &ComputedStyle) -> bool {
    side_px(&style.margin.left) != 0.0 || side_px(&style.margin.right) != 0.0
}

/// Whether an inline element paints a box RichText cannot: RichText has a background
/// as tall as its line, with no corners or borders. Such an element is a run of its
/// own and `EldurInlineBox` draws behind it. A square background stays in RichText,
/// its vertical padding unpainted (see 45-inline-boxes `#p-tall`).
pub(crate) fn paints_box(style: &ComputedStyle) -> bool {
    let sides = [
        &style.border.top,
        &style.border.right,
        &style.border.bottom,
        &style.border.left,
    ];
    if sides.into_iter().any(is_visible) {
        return true;
    }
    let r = &style.border_radius;
    let rounded = [&r.top_left, &r.top_right, &r.bottom_right, &r.bottom_left]
        .iter()
        .any(|c| !c.is_zero());
    !style.background_color.is_transparent() && rounded
}

fn draws_box(style: &ComputedStyle) -> bool {
    !style.background_color.is_transparent() || paints_box(style)
}

/// The innermost element that paints a box and holds all of `items`.
fn sole_box<'a>(items: &[Inline<'a>]) -> Option<&'a ComputedStyle> {
    let [Inline::Span(span)] = items else {
        return None;
    };
    sole_box(&span.children).or(paints_box(span.style).then_some(span.style))
}

fn holds_box(items: &[Inline<'_>]) -> bool {
    items.iter().any(|item| match item {
        // RichText widens a joiner for side space, and that joiner's fallback font
        // then decides the line's height.
        Inline::Span(span) => {
            paints_box(span.style)
                || super::text::inline_space(span.style, super::text::Side::Left) > 0.0
                || super::text::inline_space(span.style, super::text::Side::Right) > 0.0
                || has_side_margin(span.style)
                || holds_box(&span.children)
        }
        Inline::Text(_) | Inline::Atomic(_) | Inline::LineBreak | Inline::FloatAnchor(_) => false,
    })
}

/// Whether `items` must be placed by `EldurLines` for a box an element paints.
pub(crate) fn needs_lines_for_boxes(items: &[Inline<'_>]) -> bool {
    holds_box(items)
}

fn holds_painted(items: &[Inline<'_>]) -> bool {
    items.iter().any(|item| match item {
        Inline::Span(span) => paints_on_line(span.style) || holds_painted(&span.children),
        Inline::Text(_) | Inline::Atomic(_) | Inline::LineBreak | Inline::FloatAnchor(_) => false,
    })
}

/// Whether `items` need `EldurLines` for the runs' own metrics. A span that is
/// the whole line is already the `Text`'s own (`whole_span`).
pub(crate) fn needs_lines_for_runs(block: &ComputedStyle, items: &[Inline<'_>]) -> bool {
    match (super::text::whole_span(block, items), items) {
        (Some(_), [Inline::Span(span)]) => {
            relative_offset(span.style) != (0.0, 0.0) || holds_own_box(span.style, &span.children)
        }
        _ => holds_own_box(block, items),
    }
}

fn has_words(items: &[Inline<'_>]) -> bool {
    items.iter().any(|item| match item {
        Inline::Text(_) | Inline::LineBreak => true,
        Inline::Span(span) => has_words(&span.children),
        Inline::Atomic(_) | Inline::FloatAnchor(_) => false,
    })
}

/// The horizontal margins a run's spans take on the line. One `Text` cannot put
/// space inside itself, so only those at the run's edges can be honoured: each
/// span that starts or ends it, a separator's `::after` within its item as much
/// as the item.
fn run_margins(items: &[Inline<'_>]) -> [f32; 2] {
    fn edge<'a, 'b>(items: &'b [Inline<'a>], last: bool) -> Option<&'b Span<'a>> {
        let is_space = |i: &&Inline<'_>| matches!(i, Inline::Text(t) if t.trim().is_empty());
        let item = if last {
            items.iter().rev().find(|i| !is_space(i))
        } else {
            items.iter().find(|i| !is_space(i))
        };
        match item {
            Some(Inline::Span(s)) => Some(s),
            _ => None,
        }
    }
    let mut left = 0.0;
    let mut at = items;
    while let Some(span) = edge(at, false) {
        left += side_px(&span.style.margin.left);
        at = &span.children;
    }
    let mut right = 0.0;
    let mut at = items;
    while let Some(span) = edge(at, true) {
        right += side_px(&span.style.margin.right);
        at = &span.children;
    }
    [left, right]
}

pub(super) fn side_px(m: &LengthAuto) -> f32 {
    match m {
        LengthAuto::Length(l) => l.as_px().unwrap_or(0.0),
        LengthAuto::Auto => 0.0,
    }
}

/// The boxes a run paints, outermost first, and whether each opens and closes in
/// this run; `runs` is every run of the line, for an element an atomic cuts.
fn run_boxes<'b, 'a>(
    items: &'b [Inline<'a>],
    this: usize,
    runs: &[Vec<Option<NodeId>>],
) -> Vec<(&'b Span<'a>, bool, bool)> {
    let mut spans = Vec::new();
    each_span(items, &mut spans);
    spans
        .into_iter()
        .filter(|s| paints_on_line(s.style))
        .map(|s| {
            let mut with = runs
                .iter()
                .enumerate()
                .filter(|(_, r)| s.node.is_some() && r.contains(&s.node))
                .map(|(n, _)| n);
            let first = with.next().unwrap_or(this);
            let last = with.next_back().unwrap_or(first);
            (s, first == this, last == this)
        })
        .collect()
}

/// `l` plus `extra` px as a number or a binding, its percentages of `base`,
/// the width of the line's containing block (CSS 2.2 §10.2). Any
/// `<length-percentage>` takes this path: a `calc()` that can come out
/// negative, such as `calc(50% - 20px)`, computes to one clamped at zero, a
/// `max()`, which is no plain percentage.
fn length_plus(l: &Length, base: &str, extra: f32) -> String {
    if let Some(px) = l.as_px() {
        return fmt_number(round(px + extra));
    }
    match l {
        Length::Linear(lp) if lp.vw == 0.0 && lp.vh == 0.0 => format!(
            "{base} * {} + {}",
            fmt_number(f64::from(lp.percent) / 100.0),
            fmt_number(round(lp.px + extra))
        ),
        _ if round(extra) == 0.0 => length_expr(l, base),
        _ => format!("{} + {}", length_expr(l, base), fmt_number(round(extra))),
    }
}

/// `width` held between `max-width` and `min-width`, `min-width` winning
/// (CSS 2.2 §10.4), each plus `extra` px, their percentages of `base`.
fn bounded_width(style: &ComputedStyle, width: String, base: &str, extra: f32) -> String {
    let mut width = width;
    if let Size::Length(max) = &style.max_width {
        width = bound("min", length_plus(max, base, extra), width);
    }
    if let Size::Length(min) = &style.min_width
        && min.as_px() != Some(0.0)
    {
        width = bound("max", length_plus(min, base, extra), width);
    }
    width
}

/// A horizontal margin of an atomic inline: px, or a binding when it is not
/// one, its percentages of `base`. Negative margins are held at zero, as a
/// line places nothing over its neighbours.
fn side_margin(m: &LengthAuto, base: &str) -> (f32, Option<String>) {
    match m {
        LengthAuto::Length(l) => match l.as_px() {
            Some(px) => (px.max(0.0), None),
            None => (0.0, Some(format!("Math.max(0, {})", length_expr(l, base)))),
        },
        LengthAuto::Auto => (0.0, None),
    }
}

/// A piece of the line `EldurLines` places.
enum Piece<'b, 'a> {
    /// A run of text between boxes, its spans kept.
    Run(Vec<Inline<'a>>),
    /// A box, with the innermost element around it that has its own node,
    /// the outermost one that makes a stacking context, the elements around
    /// it, outermost first, and the opacity they fade it by, multiplied.
    Atomic(
        &'b LayoutBox<'a>,
        Option<NodeId>,
        Option<&'b ComputedStyle>,
        Vec<NodeId>,
        f32,
    ),
}

/// The `@keyframes` rules by name.
pub(super) type Keyframes = std::collections::BTreeMap<String, Vec<eldur_css::Keyframe>>;

/// Whether one of `style`'s animations changes its `opacity`.
pub(super) fn animates_opacity(style: &ComputedStyle, keyframes: &Keyframes) -> bool {
    style.animations.iter().any(|a| {
        keyframes.get(&a.name).is_some_and(|frames| {
            frames
                .iter()
                .any(|f| f.declarations.iter().any(|d| d.0 == "opacity"))
        })
    })
}

/// The opacity an inline element fades what it holds by. It has no item to
/// play an animation of its opacity on, so with one it fades nothing, as an
/// inline element did before it faded at all: its first frame held for good
/// would keep what a fade-in shows hidden.
pub(super) fn span_fade(style: &ComputedStyle, keyframes: &Keyframes) -> f32 {
    if animates_opacity(style, keyframes) {
        1.0
    } else {
        style.opacity
    }
}

/// Whether a span has a `z-index` that applies to it, from its rules or a
/// class, rather than making a stacking context at `auto`.
fn has_own_level(span: &ComputedStyle) -> bool {
    span.z_index.is_some() && crate::boxes::is_containing_block(span)
}

/// The level a span that makes a stacking context lifts its block by, for
/// a box in it with a level, as `stack_above_flow` has a block's: its own
/// `z-index` over the flow, or over the flow and no higher at `auto`. One
/// under 0 stays in the flow, as a block's does. The span is the one in the
/// world being emitted, so a level a class gives it counts.
fn context_level(span: &ComputedStyle) -> Option<Level> {
    match span.z_index {
        Some(z) if crate::boxes::is_containing_block(span) => (z >= 0).then(|| Level::from(z) + 1),
        _ => Some(1),
    }
}

fn pieces<'b, 'a>(
    keyframes: &Keyframes,
    parent: &ComputedStyle,
    items: &'b [Inline<'a>],
    chain: &mut Vec<&'b Span<'a>>,
    run: &mut Vec<Inline<'a>>,
    out: &mut Vec<Piece<'b, 'a>>,
) {
    for item in items {
        match item {
            Inline::Atomic(b) => {
                end_run(run, out);
                let owner = chain.iter().rev().find_map(|span| span.node);
                let kept = chain
                    .iter()
                    .find(|span| super::flow::is_context(span.style))
                    .map(|span| span.style);
                let around = chain.iter().filter_map(|span| span.node).collect();
                let fade = chain
                    .iter()
                    .map(|span| span_fade(span.style, keyframes))
                    .product();
                out.push(Piece::Atomic(b, owner, kept, around, fade));
            }
            Inline::Span(span)
                if has_atomic(&span.children)
                    || holds_own_box(span.style, &span.children)
                    || holds_painted(&span.children) =>
            {
                let own = own_box(parent, span.style) || paints_on_line(span.style);
                if own {
                    end_run(run, out);
                }
                chain.push(span);
                // With only boxes in it, no run would give the element a node.
                if span.node.is_some() && !has_words(&span.children) {
                    push_in_chain(run, Inline::Text(String::new()), chain);
                }
                pieces(keyframes, span.style, &span.children, chain, run, out);
                chain.pop();
                if own {
                    end_run(run, out);
                }
            }
            Inline::Span(span) if own_box(parent, span.style) || paints_on_line(span.style) => {
                end_run(run, out);
                push_in_chain(run, item.clone(), chain);
                end_run(run, out);
            }
            other => push_in_chain(run, other.clone(), chain),
        }
    }
}

/// What a run's boxes are, outermost first: each span around its text that has
/// its own box on the line. Every leaf of a run has the same ones, as `pieces`
/// cuts where they change, so the first path to a leaf tells.
fn run_levels<'b, 'a>(
    parent: &'b ComputedStyle,
    items: &'b [Inline<'a>],
    out: &mut Vec<(&'b ComputedStyle, Option<NodeId>)>,
) {
    let Some(span) = items.iter().find_map(|item| match item {
        Inline::Span(span) => Some(span),
        Inline::Text(t) if !t.is_empty() => None,
        _ => None,
    }) else {
        return;
    };
    // Text beside the span is of the parent's box, so the span is the same box.
    let beside = items
        .iter()
        .any(|i| matches!(i, Inline::Text(t) if !t.is_empty()));
    if beside && !own_box(parent, span.style) {
        return;
    }
    let mut next = parent;
    if own_box(parent, span.style) {
        out.push((span.style, span.node));
        next = span.style;
    }
    run_levels(next, &span.children, out);
}

/// One run's boxes for `EldurLines`, as a script's changes give them to it too.
/// In JSON, not a JavaScript literal: Qt compiles each binding of a document at a
/// cost that grows with how many it has, and a page has many runs.
fn levels_json(levels: &[(&ComputedStyle, Option<NodeId>)]) -> String {
    let parts: Vec<String> = levels
        .iter()
        .map(|(style, node)| {
            let mut fields = vec![
                format!("\"size\":{}", fmt_number(f64::from(style.font_size))),
                format!("\"family\":{}", super::fonts::stack(style)),
            ];
            if style.font_weight != 400 {
                fields.push(format!("\"weight\":{}", style.font_weight));
            }
            if style.font_style != eldur_css::FontStyle::Normal {
                fields.push("\"italic\":true".to_owned());
            }
            if let Some(line) = super::text::line_height(style) {
                fields.push(format!("\"line\":{}", fmt_number(f64::from(line))));
            }
            let (rel_x, rel_y) = relative_offset(style);
            if rel_x != 0.0 {
                fields.push(format!("\"relX\":{}", fmt_number(f64::from(rel_x))));
            }
            if rel_y != 0.0 {
                fields.push(format!("\"relY\":{}", fmt_number(f64::from(rel_y))));
            }
            let align = match style.vertical_align {
                VerticalAlign::Baseline => None,
                VerticalAlign::Sub => Some("sub"),
                VerticalAlign::Super => Some("super"),
                VerticalAlign::Top => Some("top"),
                VerticalAlign::TextTop => Some("text-top"),
                VerticalAlign::Middle => Some("middle"),
                VerticalAlign::Bottom => Some("bottom"),
                VerticalAlign::TextBottom => Some("text-bottom"),
                VerticalAlign::Length(px) => {
                    fields.push(format!("\"shift\":{}", fmt_number(f64::from(px))));
                    None
                }
                VerticalAlign::Percent(p) => {
                    fields.push(format!("\"percent\":{}", fmt_number(f64::from(p))));
                    None
                }
            };
            if let Some(align) = align {
                fields.push(format!("\"align\":\"{align}\""));
            }
            // The runs a top or bottom box holds are one thing on the line.
            if matches!(
                style.vertical_align,
                VerticalAlign::Top | VerticalAlign::Bottom
            ) && let Some(node) = node
            {
                fields.push(format!("\"group\":{}", node.index()));
            }
            format!("{{{}}}", fields.join(","))
        })
        .collect();
    format!("[{}]", parts.join(","))
}

/// Puts `inner` in `run` inside `chain`, the spans cut at a box, in the piece
/// already open for them when there is one.
fn push_in_chain<'a>(run: &mut Vec<Inline<'a>>, inner: Inline<'a>, chain: &[&Span<'a>]) {
    let Some((span, rest)) = chain.split_first() else {
        run.push(inner);
        return;
    };
    if let Some(Inline::Span(open)) = run.last_mut()
        && open.node == span.node
        && open.node.is_some()
    {
        push_in_chain(&mut open.children, inner, rest);
        return;
    }
    let mut children = Vec::new();
    push_in_chain(&mut children, inner, rest);
    run.push(Inline::Span(Span {
        node: span.node,
        style: span.style,
        children,
    }));
}

/// `items` without the second of two spaces an empty span holds apart: what the
/// `Text` draws until a script fills the span.
fn drop_doubled_spaces<'a>(items: &[Inline<'a>], after_space: &mut bool) -> Vec<Inline<'a>> {
    let mut out = Vec::new();
    for item in items {
        match item {
            Inline::Text(t) => {
                let t = if *after_space {
                    t.strip_prefix(' ').unwrap_or(t)
                } else {
                    t
                };
                if !t.is_empty() {
                    *after_space = t.ends_with(' ');
                    out.push(Inline::Text(t.to_owned()));
                }
            }
            Inline::Span(s) => out.push(Inline::Span(Span {
                node: s.node,
                style: s.style,
                children: drop_doubled_spaces(&s.children, after_space),
            })),
            other => {
                *after_space = false;
                out.push(other.clone());
            }
        }
    }
    out
}

/// Every span in `items`, depth first.
fn each_span<'b, 'a>(items: &'b [Inline<'a>], out: &mut Vec<&'b Span<'a>>) {
    for item in items {
        if let Inline::Span(span) = item {
            out.push(span);
            each_span(&span.children, out);
        }
    }
}

/// The opacity `span` and the elements in `items` around it fade it by,
/// multiplied; `None` when it is not in `items`.
fn faded_by(items: &[Inline<'_>], span: &Span<'_>, keyframes: &Keyframes) -> Option<f32> {
    items.iter().find_map(|item| match item {
        Inline::Span(s) if std::ptr::addr_eq(s, span) => Some(span_fade(s.style, keyframes)),
        Inline::Span(s) => {
            faded_by(&s.children, span, keyframes).map(|a| a * span_fade(s.style, keyframes))
        }
        _ => None,
    })
}

/// Fades a box on the line by the opacity of the elements around it, which
/// have no item of their own to carry it, on top of the box's own. Where a
/// script may write the box's style the fade is declared too (`declare`), so
/// an opacity it writes or reads is the box's own (`_fadedOpacity`,
/// `_ownOpacity`). The runtime gets the own opacity back by dividing by the
/// fade, so there both are kept to 1e-6 rather than 1/100. A fade of 0 and
/// `visibility: hidden` leave nothing to divide: the own opacity is declared.
fn fade_atomic(placed: &mut Object, fade: f32, declare: bool, style: &ComputedStyle) {
    let own = placed.get("opacity").cloned();
    // A wrapper that places the box has no opacity of the box's to lose.
    let hidden = declare && own.is_some() && style.visibility == eldur_css::Visibility::Hidden;
    if fade >= 1.0 && !hidden {
        return;
    }
    let keep = |v: f64| {
        let scale = if declare { 1e6 } else { 100.0 };
        (v * scale).round() / scale
    };
    let fade_value = keep(f64::from(fade));
    let faded = match &own {
        Some(Value::Number(own)) => Value::Number(keep(own * f64::from(fade))),
        Some(Value::Expr(own)) => Value::Expr(format!("({own}) * {}", fmt_number(fade_value))),
        _ => Value::Number(fade_value),
    };
    placed.set("opacity", faded);
    if declare {
        if fade_value == 0.0 || hidden {
            placed.members.insert(
                0,
                Member::PropertyDecl {
                    ty: "real".to_owned(),
                    name: "eldurOwnOpacity".to_owned(),
                    value: Some(match own {
                        _ if hidden => Value::Number(keep(f64::from(style.opacity))),
                        Some(v @ (Value::Number(_) | Value::Expr(_))) => v,
                        _ => Value::Number(1.0),
                    }),
                    readonly: true,
                    required: false,
                },
            );
        }
        placed.members.insert(
            0,
            Member::PropertyDecl {
                ty: "real".to_owned(),
                name: "eldurInlineFade".to_owned(),
                value: Some(Value::Number(fade_value)),
                readonly: true,
                required: false,
            },
        );
    }
    // QML multiplies the opacity into each thing drawn; CSS fades the box as
    // one picture.
    if fade < 1.0 && super::paints_count(placed) > 1 {
        placed.set("layer.enabled", true);
    }
}

fn end_run<'a>(run: &mut Vec<Inline<'a>>, out: &mut Vec<Piece<'_, 'a>>) {
    if !run.is_empty() {
        out.push(Piece::Run(std::mem::take(run)));
    }
}

/// The line height of `style` in px.
pub(super) fn line_height(style: &ComputedStyle) -> f32 {
    match style.line_height {
        LineHeight::Normal => super::fonts::normal_line(style),
        LineHeight::Number(n) => n * style.font_size,
        LineHeight::Px(px) => px,
    }
}

/// The baseline of a line of `style`'s text, from the top of the line box:
/// the glyphs are centred in it (half-leading).
pub(super) fn text_baseline(style: &ComputedStyle) -> f32 {
    super::text::whole_baseline(style, line_height(style))
}

/// The first box of an atomic inline a line places.
struct Part {
    obj: Object,
    hint: String,
    margins: [f32; 4],
    /// The left and right margins that are bindings, not px.
    side_margins: [Option<String>; 2],
    own: bool,
}

/// How the line finds an atomic's baseline, when it is not the walk over its
/// last lines; `none` is its bottom margin edge (CSS 2.2 §10.8.1).
fn baseline_kind(a: &LayoutBox<'_>) -> Option<&'static str> {
    let style = &*a.style;
    if style.overflow_x != Overflow::Visible || style.overflow_y != Overflow::Visible {
        return Some("none");
    }
    (a.kind == BoxKind::Flex || a.kind == BoxKind::Grid).then_some("first")
}

// The line puts each of a run's lines on its baseline, and Qt spaces fixed-height
// lines unevenly once they are moved: a run keeps its font's natural height.
fn drop_own_leading(text: &mut Object) {
    text.members.retain(|m| {
        !matches!(m, Member::Property { name, .. }
            if name == "lineHeight" || name == "lineHeightMode" || name == "transform"
                || name == "bottomPadding")
    });
}

/// What a run's own `line-height` asks of its line, for `EldurLines`.
fn declare_own_line(text: &mut Object, pixels: f32) {
    text.members.insert(
        0,
        Member::PropertyDecl {
            ty: "real".to_owned(),
            name: "eldurOwnLine".to_owned(),
            value: Some(number(pixels)),
            readonly: true,
            required: false,
        },
    );
}

fn string_property(obj: &mut Object, name: &str, value: &str) {
    obj.members.insert(
        0,
        Member::PropertyDecl {
            ty: "string".to_owned(),
            name: name.to_owned(),
            value: Some(Value::String(value.to_owned())),
            readonly: false,
            required: false,
        },
    );
}

fn vertical_align(obj: &mut Object, style: &ComputedStyle) {
    let mut align = style.vertical_align;
    // An atomic box's line height, if it has none of its own, is its font's.
    if let VerticalAlign::Percent(p) = align {
        align = VerticalAlign::Length(p / 100.0 * line_height(style));
    }
    let name = match align {
        VerticalAlign::Baseline => return,
        VerticalAlign::Sub => "sub",
        VerticalAlign::Super => "super",
        VerticalAlign::Top => "top",
        VerticalAlign::TextTop => "text-top",
        VerticalAlign::Middle => "middle",
        VerticalAlign::Bottom => "bottom",
        VerticalAlign::TextBottom => "text-bottom",
        VerticalAlign::Length(px) => {
            obj.members.insert(
                0,
                Member::PropertyDecl {
                    ty: "real".to_owned(),
                    name: "eldurVShift".to_owned(),
                    value: Some(number(px)),
                    readonly: false,
                    required: false,
                },
            );
            "length"
        }
        VerticalAlign::Percent(_) => return,
    };
    string_property(obj, "eldurVAlign", name);
}

impl Emitter<'_, '_> {
    /// The `EldurLines` of block container `b`'s inline content `items`.
    pub(super) fn inline_flow(
        &mut self,
        b: &LayoutBox<'_>,
        decoration: TextDecorationLine,
        items: &[Inline<'_>],
        line: Option<u32>,
    ) -> Object {
        let style = &*b.style;
        let flow_id = self
            .ids
            .claim(&format!("{} flow", super::hint(self.doc, b)));
        let mut list = Vec::new();
        let mut run = Vec::new();
        pieces(
            &self.styles.keyframes,
            style,
            items,
            &mut Vec::new(),
            &mut run,
            &mut list,
        );
        end_run(&mut run, &mut list);

        let mut flow = Object::new("EldurLines").with_id(flow_id.clone());
        // The strut: the block's font and line height.
        let strut = self.text(style, decoration, &[], line);
        for member in &strut.members {
            if let Member::Property { name, value } = member
                && (name.starts_with("font.") || name == "font" || name == "color")
            {
                flow.set(name, value.clone());
            }
        }
        if let Some(lh) = super::text::line_height(style) {
            flow.set("lineHeight", number(lh));
        }
        if let Some(size) = super::fonts::css_size(style) {
            flow.set("cssSize", Value::Number(size));
        }
        match style.text_align {
            TextAlign::Center => {
                flow.set("textAlign", Value::expr("Text.AlignHCenter"));
            }
            TextAlign::Right | TextAlign::End => {
                flow.set("textAlign", Value::expr("Text.AlignRight"));
            }
            TextAlign::Justify => {
                flow.set("textAlign", Value::expr("Text.AlignJustify"));
            }
            _ => {}
        }
        if style.white_space == WhiteSpace::NoWrap || style.white_space == WhiteSpace::Pre {
            flow.set("noWrap", true);
        }
        if !matches!(style.white_space, WhiteSpace::Normal | WhiteSpace::NoWrap) {
            flow.set("preserveSpace", true);
        }

        // Boxes cut elements too, but those are told by `all_inline`; these are
        // the elements only runs cut.
        let mut seen = std::collections::HashSet::new();
        for piece in &list {
            // A generated box is not a child `all_inline` sees, but the element
            // around it reaches across it all the same: the runtime finds the
            // box by the element's key.
            if let Piece::Atomic(_, Some(owner), ..) = piece {
                self.cut_nodes.insert(*owner);
            }
            if let Piece::Run(items) = piece {
                let mut spans = Vec::new();
                each_span(items, &mut spans);
                for node in spans.iter().filter_map(|s| s.node) {
                    if !seen.insert(node) {
                        self.cut_nodes.insert(node);
                    }
                }
            }
        }

        let run_nodes: Vec<Vec<Option<NodeId>>> = list
            .iter()
            .filter_map(|piece| match piece {
                Piece::Run(items) => {
                    let mut spans = Vec::new();
                    each_span(items, &mut spans);
                    Some(spans.iter().map(|s| s.node).collect())
                }
                Piece::Atomic(..) => None,
            })
            .collect();
        let mut run_index = 0;
        let mut runs = false;
        // Links whose first box has been made the link that is read.
        let mut named_links = std::collections::HashSet::new();
        for piece in list {
            match piece {
                Piece::Run(items) => {
                    let drawn = drop_doubled_spaces(&items, &mut false);
                    // The run is drawn in the font of its innermost box: tags
                    // cannot give an exact size or a family, and this line has
                    // only `lineLaidOut` to place a Text with.
                    let mut levels = Vec::new();
                    run_levels(style, &items, &mut levels);
                    let mut own = sole_box(&drawn).unwrap_or(style).clone();
                    if let Some((leaf, _)) = levels.last() {
                        own.font_size = leaf.font_size;
                        own.font_family.clone_from(&leaf.font_family);
                        own.line_height = leaf.line_height;
                    }
                    self.boxes_drawn = true;
                    let mut text = self.text(&own, decoration, &drawn, line);
                    self.boxes_drawn = false;
                    // A run that is all one span hoists that span's font, which
                    // may not be the innermost.
                    if !levels.is_empty() {
                        let leaf_font = self.text(&own, decoration, &[], line);
                        for member in &leaf_font.members {
                            if let Member::Property { name, value } = member
                                && (name == "font.pixelSize" || name == "font.family")
                            {
                                text.set(name, value.clone());
                            }
                        }
                    }
                    drop_own_leading(&mut text);
                    if !levels.is_empty() {
                        text.members.insert(
                            0,
                            Member::PropertyDecl {
                                ty: "string".to_owned(),
                                name: "eldurRun".to_owned(),
                                value: Some(Value::string(levels_json(&levels))),
                                readonly: false,
                                required: false,
                            },
                        );
                    }
                    let mut spans = Vec::new();
                    each_span(&items, &mut spans);
                    // A label cut by its control still takes a press on its words.
                    for span in spans {
                        if !span.node.is_some_and(|n| self.has_tapped_label(n)) {
                            self.label_tap(&mut text, span.node);
                        }
                    }
                    // The line aligns; a justified Text spreads its full lines.
                    if style.text_align != TextAlign::Justify {
                        text.members.retain(|m| {
                            !matches!(m, Member::Property { name, .. }
                                if name == "horizontalAlignment")
                        });
                    }
                    let boxes = run_boxes(&items, run_index, &run_nodes);
                    run_index += 1;
                    let [left, right] = self.paint_run_boxes(&mut text, &items, &boxes, line);
                    for (name, m) in [("eldurMarginLeft", left), ("eldurMarginRight", right)] {
                        if m != 0.0 {
                            text.members.insert(
                                0,
                                Member::PropertyDecl {
                                    ty: "real".to_owned(),
                                    name: name.to_owned(),
                                    value: Some(number(m)),
                                    readonly: true,
                                    required: false,
                                },
                            );
                        }
                    }
                    if self.runtime_dom {
                        self.declare_run_model(&mut text, b, decoration, &items);
                    }
                    flow.push_child(text);
                }
                Piece::Atomic(a, owner, kept, around, fade) => {
                    let before = self.above_flow.take();
                    let part = self.atomic(a, decoration, &flow_id);
                    // A span that makes a stacking context keeps a level the
                    // box has, or a class gives it, inside, and lifts a box
                    // with none by a level of its own: the block takes the
                    // span's level in the box's place. One at `auto` with no
                    // level for the box lifts nothing, as a block at `auto`
                    // does not (`stack_above_flow`): the block would tie an
                    // earlier overlay and paint its background over it.
                    if let Some(span) = kept
                        && (self.above_flow.is_some() || has_own_level(span))
                    {
                        self.above_flow = context_level(span);
                    }
                    self.above_flow = match (before, self.above_flow) {
                        (Some(a), Some(b)) => Some(a.max(b)),
                        (a, b) => a.or(b),
                    };
                    runs |= part.own;
                    let mut obj = part.obj;
                    // A `Text` is placed as a run: the line measures it on its
                    // natural height.
                    if obj.type_name == "Text" && own_box(style, &a.style) {
                        drop_own_leading(&mut obj);
                        declare_own_line(&mut obj, line_height(&a.style));
                    }
                    let kind = baseline_kind(a);
                    if let Some(kind) = kind {
                        string_property(&mut obj, "eldurBaseline", kind);
                    }
                    if let Some(owner) = owner.filter(|_| self.runtime_dom) {
                        obj.members.insert(
                            0,
                            Member::PropertyDecl {
                                ty: "int".to_owned(),
                                name: "eldurInlineOwner".to_owned(),
                                value: Some(number(owner.index() as f32)),
                                readonly: true,
                                required: false,
                            },
                        );
                    }
                    // The item a line holds is the one the runtime shows, hides
                    // and keeps at its element's end.
                    let pseudo = obj
                        .members
                        .iter()
                        .position(|m| matches!(m, Member::PropertyDecl { name, .. } if name == "eldurPseudo"))
                        .filter(|_| !part.own)
                        .map(|at| obj.members.remove(at));
                    // An animation of the box's own opacity sets it unfaded, so
                    // the fade goes on an item around it, as with a margin.
                    let wrap = (fade < 1.0 || owner.is_some())
                        && animates_opacity(&a.style, &self.styles.keyframes);
                    // The runtime finds the box in an item that places it, by
                    // its key, and shows and hides that item with it; that
                    // item carries a fade it declares.
                    let declare = self.places_marked();
                    let mut placed = if part.own {
                        obj
                    } else {
                        self.place_atomic(
                            obj,
                            &part.hint,
                            part.margins,
                            part.side_margins,
                            wrap,
                            declare,
                        )
                    };
                    if let Some(pseudo) = pseudo {
                        placed.members.insert(0, pseudo);
                    }
                    vertical_align(&mut placed, &a.style);
                    // Only a box in an inline element has a fade to follow.
                    if fade < 1.0 || owner.is_some() {
                        fade_atomic(&mut placed, fade, declare, &a.style);
                    }
                    if let Some(link) = a.node.and_then(|n| self.inline_link(n)) {
                        let first = named_links.insert(link);
                        self.atomic_link(&mut placed, a.node, link, first);
                        // The box is the link's item: its `:hover` and the
                        // like bind there, as the text run has none.
                        if self.markers && first && !part.own {
                            placed
                                .members
                                .push(Member::Comment(super::dynamic::marker(link)));
                        }
                    }
                    // An element around it a class may make a stacking
                    // context or not decides its lift, and has no item of
                    // its own: the class binds on the first box it holds.
                    if self.markers {
                        for &span in around.iter().filter(|n| self.restack_contexts.contains(n)) {
                            if self.carried.insert(span) {
                                placed
                                    .members
                                    .push(Member::Comment(super::dynamic::carried_marker(span)));
                            }
                        }
                    }
                    if self.options.source_comments
                        && let Some(node) = a.node
                    {
                        flow.members
                            .push(Member::Comment(super::describe(self.doc, node)));
                    }
                    flow.push_child(placed);
                }
            }
        }
        if runs {
            // The text nodes a script puts between created elements: the
            // runtime makes each from this, in the block's font and colour.
            let run_id = self.ids.claim(&format!("{flow_id} run"));
            let mut run = self.text(style, decoration, &[], line);
            drop_own_leading(&mut run);
            run.members.retain(|m| {
                !matches!(m, Member::Property { name, .. }
                    if name == "horizontalAlignment")
            });
            run.set("width", Value::expr(OWN_WIDTH));
            flow.members.insert(
                0,
                Member::PropertyDecl {
                    ty: "Component".to_owned(),
                    name: "eldurTextRun".to_owned(),
                    value: Some(Value::expr(run_id.clone())),
                    readonly: true,
                    required: false,
                },
            );
            flow.push_child(Object::new("Component").with_id(run_id).child(run));
        }
        flow
    }

    /// Puts the boxes of a run's elements behind its text, and returns what they
    /// and its other spans take on the line beside it.
    fn paint_run_boxes(
        &mut self,
        text: &mut Object,
        items: &[Inline<'_>],
        boxes: &[(&Span<'_>, bool, bool)],
        line: Option<u32>,
    ) -> [f32; 2] {
        // Margins are the run's edges' (`run_margins`); those of the boxes are
        // counted below only for how far each box's outer neighbours reach.
        let margins = run_margins(items);
        if boxes.is_empty() {
            return margins;
        }
        let id = match &text.id {
            Some(id) => id.clone(),
            None if boxes.iter().any(|(span, _, _)| draws_box(span.style)) => {
                let id = self.ids.claim("inline run");
                text.id = Some(id.clone());
                id
            }
            None => String::new(),
        };
        // Inner boxes first: what each takes pushes every box around it outwards.
        let (mut reach_left, mut reach_right) = (0.0, 0.0);
        let (mut margin_left, mut margin_right) = (0.0, 0.0);
        let mut painted = Vec::new();
        for (span, opens, closes) in boxes.iter().rev() {
            let st = span.style;
            // Each element around a box fades it, as it fades its own text.
            let alpha = faded_by(items, span, &self.styles.keyframes).unwrap_or(1.0);
            let pad = |l: &Length| l.as_px().unwrap_or(0.0).max(0.0);
            let (opens, closes) = (*opens, *closes);
            if opens {
                reach_left += pad(&st.padding.left) + border_width(&st.border.left);
            }
            if closes {
                reach_right += pad(&st.padding.right) + border_width(&st.border.right);
            }
            // Space alone takes room on the line but has nothing to draw.
            if !draws_box(st) {
                if opens {
                    reach_left += side_px(&st.margin.left);
                    margin_left += side_px(&st.margin.left);
                }
                if closes {
                    reach_right += side_px(&st.margin.right);
                    margin_right += side_px(&st.margin.right);
                }
                continue;
            }
            let mut paint = Object::new("EldurInlineBox");
            paint.set("fragments", Value::expr(format!("{id}.eldurFragments")));
            let metrics = self.text(st, TextDecorationLine::default(), &[], line);
            for member in &metrics.members {
                if let Member::Property { name, value } = member
                    && name.starts_with("font.")
                {
                    paint.set(name, value.clone());
                }
            }
            if !st.background_color.is_transparent() {
                paint.set("fill", super::units::color(st.background_color));
            }
            if alpha < 1.0 {
                paint.set("opacity", number(alpha));
            }
            let radii = self.corner_radii(st, line);
            if radii.iter().any(|r| *r != 0.0) {
                paint.set(
                    "radii",
                    list_expr(radii.iter().map(|r| fmt_number(round(*r)))),
                );
            }
            let sides = [
                &st.border.top,
                &st.border.right,
                &st.border.bottom,
                &st.border.left,
            ];
            if sides.iter().any(|s| is_visible(s)) {
                paint.set(
                    "borderWidths",
                    list_expr(sides.iter().map(|s| fmt_number(round(border_width(s))))),
                );
                paint.set(
                    "borderColors",
                    list_expr(sides.iter().map(|s| {
                        format!("\"{}\"", super::units::qml_color(s.color).to_qml_string())
                    })),
                );
            }
            if pad(&st.padding.top) != 0.0 {
                paint.set("paddingTop", number(pad(&st.padding.top)));
            }
            if pad(&st.padding.bottom) != 0.0 {
                paint.set("paddingBottom", number(pad(&st.padding.bottom)));
            }
            if reach_left != 0.0 {
                paint.set("reachLeft", number(reach_left));
            }
            if reach_right != 0.0 {
                paint.set("reachRight", number(reach_right));
            }
            if !opens {
                paint.set("opens", false);
            }
            if !closes {
                paint.set("closes", false);
            }
            painted.push(paint);
            if opens {
                reach_left += side_px(&st.margin.left);
                margin_left += side_px(&st.margin.left);
            }
            if closes {
                reach_right += side_px(&st.margin.right);
                margin_right += side_px(&st.margin.right);
            }
        }
        if !painted.is_empty() {
            text.members.insert(
                0,
                Member::PropertyDecl {
                    ty: "var".to_owned(),
                    name: "eldurFragments".to_owned(),
                    value: Some(Value::expr("[]")),
                    readonly: false,
                    required: false,
                },
            );
        }
        // The outermost is painted first.
        for paint in painted.into_iter().rev() {
            text.push_child(paint);
        }
        [
            margins[0] + reach_left - margin_left,
            margins[1] + reach_right - margin_right,
        ]
    }

    fn atomic(&mut self, a: &LayoutBox<'_>, decoration: TextDecorationLine, flow_id: &str) -> Part {
        let style = &*a.style;
        let line = a.node.and_then(|n| node_line(self.doc, n));
        let own = a.node.is_some_and(|n| self.inline_items.contains(&n));
        // Text decorations are not propagated into atomic inlines, but a
        // created inline element is one only in QML.
        let emitted = self.item(
            a,
            if own {
                decoration
            } else {
                TextDecorationLine::default()
            },
        );
        let mut obj = emitted.obj;
        let insets = self.insets(style, line);
        let (extra_w, extra_h) = match style.box_sizing {
            BoxSizing::ContentBox => (insets.horizontal(), insets.vertical()),
            BoxSizing::BorderBox => (0.0, 0.0),
        };
        let base = format!("{flow_id}.width");
        let (left, left_by) = side_margin(&style.margin.left, &base);
        let (right, right_by) = side_margin(&style.margin.right, &base);
        let margins = [
            left,
            right,
            emitted.top.value().max(0.0),
            emitted.bottom.value().max(0.0),
        ];
        if own {
            // Its template is instantiated apart from the line, so it cannot
            // name it, and it has no wrapper to hold margins: a Text keeps
            // them as padding, a painted box as the margins a line reads.
            if obj.type_name == "Text" {
                for (name, m) in [("leftPadding", margins[0]), ("rightPadding", margins[1])] {
                    if round(m) != 0.0 {
                        obj.set(name, number(m));
                    }
                }
            } else {
                // For the line it joins, as a layout it joins would read them.
                for (name, m) in [
                    ("Layout.leftMargin", margins[0]),
                    ("Layout.rightMargin", margins[1]),
                    ("Layout.topMargin", margins[2]),
                    ("Layout.bottomMargin", margins[3]),
                ] {
                    if round(m) != 0.0 {
                        obj.set(name, number(m));
                    }
                }
            }
            // A Text's implicit width is its text's, and read-only: a created
            // text-only inline-block takes its text's width (Known gap).
            if let Size::Length(l) = &style.width
                && let Some(w) = l.as_px()
                && obj.type_name != "Text"
            {
                obj.set("implicitWidth", number(w + extra_w));
            }
            obj.set("width", Value::expr(OWN_WIDTH));
            // Its line box is cut from its height, which its empty Text's
            // line would otherwise give it.
            if let Size::Length(l) = &style.height
                && let Some(h) = l.as_px()
            {
                obj.set("height", number(h + extra_h));
            }
            return Part {
                obj,
                hint: super::hint(self.doc, a),
                margins: [0.0; 4],
                side_margins: [None, None],
                own: true,
            };
        }
        match &style.width {
            Size::Length(w) => {
                let width = bounded_width(style, length_plus(w, &base, extra_w), &base, extra_w);
                match width.parse::<f32>() {
                    Ok(w) if obj.type_name == "Text" => {
                        // A Text's implicit width is its text's, and read-only, and
                        // the lines flow a Text as a run: a box of its width holds it,
                        // which the lines place whole, on its Text's baseline.
                        obj = self.fixed_text_box(obj, a, w);
                    }
                    Ok(w) => {
                        self.wrapping_fixed(&mut obj, style);
                        obj.set("implicitWidth", number(w));
                        obj.set("width", number(w));
                    }
                    Err(_) => {
                        self.wrapping_fixed(&mut obj, style);
                        obj.set("width", Value::expr(width));
                    }
                }
            }
            _ => {
                // Shrink to fit, but no wider than the line.
                let mut limit = base.clone();
                if margins[0] + margins[1] > 0.0 {
                    limit = format!("{limit} - {}", fmt_number(round(margins[0] + margins[1])));
                }
                for by in [&left_by, &right_by].into_iter().flatten() {
                    limit = format!("{limit} - {by}");
                }
                // Margins wider than the line leave it nothing, not a
                // negative width, which would pull what follows into them.
                if limit != base {
                    limit = format!("Math.max(0, {limit})");
                }
                let max = match &style.max_width {
                    Size::Length(max) => Some(length_plus(max, &base, extra_w)),
                    _ => None,
                };
                // A field keeps its width on a line too narrow; only content can shrink.
                let fixed = matches!(
                    obj.type_name.as_str(),
                    "TextField" | "TextArea" | "ComboBox" | "CheckBox" | "RadioButton" | "Slider"
                ) && !matches!(style.max_width, Size::Length(_));
                // A button's label wraps unless the white-space it inherits forbids it.
                let label_fixed = obj.type_name == "Button"
                    && matches!(style.white_space, WhiteSpace::NoWrap | WhiteSpace::Pre);
                if obj.type_name == "Button" && !label_fixed {
                    limit = self.wrapping_label(&mut obj, style, limit);
                }
                let fixed = fixed || label_fixed;
                // `max-width` caps the shrink-to-fit width, after the widest
                // word a button's label may not shrink below.
                let width = match (fixed, max) {
                    (true, None) => "implicitWidth".to_owned(),
                    (true, Some(max)) => format!("Math.min(implicitWidth, {max})"),
                    (false, None) => format!("Math.min(implicitWidth, {limit})"),
                    (false, Some(max)) => format!("Math.min(implicitWidth, {max}, {limit})"),
                };
                // `min-width` wins over the line, as over `max-width`.
                let width = match &style.min_width {
                    Size::Length(min) if min.as_px() != Some(0.0) => {
                        bound("max", length_plus(min, &base, extra_w), width)
                    }
                    _ => width,
                };
                obj.set("width", Value::expr(width));
            }
        }
        // A percentage of a height that depends on the content is `auto`
        // (CSS 2.2 §10.5); the cascade has resolved those of a definite one.
        if let Size::Length(h) = &style.height
            && !has_percentage(h)
        {
            let height = length_plus(h, "parent.height", extra_h);
            obj.set(
                "height",
                match height.parse::<f64>() {
                    Ok(h) => Value::Number(h),
                    Err(_) => Value::expr(height),
                },
            );
        }
        Part {
            obj,
            hint: super::hint(self.doc, a),
            margins,
            side_margins: [left_by, right_by],
            own: false,
        }
    }

    /// Makes a button's label (`wrap`: wrapping at its spaces) as tall as
    /// the lines it draws, and the button with it, unless a height is
    /// fixed. Returns the label's id; a label drawn as lines (an icon from
    /// `::before`) sizes itself and has none.
    pub(super) fn label_lines(
        &mut self,
        obj: &mut Object,
        style: &ComputedStyle,
        id: &str,
        wrap: bool,
    ) -> Option<String> {
        let mut found = None;
        for m in &mut obj.members {
            if let Member::Property {
                name,
                value: Value::Object(label),
            } = m
                && name == "contentItem"
                && label.type_name == "Text"
            {
                if wrap {
                    label.set("wrapMode", Value::expr("Text.WordWrap"));
                }
                // `contentItem` is typed Item, which has no `lineCount`; the
                // label's own id is typed Text.
                let label_id = match &label.id {
                    Some(label_id) => label_id.clone(),
                    None => {
                        let claimed = self.ids.claim(&format!("{id} label"));
                        label.id = Some(claimed.clone());
                        claimed
                    }
                };
                found = Some(label_id);
            }
        }
        let label_id = found?;
        if matches!(obj.get("implicitHeight"), Some(Value::Number(_)))
            && !matches!(style.height, Size::Length(_))
        {
            obj.set(
                "implicitHeight",
                Value::expr(format!(
                    "topPadding + bottomPadding + Math.max(1, {label_id}.lineCount) * {}",
                    fmt_number(round(line_box(style).unwrap_or_else(|| normal_line(style))))
                )),
            );
        }
        Some(label_id)
    }

    /// Whether an item placing a box says so (`eldurPlacesBox`): a script
    /// can hide the box, and the runtime then hides that item, or its room
    /// would stay on the line.
    fn places_marked(&self) -> bool {
        self.runtime_dom || self.hides_items
    }

    /// An `Item` of `width` holding the inline-block `text`, which wraps in it.
    fn fixed_text_box(&mut self, mut text: Object, a: &LayoutBox<'_>, width: f32) -> Object {
        let id = match text.id.clone() {
            Some(id) => id,
            None => {
                let id = self
                    .ids
                    .claim(&format!("{} text", super::hint(self.doc, a)));
                text.id = Some(id.clone());
                id
            }
        };
        let mut holder = Object::new("Item");
        if self.places_marked() {
            mark_places_box(&mut holder);
        }
        take_visible(&mut holder, &mut text);
        holder.set("implicitWidth", number(width));
        holder.set("width", number(width));
        holder.set(
            "implicitHeight",
            Value::expr(format!("{id}.implicitHeight")),
        );
        holder.set("height", Value::expr("implicitHeight"));
        text.set("width", Value::expr("parent.width"));
        holder.push_child(text);
        holder
    }

    /// A button whose width is given wraps its label at the spaces its
    /// `white-space` lets break, as Chromium's does.
    fn wrapping_fixed(&mut self, obj: &mut Object, style: &ComputedStyle) {
        if obj.type_name == "Button"
            && !matches!(style.white_space, WhiteSpace::NoWrap | WhiteSpace::Pre)
            && let Some(id) = obj.id.clone()
        {
            self.label_lines(obj, style, &id, true);
        }
    }

    /// Lets a button's label wrap, and returns the width `limit` the button
    /// can narrow to: never below its widest word, the min-content of CSS
    /// shrink-to-fit.
    fn wrapping_label(&mut self, obj: &mut Object, style: &ComputedStyle, limit: String) -> String {
        let Some(id) = obj.id.clone() else {
            return limit;
        };
        if self.label_lines(obj, style, &id, true).is_none() {
            return limit;
        }
        let words = self.ids.claim(&format!("{id} words"));
        let mut measure = Object::new("FontMetrics");
        measure.id = Some(words.clone());
        measure.set("font", Value::expr(format!("{id}.font")));
        obj.push_child(measure);
        let scale = text_scale(style);
        let widest = super::measured(
            &words,
            &format!("Math.max(...{id}.text.split(/\\s+/).map(w => {words}.advanceWidth(w)))"),
        );
        format!("Math.max({limit}, Math.ceil({widest} * {scale}) + leftPadding + rightPadding)")
    }

    /// `obj` in its margin box: a Flow places items by their outer size. A `mark`ed item says it places a box
    /// (`eldurPlacesBox`): a layer the box has puts its picture beside the
    /// box, so how many children the item has does not say so.
    fn place_atomic(
        &mut self,
        mut obj: Object,
        hint: &str,
        margins: [f32; 4],
        side_margins: [Option<String>; 2],
        wrap: bool,
        mark: bool,
    ) -> Object {
        let [left, right, top, bottom] = margins;
        let [left_by, right_by] = side_margins;
        if !wrap
            && left == 0.0
            && right == 0.0
            && top == 0.0
            && bottom == 0.0
            && left_by.is_none()
            && right_by.is_none()
        {
            return obj;
        }
        let id = match &obj.id {
            Some(id) => id.clone(),
            None => {
                let id = self.ids.claim(&format!("{hint} box"));
                obj.id = Some(id.clone());
                id
            }
        };
        let sides = [&left_by, &right_by];
        let plus = |expr: String, n: f32| {
            let expr = if n == 0.0 {
                expr
            } else {
                format!("{expr} + {}", fmt_number(round(n)))
            };
            sides
                .into_iter()
                .flatten()
                .fold(expr, |sum, by| format!("{sum} + {by}"))
        };
        if let Some(by) = &left_by {
            obj.set("x", Value::expr(by.clone()));
        } else if left != 0.0 {
            obj.set("x", number(left));
        }
        if top != 0.0 {
            obj.set("y", number(top));
        }
        let mut wrapper = Object::new("Item");
        wrapper.set(
            "implicitWidth",
            Value::expr(plus(format!("{id}.implicitWidth"), left + right)),
        );
        wrapper.set(
            "width",
            Value::expr(plus(format!("{id}.width"), left + right)),
        );
        let height = format!("{id}.height");
        wrapper.set(
            "height",
            Value::expr(if top + bottom == 0.0 {
                height
            } else {
                format!("{height} + {}", fmt_number(round(top + bottom)))
            }),
        );
        if mark {
            mark_places_box(&mut wrapper);
        }
        take_visible(&mut wrapper, &mut obj);
        wrapper.push_child(obj);
        wrapper
    }
}

fn mark_places_box(item: &mut Object) {
    item.members.insert(
        0,
        Member::PropertyDecl {
            ty: "bool".to_owned(),
            name: "eldurPlacesBox".to_owned(),
            value: Some(Value::Bool(true)),
            readonly: true,
            required: false,
        },
    );
}

/// Moves `boxed`'s `visible` to the item placing it, which is shown or
/// hidden as a whole, so it keeps no room on its line when hidden.
fn take_visible(item: &mut Object, boxed: &mut Object) {
    if let Some(pos) = boxed
        .members
        .iter()
        .position(|m| matches!(m, Member::Property { name, .. } if name == "visible"))
    {
        item.members.push(boxed.members.remove(pos));
    }
}

fn list_expr(items: impl Iterator<Item = String>) -> Value {
    Value::expr(format!("[{}]", items.collect::<Vec<_>>().join(", ")))
}
