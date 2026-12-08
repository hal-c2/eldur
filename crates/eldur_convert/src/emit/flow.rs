//! Normal-flow block layout → `ColumnLayout` (layout.md §1).
//!
//! Vertical margins are collapsed here, at conversion time (CSS 2.2
//! §8.3.1): the collapsed gap goes on the following item's
//! `Layout.topMargin`, margins that escape through a parent's top or
//! bottom edge are handed up to the parent's own margins, and empty boxes
//! that collapse through are dropped.

use eldur_css::{
    BoxSizing, Clear, ComputedStyle, Display, Float, Length, LengthAuto, Size, TextAlign,
    TextDecorationLine, Visibility,
};
use eldur_qml::{Member, Object, Value};
use std::collections::HashSet;

use super::Emitter;
use super::units::{fmt_number, length_expr, number, px_part, round};
use crate::boxes::{LayoutBox, describe, is_out_of_flow, node_line};

/// A set of adjoining margins: the largest positive and the most negative
/// one; the collapsed margin is their sum.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct MarginSet {
    pos: f32,
    neg: f32,
}

/// Boxes in a row in a column that a script can show or hide one at a time:
/// hidden ones it can show, and shown ones it hides by their display.
#[derive(Default)]
struct HiddenRun {
    before: MarginSet,
    /// What `before` is in each case, when it depends on which of the last
    /// blocks before the run show (`Emitted::bottom_cases`).
    before_cases: Option<Escape>,
    /// What the layout gives anyway: an item holding only hidden boxes stays
    /// an item, keeping its top margin.
    given: f32,
    boxes: Vec<(String, MarginSet)>,
    /// What a box's bottom margin is in each case, for boxes whose last
    /// blocks may hide too (an open `<details>` folded in another).
    box_cases: Vec<(String, Escape)>,
    /// The run starts the column and the margins at its top escape through
    /// the parent's: while every box before an item is hidden, the item's
    /// own margin escapes too and the item has none.
    escaping: bool,
    /// What escapes while each box of an escaping run is the first one
    /// shown, and, for the case that holds as loaded, what escapes then.
    escapes: Vec<(String, MarginSet, Option<MarginSet>)>,
    /// What follows the run as the page loads, when a box in it is shown:
    /// the bottom margin of the last one that is.
    shown_bottom: Option<MarginSet>,
    /// The item holding only hidden boxes the run started at, and when its
    /// content shows: it keeps `given` as its own top margin.
    holder: Option<(usize, String)>,
}

/// An escaping run that ends with the column, or at a float, with all of it
/// hidden lets through only what came before it.
fn settled(run: &mut HiddenRun) -> (Option<MarginSet>, Option<Escape>) {
    let before = run.before;
    let (loaded, cases) = run.settle(None, before, before);
    (Some(loaded), cases)
}

/// The cases of what escapes through a block, met by the margins `before` it,
/// each also on the condition `shown` the block is; and what escapes when
/// none holds. Only the first `room` cases are kept, so that nesting does not
/// multiply them past `HiddenRun::NEAREST`: past those, what escapes is as if
/// all were hidden.
fn nested(
    shown: Option<&str>,
    cases: &Escape,
    before: MarginSet,
    room: usize,
) -> (Vec<(String, MarginSet)>, MarginSet) {
    let cases = cases.clone().joined(before);
    let each = cases
        .cases
        .into_iter()
        .take(room)
        .map(|(c, m)| match shown {
            Some(shown) => (format!("{shown} && ({c})"), m),
            None => (c, m),
        })
        .collect();
    (each, cases.otherwise)
}

impl HiddenRun {
    /// A row of hundreds of hidden panels must not write hundreds of
    /// conditions on each of them: the nearest few are what a page shows.
    const NEAREST: usize = 8;

    fn push(&mut self, id: String, bottom: MarginSet) {
        if self.boxes.len() == Self::NEAREST {
            let (gone, _) = self.boxes.remove(0);
            self.box_cases.retain(|(b, _)| *b != gone);
        }
        self.boxes.push((id, bottom));
    }

    /// Margins that come after every box of the run so far.
    fn join_after(&mut self, m: MarginSet) {
        self.before.join(m);
        self.before_cases = self.before_cases.take().map(|c| c.joined(m));
        for (_, bottom) in &mut self.boxes {
            bottom.join(m);
        }
        for (_, cases) in &mut self.box_cases {
            *cases = cases.clone().joined(m);
        }
        if let Some(bottom) = &mut self.shown_bottom {
            bottom.join(m);
        }
    }

    /// A box of an escaping run, `shown` when `id` holds: `at` escapes
    /// while it is the first shown, or its own cases, when the margins of
    /// its first blocks depend on a script too.
    fn escape(
        &mut self,
        id: &str,
        cases: Option<&Escape>,
        before: MarginSet,
        at: MarginSet,
        loaded: bool,
    ) {
        let otherwise = match cases {
            Some(cases) => {
                // The box's own case takes one place too.
                let room = Self::NEAREST.saturating_sub(self.escapes.len() + 1);
                let (each, otherwise) = nested(Some(id), cases, before, room);
                self.escapes
                    .extend(each.into_iter().map(|(c, m)| (c, m, None)));
                otherwise
            }
            None => at,
        };
        self.escapes
            .push((id.to_owned(), otherwise, loaded.then_some(at)));
    }

    /// The escaping run is over at a block that stays: what escapes is the
    /// first shown box's top margin, or with all of them hidden that block's,
    /// `at` as loaded and `cases` when its own first blocks may hide.
    /// Returns what escapes as loaded and, when it depends on them, what it
    /// is in each case.
    fn settle(
        &mut self,
        cases: Option<&Escape>,
        before: MarginSet,
        at: MarginSet,
    ) -> (MarginSet, Option<Escape>) {
        self.escaping = false;
        let mut escapes: Vec<_> = std::mem::take(&mut self.escapes);
        let loaded = escapes
            .iter()
            .find_map(|(_, _, loaded)| *loaded)
            .unwrap_or(at);
        let otherwise = match cases {
            Some(cases) => {
                let room = Self::NEAREST.saturating_sub(escapes.len());
                let (each, otherwise) = nested(None, cases, before, room);
                escapes.extend(each.into_iter().map(|(c, m)| (c, m, None)));
                otherwise
            }
            None => at,
        };
        let escape = Escape {
            cases: escapes.into_iter().map(|(id, m, _)| (id, m)).collect(),
            otherwise,
        };
        (loaded, escape.varies().then_some(escape))
    }
}

/// Margins escaping through a parent's top edge that depend on which of its
/// first blocks a script shows: those of the first case whose condition
/// holds, else `otherwise`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Escape {
    cases: Vec<(String, MarginSet)>,
    otherwise: MarginSet,
}

impl Escape {
    /// Collapsed with the margins `with` they meet on their way up.
    pub(crate) fn joined(mut self, with: MarginSet) -> Self {
        for (_, m) in &mut self.cases {
            m.join(with);
        }
        self.otherwise.join(with);
        self
    }

    /// Margins that adjoin these: in each case of both, the two sets
    /// collapse together. The pairs come first, so that a case of one
    /// alone holds only while none of the other's does.
    pub(crate) fn meet(&self, other: &Escape) -> Escape {
        let both = |a: MarginSet, b: MarginSet| {
            let mut m = a;
            m.join(b);
            m
        };
        // As `nested` does: past the nearest few boxes, as if hidden. The
        // farthest box goes from whichever side keeps more, never a case
        // from the middle of the list, and a box goes with the cases of its
        // own last blocks, so every kept box keeps all of its cases and its
        // own.
        let (cuts_a, cuts_b) = (self.whole_cuts(), other.whole_cuts());
        let (mut ia, mut ib) = (cuts_a.len() - 1, cuts_b.len() - 1);
        while cuts_a[ia] * (cuts_b[ib] + 1) + cuts_b[ib] > HiddenRun::NEAREST {
            if ia >= ib && ia > 0 {
                ia -= 1;
            } else {
                ib -= 1;
            }
        }
        let (mine, theirs) = (&self.cases[..cuts_a[ia]], &other.cases[..cuts_b[ib]]);
        let mut cases = Vec::new();
        for (a, ma) in mine {
            for (b, mb) in theirs {
                cases.push((format!("({a}) && ({b})"), both(*ma, *mb)));
            }
            cases.push((a.clone(), both(*ma, other.otherwise)));
        }
        for (b, mb) in theirs {
            cases.push((b.clone(), both(self.otherwise, *mb)));
        }
        Escape {
            cases,
            otherwise: both(self.otherwise, other.otherwise),
        }
    }

    /// Where the cases can be cut, from none to all: never between a box's
    /// own case and those `after_run` lists before it for its last blocks
    /// (`nested`'s `{box} && (…)`).
    fn whole_cuts(&self) -> Vec<usize> {
        (0..=self.cases.len())
            .filter(|&k| {
                let (kept, gone) = self.cases.split_at(k);
                !kept.iter().any(|(c, _)| {
                    gone.iter()
                        .any(|(d, _)| c.starts_with(&format!("{d} && (")))
                })
            })
            .collect()
    }

    /// The margins escaping through a column's bottom edge while its last
    /// boxes are hidden ones a script can show: the bottom margin of the
    /// last one shown, or with all of them hidden what came before them.
    fn after_run(run: &HiddenRun) -> Option<Escape> {
        let mut cases = Vec::new();
        for (id, bottom) in run.boxes.iter().rev() {
            match run.box_cases.iter().find(|(b, _)| b == id) {
                // Shown, it passes on what its own last blocks do.
                Some((_, inner)) => {
                    let room = HiddenRun::NEAREST.saturating_sub(cases.len() + 1);
                    let (each, otherwise) = nested(Some(id), inner, MarginSet::default(), room);
                    cases.extend(each);
                    cases.push((id.clone(), otherwise));
                }
                None => cases.push((id.clone(), *bottom)),
            }
        }
        let mut escape = Escape {
            cases,
            otherwise: run.before,
        };
        if let Some(before) = &run.before_cases {
            escape.cases.extend(before.cases.iter().cloned());
            escape.otherwise = before.otherwise;
        }
        escape.varies().then_some(escape)
    }

    /// Whether one of its cases waits on a block a script's display write
    /// reaches. Cases only of blocks nothing shows, such as a template, or
    /// boxes only rules hide, keep the margins pages had before (#85).
    pub(crate) fn reaches(&self, ids: &HashSet<String>) -> bool {
        self.cases.iter().any(|(c, _)| {
            c.split(|ch: char| !(ch.is_alphanumeric() || ch == '_' || ch == '.'))
                .filter_map(|t| t.strip_suffix(".visible"))
                .any(|id| ids.contains(id))
        })
    }

    /// Compared unrounded and with negative margins kept: cases that look
    /// the same here can still differ once the parent's margins join them.
    fn varies(&self) -> bool {
        self.cases.iter().any(|(_, m)| *m != self.otherwise)
    }

    /// The item's `Layout.topMargin`, where the margins come to rest.
    fn set_on(&self, obj: &mut Object) {
        set_top(obj, self.gap(0.0));
    }

    /// The gap the margins leave, `less` what is already given above it: a
    /// number, or a condition on the cases when they leave different ones.
    fn gap(&self, less: f32) -> Gap {
        self.each(|m| round((m.value() - less).max(0.0)))
    }

    /// `value` of the margins in each case: a number when they all give one.
    fn each(&self, value: impl Fn(MarginSet) -> f64) -> Gap {
        let otherwise = value(self.otherwise);
        if self.cases.iter().all(|(_, m)| value(*m) == otherwise) {
            return Gap::Number(otherwise);
        }
        let mut expr = fmt_number(otherwise);
        for (id, m) in self.cases.iter().rev() {
            expr = format!("{id} ? {} : {expr}", fmt_number(value(*m)));
        }
        Gap::Expr(expr)
    }
}

/// A `Layout.topMargin` as written.
#[derive(PartialEq)]
enum Gap {
    Number(f64),
    Expr(String),
}

impl Gap {
    fn may_be_negative(&self) -> bool {
        match self {
            Gap::Number(n) => *n < 0.0,
            Gap::Expr(_) => true,
        }
    }

    /// As a branch of a condition.
    fn branch(&self) -> String {
        match self {
            Gap::Number(n) => fmt_number(*n),
            Gap::Expr(e) => format!("({e})"),
        }
    }
}

fn set_top(obj: &mut Object, gap: Gap) {
    set_gap(obj, "Layout.topMargin", gap);
}

fn set_gap(obj: &mut Object, prop: &str, gap: Gap) {
    match gap {
        Gap::Number(n) if n > 0.0 => {
            obj.set(prop, Value::Number(n));
        }
        Gap::Number(_) => {}
        Gap::Expr(e) => {
            obj.set(prop, Value::expr(e));
        }
    }
}

/// Floats beside the blocks being emitted (`Emitter::float_group`).
pub(crate) struct Wrap {
    row: String,
    /// Where the row's floats are, in its terms ([`floats_rect`]).
    rect: String,
    left: bool,
}

/// The extent of float row `row`'s floats: its `childrenRect`, or, when a
/// float may be hidden, the extent of those showing, as `childrenRect`
/// counts hidden items where they were last put.
fn floats_rect(row: &Object) -> String {
    let id = row.id.as_deref().expect("a float row has an id");
    let shown = row
        .members
        .iter()
        .any(|m| matches!(m, Member::PropertyDecl { name, .. } if name == "eldurShown"));
    if shown {
        format!("{id}.eldurShown")
    } else {
        format!("{id}.childrenRect")
    }
}

/// The handler of a change to [`floats_rect`]'s `rect`.
fn rect_changed(rect: &str) -> String {
    if rect.ends_with(".eldurShown") {
        "onEldurShownChanged".to_owned()
    } else {
        "onChildrenRectChanged".to_owned()
    }
}

/// Floats that stand on the last line of the text before them, where they
/// were in its paragraph: the paragraph is split there for the document's
/// order, and its two parts lay out as one.
pub(crate) struct Anchored {
    /// The `Text` before the floats.
    before: String,
    /// The item holding the floats and what is beside them.
    group: String,
    /// The floats' row.
    row: String,
    /// Where its floats are ([`floats_rect`]).
    rect: String,
    left: bool,
    /// The `Text` after the floats, whose first line goes on from the
    /// last line of `before`.
    after: Option<String>,
}

/// Has `text`, the `Text` before anchored floats, record where its last line
/// ends, leave room on it for the first line of the text after the floats,
/// and say where on it the floats stand.
fn end_line(text: &mut Object, a: &Anchored) {
    Emitter::wrap_lines_by(text, &a.row, &a.rect, a.left);
    // Its lines are where it is laid out, not where its glyphs are moved to:
    // the line just above the floats is not beside them.
    let at = format!("const at = mapToItem({}, 0, 0);", a.row);
    if let Some(Member::Function { body, .. }) = text
        .members
        .iter_mut()
        .find(|m| matches!(m, Member::Function { name, .. } if name == "eldurCut"))
    {
        // Nor is it beside them for what rounding leaves of where they are.
        let meets = format!("bottom > {}.y) {{", a.rect);
        for line in body.iter_mut() {
            if *line == at {
                *line = format!(
                    "const at = mapToItem({}, 0, transform.length > 0 ? -(transform[0].y || 0) : 0);",
                    a.row
                );
            } else if line == "    if (cut > 0) {" {
                // What is on the line before the floats stays on it: they
                // go below a line they do not fit beside (§9.5.1 rule 6),
                // which this line, left whole, tells `eldurFloatTop`.
                *line = "    if (cut > 0 && !(line.implicitWidth + cut > line.width + 0.01)) {"
                    .to_owned();
            } else if line.ends_with(&meets) {
                *line = line.replace(&meets, &format!("bottom > {}.y + 0.01) {{", a.rect));
            }
        }
    }
    text.members.push(Member::PropertyDecl {
        ty: "var".to_owned(),
        name: "eldurEnd".to_owned(),
        value: Some(Value::expr(
            "({ top: 0, height: 0, x: 0, width: 0, used: 0 })",
        )),
        readonly: false,
        required: false,
    });
    let next = a
        .after
        .as_ref()
        .map_or_else(|| "0".to_owned(), |after| format!("{after}.eldurFirst"));
    text.members.push(Member::PropertyDecl {
        ty: "real".to_owned(),
        name: "eldurNext".to_owned(),
        value: Some(Value::expr(next)),
        readonly: false,
        required: false,
    });
    text.members.push(Member::Handler {
        name: "onEldurNextChanged".to_owned(),
        params: Vec::new(),
        body: vec!["Qt.callLater(forceLayout)".to_owned()],
    });
    // Where the last line ends before the text after the floats takes its
    // part of it: recorded only when it changes, as what reads it lays
    // this text out again.
    let record = [
        // Not in Qt's pass for the text's natural width, wider than it. Text
        // that does not wrap has only lines of Qt's largest width, which
        // are its lines all the same.
        "if (line.isLast && (wrapMode === Text.NoWrap",
        "        || line.width <= width - leftPadding - rightPadding + 0.5)) {",
        "    const end = {",
        "        top: line.y,",
        "        height: lineHeightMode === Text.FixedHeight ? lineHeight : line.height,",
        "        x: line.x,",
        "        width: line.width,",
        "        used: Math.min(line.implicitWidth, line.width)",
        "    };",
        "    if (JSON.stringify(end) !== JSON.stringify(eldurEnd))",
        "        eldurEnd = end;",
        "    line.width = Math.max(0, line.width - eldurNext);",
        "}",
    ];
    if let Some(Member::Handler { body, .. }) = text
        .members
        .iter_mut()
        .find(|m| matches!(m, Member::Handler { name, .. } if name == "onLineLaidOut"))
    {
        if let Some(last) = body.last_mut()
            && !last.ends_with(';')
        {
            last.push(';');
        }
        body.extend(record.iter().map(|l| (*l).to_owned()));
    }
    // A float goes on that line when it fits beside what is on it before
    // the float, else below it (CSS 2.2 §9.5.1 rule 6 and the line-box
    // rules of §9.4.2).
    text.members.push(Member::Function {
        name: "eldurFloatTop".to_owned(),
        params: vec!["room".to_owned()],
        body: vec![
            "const at = eldurEnd;".to_owned(),
            "const fits = at.used + room <= width - leftPadding - rightPadding + 0.01;".to_owned(),
            "return topPadding + (fits ? at.top : at.top + at.height);".to_owned(),
        ],
    });
}

/// The condition on which an item that only holds hidden boxes, or boxes a
/// script hides, has content, and whether one of them shows as loaded.
fn shown_when(obj: &Object, b: &LayoutBox<'_>, cx: &mut Emitter<'_, '_>) -> Option<(String, bool)> {
    let line = b.node.and_then(|n| node_line(cx.doc, n));
    let insets = cx.insets(&b.style, line);
    if insets.vertical() != 0.0 || !matches!(b.style.height, eldur_css::Size::Auto) {
        return None;
    }
    if let Some(shown) = waits_for_text(obj) {
        return Some((shown, false));
    }
    let mut ids = Vec::new();
    let mut loaded = false;
    let mut kids: Vec<&Object> = vec![obj];
    while let Some(holder) = kids.pop() {
        for member in &holder.members {
            if let Member::Child(kid) = member {
                match (&kid.id, kid.get("visible")) {
                    (Some(id), Some(Value::Bool(false))) => ids.push(format!("{id}.visible")),
                    (Some(id), _) if cx.hideable_ids.contains(id) => {
                        ids.push(format!("{id}.visible"));
                        loaded = true;
                    }
                    _ if let Some(shown) = waits_for_text(kid) => ids.push(shown),
                    // An item's line of text is its only child.
                    _ if kid.type_name == "EldurLines" => kids.push(kid),
                    _ => return None,
                }
            }
        }
    }
    (!ids.is_empty() && ids.len() <= HiddenRun::NEAREST).then(|| (ids.join(" || "), loaded))
}

/// An empty block a script may fill is kept as a `Text` with no line box; until
/// it has text or an element, margins collapse through it as through any empty
/// block.
fn waits_for_text(obj: &Object) -> Option<String> {
    let id = obj.id.as_ref()?;
    (obj.type_name == "Text"
        && matches!(obj.get("text"), Some(Value::String(t)) if t.is_empty())
        && matches!(obj.get("Layout.preferredHeight"), Some(Value::Expr(_))))
    .then(|| format!("({id}.text !== \"\" || {id}.children.length > 0)"))
}

/// The top margin of the item after a hidden run: collapsed with the bottom
/// margin of the nearest box shown, or with what came before them all. Its
/// own top margin is `top`, or `cases` when its first blocks may hide too.
fn set_hidden_margin(obj: &mut Object, run: &HiddenRun, top: MarginSet, cases: Option<&Escape>) {
    let gap = |base: MarginSet, less: f32| match cases {
        Some(cases) => cases.clone().joined(base).gap(less),
        None => {
            let mut margin = base;
            margin.join(top);
            Gap::Number(round((margin.value() - less).max(0.0)))
        }
    };
    // While all of an escaping run is hidden, the margins are the parent's.
    let otherwise = if run.escaping {
        Gap::Number(0.0)
    } else if let Some(before) = &run.before_cases {
        match cases {
            Some(cases) => before.meet(cases),
            None => before.clone().joined(top),
        }
        .gap(run.given)
    } else {
        gap(run.before, run.given)
    };
    let shown: Vec<_> = run
        .boxes
        .iter()
        .map(|(id, b)| {
            let g = match run.box_cases.iter().find(|(c, _)| c == id) {
                // Shown, it passes on what its own last blocks do.
                Some((_, inner)) => match cases {
                    Some(cases) => inner.meet(cases),
                    None => inner.clone().joined(top),
                }
                .gap(0.0),
                None => gap(*b, 0.0),
            };
            (id, g)
        })
        .collect();
    if shown.iter().all(|(_, g)| *g == otherwise) {
        set_top(obj, otherwise);
        return;
    }
    let mut expr = otherwise.branch();
    for (id, g) in shown {
        expr = format!("{id} ? {} : {expr}", g.branch());
    }
    obj.set("Layout.topMargin", Value::expr(expr));
}

impl MarginSet {
    pub(crate) fn of(px: f32) -> Self {
        Self {
            pos: px.max(0.0),
            neg: px.min(0.0),
        }
    }

    pub(crate) fn join(&mut self, other: Self) {
        self.pos = self.pos.max(other.pos);
        self.neg = self.neg.min(other.neg);
    }

    pub(crate) fn value(self) -> f32 {
        self.pos + self.neg
    }
}

/// A converted block-level box, as its parent's flow sees it.
pub(crate) struct Emitted {
    pub obj: Object,
    /// Collapsible margin at the top edge (own top margin, joined with
    /// what escaped from the first child).
    pub top: MarginSet,
    pub bottom: MarginSet,
    /// Empty box whose top and bottom margins collapse together; it is
    /// not emitted.
    pub collapse_through: bool,
    /// What `top` is while a script shows or hides the first blocks whose
    /// margins escape through this box's top edge, when that changes it.
    pub top_cases: Option<Escape>,
    /// What `bottom` is while a script, a rule or a closed `<details>`
    /// shows or hides the last blocks whose margins escape through this
    /// box's bottom edge, when that changes it (#70).
    pub bottom_cases: Option<Escape>,
}

/// The children of a block container as a `ColumnLayout`.
pub(crate) struct Column {
    /// `None` when every child collapsed through.
    pub obj: Option<Object>,
    /// Margins that escaped through the top edge (everything, when there
    /// is no item).
    pub escaped_top: MarginSet,
    /// What escapes through the top as a script hides or shows the first
    /// blocks, when that changes it; `escaped_top` is what it is as loaded.
    pub escaped_cases: Option<Escape>,
    pub escaped_bottom: MarginSet,
    /// What escapes through the bottom as the last blocks show or hide,
    /// when that changes it; `escaped_bottom` is what it is as loaded.
    pub escaped_bottom_cases: Option<Escape>,
    /// Only out-of-flow boxes' slots, which take no room: the box's own
    /// margins still collapse through it.
    pub only_slots: bool,
}

impl Emitter<'_, '_> {
    /// `top_open`/`bottom_open`: whether the parent's own margins collapse
    /// with its first/last child's.
    /// The overlays the block just placed sent to this column's stop, after it.
    fn place_hoisted(&mut self, stop: Option<usize>, layout: &mut Object) {
        let Some(stop) = stop else {
            return;
        };
        let (here, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.hoisted)
            .into_iter()
            .partition(|(s, _)| *s == stop);
        self.hoisted = rest;
        for (_, host) in here {
            layout.push_child(host);
        }
    }

    pub(super) fn column(
        &mut self,
        children: &[LayoutBox<'_>],
        decoration: TextDecorationLine,
        top_open: bool,
        bottom_open: bool,
    ) -> Column {
        // A block of floats alone lends them to this flow, where they line
        // up with the floats around it.
        let spliced: Vec<LayoutBox<'_>>;
        let children = if children.iter().any(|c| self.lends_floats(c)) {
            spliced = children
                .iter()
                .flat_map(|c| match &c.content {
                    crate::boxes::Content::Blocks(kids) if self.lends_floats(c) => kids.clone(),
                    _ => vec![c.clone()],
                })
                .collect();
            &spliced[..]
        } else {
            children
        };
        // This block's floats overflow it: a block after it clears them.
        let overflow = std::mem::take(&mut self.floats_overflow);
        let mut layout = Object::new("ColumnLayout");
        layout.set("spacing", Value::Number(0.0));
        let mut pending = MarginSet::default();
        // What `pending` is in each case, when the item before it ends with
        // blocks that may hide.
        let mut pending_cases: Option<Escape> = None;
        let mut escaped_top = None;
        let mut escaped_cases = None;
        let mut last: Option<usize> = None;
        // Blocks whose lines go over the floats and blocks after them; a
        // later box that paints over lines without a `z` of its own would
        // go under them, so it keeps them where they are.
        let mut raised_lines: Vec<usize> = Vec::new();
        // The last items were hidden boxes a script can show (`display:
        // none`, kept invisible): the margins before them, which reach past
        // them while they are hidden, and each one's id and bottom margin.
        let mut hidden = HiddenRun::default();
        // The item before the hidden one, which keeps its bottom margin
        // while the hidden one ends the column.
        let mut before_hidden: Option<usize> = None;
        // A stop's blocks send their overlays here when a box that follows
        // them paints in the positioned layer itself: else their blocks'
        // lifts already order them. A block lifted only for what it holds
        // counts for nothing, as its own flow would then paint over them,
        // which in CSS paints under every overlay.
        let stop = self.column_stop.take();
        let own_hoist = self.hoist_into;
        let own_icb_hoist = self.icb_hoist_into;
        let mut later_rises = vec![self.writes_z_index; children.len()];
        // The initial block's overlays paint over the whole page, so they
        // go too when a box before them rises: else the stop's column
        // and the initial block would split what CSS orders as one layer.
        let mut others_rise = later_rises.clone();
        // And a block after one that sent what it holds there: what rises
        // in it paints over that, as it follows it in the positioned layer.
        let mut after_sent = later_rises.clone();
        if stop.is_some() && !self.writes_z_index {
            // A box a class or state restacks may paint later in one
            // combination only, which would give the blocks before it one
            // shape in some and another in the rest: it counts in all of
            // them, and sending an overlay to the stop orders it right
            // whatever follows.
            let later: Vec<bool> = children
                .iter()
                .map(|c| super::lists::paints_later(c) || self.restacked(c))
                .collect();
            let mut any = false;
            for (i, &l) in later.iter().enumerate().rev() {
                later_rises[i] = any;
                any = any || l;
            }
            let mut any = false;
            let mut sent = false;
            for (i, &l) in later.iter().enumerate() {
                others_rise[i] = any || later_rises[i];
                after_sent[i] = sent;
                any = any || l;
                sent = sent || (later_rises[i] && l);
            }
        }
        // The floats the block before overflowed: the reach of their
        // bottom past its own, for the block after it that clears them.
        let mut cleared: Option<String> = None;
        let mut rest = children;
        while let Some(child) = rest.first() {
            if let Some(stop) = stop {
                let i = children.len() - rest.len();
                self.hoist_into = (later_rises[i] || after_sent[i]).then_some(stop);
                self.icb_hoist_into = others_rise[i].then_some(stop);
            }
            if is_out_of_flow(&child.style) {
                rest = &rest[1..];
                // Its static position is past the margins so far, unless
                // they escape through the parent's top edge, which moves
                // the slot with them.
                let margin = if last.is_none() && top_open {
                    0.0
                } else {
                    pending.value()
                };
                if let Some(slot) = self.out_of_flow_box(child, margin) {
                    layout.push_child(slot);
                }
                self.place_hoisted(stop, &mut layout);
                continue;
            }
            // The text just before, when it ends where these floats were in
            // its paragraph: they stand on its last line.
            let anchor = self.anchor_end.take().filter(|id| {
                matches!(layout.members.last(), Some(Member::Child(c)) if c.id.as_deref() == Some(id.as_str()))
            });
            let run = float_run(rest);
            let wrapped = rest.get(run..).map_or(0, |after| {
                let side = child.style.float;
                after
                    .iter()
                    .take_while(|b| float_run(std::slice::from_ref(b)) == 0 && !clears(b, side))
                    .count()
            });
            let anchor = anchor.filter(|_| run > 0);
            if run > 0 && (wrapped > 0 || anchor.is_some()) {
                let floats = &rest[..run];
                let around = &rest[run..run + wrapped];
                rest = &rest[run + wrapped..];
                let escapes = last.is_none() && top_open;
                let clearing = rest
                    .first()
                    .filter(|b| float_run(std::slice::from_ref(b)) == 0);
                let clear_top = clearing.map(|b| {
                    let line = b.node.and_then(|n| node_line(self.doc, n));
                    MarginSet::of(self.vertical_margin(&b.style.margin.top, line))
                });
                let above = pending_cases.as_ref().filter(|_| !escapes);
                let (mut obj, top, top_cases, bottom, bottom_cases, anchored) = self.float_group(
                    floats,
                    around,
                    decoration,
                    (pending, above),
                    escapes,
                    clear_top,
                    anchor.as_deref(),
                );
                if let Some(a) = &anchored
                    && let Some(Member::Child(before)) = layout.members.last_mut()
                {
                    end_line(before, a);
                }
                if escapes {
                    escaped_top = Some(top);
                } else if let Some(cases) = top_cases {
                    cases.set_on(&mut obj);
                } else {
                    self.set_margin(&mut obj, "Layout.topMargin", top.value());
                }
                layout.push_child(obj);
                last = Some(layout.members.len() - 1);
                self.place_hoisted(stop, &mut layout);
                pending = bottom;
                pending_cases = bottom_cases;
                if hidden.escaping {
                    (escaped_top, escaped_cases) = settled(&mut hidden);
                }
                hidden = HiddenRun::default();
                continue;
            }
            // Floats to both sides share their row when no block after
            // them wraps around them: lines are cut by floats to one side.
            let any = float_run_any(rest);
            let run = match rest.get(any) {
                _ if any == run => run,
                None => any,
                Some(next) if clears(next, Float::Left) && clears(next, Float::Right) => any,
                Some(_) => run,
            };
            if run > 1 || (overflow && run > 0) {
                let floats = &rest[..run];
                rest = &rest[run..];
                let mut obj = self.float_row(floats, decoration);
                // They overflow the block, whose height is what it holds in
                // flow; the block after it clears them (§9.5.2).
                if overflow {
                    obj.set("Layout.preferredHeight", Value::Number(0.0));
                    self.overflowed_floats = obj.id.clone();
                }
                if let Some(next) = rest
                    .first()
                    .filter(|b| float_run(std::slice::from_ref(b)) > 0)
                {
                    let line = next.node.and_then(|n| crate::boxes::node_line(self.doc, n));
                    self.diags.warning(
                        "css",
                        line,
                        format!(
                            "{} is placed below the floats before it, not beside them",
                            next.node
                                .map_or_else(|| "a box".to_owned(), |n| describe(self.doc, n))
                        ),
                    );
                }
                // Margins do not collapse with a float's.
                if last.is_none() && top_open && pending == MarginSet::default() {
                    escaped_top = Some(pending);
                } else if let Some(cases) = &pending_cases {
                    cases.set_on(&mut obj);
                } else {
                    self.set_margin(&mut obj, "Layout.topMargin", pending.value());
                }
                layout.push_child(obj);
                last = Some(layout.members.len() - 1);
                self.place_hoisted(stop, &mut layout);
                pending = MarginSet::default();
                pending_cases = None;
                if hidden.escaping {
                    (escaped_top, escaped_cases) = settled(&mut hidden);
                }
                hidden = HiddenRun::default();
                continue;
            }
            rest = &rest[1..];
            self.column_child = true;
            // What a `<details>` folds the runtime hides while it is closed
            // and shows when it opens: a closed one's as a block hidden until
            // a script shows it, an open one's as one a script can hide (#70).
            // A template's probe can't read its siblings' ids; the runtime
            // works out a made one's margins as it opens and closes.
            let folds = child
                .node
                .filter(|_| self.runtime_dom && !self.no_carry)
                .and_then(|n| crate::scripts::details_fold(self.doc, n));
            let collapsed = child.style.visibility == Visibility::Collapse
                || child.node.is_some_and(|n| self.collapsed.contains(&n))
                || folds == Some(false);
            // A block raised over what follows its own block, in a column
            // that makes no stacking context, goes to its stop's: in CSS
            // only it paints over those boxes, and the rest of its block
            // under them. A script that walks the DOM reads it where its
            // slot is.
            let rise = stop.is_none()
                && self.hoist_into.is_some()
                && !self.no_carry
                && !collapsed
                && !child.node.is_some_and(|n| self.script_hides.contains(&n))
                // A block a `<details>` folds hides with it, as one a script
                // hides does, so it stays in its block.
                && folds.is_none()
                && !child.node.is_some_and(|n| self.restacks.contains(&n))
                && super::lists::rises_in_flow(&child.style)
                // A box at `auto` is no stacking context: a level it holds,
                // or one a class or state may give it or what it holds, or
                // one a script may give what it holds, lifts only that box,
                // so it stays in its block and the block lifts. A level a
                // script gives the box itself stacks the risen box alone,
                // where Chromium puts it among its block's later siblings.
                && (child.style.z_index.is_some()
                    || !((self.writes_z_index && super::lists::holds_element(child))
                        || self.restacked(child)
                        || super::lists::holds_level(child)));
            self.rise_out = rise;
            // A block of floats alone, with a block after it that clears
            // them: the floats overflow it, and that block starts below them.
            let floats_overflow = !super::establishes_bfc(&child.style)
                && child.kind == crate::boxes::BoxKind::Block
                && child.style.height == Size::Auto
                && self.holds_only_floats(child)
                && rest
                    .iter()
                    .find(|b| !is_out_of_flow(&b.style))
                    .is_some_and(|next| {
                        next.style.float == Float::None
                            && floated_sides(child)
                                .into_iter()
                                .all(|side| clears(next, side))
                    });
            self.floats_overflow = floats_overflow;
            let emitted = self.block(child, decoration);
            self.floats_overflow = false;
            let overflowed = self.overflowed_floats.take().filter(|_| floats_overflow);
            if emitted.collapse_through {
                self.place_hoisted(stop, &mut layout);
                // A strut that widens a shrink-to-fit column; it takes no
                // part in the margins around it.
                if !emitted.obj.members.is_empty() {
                    layout.push_child(emitted.obj);
                }
                // Hidden in this combination, it has no margins; the ones
                // that show it differ, so the next margin follows its state.
                if child.node.is_some_and(|n| self.collapsed.contains(&n)) {
                    continue;
                }
                pending.join(emitted.top);
                pending.join(emitted.bottom);
                pending_cases = pending_cases.map(|c| c.joined(emitted.top).joined(emitted.bottom));
                // An empty block's margins collapse with whichever box before
                // it shows, or with what came before them all.
                if !hidden.boxes.is_empty() {
                    for m in [emitted.top, emitted.bottom] {
                        hidden.join_after(m);
                    }
                }
                continue;
            }
            let mut emitted = emitted;
            let mut obj = std::mem::replace(&mut emitted.obj, Object::new("Item"));
            self.flow_item(&mut obj, child);
            let clears_floats = cleared.take().filter(|_| child.style.clear != Clear::None);
            // How far the floats it holds reach past its bottom edge.
            let reach = overflowed.map(|row| {
                let id = match &obj.id {
                    Some(id) => id.clone(),
                    None => {
                        let id = self
                            .ids
                            .claim(&format!("{} box", super::hint(self.doc, child)));
                        obj.id = Some(id.clone());
                        id
                    }
                };
                let line = child.node.and_then(|n| node_line(self.doc, n));
                let top = self.insets(&child.style, line).top;
                let top = match round(top) {
                    0.0 => String::new(),
                    t => format!(" + {}", fmt_number(t)),
                };
                format!("{row}.y + {row}.implicitHeight{top} - {id}.height")
            });
            // Its line box separates its margins from its neighbours'.
            let strut = if hidden.boxes.is_empty() {
                line_strut(
                    self.doc,
                    child,
                    &obj,
                    emitted.top.value(),
                    emitted.bottom.value(),
                )
            } else {
                None
            };
            if strut.is_some() {
                emitted.top = MarginSet::default();
                emitted.bottom = MarginSet::default();
                emitted.bottom_cases = None;
            }
            // A block a script hides by its display (#51): the margins
            // either side of it then collapse together, as they do around one
            // that is hidden until a script shows it.
            let reached = !collapsed
                && (folds.is_some() || child.node.is_some_and(|n| self.script_hides.contains(&n)))
                && crate::boxes::is_block_level(child.style.display);
            let hides = (collapsed || reached) && obj.id.is_some();
            if reached && let Some(id) = &obj.id {
                self.hideable_ids.insert(id.clone());
            }
            let shown_when_hides = obj.id.as_ref().map(|id| format!("{id}.visible"));
            // An item holding only hidden boxes: its margins collapse through
            // it until something in it shows.
            let holds = if hides {
                None
            } else {
                shown_when(&obj, child, self)
            };
            if hidden.boxes.is_empty() {
                let before = pending;
                if hides {
                    hidden.before = pending;
                    hidden.before_cases = pending_cases
                        .clone()
                        .filter(|c| c.reaches(&self.hideable_ids));
                    hidden.given = 0.0;
                    hidden.shown_bottom = None;
                    before_hidden = last;
                }
                pending.join(emitted.top);
                if last.is_none() && top_open {
                    if hides && let Some(id) = shown_when_hides.clone() {
                        hidden.escaping = true;
                        let cases = emitted.top_cases.as_ref();
                        hidden.escape(&id, cases, before, pending, !collapsed);
                    } else if let Some((shown, loaded)) = &holds {
                        // Empty at the column's top, it lets the margins
                        // after it escape too (#51).
                        hidden.escaping = true;
                        let cases = emitted.top_cases.as_ref();
                        hidden.escape(&format!("({shown})"), cases, before, pending, *loaded);
                    } else {
                        escaped_top = Some(pending);
                        escaped_cases = emitted.top_cases.clone().map(|e| e.joined(before));
                    }
                } else if let Some(cases) = emitted.top_cases.clone() {
                    let reach = &self.hideable_ids;
                    match pending_cases.as_ref().filter(|c| c.reaches(reach)) {
                        Some(above) => above.meet(&cases).set_on(&mut obj),
                        None => cases.joined(before).set_on(&mut obj),
                    }
                } else if strut.is_none()
                    && let Some(above) = &pending_cases
                {
                    // The item before passes on what its last shown block's
                    // bottom margin is; a line box between keeps it a number.
                    above.clone().joined(emitted.top).set_on(&mut obj);
                } else {
                    self.set_margin(&mut obj, "Layout.topMargin", pending.value());
                }
            } else {
                // Shown, a box before this one separates the margins before
                // it from this one's; hidden, they collapse with this one's.
                set_hidden_margin(&mut obj, &hidden, emitted.top, emitted.top_cases.as_ref());
                if hidden.escaping {
                    let mut at = hidden.before;
                    at.join(emitted.top);
                    let cases = emitted.top_cases.as_ref();
                    let before = hidden.before;
                    match shown_when_hides.clone() {
                        Some(id) if hides && hidden.escapes.len() < HiddenRun::NEAREST => {
                            hidden.escape(&id, cases, before, at, !collapsed);
                        }
                        // The first block that stays, or as far as conditions
                        // are written: what escapes is known.
                        _ => {
                            let (loaded, cases) = hidden.settle(cases, before, at);
                            escaped_top = Some(loaded);
                            escaped_cases = cases;
                        }
                    }
                }
                if !hides {
                    before_hidden = None;
                }
            }
            // Clearance: its border edge is at the floats' bottom unless the
            // margins above take it further (CSS 2.2 §9.5.2).
            if let Some(reach) = clears_floats {
                let margin = match obj.get("Layout.topMargin") {
                    Some(Value::Number(n)) => fmt_number(*n),
                    Some(Value::Expr(e)) => format!("({e})"),
                    _ => "0".to_owned(),
                };
                obj.set(
                    "Layout.topMargin",
                    Value::expr(format!("Math.max({margin}, {reach})")),
                );
            }
            if let Some((above, below)) = strut {
                let set = match obj.get("Layout.topMargin") {
                    Some(Value::Number(n)) => *n as f32,
                    _ => 0.0,
                };
                self.set_margin(&mut obj, "Layout.topMargin", set + above);
                self.set_margin(&mut obj, "Layout.bottomMargin", below);
            }
            if hides && let Some(id) = &obj.id {
                let shown = format!("{id}.visible");
                if let Some(cases) = &emitted.bottom_cases {
                    hidden.box_cases.push((shown.clone(), cases.clone()));
                }
                hidden.push(shown, emitted.bottom);
                if !collapsed {
                    hidden.shown_bottom = Some(emitted.bottom);
                }
            } else {
                hidden.boxes.clear();
                hidden.box_cases.clear();
                hidden.shown_bottom = None;
                hidden.holder = None;
                if let Some((shown, _)) = holds {
                    hidden.holder = Some((usize::MAX, shown.clone()));
                    let mut given = pending;
                    given.join(emitted.top);
                    hidden.before = given;
                    hidden.before.join(emitted.bottom);
                    hidden.before_cases = pending_cases
                        .clone()
                        .map(|c| c.joined(emitted.top).joined(emitted.bottom));
                    // Escaping, its top margin is the parent's.
                    hidden.given = if hidden.escaping {
                        0.0
                    } else {
                        given.value().max(0.0)
                    };
                    hidden.push(shown, emitted.bottom);
                    before_hidden = None;
                }
            }
            if self.options.source_comments
                && let Some(node) = child.node
            {
                layout
                    .members
                    .push(Member::Comment(describe(self.doc, node)));
            }
            match self.hoist_into.filter(|_| rise) {
                Some(to) => {
                    let (slot, host) = self.risen_host(child, obj);
                    if !over_raised_lines(&host) {
                        raised_lines.clear();
                    }
                    layout.push_child(slot);
                    self.hoisted.push((to, host));
                }
                None => {
                    if super::lists::paints_later(child) && !over_raised_lines(&obj) {
                        raised_lines.clear();
                    }
                    if self.lines_overflow_over(child, &obj, &layout) {
                        raised_lines.push(layout.members.len());
                    }
                    layout.push_child(obj);
                }
            }
            last = Some(layout.members.len() - 1);
            pending = emitted.bottom;
            pending_cases = emitted.bottom_cases.clone();
            cleared = reach;
            if let Some((at, _)) = &mut hidden.holder
                && *at == usize::MAX
            {
                *at = layout.members.len() - 1;
            }
            self.place_hoisted(stop, &mut layout);
        }
        for at in raised_lines {
            if let Some(Member::Child(obj)) = layout.members.get_mut(at) {
                obj.set("z", Value::Number(1.0));
            }
        }
        self.hoist_into = own_hoist;
        self.icb_hoist_into = own_icb_hoist;
        // Its margins escape through the top too while all of it is hidden.
        let escapes_through = hidden.escaping;
        // Every block of the column is one a script can hide.
        if hidden.escaping {
            (escaped_top, escaped_cases) = settled(&mut hidden);
        }
        let only_slots =
            last.is_none() && layout.members.iter().any(|m| matches!(m, Member::Child(_)));
        let Some(mut last) = last else {
            return Column {
                obj: only_slots.then_some(layout),
                escaped_top: pending,
                escaped_cases: None,
                escaped_bottom: MarginSet::default(),
                escaped_bottom_cases: None,
                only_slots,
            };
        };
        // A slot after the last item counts its static position from past
        // the item's margins, so those go below the slot. A hidden slot isn't
        // laid out: margins there would be lost.
        if let Some(tail) = layout.members.iter().rposition(|m| {
            matches!(m, Member::Child(o) if !matches!(o.get("visible"), Some(Value::Bool(false)))
                && !super::lists::is_host(o))
        }) {
            last = tail;
        }
        let mut escaped_bottom_cases = None;
        // What passes on as the last blocks show or hide: the bottom margin
        // of the last one shown, or what came before them all. A column all
        // of whose blocks can hide lets its margins escape through the top.
        let escaped_bottom = if bottom_open {
            escaped_bottom_cases = if escapes_through {
                None
            } else if hidden.boxes.is_empty() {
                pending_cases.clone()
            } else {
                Escape::after_run(&hidden)
            };
            // The page as loaded: a hidden last box passes on the margins
            // before it, or the bottom one of the last box shown.
            if hidden.boxes.is_empty() {
                pending
            } else if let Some(bottom) = hidden.shown_bottom {
                bottom
            } else {
                // A holder of hidden boxes at the end keeps the margins
                // before it as its top one only while they show; hidden,
                // they pass on with the column's, not on top of them.
                if hidden.given > 0.0
                    && let Some((i, shown)) = &hidden.holder
                    && let Some(Member::Child(obj)) = layout.members.get_mut(*i)
                {
                    let kept = match obj.get("Layout.topMargin") {
                        Some(Value::Number(n)) => Some(fmt_number(*n)),
                        Some(Value::Expr(e)) => Some(format!("({e})")),
                        _ => None,
                    };
                    if let Some(kept) = kept {
                        obj.set(
                            "Layout.topMargin",
                            Value::expr(format!("{shown} ? {kept} : 0")),
                        );
                    }
                }
                hidden.before
            }
        } else {
            if let Some(Member::Child(obj)) = layout.members.get_mut(last) {
                // The last item's own last blocks may hide: what stays inside
                // the edge is the bottom margin of the last one shown. When
                // the item itself may hide, a layout skips it and its margin.
                let reach = &self.hideable_ids;
                match pending_cases.as_ref().filter(|c| c.reaches(reach)) {
                    Some(cases) => set_gap(obj, "Layout.bottomMargin", cases.gap(0.0)),
                    None => self.set_margin(obj, "Layout.bottomMargin", pending.value()),
                }
            }
            // With all of the run hidden, the margins before it: in each case,
            // when the boxes before it end with blocks that may hide too.
            let all_hidden = match &hidden.before_cases {
                Some(cases) => cases.gap(0.0),
                None => Gap::Number(round(hidden.before.value().max(0.0))),
            };
            if !hidden.boxes.is_empty()
                && let Some(i) = before_hidden
                && let Some(Member::Child(obj)) = layout.members.get_mut(i)
                && !matches!(all_hidden, Gap::Number(n) if n <= 0.0)
            {
                let shown = hidden
                    .boxes
                    .iter()
                    .map(|(shown, _)| shown.clone())
                    .collect::<Vec<_>>()
                    .join(" || ");
                obj.set(
                    "Layout.bottomMargin",
                    Value::expr(format!("{shown} ? 0 : {}", all_hidden.branch())),
                );
            }
            MarginSet::default()
        };
        self.carry(&mut layout);
        Column {
            obj: Some(layout),
            escaped_top: escaped_top.unwrap_or_default(),
            escaped_cases,
            escaped_bottom,
            escaped_bottom_cases,
            only_slots: false,
        }
    }

    /// Floats and the blocks after them that wrap around them: the floats'
    /// row over a column of the blocks, where each line beside the floats'
    /// margin box is shortened by it, in nested blocks too (CSS 2.2 §9.5).
    /// Blocks themselves are not narrowed: only their lines move.
    ///
    /// A float is placed past the margins `pending` so far, which still
    /// collapse with the first block's beside it; when they escape through
    /// the parent (`escapes`) the floats wait for them at its top. A block
    /// that clears them after (`clear_top`, its top margin) has its border
    /// edge at their bottom unless the margins above it take it further,
    /// which absorbs them (§9.5.2). Returns the group, the margins above
    /// it, and those escaping through its bottom.
    #[allow(clippy::too_many_arguments)]
    fn float_group(
        &mut self,
        floats: &[LayoutBox<'_>],
        around: &[LayoutBox<'_>],
        decoration: TextDecorationLine,
        // The margins before the group, and what they are in each case when
        // the blocks before it may hide.
        (pending, pending_cases): (MarginSet, Option<&Escape>),
        escapes: bool,
        clear_top: Option<MarginSet>,
        // The `Text` before the floats whose last line they stand on.
        anchor: Option<&str>,
    ) -> (
        Object,
        MarginSet,
        Option<Escape>,
        MarginSet,
        Option<Escape>,
        Option<Anchored>,
    ) {
        let left = floats[0].style.float == Float::Left;
        let mut row = self.float_row(floats, decoration);
        let row_id = row.id.clone().expect("a float row has an id");
        let rect = floats_rect(&row);
        row.members
            .retain(|m| !matches!(m, Member::Property { name, .. } if name == "Layout.fillWidth"));
        for edge in ["left", "right", "top"] {
            row.set(
                &format!("anchors.{edge}"),
                Value::expr(format!("parent.{edge}")),
            );
        }
        let outer = self.wrap.replace(Wrap {
            row: row_id.clone(),
            rect: rect.clone(),
            left,
        });
        // A group in the column has its own text going on, or none: what
        // this one's text after the floats is stays this group's.
        let outer_from = std::mem::replace(&mut self.continue_from, anchor.map(str::to_owned));
        let outer_continued = self.continued.take();
        let column = self.column(around, decoration, true, true);
        self.continue_from = outer_from;
        let continued =
            std::mem::replace(&mut self.continued, outer_continued).filter(|_| anchor.is_some());
        self.wrap = outer;
        let mut group = Object::new("Item");
        group.set("Layout.fillWidth", true);
        // On the anchor's line: the text before is the group's sibling just
        // before it, so that line is at the text's place less the group's.
        let anchored = anchor.map(|before| {
            let group_id = self.ids.claim("float group");
            group.id = Some(group_id.clone());
            row.members.retain(
                |m| !matches!(m, Member::Property { name, .. } if name == "anchors.topMargin"),
            );
            row.set(
                "anchors.topMargin",
                Value::expr(format!(
                    "{before}.y - {group_id}.y + {before}.eldurFloatTop({rect}.width)"
                )),
            );
            Anchored {
                before: before.to_owned(),
                group: group_id,
                row: row_id.clone(),
                rect: rect.clone(),
                left,
                after: continued.clone(),
            }
        });
        let Some(mut col) = column.obj else {
            if anchored.is_some() {
                row.members.push(Member::Handler {
                    name: "onYChanged".to_owned(),
                    params: Vec::new(),
                    body: vec![format!(
                        "Qt.callLater({}.forceLayout);",
                        anchor.unwrap_or_default()
                    )],
                });
                row.members.push(Member::Handler {
                    name: rect_changed(&rect),
                    params: Vec::new(),
                    body: vec![format!(
                        "Qt.callLater({}.forceLayout);",
                        anchor.unwrap_or_default()
                    )],
                });
            }
            group.push_child(row);
            let Some(clear) = clear_top else {
                group.set(
                    "implicitHeight",
                    Value::expr(if anchored.is_some() {
                        format!("Math.max(0, {row_id}.y + {row_id}.implicitHeight)")
                    } else {
                        format!("{row_id}.implicitHeight")
                    }),
                );
                // Every block beside the floats collapsed through: their
                // margins go on past the floats.
                return (
                    group,
                    pending,
                    pending_cases.cloned(),
                    column.escaped_top,
                    None,
                    anchored,
                );
            };
            // A clearing block's top margin collapses with those before it
            // and through the blocks beside the floats, which puts it where
            // it would be without clearance; the floats may take it lower
            // (CSS 2.2 §9.5.2). The group is where the margins before it
            // end, and leaves room for the block's own top margin.
            let hypothetical = |m: MarginSet| {
                let mut all = m;
                all.join(column.escaped_top);
                all.join(clear);
                round(all.value() - m.value() - clear.value())
            };
            let through = match pending_cases {
                Some(cases) => cases.each(hypothetical),
                None => Gap::Number(hypothetical(pending)),
            };
            let negative = through.may_be_negative();
            let through = match through {
                Gap::Number(n) => fmt_number(n),
                Gap::Expr(e) => format!("({e})"),
            };
            let below = below_clear(clear);
            set_reach(
                &mut group,
                format!("Math.max({through}, {row_id}.y + {row_id}.implicitHeight{below})"),
                negative,
            );
            return (
                group,
                pending,
                pending_cases.cloned(),
                MarginSet::default(),
                None,
                anchored,
            );
        };
        let mut top = pending;
        top.join(column.escaped_top);
        // The floats stay where the margins before them end; the wrapped
        // column's own top margin may take the group further. When the
        // margins before depend on which blocks show, so do both.
        let escaped = column.escaped_top;
        let top_cases = pending_cases.map(|c| c.clone().joined(escaped));
        let shift = match pending_cases {
            Some(cases) => cases.each(|m| {
                let mut with = m;
                with.join(escaped);
                round(m.value() - with.value())
            }),
            None if escapes => Gap::Number(0.0),
            None => Gap::Number(round(pending.value() - top.value())),
        };
        match shift {
            _ if anchored.is_some() => {}
            Gap::Number(0.0) => {}
            Gap::Number(n) => {
                row.set("anchors.topMargin", Value::Number(n));
            }
            Gap::Expr(e) => {
                row.set("anchors.topMargin", Value::expr(e));
            }
        }
        let col_id = self.ids.claim("wrapped");
        col.id = Some(col_id.clone());
        for edge in ["left", "right", "top"] {
            col.set(
                &format!("anchors.{edge}"),
                Value::expr(format!("parent.{edge}")),
            );
        }
        let mut texts = Vec::new();
        self.cut_texts(&mut col, &row_id, &mut texts);
        self.track_flows(&mut col, &rect, &mut vec![row_id.clone(), col_id.clone()]);
        if let Some(a) = &anchored {
            // The text after the floats starts on the anchor's line; where
            // the lines of either text are not told to it (ljos tells
            // plain text's only), so that one cannot be placed after the
            // other, it starts below the anchor's text.
            if let Some(after) = &a.after {
                col.set(
                    "anchors.topMargin",
                    Value::expr(format!(
                        "{0}.y + {0}.topPadding + ({after}.eldurLaid && {0}.eldurEnd.height > 0 ? {0}.eldurEnd.top : {0}.contentHeight) - {1}.y - {after}.y - {after}.topPadding",
                        a.before, a.group
                    )),
                );
            }
            texts.insert(0, a.before.clone());
        }
        if !texts.is_empty() {
            row.members.push(Member::Handler {
                name: rect_changed(&rect),
                params: Vec::new(),
                body: texts
                    .iter()
                    .map(|t| format!("Qt.callLater({t}.forceLayout);"))
                    .collect(),
            });
            if anchored.is_some() {
                // The lines beside the floats move with them.
                row.members.push(Member::Handler {
                    name: "onYChanged".to_owned(),
                    params: Vec::new(),
                    body: texts
                        .iter()
                        .map(|t| format!("Qt.callLater({t}.forceLayout);"))
                        .collect(),
                });
            }
        }
        // Not the wrapped text's: its unwrapped width only settles after the
        // first polish, and an ancestor its layout has not sized yet takes
        // it as its width for a frame, where an SVG rendered at that width
        // exceeds Qt's image allocation limit. A shrink-to-fit container
        // therefore sizes this group to its floats.
        group.set(
            "implicitWidth",
            Value::expr(format!("{row_id}.implicitWidth")),
        );
        let mut negative = false;
        let (height, bottom, bottom_cases) = match clear_top {
            // The clearing block keeps its own top margin, which the group
            // leaves room for: the column's bottom margins past it, in each
            // case when they depend on which blocks show.
            Some(clear) => {
                let past = |m: MarginSet| {
                    let mut merged = m;
                    merged.join(clear);
                    round(merged.value() - clear.value())
                };
                let more = match &column.escaped_bottom_cases {
                    Some(cases) => cases.each(past),
                    None => Gap::Number(past(column.escaped_bottom)),
                };
                negative = more.may_be_negative();
                let more = match more {
                    Gap::Number(0.0) => String::new(),
                    Gap::Number(n) if n < 0.0 => format!(" - {}", fmt_number(-n)),
                    Gap::Number(n) => format!(" + {}", fmt_number(n)),
                    Gap::Expr(e) => format!(" + ({e})"),
                };
                let below = below_clear(clear);
                (
                    format!(
                        "Math.max({col_id}.implicitHeight{more}, {row_id}.y + {row_id}.implicitHeight{below})"
                    ),
                    MarginSet::default(),
                    None,
                )
            }
            None => (
                format!("Math.max({col_id}.implicitHeight, {row_id}.y + {row_id}.implicitHeight)"),
                column.escaped_bottom,
                column.escaped_bottom_cases,
            ),
        };
        // Its column starts a line up, on the anchor's line.
        let height = match &anchored {
            Some(_) => format!(
                "Math.max(0, {})",
                height.replacen(
                    &format!("{col_id}.implicitHeight"),
                    &format!("{col_id}.y + {col_id}.implicitHeight"),
                    1
                )
            ),
            None => height,
        };
        set_reach(&mut group, height, negative);
        // Floats are painted over the blocks' backgrounds (CSS 2.2
        // Appendix E); the lines beside them do not reach them.
        group.push_child(col);
        group.push_child(row);
        (group, top, top_cases, bottom, bottom_cases, anchored)
    }

    /// Gives line boxes the floats around them as their `exclusion`, in
    /// their own terms.
    pub(super) fn wrap_flow(&mut self, flow: &mut Object) {
        let Some(wrap) = &self.wrap else {
            return;
        };
        let (row_id, left) = (&wrap.row, wrap.left);
        // The second argument is what the place depends on, which a binding
        // on `mapToItem` alone would not follow; [`Self::track_flows`] adds
        // the items between this and the floats to it.
        flow.set(
            "exclusion",
            Value::expr(format!("eldurExclusion({}, [x, y])", wrap.rect)),
        );
        flow.members.push(Member::Function {
            name: "eldurExclusion".to_owned(),
            params: vec!["rect".to_owned(), "moves".to_owned()],
            body: vec![
                format!("const at = mapToItem({row_id}, 0, 0);"),
                format!(
                    "return {{ left: {left}, from: rect.x - at.x, to: rect.x + rect.width - at.x, \
                     top: rect.y - at.y, bottom: rect.y + rect.height - at.y }};"
                ),
            ],
        });
    }

    /// `text`'s id, given one when it has none.
    pub(super) fn claim_text_id(&mut self, text: &mut Object, hint: &str) -> String {
        if let Some(id) = &text.id {
            return id.clone();
        }
        let id = self.ids.claim(hint);
        text.id = Some(id.clone());
        id
    }

    /// Has `text`, the text after anchored floats, start its first line
    /// where the last line of `before` ends, and say how much of it that
    /// line takes.
    pub(super) fn continue_line(&mut self, text: &mut Object, before: &str) {
        text.members.push(Member::PropertyDecl {
            ty: "var".to_owned(),
            name: "eldurBefore".to_owned(),
            value: Some(Value::expr(format!("{before}.eldurEnd"))),
            readonly: false,
            required: false,
        });
        text.members.push(Member::PropertyDecl {
            ty: "real".to_owned(),
            name: "eldurFirst".to_owned(),
            value: Some(Value::Number(0.0)),
            readonly: false,
            required: false,
        });
        text.members.push(Member::PropertyDecl {
            ty: "bool".to_owned(),
            name: "eldurLaid".to_owned(),
            value: Some(Value::Bool(false)),
            readonly: false,
            required: false,
        });
        text.members.push(Member::Handler {
            name: "onEldurBeforeChanged".to_owned(),
            params: Vec::new(),
            body: vec!["Qt.callLater(forceLayout)".to_owned()],
        });
        // In `eldurCut`, so the runtime's measuring twin lays it out the same.
        let first = vec![
            "if (line.number === 0 && eldurBefore.height > 0) {".to_owned(),
            "    if (lineHeightMode === Text.FixedHeight)".to_owned(),
            "        line.y = 0;".to_owned(),
            "    const end = eldurBefore;".to_owned(),
            format!("    const dx = mapToItem({before}, 0, 0).x;"),
            format!("    line.x = end.x + end.used + {before}.leftPadding - leftPadding - dx;"),
            "    line.width = Math.max(0, end.width - end.used);".to_owned(),
            "    return;".to_owned(),
            "}".to_owned(),
        ];
        match text
            .members
            .iter_mut()
            .find(|m| matches!(m, Member::Function { name, .. } if name == "eldurCut"))
        {
            Some(Member::Function { body, .. }) => {
                body.splice(0..0, first);
            }
            _ => {
                text.members.push(Member::Function {
                    name: "eldurCut".to_owned(),
                    params: vec!["line".to_owned()],
                    body: first,
                });
                text.members.push(Member::Handler {
                    name: "onLineLaidOut".to_owned(),
                    params: vec!["line".to_owned()],
                    body: vec!["eldurCut(line)".to_owned()],
                });
            }
        }
        if let Some(Member::Handler { body, .. }) = text
            .members
            .iter_mut()
            .find(|m| matches!(m, Member::Handler { name, .. } if name == "onLineLaidOut"))
        {
            if let Some(last) = body.last_mut()
                && !last.ends_with(';')
            {
                last.push(';');
            }
            body.push("if (line.number === 0) {".to_owned());
            body.push("    eldurFirst = Math.min(line.implicitWidth, line.width);".to_owned());
            body.push("    eldurLaid = true;".to_owned());
            body.push("}".to_owned());
        }
    }

    /// Shortens each line of `text` that is beside the floats around it.
    pub(super) fn wrap_lines(&mut self, text: &mut Object) {
        let Some(wrap) = &self.wrap else {
            return;
        };
        let (row_id, rect, left) = (wrap.row.clone(), wrap.rect.clone(), wrap.left);
        Self::wrap_lines_by(text, &row_id, &rect, left);
    }

    /// Cuts `text`'s lines where `row_id`'s floats, to its `left` or right,
    /// stand beside them.
    fn wrap_lines_by(text: &mut Object, row_id: &str, rect: &str, left: bool) {
        let cut = if left {
            format!("{rect}.x + {rect}.width - at.x")
        } else {
            format!("at.x + width - {rect}.x")
        };
        // A fixed line height spaces lines evenly from the top. With this
        // handler Qt puts a fixed line's leading above its glyphs (`line.y`
        // is offset within the line), where without it the leading is
        // below, which the `Text`'s half-leading shift assumes: the line
        // goes back to the top.
        let mut body = vec![
            "const fixed = lineHeightMode === Text.FixedHeight;".to_owned(),
            "if (fixed) {".to_owned(),
            "    line.y = line.number * lineHeight;".to_owned(),
            "}".to_owned(),
            format!("const at = mapToItem({row_id}, 0, 0);"),
            "const top = at.y + (fixed ? line.number * lineHeight : line.y);".to_owned(),
            "const bottom = top + (fixed ? lineHeight : line.height);".to_owned(),
            format!("if (top < {rect}.y + {rect}.height && bottom > {rect}.y) {{"),
            format!("    const cut = {cut};"),
            "    if (cut > 0) {".to_owned(),
            "        line.width -= cut;".to_owned(),
        ];
        if left {
            body.push("        line.x += cut;".to_owned());
        }
        body.extend(["    }".to_owned(), "}".to_owned()]);
        // A function, so the runtime's measuring twin cuts its lines the same.
        text.members.push(Member::Function {
            name: "eldurCut".to_owned(),
            params: vec!["line".to_owned()],
            body,
        });
        // A summary's marker moves its first line in by its own handler:
        // one handler does both, the marker's first, as the line then starts
        // past the floats and the marker before its text.
        let mut lines = Vec::new();
        text.members.retain(|m| match m {
            Member::Property {
                name,
                value: Value::Expr(e),
            } if name == "onLineLaidOut" => {
                lines.push(format!("({e})(line);"));
                false
            }
            _ => true,
        });
        lines.push("eldurCut(line)".to_owned());
        text.members.push(Member::Handler {
            name: "onLineLaidOut".to_owned(),
            params: vec!["line".to_owned()],
            body: lines,
        });
        // Lines are laid out for the place the text had then. Later: the
        // handler above reads geometry whose change would relayout the text
        // under it.
        text.members.push(Member::Handler {
            name: "onYChanged".to_owned(),
            params: Vec::new(),
            body: vec!["Qt.callLater(forceLayout)".to_owned()],
        });
    }

    /// Has each line box in `obj` that the floats of `rect` shorten follow
    /// the places of the items between it and them: `path` names the row,
    /// then the column beside it and the items below that down to `obj`.
    /// The row moves with the line it stands on, the column starts on that
    /// line, and a block moves as the ones before it are laid out, none of
    /// which the line box's own place says.
    fn track_flows(&mut self, obj: &mut Object, rect: &str, path: &mut Vec<String>) {
        let own = Value::expr(format!("eldurExclusion({rect}, [x, y])"));
        fn holds(obj: &Object, own: &Value) -> bool {
            obj.get("exclusion") == Some(own) || obj.children().any(|c| holds(c, own))
        }
        for child in obj.children_mut() {
            if child.get("exclusion") == Some(&own) {
                let moves: Vec<String> = path
                    .iter()
                    .flat_map(|id| [format!("{id}.x"), format!("{id}.y")])
                    .collect();
                child.set(
                    "exclusion",
                    Value::expr(format!(
                        "eldurExclusion({rect}, [x, y, {}])",
                        moves.join(", ")
                    )),
                );
            }
            if child.children().any(|c| holds(c, &own)) {
                let id = match &child.id {
                    Some(id) => id.clone(),
                    None => {
                        let id = self.ids.claim("wrapped block");
                        child.id = Some(id.clone());
                        id
                    }
                };
                path.push(id);
                self.track_flows(child, rect, path);
                path.pop();
            }
        }
    }

    /// The ids of the `Text`s in `obj` whose lines `row_id`'s floats cut,
    /// given one where the block had none: the floats tell them to relayout.
    fn cut_texts(&mut self, obj: &mut Object, row_id: &str, out: &mut Vec<String>) {
        let mark = format!("const at = mapToItem({row_id}, 0, 0);");
        let cut = obj.members.iter().any(|m| {
            matches!(m, Member::Function { name, body, .. } if name == "eldurCut" && body.contains(&mark))
        });
        if cut {
            let id = match &obj.id {
                Some(id) => id.clone(),
                None => {
                    let id = self.ids.claim("wrapped text");
                    obj.id = Some(id.clone());
                    id
                }
            };
            out.push(id);
        }
        for child in obj.children_mut() {
            self.cut_texts(child, row_id, out);
        }
    }

    /// A run of floats as a `Flow` to their side: each takes its margin box
    /// along the line, and one that does not fit starts a new line below
    /// (which is where CSS puts it when the floats are as tall). Floats to
    /// both sides are two `Flow`s over each other, across the same width,
    /// in an `Item` as tall as the taller.
    fn float_row(&mut self, floats: &[LayoutBox<'_>], decoration: TextDecorationLine) -> Object {
        let side = floats[0].style.float;
        if floats.iter().all(|b| b.style.float == side) {
            let mut row = self.float_flow(side, floats.iter(), decoration);
            row.set("Layout.fillWidth", true);
            return row;
        }
        let mut row = Object::new("Item").with_id(self.ids.claim("floats"));
        row.set("Layout.fillWidth", true);
        let mut flows = Vec::new();
        for side in [Float::Left, Float::Right] {
            let mut flow = self.float_flow(
                side,
                floats.iter().filter(|b| b.style.float == side),
                decoration,
            );
            flow.set("width", Value::expr("parent.width"));
            flows.push(flow.id.clone().expect("a float row has an id"));
            row.push_child(flow);
        }
        let [left, right] = [&flows[0], &flows[1]];
        row.set(
            "implicitWidth",
            Value::expr(format!("{left}.implicitWidth + {right}.implicitWidth")),
        );
        row.set(
            "implicitHeight",
            Value::expr(format!(
                "Math.max({left}.implicitHeight, {right}.implicitHeight)"
            )),
        );
        row
    }

    /// The floats to `side` of a row, as a `Flow`.
    fn float_flow<'b, 'x: 'b>(
        &mut self,
        side: Float,
        floats: impl Iterator<Item = &'b LayoutBox<'x>>,
        decoration: TextDecorationLine,
    ) -> Object {
        let id = self.ids.claim("floats");
        let mut row = Object::new("Flow").with_id(id.clone());
        if side == Float::Right {
            row.set("layoutDirection", Value::expr("Qt.RightToLeft"));
        }
        let base = format!("{id}.width");
        // Whether the floats' extent is of some of the cells only.
        let mut some_cells = false;
        for b in floats {
            self.in_float_run = true;
            let mut obj = self.block(b, decoration).obj;
            self.in_float_run = false;
            let style = &*b.style;
            let line = b.node.and_then(|n| crate::boxes::node_line(self.doc, n));
            let insets = self.insets(style, line);
            let (extra_w, extra_h) = match style.box_sizing {
                BoxSizing::ContentBox => (insets.horizontal(), insets.vertical()),
                BoxSizing::BorderBox => (0.0, 0.0),
            };
            // `auto` margins of a float are zero; percentages are of the
            // containing block's width.
            let margin = |m: &LengthAuto| match m {
                LengthAuto::Length(l) => match l.as_px() {
                    Some(px) => fmt_number(round(px)),
                    None => format!("({})", length_expr(l, &base)),
                },
                LengthAuto::Auto => "0".to_owned(),
            };
            let m = &style.margin;
            let (mt, mr, mb, ml) = (
                margin(&m.top),
                margin(&m.right),
                margin(&m.bottom),
                margin(&m.left),
            );
            let child_id = match &obj.id {
                Some(child_id) => child_id.clone(),
                None => {
                    let child_id = self.ids.claim(&format!("{} box", super::hint(self.doc, b)));
                    obj.id = Some(child_id.clone());
                    child_id
                }
            };
            match &style.width {
                Size::Length(w) => {
                    let w = length_expr(w, &base);
                    obj.set(
                        "width",
                        Value::expr(if extra_w == 0.0 {
                            w
                        } else {
                            format!("{w} + {}", fmt_number(round(extra_w)))
                        }),
                    );
                }
                // Shrink-to-fit, within the line.
                _ => {
                    obj.set(
                        "width",
                        Value::expr(format!("Math.min(implicitWidth, {base} - {ml} - {mr})")),
                    );
                }
            }
            // A percentage of a height the float's containing block takes
            // from its content is `auto`, and `min-height` 0 (CSS 2.2
            // §10.5, §10.7); `min-height` wins over `max-height`.
            let limit = |s: &Size| match s {
                Size::Length(l) => l.as_px(),
                _ => None,
            };
            let (min, max) = (
                limit(&style.min_height).filter(|&px| px != 0.0),
                limit(&style.max_height),
            );
            match limit(&style.height) {
                Some(px) => {
                    let used = super::grid::clamped_px(px, &style.min_height, &style.max_height);
                    obj.set("height", number(used + extra_h));
                }
                None if min.is_some() || max.is_some() => {
                    let mut h = "implicitHeight".to_owned();
                    if let Some(max) = max {
                        h = format!("Math.min({h}, {})", fmt_number(round(max + extra_h)));
                    }
                    if let Some(min) = min {
                        h = format!("Math.max({h}, {})", fmt_number(round(min + extra_h)));
                    }
                    obj.set("height", Value::expr(h));
                }
                None => {}
            }
            if ml != "0" {
                obj.set("x", Value::expr(ml.clone()));
            }
            if mt != "0" {
                obj.set("y", Value::expr(mt.clone()));
            }
            let mut cell = Object::new("Item");
            let mut width = format!("{child_id}.width + {ml} + {mr}").replace(" + 0", "");
            // Negative margins can leave the margin box no room, and Qt's
            // positioners neither place nor show an item of no width: a
            // hundredth of a pixel still is one.
            if ml.contains('-') || mr.contains('-') {
                width = format!("Math.max(0.01, {width})");
            }
            let mut height = format!("{child_id}.height + {mt} + {mb}").replace(" + 0", "");
            // The same for its height, but a margin box of no height takes
            // no room beside the lines (Chromium's exclusion has none): the
            // floats' extent leaves out a cell whose `eldurRoom` is none.
            if mt.contains('-') || mb.contains('-') {
                cell.members.push(Member::PropertyDecl {
                    ty: "real".to_owned(),
                    name: "eldurRoom".to_owned(),
                    value: Some(Value::expr(height)),
                    readonly: true,
                    required: false,
                });
                height = "Math.max(0.01, eldurRoom)".to_owned();
                some_cells = true;
            }
            // A float hidden, or one a script may hide, takes no room in the
            // row: Qt's positioners skip a cell of no size, and the row's
            // extent is of the cells showing ([`floats_rect`]). The cell
            // itself stays visible: the float's `visible` is false under a
            // hidden parent, so a cell that followed it would never show
            // again.
            let hideable = style.visibility == Visibility::Collapse
                || b.node
                    .is_some_and(|n| self.collapsed.contains(&n) || self.wanted.contains(&n))
                || (self.markers && b.node.is_some());
            if hideable {
                cell.members.push(Member::PropertyDecl {
                    ty: "bool".to_owned(),
                    name: "eldurShowing".to_owned(),
                    value: Some(Value::expr(format!("{child_id}.visible"))),
                    readonly: true,
                    required: false,
                });
                width = format!("eldurShowing ? {width} : 0");
                height = format!("eldurShowing ? {height} : 0");
                some_cells = true;
            }
            cell.set("width", Value::expr(width));
            cell.set("height", Value::expr(height));
            if self.options.source_comments
                && let Some(node) = b.node
            {
                row.members.push(Member::Comment(describe(self.doc, node)));
            }
            cell.push_child(obj);
            row.push_child(cell);
        }
        if some_cells {
            // Read in the binding, each cell's place, size and visibility
            // are what it follows.
            row.members.push(Member::PropertyDecl {
                ty: "rect".to_owned(),
                name: "eldurShown".to_owned(),
                value: Some(Value::expr("eldurShownRect(children)")),
                readonly: true,
                required: false,
            });
            row.members.push(Member::Function {
                name: "eldurShownRect".to_owned(),
                params: vec!["cells".to_owned()],
                body: [
                    "let left = Infinity, top = Infinity, right = -Infinity, bottom = -Infinity;",
                    "for (let i = 0; i < cells.length; ++i) {",
                    "    const c = cells[i];",
                    "    if (!c.visible || c.eldurShowing === false || c.eldurRoom <= 0) continue;",
                    "    left = Math.min(left, c.x);",
                    "    top = Math.min(top, c.y);",
                    "    right = Math.max(right, c.x + c.width);",
                    "    bottom = Math.max(bottom, c.y + c.height);",
                    "}",
                    "return left === Infinity ? Qt.rect(0, 0, 0, 0) : Qt.rect(left, top, right - left, bottom - top);",
                ]
                .map(str::to_owned)
                .to_vec(),
            });
        }
        row
    }

    /// `Layout.*` sizing of a block-level box in a `ColumnLayout`.
    pub(super) fn flow_item(&mut self, obj: &mut Object, b: &LayoutBox<'_>) {
        let style = &*b.style;
        let line = b.node.and_then(|n| crate::boxes::node_line(self.doc, n));
        let insets = self.insets(style, line);
        // Sizes are of the content box unless `border-box`; QML sizes are
        // of the whole item.
        let extra_w = match style.box_sizing {
            BoxSizing::ContentBox => insets.horizontal(),
            BoxSizing::BorderBox => 0.0,
        };
        let extra_h = match style.box_sizing {
            BoxSizing::ContentBox => insets.vertical(),
            BoxSizing::BorderBox => 0.0,
        };
        let auto_left = style.margin.left == LengthAuto::Auto;
        let auto_right = style.margin.right == LengthAuto::Auto;
        // Floats stack as blocks here, so one that does not share its line
        // is placed right; `auto` margins of a float are zero.
        let alignment = match (style.float, auto_left, auto_right) {
            (Float::Right, ..) => Some("Qt.AlignRight"),
            (Float::Left, ..) => None,
            (_, true, true) => Some("Qt.AlignHCenter"),
            (_, true, false) => Some("Qt.AlignRight"),
            _ => None,
        };
        // An `inline-flex`/`inline-grid` laid out as a block keeps its
        // shrink-to-fit width.
        let shrink = b.kind == crate::boxes::BoxKind::Replaced
            || matches!(
                style.display,
                Display::InlineFlex
                    | Display::InlineGrid
                    | Display::InlineTable
                    | Display::InlineBlock
            );
        // An inline-level box's place in its line comes from the `text-align`
        // of the block it is in; its own (a button's is `center`) is for its
        // content.
        let alignment = alignment.or(match (style.display, self.line_align) {
            (Display::InlineBlock | Display::InlineTable, TextAlign::Center) => {
                Some("Qt.AlignHCenter")
            }
            (Display::InlineBlock | Display::InlineTable, TextAlign::Right | TextAlign::End) => {
                Some("Qt.AlignRight")
            }
            _ => None,
        });
        // A Qt Layout fills its cell by default, which would override a
        // width the box has of its own.
        if is_layout(&obj.type_name) && matches!(style.width, Size::Length(_)) {
            obj.set("Layout.fillWidth", false);
        }
        // A preferred width bound to the column's width feeds the column's
        // implicit width back into itself, which can widen the whole page,
        // and a control that does not fill cannot be narrower than its
        // implicit width: an item fills up to its percentage instead. A
        // Layout's own width does not depend on its column's.
        let fill_percent = super::image::is_percent_width(style) && !is_layout(&obj.type_name);
        let mut overflow_column = false;
        match &style.width {
            Size::Length(w) if fill_percent => {
                obj.set("Layout.fillWidth", true);
                if *w != Length::Linear(eldur_css::LengthPercentage::percent(100.0)) {
                    obj.set("Layout.maximumWidth", size_value(w, extra_w));
                }
                if let Some(a) = alignment {
                    obj.set("Layout.alignment", Value::expr(a));
                }
            }
            Size::Length(w) => {
                obj.set("Layout.preferredWidth", size_value(w, extra_w));
                if let Some(a) = alignment {
                    obj.set("Layout.alignment", Value::expr(a));
                }
                overflow_column = self.column_fills && alignment.is_none() && w.as_px().is_some();
            }
            _ if shrink => {
                if let Some(a) = alignment {
                    obj.set("Layout.alignment", Value::expr(a));
                }
            }
            _ if style.float != Float::None && style.max_width == Size::None => {
                // Shrink-to-fit (CSS 2 §10.3.5): as wide as its content, no
                // wider than the column.
                obj.set("Layout.fillWidth", true);
                obj.set("Layout.maximumWidth", Value::expr("implicitWidth"));
                if let Some(a) = alignment {
                    obj.set("Layout.alignment", Value::expr(a));
                }
            }
            _ => {
                obj.set("Layout.fillWidth", true);
                // A fill item with a maximum width is centred by the
                // alignment (measured), as auto margins do in CSS.
                if (matches!(style.max_width, Size::Length(_)) || style.display == Display::Table)
                    && let Some(a) = alignment
                {
                    obj.set("Layout.alignment", Value::expr(a));
                }
            }
        }
        let full = Size::Length(Length::Linear(eldur_css::LengthPercentage::percent(100.0)));
        let own_width = match &style.width {
            Size::Auto => Some(Value::expr("implicitWidth")),
            Size::Length(w) => w.as_px().map(number),
            _ => None,
        };
        if let Some(own_width) = own_width
            && b.kind == crate::boxes::BoxKind::Replaced
            && style.max_width == full
            && extra_w == 0.0
            && !self.column_fills
        {
            // Its own width, no wider than the column: it fills up to it.
            // Bound to a column as wide as its content, the percentage
            // would be cyclic (CSS Sizing 3 §5.2.1) and hold both at zero,
            // and an item that does not fill could not shrink below it.
            obj.set("Layout.fillWidth", true);
            obj.set("Layout.maximumWidth", own_width);
        } else if let Size::Length(max) = &style.max_width {
            obj.set("Layout.maximumWidth", size_value(max, extra_w));
        } else if is_layout(&obj.type_name) && obj.get("Layout.maximumWidth").is_none() {
            // A layout's maximum width defaults to its children's largest;
            // a block without `max-width` still spans its container.
            obj.set(
                "Layout.maximumWidth",
                Value::expr("Number.POSITIVE_INFINITY"),
            );
        }
        if let Size::Length(min) = &style.min_width
            && min.as_px() != Some(0.0)
        {
            obj.set("Layout.minimumWidth", size_value(min, extra_w));
        }
        for (name, margin) in [
            ("Layout.leftMargin", &style.margin.left),
            ("Layout.rightMargin", &style.margin.right),
        ] {
            if let LengthAuto::Length(l) = margin
                && l.as_px() != Some(0.0)
            {
                obj.set(name, length_value_nonneg(l));
            }
        }
        // A Layout's column is at least as wide as an item that does not fill,
        // so an item wider than the column would widen its siblings. In CSS it
        // overflows them. The margin asks the column for nothing, and the item
        // stays at its preferred width in whatever cell it gets. It cannot follow
        // the column's width: a column once widened would stay as wide.
        if overflow_column
            && obj.get("Layout.leftMargin").is_none()
            && obj.get("Layout.rightMargin").is_none()
        {
            // A script can move it to a row or a grid, where the cell is its own.
            obj.set(
                "Layout.rightMargin",
                Value::expr("parent instanceof ColumnLayout ? -Layout.preferredWidth : 0"),
            );
        }
        // A filling item is no wider than its cell, but a percentage of the
        // content box overflows by the padding and border, as in CSS; it
        // overflows on the right, so an item placed right keeps its edge.
        if fill_percent
            && extra_w > 0.0
            && alignment.is_none()
            && let LengthAuto::Length(l) = &style.margin.right
            && let Some(right) = l.as_px()
        {
            obj.set("Layout.rightMargin", number(right.max(0.0) - extra_w));
        }
        match &style.height {
            Size::Length(h) if h.as_px().is_some() || is_viewport_relative(h) => {
                obj.set("Layout.preferredHeight", size_value(h, extra_h));
            }
            Size::Length(Length::Linear(l))
                if let Some(base) = self.percent_height_base
                    && l.vw == 0.0
                    && l.vh == 0.0 =>
            {
                obj.set(
                    "Layout.preferredHeight",
                    number(l.px + l.percent / 100.0 * base + extra_h),
                );
            }
            Size::Length(Length::Linear(l))
                if self.percent_of_parent && l.px == 0.0 && l.vw == 0.0 && l.vh == 0.0 =>
            {
                // A full-height item with a sibling overflows its column, which Qt's
                // layouts answer with a recursive rearrange: it takes what the sibling
                // leaves.
                if self.percent_fills {
                    obj.set("Layout.preferredHeight", 0.0);
                    obj.set("Layout.fillHeight", true);
                } else {
                    let h = format!(
                        "parent.height * {}",
                        fmt_number(f64::from(l.percent) / 100.0)
                    );
                    obj.set("Layout.preferredHeight", Value::expr(h.clone()));
                    obj.set("Layout.minimumHeight", Value::expr(h));
                }
            }
            Size::Length(Length::Linear(l))
                if let Some(vh) = self.percent_of_vh
                    && l.vw == 0.0
                    && l.vh == 0.0 =>
            {
                let of_viewport = eldur_css::LengthPercentage {
                    vh: vh * l.percent / 100.0,
                    percent: 0.0,
                    ..*l
                };
                obj.set(
                    "Layout.preferredHeight",
                    size_value(&Length::Linear(of_viewport), extra_h),
                );
            }
            Size::Length(_) => {
                self.diags.info(
                    "css",
                    line,
                    format!(
                        "percentage height on {} is treated as `auto`",
                        b.node
                            .map_or("an anonymous box".to_owned(), |n| describe(self.doc, n))
                    ),
                );
            }
            Size::Auto => ratio_height(
                obj,
                style,
                b.kind == crate::boxes::BoxKind::Replaced,
                extra_w,
                extra_h,
            ),
            _ => {}
        }
        if let Size::Length(min) = &style.min_height
            && let Some(px) = min.as_px()
            && px != 0.0
        {
            obj.set("Layout.minimumHeight", number(px + extra_h));
        }
        if let Size::Length(max) = &style.max_height
            && let Some(px) = max.as_px()
        {
            obj.set("Layout.maximumHeight", number(px + extra_h));
        }
    }

    /// Whether a block's lines overflow onto what follows it, where they
    /// paint over the floats and block backgrounds of its stacking context
    /// (CSS 2 Appendix E, steps 4, 5 and 7) but a layout paints in order: a
    /// block that paints nothing but its lines, held to a height they may
    /// overflow. Not past a box before it that is lifted already; the
    /// column drops the lift when a later box paints over lines without
    /// a `z` that keeps it there (step 8).
    fn lines_overflow_over(&self, child: &LayoutBox<'_>, obj: &Object, layout: &Object) -> bool {
        let style = &*child.style;
        matches!(child.content, crate::boxes::Content::Inline(_))
            && obj.type_name == "Item"
            && obj.get("z").is_none()
            && style.overflow_x == eldur_css::Overflow::Visible
            && style.overflow_y == eldur_css::Overflow::Visible
            && (matches!(obj.get("Layout.preferredHeight"), Some(Value::Number(_)))
                || obj.get("Layout.maximumHeight").is_some())
            && !super::lists::paints_later(child)
            && !layout
                .members
                .iter()
                .any(|m| matches!(m, Member::Child(o) if o.get("z").is_some()))
    }

    /// `Layout.topMargin` of the item after a hidden box `id`: `shown`
    /// while that is visible, else `hidden`.
    fn set_margin(&mut self, obj: &mut Object, name: &str, px: f32) {
        if px > 0.0 || px < 0.0 && covers_negative_margin(obj, name, px) {
            obj.set(name, number(px));
        } else if px < 0.0 {
            self.diags.info(
                "qml",
                None,
                "negative vertical margins are approximated as 0".to_owned(),
            );
        }
    }

    /// A box's own vertical margin in px (CSS: `auto` is 0 in block flow;
    /// percentages are of the containing block's width, which is not
    /// known at conversion time).
    pub(super) fn vertical_margin(&mut self, margin: &LengthAuto, line: Option<u32>) -> f32 {
        match margin {
            LengthAuto::Auto => 0.0,
            LengthAuto::Length(l) => {
                let (px, dropped) = px_part(l);
                if dropped {
                    self.diags.info(
                        "css",
                        line,
                        "percentage vertical margin uses its px part only".to_owned(),
                    );
                }
                px
            }
        }
    }
}

/// An `auto` height follows the width through `aspect-ratio` (CSS Sizing 4
/// §5.1), which is the content box's unless the box is `border-box`. Unless
/// the box scrolls or has a `min-height`, its content is its automatic
/// minimum, so taller content makes it taller rather than overflowing. A
/// replaced box has no such minimum (CSS Sizing 4 §5.2): its intrinsic size is
/// not its content.
pub(super) fn ratio_height(
    obj: &mut Object,
    style: &ComputedStyle,
    replaced: bool,
    extra_w: f32,
    extra_h: f32,
) {
    let Some(expr) = ratio_height_expr(style, extra_w, extra_h) else {
        return;
    };
    let expr = if ratio_has_content_min(style, replaced) {
        at_least_content(expr)
    } else {
        expr
    };
    obj.set("Layout.preferredHeight", expr);
}

/// Whether a box sized by `aspect-ratio` grows to its content: it does not
/// scroll, has no `min-height` and is not replaced.
pub(super) fn ratio_has_content_min(style: &ComputedStyle, replaced: bool) -> bool {
    !replaced
        && style.overflow_y == eldur_css::Overflow::Visible
        && matches!(style.min_height, Size::Auto)
}

/// `v`, or the box's content height when that is taller.
pub(super) fn at_least_content(v: Value) -> Value {
    match v {
        Value::Expr(e) => Value::expr(format!("Math.max({e}, implicitHeight)")),
        Value::Number(n) => Value::expr(format!("Math.max({}, implicitHeight)", fmt_number(n))),
        v => v,
    }
}

/// The height `aspect-ratio` gives a box from its width.
pub(super) fn ratio_height_expr(
    style: &ComputedStyle,
    extra_w: f32,
    extra_h: f32,
) -> Option<Value> {
    let r = style.aspect_ratio?;
    let mut expr = if extra_w == 0.0 {
        "width".to_owned()
    } else {
        format!("(width - {})", fmt_number(round(extra_w)))
    };
    // An f32's shortest form: `0.8`, not its f64 widening.
    expr = format!("{expr} / {r}");
    if extra_h != 0.0 {
        expr = format!("{expr} + {}", fmt_number(round(extra_h)));
    }
    Some(Value::expr(expr))
}

/// Whether a box's `height` (or `min-height`) keeps its margins apart.
/// Whether `b` is placed below floats to `side` rather than beside them.
fn clears(b: &LayoutBox<'_>, side: Float) -> bool {
    match b.style.clear {
        Clear::None => false,
        Clear::Both => true,
        Clear::Left => side == Float::Left,
        Clear::Right => side == Float::Right,
    }
}

/// How many boxes from the first float to the same side in a row; 0 when
/// the first is not a float.
fn float_run(boxes: &[LayoutBox<'_>]) -> usize {
    let side = |b: &LayoutBox<'_>| match b.style.float {
        Float::None => None,
        _ if b.style.display == Display::None => None,
        side => Some(side),
    };
    let Some(first) = boxes.first().and_then(side) else {
        return 0;
    };
    boxes.iter().take_while(|b| side(b) == Some(first)).count()
}

/// Whether a block lends its floats to the flow it is in: it holds only
/// floats and has nothing of its own to lay out or paint, so its floats are
/// placed as if they were its parent's children (CSS 2.2 §9.5: floats are
/// placed in their block formatting context, not in the block that holds
/// them). Its width is its parent's, so their percentages mean the same.
fn lends_floats(b: &LayoutBox<'_>) -> bool {
    let s = &*b.style;
    let zero = |l: &Length| l.as_px() == Some(0.0);
    let zero_margin = |m: &LengthAuto| matches!(m, LengthAuto::Length(l) if zero(l));
    let sides = |f: &dyn Fn(Side) -> bool| {
        [Side::Top, Side::Right, Side::Bottom, Side::Left]
            .into_iter()
            .all(f)
    };
    b.kind == crate::boxes::BoxKind::Block
        && b.pseudo.is_none()
        && b.marker.is_none()
        && !super::establishes_bfc(s)
        && s.position == eldur_css::Position::Static
        && s.clear == Clear::None
        && s.visibility == Visibility::Visible
        && sides(&|side| {
            zero_margin(side.of(&s.margin))
                && zero(side.of(&s.padding))
                && super::decoration::border_width(side.of(&s.border)) == 0.0
        })
        && s.background_color.is_transparent()
        && s.background_layers.is_empty()
        && s.box_shadow.is_empty()
        && s.outline.width == 0.0
        && s.width == Size::Auto
        && s.height == Size::Auto
        && (s.min_height == Size::Auto || matches!(&s.min_height, Size::Length(l) if zero(l)))
        && s.max_height == Size::None
        && s.opacity == 1.0
        && s.transform.is_empty()
        && s.translate.is_none()
        && s.rotate.is_none()
        && s.scale.is_none()
        && s.filter.is_none()
        && s.z_index.is_none()
        && matches!(&b.content, crate::boxes::Content::Blocks(kids)
            if !kids.is_empty() && kids.iter().all(|k| float_run(std::slice::from_ref(k)) == 1
                && !is_out_of_flow(&k.style)))
}

#[derive(Clone, Copy)]
enum Side {
    Top,
    Right,
    Bottom,
    Left,
}

impl Side {
    fn of<T>(self, sides: &eldur_css::Sides<T>) -> &T {
        match self {
            Side::Top => &sides.top,
            Side::Right => &sides.right,
            Side::Bottom => &sides.bottom,
            Side::Left => &sides.left,
        }
    }
}

/// The sides the floats of a block of floats alone are to.
fn floated_sides(b: &LayoutBox<'_>) -> Vec<Float> {
    let mut sides = Vec::new();
    if let crate::boxes::Content::Blocks(kids) = &b.content {
        for k in kids {
            let side = match &k.content {
                crate::boxes::Content::Blocks(_) if k.style.float == Float::None => {
                    floated_sides(k)
                }
                _ => vec![k.style.float],
            };
            for s in side {
                if !sides.contains(&s) {
                    sides.push(s);
                }
            }
        }
    }
    sides
}

/// How many boxes from the first float are floats, to either side; 0 when
/// the first is not a float.
fn float_run_any(boxes: &[LayoutBox<'_>]) -> usize {
    boxes
        .iter()
        .take_while(|b| float_run(std::slice::from_ref(b)) == 1)
        .count()
}

impl Emitter<'_, '_> {
    /// [`lends_floats`], for a block that nothing restyles or a script
    /// reaches: those keep their item.
    fn lends_floats(&self, b: &LayoutBox<'_>) -> bool {
        lends_floats(b)
            && b.node.is_none_or(|n| {
                !self.wanted.contains(&n)
                    && !self.restacks.contains(&n)
                    && !self.script_hides.contains(&n)
                    && self.styles.variants_of(n).next().is_none()
            })
    }

    /// Whether every box `b` holds is a float, once the blocks that lend
    /// theirs have.
    fn holds_only_floats(&self, b: &LayoutBox<'_>) -> bool {
        matches!(&b.content, crate::boxes::Content::Blocks(kids)
        if !kids.is_empty() && kids.iter().all(|k| {
            (float_run(std::slice::from_ref(k)) == 1 && !is_out_of_flow(&k.style))
                || self.lends_floats(k)
        }))
    }

    /// Whether a class or state restacks the box or one it holds, short of
    /// a stacking context: CSS keeps a level inside the context that holds
    /// it, as `lists::holds_level` does. A class that makes or unmakes the
    /// context restacks the context itself, so that one still counts.
    fn restacked(&self, b: &LayoutBox<'_>) -> bool {
        self.marked(b.node)
            || match &b.content {
                crate::boxes::Content::Blocks(kids) => kids.iter().any(|k| self.restacked_held(k)),
                // Inline content counts too, as in `lists::holds_level`: a
                // class can give a span or an inline-block a level.
                crate::boxes::Content::Inline(items) => {
                    items.iter().any(|i| self.restacked_inline(i))
                }
                crate::boxes::Content::Empty => false,
            }
    }

    /// Whether a box the box holds restacks: a context only when a class
    /// restacks the context itself.
    fn restacked_held(&self, k: &LayoutBox<'_>) -> bool {
        if is_context(&k.style) {
            self.marked(k.node)
        } else {
            self.restacked(k)
        }
    }

    fn restacked_inline(&self, i: &crate::boxes::Inline<'_>) -> bool {
        use crate::boxes::Inline;
        match i {
            Inline::Span(s) => {
                self.marked(s.node)
                    || (!is_context(s.style) && s.children.iter().any(|c| self.restacked_inline(c)))
            }
            Inline::Atomic(b) => self.restacked_held(b),
            Inline::Text(_) | Inline::LineBreak | Inline::FloatAnchor(_) => false,
        }
    }

    fn marked(&self, n: Option<eldur_dom::NodeId>) -> bool {
        n.is_some_and(|n| self.restacks.contains(&n))
    }

    /// Whether a percentage height on a child of the current block means
    /// anything.
    pub(super) fn percent_resolves(&self) -> bool {
        self.percent_height_base.is_some() || self.percent_of_vh.is_some()
    }

    /// Whether a box here has a height of its own, which keeps the
    /// margins of its last child inside it. A percentage of a containing
    /// block whose height depends on its content is `auto` (CSS 2.2 §10.5,
    /// and 0 for `min-height`, §10.7), so margins collapse through it.
    pub(super) fn has_used_height(&self, style: &ComputedStyle) -> bool {
        let percent_resolves = self.percent_resolves() || self.percent_of_parent;
        let definite = |s: &Size| match s {
            Size::Length(l) if l.as_px() == Some(0.0) => false,
            Size::Length(Length::Linear(l)) if l.percent != 0.0 => percent_resolves,
            Size::Length(_) => true,
            _ => false,
        };
        definite(&style.height) || definite(&style.min_height)
    }
}

/// Whether a box makes a stacking context: one at `auto` that still
/// makes one, or a positioned box with a level.
pub(super) fn is_context(style: &ComputedStyle) -> bool {
    crate::boxes::is_context_at_auto(style)
        || (crate::boxes::is_containing_block(style) && style.z_index.is_some())
}

/// A stretched block fills after all if a child's percentage height needs that.
pub(crate) fn holds_percent_height(b: &LayoutBox<'_>) -> bool {
    matches!(&b.content, crate::boxes::Content::Blocks(kids) if kids.iter().any(|k| {
        matches!(&k.style.height, Size::Length(Length::Linear(l)) if l.percent != 0.0)
    }))
}

/// A group before a clearing block reaches to where that block's top margin
/// starts, which may be above the group's top when the margin is larger than
/// the space the floats take: a layout gives an item no less than no height,
/// so the rest goes on as a negative margin. The reach is the larger of the
/// blocks' term and the floats', so only a blocks' term that may be negative
/// needs it.
fn set_reach(group: &mut Object, reach: String, negative: bool) {
    group.set("implicitHeight", Value::expr(reach));
    if negative {
        group.set(
            "Layout.bottomMargin",
            Value::expr("Math.min(0, implicitHeight)"),
        );
    }
}

/// What the floats' bottom edge is less a clearing block's top margin, which
/// the block adds back, as a term after the edge.
fn below_clear(clear: MarginSet) -> String {
    match round(clear.value()) {
        0.0 => String::new(),
        px if px < 0.0 => format!(" + {}", fmt_number(-px)),
        px => format!(" - {}", fmt_number(px)),
    }
}

pub(crate) fn has_height(style: &ComputedStyle) -> bool {
    let definite = |s: &Size| matches!(s, Size::Length(l) if l.as_px() != Some(0.0));
    definite(&style.height) || definite(&style.min_height)
}

/// QML Layout types: their size limits default to their children's, not
/// to infinity as for other items.
pub(crate) fn is_layout(type_name: &str) -> bool {
    matches!(type_name, "ColumnLayout" | "RowLayout" | "GridLayout")
}

/// A length of px and viewport units only: definite at any depth (unlike a
/// percentage height, which needs a definite containing block).
pub(crate) fn is_viewport_relative(length: &Length) -> bool {
    matches!(length, Length::Linear(l) if l.percent == 0.0)
}

pub(crate) fn size_value(length: &Length, extra: f32) -> Value {
    match length.as_px() {
        Some(px) => number(px + extra),
        None if extra == 0.0 => Value::Expr(length_expr(length, "parent.width")),
        None => Value::Expr(format!(
            "{} + {}",
            length_expr(length, "parent.width"),
            super::units::fmt_number(super::units::round(extra))
        )),
    }
}

/// Layout margins are not negative in Qt; negative CSS margins are
/// approximated as 0.
pub(crate) fn length_value_nonneg(l: &Length) -> Value {
    match l.as_px() {
        Some(px) => number(px.max(0.0)),
        None => Value::Expr(format!("Math.max(0, {})", length_expr(l, "parent.width"))),
    }
}

/// Whether a box that paints over lines (CSS 2 Appendix E, step 8) stays
/// over lines lifted to `z: 1` before it: by a `z` of its own at least that.
fn over_raised_lines(obj: &Object) -> bool {
    matches!(obj.get("z"), Some(Value::Number(z)) if *z >= 1.0)
}

/// The space a block-laid-out inline replaced element `b` (border box
/// `obj`) keeps above and below it in its line box, margins included: its
/// bottom margin edge sits on the baseline, raised by `vertical-align`,
/// and the line is at least `line-height` tall (CSS 2.2 §10.8). `None`
/// for a block-level box, one whose baseline is its text's, or one whose
/// height or alignment is not known here.
/// A layout gives an item a cell of its height and margins and clamps the
/// cell at 0: a negative margin is exact while the item's own height covers
/// it, which then overlaps the item with what is before or after it.
fn covers_negative_margin(obj: &Object, name: &str, px: f32) -> bool {
    let fixed = |key: &str| match obj.get(key) {
        Some(Value::Number(n)) => Some(*n),
        None => Some(0.0),
        _ => None,
    };
    let Some(Value::Number(height)) = obj.get("Layout.preferredHeight") else {
        return false;
    };
    let other = match name {
        "Layout.topMargin" => fixed("Layout.bottomMargin"),
        "Layout.bottomMargin" => fixed("Layout.topMargin"),
        _ => None,
    };
    other.is_some_and(|other| height + other + f64::from(px) >= 0.0)
}

fn line_strut(
    doc: &eldur_dom::Document,
    b: &LayoutBox<'_>,
    obj: &Object,
    mt: f32,
    mb: f32,
) -> Option<(f32, f32)> {
    use eldur_css::VerticalAlign;
    let style = &*b.style;
    if b.kind != crate::boxes::BoxKind::Replaced
        || crate::boxes::is_block_level(style.display)
        || style.float != Float::None
    {
        return None;
    }
    // A form control that shows text has that text's baseline.
    let element = doc.element(b.node?)?;
    let bottom_baseline = element.is_svg()
        || (element.is_html()
            && matches!(
                element.local_name(),
                "img" | "video" | "canvas" | "iframe" | "embed" | "object" | "progress" | "meter"
            ));
    if !bottom_baseline {
        return None;
    }
    let raise = match style.vertical_align {
        VerticalAlign::Baseline => 0.0,
        VerticalAlign::Length(v) => v,
        _ => return None,
    };
    let Some(Value::Number(h)) = obj
        .get("Layout.preferredHeight")
        .or_else(|| obj.get("implicitHeight"))
    else {
        return None;
    };
    let line = super::inline::line_height(style);
    let bottom_edge = super::inline::text_baseline(style) - raise;
    let top_edge = bottom_edge - (mt + *h as f32 + mb);
    let line_top = top_edge.min(0.0);
    let line_bottom = bottom_edge.max(line);
    Some((top_edge - line_top + mt, line_bottom - bottom_edge + mb))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn side(prefix: &str, margins: &[f32], otherwise: f32) -> Escape {
        Escape {
            cases: margins
                .iter()
                .enumerate()
                .map(|(i, m)| (format!("{prefix}{i}"), MarginSet::of(*m)))
                .collect(),
            otherwise: MarginSet::of(otherwise),
        }
    }

    /// The margin the cases give while the boxes in `shown` are shown.
    fn under(escape: &Escape, shown: &[String]) -> f32 {
        let holds = |cond: &str| {
            cond.split(" && ").all(|c| {
                shown
                    .iter()
                    .any(|s| *s == c.trim_matches(|ch| ch == '(' || ch == ')'))
            })
        };
        escape
            .cases
            .iter()
            .find(|(c, _)| holds(c))
            .map_or(escape.otherwise, |(_, m)| *m)
            .value()
    }

    #[test]
    fn meeting_cases_past_the_nearest_keeps_each_kept_box_alone() {
        // Nearest first on both sides, as `after_run` and `nested` list them.
        let above = side("a", &[10.0, 20.0, 30.0], 4.0);
        let below = side("b", &[12.0, 24.0, 36.0], 2.0);
        let met = above.meet(&below);
        assert!(met.cases.len() <= HiddenRun::NEAREST);
        let names = |p: &'static str| (0..3).map(move |i| format!("{p}{i}"));
        for a in (0..=3).map(|n| names("a").take(n).collect::<Vec<_>>()) {
            for b in (0..=3).map(|n| names("b").take(n).collect::<Vec<_>>()) {
                // Each side shows its nearest boxes: the dropped ones are
                // the farthest, so these margins are exact.
                let first = |s: &[String], e: &Escape| {
                    s.first().map_or(e.otherwise, |id| {
                        e.cases
                            .iter()
                            .find(|(c, _)| c == id)
                            .expect("a case for each kept id")
                            .1
                    })
                };
                let mut want = first(&a, &above);
                want.join(first(&b, &below));
                let shown: Vec<String> = a.iter().chain(&b).cloned().collect();
                assert_eq!(under(&met, &shown), want.value(), "shown {shown:?}");
            }
        }
        // The nearest box alone on the lower side still holds when the upper
        // side is all hidden: the case the old cut dropped.
        assert_eq!(under(&met, &["b0".to_owned()]), 12.0);
        assert_eq!(under(&met, &["a0".to_owned(), "b0".to_owned()]), 12.0);
    }

    #[test]
    fn meeting_cases_keeps_a_box_with_the_cases_of_its_last_blocks() {
        // As `after_run` lists a box `a` whose last blocks `x`, `y` may show.
        let above = Escape {
            cases: vec![
                ("a && (x)".to_owned(), MarginSet::of(16.0)),
                ("a && (y)".to_owned(), MarginSet::of(24.0)),
                ("a".to_owned(), MarginSet::of(0.0)),
            ],
            otherwise: MarginSet::of(40.0),
        };
        let below = side("b", &[12.0, 24.0, 36.0], 2.0);
        let met = above.meet(&below);
        assert!(met.cases.len() <= HiddenRun::NEAREST);
        let shown = |s: &[&str]| s.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(under(&met, &shown(&["a"])), 2.0);
        assert_eq!(under(&met, &shown(&["a", "x"])), 16.0);
        assert_eq!(under(&met, &shown(&["a", "y"])), 24.0);
        assert_eq!(under(&met, &shown(&[])), 40.0);
    }

    #[test]
    fn a_box_past_the_nearest_takes_its_cases_with_it() {
        let mut run = HiddenRun::default();
        for i in 0..=HiddenRun::NEAREST {
            let id = format!("h{i}");
            run.box_cases.push((id.clone(), side("c", &[1.0], 0.0)));
            run.push(id, MarginSet::of(0.0));
        }
        assert_eq!(run.boxes.len(), HiddenRun::NEAREST);
        assert_eq!(run.box_cases.len(), HiddenRun::NEAREST);
        assert!(run.box_cases.iter().all(|(b, _)| b != "h0"));
    }
}
