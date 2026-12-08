//! Conditional styles (`docs/design/dynamic-styles.md` §4, §13 item 4):
//! classes scripts toggle and `:hover`, `:focus`, `:active`, `:checked`
//! and `:disabled` become bindings on the static elements' properties.
//!
//! The page is emitted once for each combination ("world") of flipped
//! conditions some element depends on, with every element styled as
//! [`eldur_css::conditional_styles`] has it there, and each world's tree is
//! compared with the document's. A property that differs becomes a nested
//! ternary over the conditions. One emission path decides every form, so a
//! hover colour is written the way a static colour is.
//!
//! The worlds must share one tree shape. Variable lists (transforms,
//! shadows) are padded to a common shape, an element that gains paint or
//! padding somewhere is painted everywhere ("sticky"), and `display: none`
//! is `visible: false` on a laid-out item. What still changes shape keeps
//! its document form and is reported (`dynamic-form`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use eldur_css::{
    BorderCollapse, ComputedStyle, Condition, ConditionalStyles, Display, ElementConditional,
    LengthPercentage, ListStyleType, PseudoState, Rgba, Shadow, Structural, StyleMap, Stylesheet,
    TransformFn,
};
use eldur_dom::{Document, Element, NodeId};
use eldur_js::ElementRef;
use eldur_qml::{Member, Object, Value};

use super::accessible;
use super::controls::{Control, classify};
use super::ids::Ids;
use super::units::{ROOT_ID, fmt_number};
use super::{Emitter, Form, Target};
use crate::Options;
use crate::boxes::{self, describe, node_line};
use crate::diag::Diagnostics;
use crate::images::ImageAsset;
use crate::scripts::Scripts;

/// More worlds than this are left out (each is a full emission).
const MAX_WORLDS: usize = 512;
/// A container scripts change with more element children than this keeps
/// its children's document positions (each position is a condition).
const MAX_POSITIONED: usize = 32;

const MARKER: &str = "\u{1}eldur:";

#[cfg(test)]
thread_local! {
    /// Page emissions so far on this thread, for the work tests.
    pub(super) static PAGE_EMISSIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Emit every world alone, as the shared emissions must agree with.
    pub(super) static ONE_WORLD_AT_A_TIME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The marker comment [`Emitter`] puts on `node`'s outermost object.
pub(super) fn marker(node: NodeId) -> String {
    format!("{MARKER}{}", node.index())
}

/// The marker comment [`Emitter`] puts on the first box an inline element
/// with no item of its own holds, when a class may make the element a
/// stacking context: the box's lift follows the class, so the class binds
/// there. [`strip_markers`] strips it with the others.
pub(super) fn carried_marker(node: NodeId) -> String {
    format!("{MARKER}{CARRIED}{}", node.index())
}

const CARRIED: &str = "in:";

fn marked(obj: &Object) -> Option<usize> {
    obj.members.iter().find_map(|m| match m {
        Member::Comment(c) => c.strip_prefix(MARKER).and_then(|n| n.parse().ok()),
        _ => None,
    })
}

pub(crate) struct Inputs<'a> {
    pub doc: &'a Document,
    pub styles: &'a StyleMap,
    pub sheets: &'a [Stylesheet],
    pub options: &'a Options,
    pub wanted: &'a HashSet<NodeId>,
    pub images: &'a BTreeMap<NodeId, ImageAsset>,
    pub background_images: &'a BTreeMap<String, String>,
    pub unserved_backgrounds: &'a std::collections::BTreeSet<String>,
    /// The `MediaPlayer.source` of each `<video>` and `<audio>` with one.
    pub media: &'a BTreeMap<NodeId, String>,
    /// Where every emission writes the files of its inline `<svg>`s.
    pub svgs: &'a std::cell::RefCell<BTreeMap<String, Vec<u8>>>,
    pub runtime_dom: bool,
    /// The page's scripts, when it has any.
    pub scripts: Option<&'a Scripts>,
    /// Set when this is the probe document of the templates.
    pub probe: Option<&'a Probe>,
    /// The root element of a component (`RootKind::Component`): only its
    /// subtree is emitted, as a component rather than a window.
    pub component: Option<super::component::Root>,
}

/// The box tree an emission lays out: the root element's, or the
/// component root's (`Inputs::component`).
fn box_tree<'a>(
    cx: &Inputs<'a>,
    styles: &'a StyleMap,
    uncounted: Option<&'a HashSet<NodeId>>,
    diags: &mut Diagnostics,
) -> Option<boxes::LayoutBox<'a>> {
    let own = cx.probe.map(|p| &p.inline_items);
    match cx.component {
        Some(root) => boxes::build_component(
            cx.doc,
            styles,
            root.node,
            Some(cx.wanted),
            own,
            uncounted,
            diags,
        ),
        None => boxes::build_with(cx.doc, styles, Some(cx.wanted), own, uncounted, diags),
    }
}

/// What a probe emission (`super::templates`) adds: class conditions on
/// the probe elements, the ids the page already uses, and the elements
/// whose conditions can reach a template (the probes and their ancestors).
pub(crate) struct Probe {
    /// Class, and whether the probe has it, for each probe element.
    pub classes: BTreeMap<NodeId, BTreeMap<String, bool>>,
    pub reserved: BTreeSet<String>,
    pub relevant: HashSet<NodeId>,
    /// Every probe element: each is a child its container gains.
    pub nodes: HashSet<NodeId>,
    /// The probes that are an item of their own when inline: those inside
    /// a created element or in `<body>` (dynamic-styles.md §6.8).
    pub inline_items: HashSet<NodeId>,
}

/// What a probe emission leaves for the templates. Its bindings read each
/// condition through [`token`], which each template replaces with its own
/// expression for it.
#[derive(Default)]
pub(crate) struct ProbeOut {
    /// Each condition, and whether it holds in the probe document.
    pub conditions: Vec<(Condition, bool)>,
    /// The expression for a condition inside the template of its element.
    pub locals: BTreeMap<u16, String>,
    /// Elements whose form differs under some condition.
    pub reshaped: BTreeSet<NodeId>,
}

const TOKEN_START: char = '\u{2}';
const TOKEN_END: char = '\u{3}';

/// The stand-in for condition `c` in a probe emission's bindings.
fn token(c: u16) -> String {
    format!("{TOKEN_START}{c}{TOKEN_END}")
}

/// `expr` with each [`token`] replaced by `with` of its condition.
pub(crate) fn replace_tokens(expr: &str, mut with: impl FnMut(u16) -> String) -> String {
    let mut out = String::with_capacity(expr.len());
    let mut rest = expr;
    while let Some(start) = rest.find(TOKEN_START) {
        out.push_str(&rest[..start]);
        let after = &rest[start + TOKEN_START.len_utf8()..];
        let Some(end) = after.find(TOKEN_END) else {
            break;
        };
        match after[..end].parse() {
            Ok(c) => out.push_str(&with(c)),
            Err(_) => out.push_str(&rest[start..start + TOKEN_START.len_utf8() + end + 1]),
        }
        rest = &after[end + TOKEN_END.len_utf8()..];
    }
    out.push_str(rest);
    out
}

/// The object of each element, by node index, in a probe emission's tree.
pub(crate) fn element_paths(root: &Object) -> HashMap<usize, Vec<usize>> {
    let mut paths = HashMap::new();
    marker_paths(root, &mut Vec::new(), &mut paths);
    paths
        .into_iter()
        .map(|(n, p)| {
            let children = p
                .into_iter()
                .map(|s| match s {
                    Step::Child(i) => i,
                    Step::Prop(_) | Step::Item(_) => unreachable!("markers sit on children"),
                })
                .collect();
            (n, children)
        })
        .collect()
}

/// The element a marked object is of.
pub(crate) fn marked_node(obj: &Object) -> Option<usize> {
    marked(obj)
}

pub(crate) fn remove_markers(obj: &mut Object) {
    strip_markers(obj);
}

pub(crate) struct Emission {
    pub root: Object,
    pub targets: BTreeMap<NodeId, Target>,
    pub forms: BTreeMap<NodeId, Form>,
    pub imports: BTreeSet<&'static str>,
    /// Some `Behavior` waits for `root.eldurAnimate`, which the page's init
    /// handler must declare and set once the scripts have run.
    pub gated: bool,
    /// Set for a probe emission; its tree keeps the markers.
    pub probe: ProbeOut,
    /// Inline elements and options scripts reach through `eldurInline`.
    pub inline_covered: std::collections::BTreeSet<NodeId>,
}

impl Emission {
    /// A component without a root element: an empty item.
    pub(crate) fn empty_component() -> Self {
        Self {
            root: Object::new("Item").with_id(ROOT_ID),
            targets: BTreeMap::new(),
            forms: BTreeMap::new(),
            imports: BTreeSet::new(),
            gated: false,
            probe: ProbeOut::default(),
            inline_covered: BTreeSet::new(),
        }
    }
}

/// The QML tree of the page, with conditional bindings when
/// `options.state_variants` is on and some condition changes a style.
pub(crate) fn emit(cx: &Inputs<'_>, diags: &mut Diagnostics) -> Emission {
    let conds = if cx.options.state_variants {
        conditions(cx, diags)
    } else {
        Vec::new()
    };
    if conds.is_empty() {
        return plain(cx, diags);
    }
    let list: Vec<Condition> = conds.iter().map(|c| c.cond.clone()).collect();
    let found = eldur_css::conditional_styles(cx.doc, cx.sheets, &cx.options.viewport, &list);
    for d in &found.diagnostics {
        diags.push(crate::pipeline::css_diagnostic(d));
    }
    if found.elements.is_empty() {
        return plain(cx, diags);
    }
    Dynamic {
        cx,
        conds,
        found,
        diags,
    }
    .run()
}

fn plain(cx: &Inputs<'_>, diags: &mut Diagnostics) -> Emission {
    let tree = box_tree(cx, cx.styles, None, diags);
    let body = cx.doc.body().and_then(|b| cx.styles.style(b));
    let mut emitter = Emitter::new(cx.doc, cx.styles, cx.options, diags, cx.wanted);
    emitter.images = cx.images.clone();
    emitter.background_images = cx.background_images.clone();
    emitter.unserved_backgrounds = cx.unserved_backgrounds.clone();
    emitter.media = cx.media.clone();
    emitter.runtime_dom = cx.runtime_dom;
    // A `<details>` alone brings the scripts' runtime but no script that
    // could listen or write.
    emitter.scripted = cx.scripts.is_some_and(|s| !s.inputs.is_empty());
    if let Some(scripts) = cx.scripts {
        emitter.open_elements = scripts.analysis.open_elements;
        emitter.hides_items = scripts.analysis.touches_inline_style;
        emitter.writes_z_index = scripts.analysis.writes_z_index;
        emitter.script_hides = scripts.display_writes();
        emitter.rules_hide.clone_from(&scripts.rules_hide);
        emitter.sheet_vars.clone_from(&scripts.sheet_vars);
        emitter.cascade_rules = scripts.analysis.needs_cascade();
        // Rows a script makes are sized by the same solver, table or no table.
        emitter.has_table = scripts.analysis.open_elements
            || !scripts.live_tables.is_empty()
            || scripts.analysis.created.iter().any(|c| {
                matches!(
                    c.tag.as_str(),
                    "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th"
                )
            });
        emitter.gains.clone_from(&scripts.gains.nodes);
        emitter.live_tables.clone_from(&scripts.live_tables);
        // A read needs an element to read: an empty one is not left out.
        emitter.gains_any_empty = scripts.gains.any_empty || scripts.analysis.reads_computed_style;
    }
    emitter.by_path = cx.scripts.is_some_and(|s| s.analysis.dispatch_by_path);
    emitter.tap_heard = cx.scripts.map(|s| s.tap_heard(cx.doc)).unwrap_or_default();
    emitter.script_attrs = cx
        .scripts
        .is_some_and(|s| s.analysis.reads_attributes || s.analysis.needs_cascade());
    if let Some(probe) = cx.probe {
        emitter.markers = true;
        emitter.no_carry = true;
        emitter.inline_items = probe.inline_items.clone();
        emitter.made_tables.clone_from(&probe.nodes);
        for id in &probe.reserved {
            emitter.ids.reserve(id);
        }
    }
    let root = match cx.component {
        Some(root) => emitter.component(tree.as_ref(), root),
        None => emitter.document(tree.as_ref(), body),
    };
    cx.svgs.borrow_mut().append(&mut emitter.svgs);
    Emission {
        root,
        targets: std::mem::take(&mut emitter.targets),
        forms: std::mem::take(&mut emitter.forms),
        imports: std::mem::take(&mut emitter.imports),
        gated: false,
        probe: ProbeOut::default(),
        inline_covered: std::mem::take(&mut emitter.inline_covered),
    }
}

/// A condition and whether it holds in the document.
struct Cond {
    cond: Condition,
    initial: bool,
}

fn node_of(c: &Condition) -> NodeId {
    match c {
        Condition::Class { node, .. }
        | Condition::State { node, .. }
        | Condition::Structural { node, .. } => *node,
    }
}

/// The conditions of the page: states its selectors use where QML has the
/// state, and classes its scripts write.
fn conditions(cx: &Inputs<'_>, diags: &mut Diagnostics) -> Vec<Cond> {
    let doc = cx.doc;
    let mut out: BTreeMap<Condition, bool> = BTreeMap::new();
    let disabled_writes: HashSet<NodeId> = cx
        .scripts
        .map(|s| {
            s.analysis
                .writes
                .iter()
                .filter(|(_, prop)| prop == "disabled")
                .flat_map(|(q, _)| s.matches(q).iter().copied())
                .collect()
        })
        .unwrap_or_default();
    for v in &cx.styles.variants {
        let control = classify(doc, v.node);
        let element = doc.element(v.node);
        let has = |name: &str| element.is_some_and(|e| e.has_attr(name));
        let line = node_line(doc, v.node);
        let initial = match v.state {
            PseudoState::Hover | PseudoState::Active | PseudoState::Visited => false,
            PseudoState::Focus | PseudoState::FocusVisible => {
                // A block link of a page with no runtime is a tab stop of its
                // own (`link_keys`); an inline one is part of a text run.
                let link_stop = !cx.runtime_dom
                    && element.is_some_and(|e| e.local_name() == "a")
                    && has("href")
                    && cx.styles.computed(v.node).is_some_and(|c| {
                        !matches!(
                            c.style.display,
                            eldur_css::Display::Inline
                                | eldur_css::Display::Contents
                                | eldur_css::Display::None
                        )
                    });
                if control.is_none() && !has("tabindex") && !link_stop {
                    diags.info(
                        "css",
                        line,
                        format!(
                            "`:focus` styles of {} are left out: only form controls and what has a `tabindex` take focus here",
                            describe(doc, v.node)
                        ),
                    );
                    continue;
                }
                false
            }
            PseudoState::FocusWithin => {
                if focusable_within(doc, v.node).is_empty() {
                    continue;
                }
                false
            }
            PseudoState::PlaceholderShown => {
                if !matches!(control, Some(Control::Text | Control::TextArea))
                    || !has("placeholder")
                {
                    continue;
                }
                eldur_css::state_in_document(doc, v.node, v.state)
            }
            PseudoState::Valid | PseudoState::Invalid => {
                if element
                    .and_then(|e| broken_constraint("", e, control))
                    .is_none()
                {
                    continue;
                }
                eldur_css::state_in_document(doc, v.node, v.state)
            }
            PseudoState::Checked => {
                if !matches!(control, Some(Control::CheckBox | Control::Radio)) {
                    continue;
                }
                has("checked")
            }
            PseudoState::Disabled => {
                // Otherwise the document's value is all there is.
                if control.is_none() || !disabled_writes.contains(&v.node) {
                    continue;
                }
                has("disabled")
            }
        };
        if v.state == PseudoState::Visited {
            // Links are never visited in a converted page.
            continue;
        }
        out.insert(
            Condition::State {
                node: v.node,
                state: v.state,
            },
            initial,
        );
    }
    if let Some(scripts) = cx.scripts {
        class_conditions(cx, scripts, &mut out);
    }
    structural_conditions(cx, &mut out, diags);
    if let Some(probe) = cx.probe {
        for (&node, classes) in &probe.classes {
            for (class, &initial) in classes {
                out.insert(
                    Condition::Class {
                        node,
                        class: class.clone(),
                    },
                    initial,
                );
            }
        }
        out.retain(|c, _| probe.relevant.contains(&node_of(c)));
    }
    out.into_iter()
        .map(|(cond, initial)| Cond { cond, initial })
        .collect()
}

/// Classes scripts write on static elements (dynamic-styles §5.1): a
/// literal query's elements, or every element the class would restyle
/// when the target is not known.
fn class_conditions(cx: &Inputs<'_>, scripts: &Scripts, out: &mut BTreeMap<Condition, bool>) {
    let doc = cx.doc;
    let styled = eldur_css::styled_classes(cx.sheets);
    let own = |node: NodeId| -> Vec<String> {
        doc.element(node)
            .map(|e| e.classes().map(str::to_owned).collect())
            .unwrap_or_default()
    };
    let add = |node: NodeId, class: &str, out: &mut BTreeMap<Condition, bool>| {
        if !styled.contains(class) {
            return;
        }
        let initial = own(node).iter().any(|c| c == class);
        out.insert(
            Condition::Class {
                node,
                class: class.to_owned(),
            },
            initial,
        );
    };
    for write in &scripts.analysis.class_writes {
        let nodes: Vec<NodeId> = match &write.target {
            ElementRef::Query(query) => scripts.matches(query).to_vec(),
            ElementRef::Unknown => {
                let mut nodes = BTreeSet::new();
                for name in &write.names {
                    for node in eldur_css::class_candidates(doc, cx.sheets, name) {
                        add(node, name, out);
                        nodes.insert(node);
                    }
                }
                nodes.into_iter().collect()
            }
            // Templates (S7).
            ElementRef::Created(_) => continue,
        };
        for node in nodes {
            for name in &write.names {
                add(node, name, out);
            }
            let classes = own(node);
            if write.assigns {
                for class in &classes {
                    add(node, class, out);
                }
            }
            if write.open {
                let tag = doc
                    .element(node)
                    .map(|e| e.local_name().to_ascii_lowercase())
                    .unwrap_or_default();
                let mut known = classes.clone();
                known.extend(write.names.iter().cloned());
                for class in eldur_css::open_class_candidates(cx.sheets, &tag, &known) {
                    add(node, &class, out);
                }
            }
        }
    }
}

/// The places of the children of containers scripts insert into or remove
/// from (dynamic-styles §5.5), for the structural pseudo-classes the
/// sheets use. Other containers keep the document's positions.
fn structural_conditions(
    cx: &Inputs<'_>,
    out: &mut BTreeMap<Condition, bool>,
    diags: &mut Diagnostics,
) {
    let tests = eldur_css::structural_pseudos(cx.sheets);
    if tests.is_empty() {
        return;
    }
    let doc = cx.doc;
    let mut containers: BTreeSet<NodeId> = BTreeSet::new();
    if let Some(scripts) = cx.scripts {
        let analysis = &scripts.analysis;
        let parents = analysis
            .created
            .iter()
            .flat_map(|e| &e.parents)
            .chain(&analysis.mutated_parents);
        for target in parents {
            if let ElementRef::Query(query) = target {
                containers.extend(scripts.matches(query).iter().copied());
            }
        }
        for target in &analysis.mutated_siblings {
            if let ElementRef::Query(query) = target {
                containers.extend(
                    scripts
                        .matches(query)
                        .iter()
                        .filter_map(|&n| doc.parent_element(n)),
                );
            }
        }
    }
    if let Some(probe) = cx.probe {
        containers.extend(probe.nodes.iter().filter_map(|&n| doc.parent_element(n)));
    }
    for container in containers {
        let kids: Vec<NodeId> = doc.element_children(container).collect();
        if kids.len() > MAX_POSITIONED {
            if cx.probe.is_none() {
                diags.warning(
                    "css",
                    node_line(doc, container),
                    format!(
                        "{} has more than {MAX_POSITIONED} children; scripts changing them do not restyle `:first-child`, `:nth-child()` and the like (dynamic-structural)",
                        describe(doc, container)
                    ),
                );
            }
            continue;
        }
        for kid in kids {
            let (place, type_place) = crate::metadata::position(doc, kid);
            for &test in &tests {
                let (index, count) = if test.of_type() { type_place } else { place };
                out.insert(
                    Condition::Structural { node: kid, test },
                    test.matches(index, count),
                );
            }
        }
    }
}

/// The QML test of `test` on the element with id `id`, which declares
/// [`crate::metadata::declare_position`]'s properties.
pub(crate) fn structural_expr(test: Structural, id: &str) -> String {
    let (index, count) = if test.of_type() {
        (
            format!("{id}.eldurTypeIndex"),
            format!("{id}.eldurTypeCount"),
        )
    } else {
        (format!("{id}.eldurIndex"), format!("{id}.eldurCount"))
    };
    let from_end = format!("({count} - {index} + 1)");
    match test {
        Structural::FirstChild | Structural::FirstOfType => format!("{index} === 1"),
        Structural::LastChild | Structural::LastOfType => format!("{index} === {count}"),
        Structural::OnlyChild | Structural::OnlyOfType => format!("{count} === 1"),
        Structural::NthChild { a, b } | Structural::NthOfType { a, b } => nth(a, b, &index),
        Structural::NthLastChild { a, b } | Structural::NthLastOfType { a, b } => {
            nth(a, b, &from_end)
        }
    }
}

/// Whether `x` is `a`n+`b` for some n >= 0.
fn nth(a: i32, b: i32, x: &str) -> String {
    let offset = match b {
        0 => x.to_owned(),
        b if b > 0 => format!("({x} - {b})"),
        b => format!("({x} + {})", -i64::from(b)),
    };
    match a {
        0 => format!("{x} === {b}"),
        1 => format!("{x} >= {b}"),
        -1 => format!("{x} <= {b}"),
        a if a > 0 && b <= 1 => format!("{offset} % {a} === 0"),
        a if a > 0 => format!("({x} >= {b} && {offset} % {a} === 0)"),
        a => format!("({x} <= {b} && ({b} - {x}) % {} === 0)", -i64::from(a)),
    }
}

/// How the sheets write `test`.
pub(crate) fn structural_name(test: Structural) -> String {
    let formula = |a: i32, b: i32| match (a, b) {
        (0, b) => b.to_string(),
        (a, 0) => format!("{a}n"),
        (a, b) if b > 0 => format!("{a}n+{b}"),
        (a, b) => format!("{a}n{b}"),
    };
    match test {
        Structural::FirstChild => ":first-child".to_owned(),
        Structural::LastChild => ":last-child".to_owned(),
        Structural::OnlyChild => ":only-child".to_owned(),
        Structural::FirstOfType => ":first-of-type".to_owned(),
        Structural::LastOfType => ":last-of-type".to_owned(),
        Structural::OnlyOfType => ":only-of-type".to_owned(),
        Structural::NthChild { a, b } => format!(":nth-child({})", formula(a, b)),
        Structural::NthLastChild { a, b } => format!(":nth-last-child({})", formula(a, b)),
        Structural::NthOfType { a, b } => format!(":nth-of-type({})", formula(a, b)),
        Structural::NthLastOfType { a, b } => format!(":nth-last-of-type({})", formula(a, b)),
    }
}

/// One step from an object to a nested one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Step {
    /// The child at this member index.
    Child(usize),
    /// The object value of this property.
    Prop(String),
    /// The object at this index of the list value of the previous `Prop`.
    Item(usize),
}

type Path = Vec<Step>;

/// One property that differs between worlds.
struct Change {
    owner: Option<NodeId>,
    /// The owning object's type.
    ty: String,
    base: Option<Value>,
    /// The worlds where it differs from `base` (`None`: not set there).
    worlds: BTreeMap<usize, Option<Value>>,
}

#[derive(Default)]
struct Diffs {
    changes: BTreeMap<(Path, String), Change>,
    /// Subtrees whose shape differs in a world: nothing is known there.
    unknown: Vec<(Path, usize)>,
    /// Elements whose form differs in some world.
    reshaped: BTreeSet<Option<NodeId>>,
    /// Properties only a world declares, such as the carry a margin there
    /// reads: its bindings come into the document's, so the declaration does.
    /// What each world gives one is a change too, so where worlds give
    /// different values the declaration takes the binding that picks them.
    decls: BTreeMap<(Path, String), Member>,
}

impl Diffs {
    fn diff<'o>(
        &mut self,
        world: usize,
        base: &'o Object,
        other: &'o Object,
        path: &mut Path,
        owner: Option<NodeId>,
        nodes: &HashMap<usize, NodeId>,
    ) {
        let owner = marked(base).and_then(|i| nodes.get(&i).copied()).or(owner);
        let children = |o: &Object| -> Vec<usize> {
            o.members
                .iter()
                .enumerate()
                .filter_map(|(i, m)| matches!(m, Member::Child(_)).then_some(i))
                .collect()
        };
        let (bc, oc) = (children(base), children(other));
        if base.type_name != other.type_name || base.id != other.id || bc.len() != oc.len() {
            self.unknown.push((path.clone(), world));
            self.reshaped.insert(owner);
            return;
        }
        fn props(o: &Object) -> Vec<(&str, &Value)> {
            o.members
                .iter()
                .filter_map(|m| match m {
                    Member::Property { name, value } => Some((name.as_str(), value)),
                    _ => None,
                })
                .collect()
        }
        for name in FADE_PARTS {
            let (b, o) = (declared(base, name), declared(other, name));
            let Some((_, decl)) = o.or(b) else { continue };
            let key = (path.clone(), name.to_owned());
            if b.is_none() {
                self.decls
                    .entry(key.clone())
                    .or_insert_with(|| decl.clone());
            }
            let (from, to) = (fade_part(base, name), fade_part(other, name));
            if from != to {
                self.changes
                    .entry(key)
                    .or_insert_with(|| Change {
                        owner,
                        ty: base.type_name.clone(),
                        base: from,
                        worlds: BTreeMap::new(),
                    })
                    .worlds
                    .insert(world, to);
            }
        }
        for m in &other.members {
            if let Member::PropertyDecl { name, value, .. } = m
                && !FADE_PARTS.contains(&name.as_str())
                && !base
                    .members
                    .iter()
                    .any(|b| matches!(b, Member::PropertyDecl { name: n, .. } if n == name))
            {
                let key = (path.clone(), name.clone());
                self.decls.entry(key.clone()).or_insert_with(|| m.clone());
                if let Some(value) = value {
                    // Where no world declares it nothing reads it, and the
                    // first world's value stands for those; but one the
                    // runtime reads either way, such as the custom properties
                    // a class's rule declares, is its default there (#85).
                    let base = default_value(&other.type_name, name)
                        .is_none()
                        .then(|| value.clone());
                    self.changes
                        .entry(key)
                        .or_insert_with(|| Change {
                            owner,
                            ty: other.type_name.clone(),
                            base,
                            worlds: BTreeMap::new(),
                        })
                        .worlds
                        .insert(world, Some(value.clone()));
                }
            }
        }
        let (bp, op) = (props(base), props(other));
        let mut names: Vec<&str> = bp.iter().map(|&(n, _)| n).collect();
        for &(n, _) in &op {
            if !names.contains(&n) {
                names.push(n);
            }
        }
        let get = |list: &[(&str, &'o Value)], name: &str| -> Option<&'o Value> {
            list.iter().find(|(n, _)| *n == name).map(|&(_, v)| v)
        };
        for name in names {
            let (b, o) = (get(&bp, name), get(&op, name));
            if b == o {
                continue;
            }
            match (b, o) {
                (Some(Value::Object(b)), Some(Value::Object(o))) => {
                    path.push(Step::Prop(name.to_owned()));
                    self.diff(world, b, o, path, owner, nodes);
                    path.pop();
                }
                (Some(Value::List(bl)), Some(Value::List(ol)))
                    if bl.len() == ol.len()
                        && bl.iter().chain(ol).all(|v| matches!(v, Value::Object(_))) =>
                {
                    for (k, (b, o)) in bl.iter().zip(ol).enumerate() {
                        let (Value::Object(b), Value::Object(o)) = (b, o) else {
                            unreachable!("checked above");
                        };
                        path.push(Step::Prop(name.to_owned()));
                        path.push(Step::Item(k));
                        self.diff(world, b, o, path, owner, nodes);
                        path.pop();
                        path.pop();
                    }
                }
                _ => {
                    let change = self
                        .changes
                        .entry((path.clone(), name.to_owned()))
                        .or_insert_with(|| Change {
                            owner,
                            ty: base.type_name.clone(),
                            base: b.cloned(),
                            worlds: BTreeMap::new(),
                        });
                    change.worlds.insert(world, o.cloned());
                }
            }
        }
        for (bi, oi) in bc.into_iter().zip(oc) {
            let (Member::Child(b), Member::Child(o)) = (&base.members[bi], &other.members[oi])
            else {
                unreachable!("children");
            };
            path.push(Step::Child(bi));
            self.diff(world, b, o, path, owner, nodes);
            path.pop();
        }
    }

    fn known(&self, path: &Path, world: usize) -> bool {
        !self
            .unknown
            .iter()
            .any(|(p, w)| *w == world && path.starts_with(p))
    }
}

/// Worlds emitted together: no element one of them restyles depends on a
/// condition another flips, and each repaints only subtrees the others
/// leave alone, so one emission shows each of them where it differs.
#[derive(Default)]
struct Batch {
    worlds: Vec<usize>,
    /// The conditions its worlds flip.
    flips: BTreeSet<u16>,
    /// The conditions the elements they restyle depend on.
    reads: HashSet<u16>,
    /// The marked element over each repainted one, and its world.
    roots: HashMap<NodeId, usize>,
    /// Their ancestors.
    above: HashSet<NodeId>,
    /// Whether its worlds may share an emission at all.
    shared: bool,
}

/// What a world restyles: the conditions those elements depend on and the
/// marked elements over them. `None` when it changes more than paint.
struct Region {
    reads: HashSet<u16>,
    roots: BTreeSet<NodeId>,
}

impl Batch {
    fn admits(&self, flipped: &[u16], region: &Region, doc: &Document) -> bool {
        self.shared
            && flipped.iter().all(|c| !self.reads.contains(c))
            && region.reads.iter().all(|c| !self.flips.contains(c))
            && region.roots.iter().all(|&r| {
                !self.roots.contains_key(&r)
                    && !self.above.contains(&r)
                    && doc.ancestors(r).all(|a| !self.roots.contains_key(&a))
            })
    }

    fn add(&mut self, world: usize, flipped: &[u16], region: Region, doc: &Document) {
        self.worlds.push(world);
        self.flips.extend(flipped);
        self.reads.extend(region.reads);
        for r in region.roots {
            self.roots.insert(r, world);
            self.above.extend(doc.ancestors(r));
        }
    }

    /// The world whose region `owner` is in.
    fn world_of(&self, owner: Option<NodeId>, doc: &Document) -> Option<usize> {
        let owner = owner?;
        std::iter::once(owner)
            .chain(doc.ancestors(owner))
            .find_map(|n| self.roots.get(&n).copied())
    }
}

/// Whether `other` differs from `base` in paint alone, which an element
/// draws on itself and what it contains, never on what is around it. A
/// control is the exception: whether the page sets its background or border
/// decides whether it keeps its native box.
fn repaints_only(base: &ComputedStyle, other: &ComputedStyle, control: bool) -> bool {
    let mut painted = base.clone();
    painted.color = other.color;
    painted.background_color = other.background_color;
    painted.text_decoration_color = other.text_decoration_color;
    if !control {
        painted.author_background = other.author_background;
        painted.author_border = other.author_border;
    }
    for (side, from) in [
        (&mut painted.border.top, &other.border.top),
        (&mut painted.border.right, &other.border.right),
        (&mut painted.border.bottom, &other.border.bottom),
        (&mut painted.border.left, &other.border.left),
    ] {
        side.color = from.color;
        side.explicit_color = from.explicit_color;
    }
    painted == *other
}

#[cfg(test)]
fn one_world_at_a_time() -> bool {
    ONE_WORLD_AT_A_TIME.with(std::cell::Cell::get)
}

#[cfg(not(test))]
fn one_world_at_a_time() -> bool {
    false
}

fn object_at<'o>(root: &'o mut Object, path: &[Step]) -> Option<&'o mut Object> {
    let mut at = root;
    let mut i = 0;
    while i < path.len() {
        at = match &path[i] {
            Step::Child(m) => match at.members.get_mut(*m) {
                Some(Member::Child(c)) => c,
                _ => return None,
            },
            Step::Prop(name) => {
                let value = at.members.iter_mut().find_map(|m| match m {
                    Member::Property { name: n, value } if n == name => Some(value),
                    _ => None,
                })?;
                match (value, path.get(i + 1)) {
                    (Value::Object(o), _) => o,
                    (Value::List(items), Some(Step::Item(k))) => {
                        i += 1;
                        match items.get_mut(*k) {
                            Some(Value::Object(o)) => o,
                            _ => return None,
                        }
                    }
                    _ => return None,
                }
            }
            Step::Item(_) => return None,
        };
        i += 1;
    }
    Some(at)
}

/// Every marked object's path.
fn marker_paths(obj: &Object, path: &mut Path, out: &mut HashMap<usize, Path>) {
    marks_under(obj, path, MARKER, out);
}

/// Where each [`carried_marker`] is.
fn carried_paths(obj: &Object, path: &mut Path, out: &mut HashMap<usize, Path>) {
    marks_under(obj, path, &format!("{MARKER}{CARRIED}"), out);
}

fn marks_under(obj: &Object, path: &mut Path, prefix: &str, out: &mut HashMap<usize, Path>) {
    // An item can be more than one element's: an icon in an inline link is
    // the svg's item and the link's.
    for m in &obj.members {
        if let Member::Comment(c) = m
            && let Some(i) = c.strip_prefix(prefix).and_then(|n| n.parse().ok())
        {
            out.entry(i).or_insert_with(|| path.clone());
        }
    }
    for (i, m) in obj.members.iter().enumerate() {
        if let Member::Child(c) = m {
            path.push(Step::Child(i));
            marks_under(c, path, prefix, out);
            path.pop();
        }
    }
}

fn strip_markers(obj: &mut Object) {
    obj.members
        .retain(|m| !matches!(m, Member::Comment(c) if c.starts_with(MARKER)));
    for m in &mut obj.members {
        match m {
            Member::Child(c) => strip_markers(c),
            Member::Property { value, .. } => strip_value(value),
            _ => {}
        }
    }
}

fn strip_value(value: &mut Value) {
    match value {
        Value::Object(o) => strip_markers(o),
        Value::List(items) => items.iter_mut().for_each(strip_value),
        _ => {}
    }
}

struct Dynamic<'a, 'd> {
    cx: &'a Inputs<'a>,
    conds: Vec<Cond>,
    found: ConditionalStyles,
    diags: &'d mut Diagnostics,
}

/// What one emission of a world leaves.
struct Emitted {
    root: Object,
    targets: BTreeMap<NodeId, Target>,
    forms: BTreeMap<NodeId, Form>,
    imports: BTreeSet<&'static str>,
    ids: Ids,
    inline_covered: BTreeSet<NodeId>,
}

/// What every combination is emitted with, found from all of them so that
/// their forms agree.
struct Across {
    sticky: HashSet<NodeId>,
    strips: HashMap<NodeId, [bool; 4]>,
    plain_edges: HashSet<NodeId>,
    shares: HashSet<NodeId>,
    restacks: HashSet<NodeId>,
    /// The elements hidden in some combination (the keys of `shown`).
    hideable: HashSet<NodeId>,
    /// Elements a class or state may make a stacking context or not.
    contexts: HashSet<NodeId>,
}

impl Dynamic<'_, '_> {
    fn run(mut self) -> Emission {
        for element in &mut self.found.elements {
            normalize(&mut element.by_mask);
        }
        let sticky: HashSet<NodeId> = self
            .found
            .elements
            .iter()
            .filter(|e| is_sticky(&e.by_mask))
            .map(|e| e.node)
            .collect();
        let strips: HashMap<NodeId, [bool; 4]> = self
            .found
            .elements
            .iter()
            .filter_map(|e| border_strips(&e.by_mask).map(|s| (e.node, s)))
            .collect();
        if self.found.elements.iter().any(|e| {
            outline_changes(&e.by_mask)
                && e.by_mask
                    .iter()
                    .any(|s| super::decoration::is_visible(&s.outline))
        }) {
            self.diags.info(
                "css",
                None,
                "an outline that changes under a class or state is not drawn".to_owned(),
            );
        }
        let plain_edges: HashSet<NodeId> = self
            .found
            .elements
            .iter()
            .filter(|e| edges_change_form(&e.by_mask))
            .map(|e| e.node)
            .collect();
        let shares: HashSet<NodeId> = self
            .found
            .elements
            .iter()
            .filter(|e| e.by_mask.iter().any(|s| super::grid::is_share(&s.width)))
            .map(|e| e.node)
            .collect();
        let doc = self.cx.doc;
        let contexts: HashSet<NodeId> = self
            .found
            .elements
            .iter()
            .filter(|e| matches!(restacks(&e.by_mask), Restacks::Subtree))
            .map(|e| e.node)
            .collect();
        let restacks: HashSet<NodeId> = self
            .found
            .elements
            .iter()
            .flat_map(|e| match restacks(&e.by_mask) {
                Restacks::Subtree => doc.descendants(e.node).collect(),
                Restacks::Box => vec![e.node],
                Restacks::No => Vec::new(),
            })
            .collect();
        // The display an element hidden in some combinations has when shown.
        let shown: HashMap<NodeId, Display> = self
            .found
            .elements
            .iter()
            .filter_map(|e| {
                let none = e.by_mask.iter().any(|s| s.display == Display::None);
                let shown = e.by_mask.iter().find(|s| s.display != Display::None)?;
                (none && shown.display != Display::Inline).then_some((e.node, shown.display))
            })
            .collect();
        let across = Across {
            sticky,
            strips,
            plain_edges,
            shares,
            restacks,
            hideable: shown.keys().copied().collect(),
            contexts,
        };
        let (styles, collapsed) = self.world(&[], &shown);
        let Emitted {
            mut root,
            targets,
            forms,
            inline_covered,
            mut imports,
            mut ids,
        } = Self::emit_world(self.cx, &styles, &across, collapsed, self.diags);
        let mut markers = HashMap::new();
        marker_paths(&root, &mut Vec::new(), &mut markers);
        let mut carried = HashMap::new();
        carried_paths(&root, &mut Vec::new(), &mut carried);
        carried.retain(|i, _| !markers.contains_key(i));
        // A condition on an element without an item of its own (an inline
        // link in a paragraph) has nothing to bind; its combinations would
        // only change the form of the text around it. A class that may make
        // it a stacking context binds on a box it holds.
        let unmarked: BTreeSet<u16> = (0..self.conds.len())
            .filter(|&c| {
                let cond = &self.conds[c].cond;
                let at = node_of(cond).index();
                !markers.contains_key(&at)
                    && !(carried.contains_key(&at) && matches!(cond, Condition::Class { .. }))
            })
            .map(|c| u16::try_from(c).expect("conditions fit u16"))
            .collect();
        for &c in &unmarked {
            // The runtime styles a node's classes itself, by the page's rules,
            // and watches the pointer over its glyphs for `:hover` and `:active`.
            let drawn_by_runtime = match &self.conds[usize::from(c)].cond {
                Condition::Class { node, .. } => Some(node),
                Condition::State {
                    node,
                    state: PseudoState::Hover | PseudoState::Active,
                } => Some(node),
                _ => None,
            };
            if let Some(node) = drawn_by_runtime
                && self.cx.runtime_dom
                && inline_covered.contains(node)
            {
                continue;
            }
            no_item(self.cx.doc, &self.conds[usize::from(c)].cond, self.diags);
        }
        let worlds = self.worlds(&unmarked, &shown);
        let lattice = Lattice::of(&worlds);
        let nodes: HashMap<usize, NodeId> = self
            .cx
            .doc
            .descendants(self.cx.doc.root())
            .map(|n| (n.index(), n))
            .collect();
        let mut diffs = Diffs::default();
        for batch in self.batches(&worlds, &markers, &shown) {
            if batch.worlds.len() > 1 {
                let flipped: Vec<u16> = batch.flips.iter().copied().collect();
                let (styles, collapsed) = self.world(&flipped, &shown);
                // Only the document's world reports; the others repeat it.
                let mut scratch = Diagnostics::new(&self.diags.document);
                let emitted = Self::emit_world(self.cx, &styles, &across, collapsed, &mut scratch);
                let mut shared = Diffs::default();
                shared.diff(0, &root, &emitted.root, &mut Vec::new(), None, &nodes);
                drop(emitted.root);
                // A difference outside every region, or in the tree's shape,
                // is one no world alone was meant to have: emit them apart.
                let owned: Option<Vec<usize>> = shared
                    .changes
                    .values()
                    .map(|c| batch.world_of(c.owner, self.cx.doc))
                    .collect();
                if let Some(owned) = owned
                    && shared.unknown.is_empty()
                    && emitted.imports.is_subset(&imports)
                {
                    for ((key, change), w) in shared.changes.into_iter().zip(owned) {
                        let Change {
                            owner,
                            ty,
                            base,
                            worlds: mut there,
                        } = change;
                        let value = there.remove(&0).expect("the shared world's value");
                        diffs
                            .changes
                            .entry(key)
                            .or_insert_with(|| Change {
                                owner,
                                ty,
                                base,
                                worlds: BTreeMap::new(),
                            })
                            .worlds
                            .insert(w, value);
                    }
                    for (key, decl) in shared.decls {
                        diffs.decls.entry(key).or_insert(decl);
                    }
                    continue;
                }
            }
            for &w in &batch.worlds {
                let (styles, collapsed) = self.world(&worlds[w], &shown);
                let mut scratch = Diagnostics::new(&self.diags.document);
                let emitted = Self::emit_world(self.cx, &styles, &across, collapsed, &mut scratch);
                imports.extend(emitted.imports);
                diffs.diff(w, &root, &emitted.root, &mut Vec::new(), None, &nodes);
            }
        }
        for owner in diffs.reshaped.iter().filter(|_| self.cx.probe.is_none()) {
            let what = owner.map_or_else(|| "the page".to_owned(), |n| describe(self.cx.doc, n));
            self.diags.warning(
                "css",
                owner.and_then(|n| node_line(self.cx.doc, n)),
                format!(
                    "{what} changes its form under a class or state (dynamic-form); it keeps the document's"
                ),
            );
        }
        let mut sources = Sources {
            probe: self.cx.probe.is_some(),
            carried,
            ..Sources::default()
        };
        let mut bindings: BTreeMap<Path, Vec<(String, String, Option<Member>)>> = BTreeMap::new();
        let gate = self.cx.scripts.is_some();
        let mut gated = false;
        let mut changes = std::mem::take(&mut diffs.changes);
        // A declaration every world gives the same value needs no binding.
        changes.retain(|key, c| {
            !diffs.decls.contains_key(key) || c.worlds.values().any(|v| *v != c.base)
        });
        let index: HashMap<&[u16], usize> = worlds
            .iter()
            .enumerate()
            .map(|(w, set)| (set.as_slice(), w))
            .collect();
        for ((path, prop), change) in &changes {
            let Some(order) = self.dependencies(
                change,
                path,
                &diffs,
                &lattice,
                &markers,
                &mut sources,
                &mut root,
                &mut ids,
            ) else {
                continue;
            };
            let Some(binding) = self.binding(
                &order, path, prop, change, &diffs, &worlds, &index, &sources,
            ) else {
                continue;
            };
            let behavior = self.behavior(change, prop, gate);
            gated |= behavior.is_some();
            bindings
                .entry(path.clone())
                .or_default()
                .push((prop.clone(), binding, behavior));
        }
        for (path, props) in bindings {
            let Some(obj) = object_at(&mut root, &path) else {
                continue;
            };
            for (prop, binding, behavior) in props {
                // A readonly property takes no second assignment: a fade
                // the document declares has the binding for its value.
                let decl = obj.members.iter_mut().find_map(|m| match m {
                    Member::PropertyDecl { name, value, .. }
                        if *name == prop && FADE_PARTS.contains(&name.as_str()) =>
                    {
                        Some(value)
                    }
                    _ => None,
                });
                match decl {
                    Some(value) => *value = Some(Value::Expr(binding)),
                    None => {
                        obj.set(&prop, Value::Expr(binding));
                    }
                }
                if let Some(b) = behavior {
                    obj.members.push(b);
                }
            }
        }
        for ((path, name), decl) in std::mem::take(&mut diffs.decls) {
            let Some(obj) = object_at(&mut root, &path) else {
                continue;
            };
            if obj
                .members
                .iter()
                .any(|m| matches!(m, Member::PropertyDecl { name: n, .. } if *n == name))
            {
                continue;
            }
            let mut decl = decl;
            // The binding that picks each world's value is the declaration's.
            if let Some(at) = obj
                .members
                .iter()
                .position(|m| matches!(m, Member::Property { name: n, .. } if *n == name))
                && let Member::Property { value: picked, .. } = obj.members.remove(at)
                && let Member::PropertyDecl { value, .. } = &mut decl
            {
                *value = Some(picked);
            }
            obj.members.push(decl);
        }
        let locals = std::mem::take(&mut sources.locals);
        let qt_takes_focus =
            !(self.cx.runtime_dom && self.cx.scripts.is_some_and(|s| s.analysis.dispatch_by_path));
        sources.apply(
            &mut root,
            self.cx.doc,
            self.cx.styles,
            self.diags,
            qt_takes_focus,
        );
        let mut probe = ProbeOut::default();
        if self.cx.probe.is_some() {
            probe = ProbeOut {
                conditions: self
                    .conds
                    .iter()
                    .map(|c| (c.cond.clone(), c.initial))
                    .collect(),
                locals,
                reshaped: diffs.reshaped.iter().flatten().copied().collect(),
            };
        } else {
            strip_markers(&mut root);
        }
        Emission {
            root,
            targets,
            forms,
            imports,
            gated: gated && gate,
            probe,
            inline_covered,
        }
    }

    /// The styles where `flipped` differ from the document, and the elements
    /// hidden there.
    fn world(
        &self,
        flipped: &[u16],
        shown: &HashMap<NodeId, Display>,
    ) -> (StyleMap, HashSet<NodeId>) {
        debug_assert!(flipped.is_sorted());
        let mut collapsed = HashSet::new();
        let overrides: Vec<(NodeId, ComputedStyle)> = self
            .found
            .elements
            .iter()
            .map(|e| {
                let (style, hidden) = self.style_in(e, flipped, shown);
                if hidden {
                    collapsed.insert(e.node);
                }
                (e.node, style)
            })
            .collect();
        (self.cx.styles.with_styles(overrides), collapsed)
    }

    /// `e`'s style where `flipped` differ from the document, and whether
    /// it is hidden there.
    fn style_in(
        &self,
        e: &ElementConditional,
        flipped: &[u16],
        shown: &HashMap<NodeId, Display>,
    ) -> (ComputedStyle, bool) {
        let mask = e
            .depends_on
            .iter()
            .enumerate()
            .filter(|&(_, c)| self.holds(*c, flipped))
            .fold(0usize, |m, (i, _)| m | 1 << i);
        let mut style = (*e.by_mask[mask]).clone();
        // A drawn outline is another object: one that comes and goes
        // would make the worlds differ in form, and every other state
        // binding of the page's tree would go with it.
        if outline_changes(&e.by_mask) {
            style.outline = Default::default();
            style.outline_offset = Default::default();
        }
        let mut hidden = false;
        if style.display == Display::None
            && let Some(display) = shown.get(&e.node)
        {
            style.display = *display;
            hidden = true;
        }
        (style, hidden)
    }

    /// The worlds after the document's, in batches that share an emission.
    fn batches(
        &self,
        worlds: &[Vec<u16>],
        markers: &HashMap<usize, Path>,
        shown: &HashMap<NodeId, Display>,
    ) -> Vec<Batch> {
        let doc = self.cx.doc;
        let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); self.conds.len()];
        for (i, e) in self.found.elements.iter().enumerate() {
            for &c in &e.depends_on {
                dependents[usize::from(c)].push(i);
            }
        }
        let alone = one_world_at_a_time();
        let mut batches: Vec<Batch> = Vec::new();
        for (w, flipped) in worlds.iter().enumerate().skip(1) {
            let region = (!alone)
                .then(|| self.region(flipped, &dependents, markers, shown))
                .flatten();
            let Some(region) = region else {
                batches.push(Batch {
                    worlds: vec![w],
                    ..Batch::default()
                });
                continue;
            };
            match batches.iter_mut().find(|b| b.admits(flipped, &region, doc)) {
                Some(batch) => batch.add(w, flipped, region, doc),
                None => {
                    let mut batch = Batch {
                        shared: true,
                        ..Batch::default()
                    };
                    batch.add(w, flipped, region, doc);
                    batches.push(batch);
                }
            }
        }
        batches
    }

    /// What `flipped` restyles, when that is paint under marked elements.
    fn region(
        &self,
        flipped: &[u16],
        dependents: &[Vec<usize>],
        markers: &HashMap<usize, Path>,
        shown: &HashMap<NodeId, Display>,
    ) -> Option<Region> {
        debug_assert!(flipped.is_sorted());
        let doc = self.cx.doc;
        let restyled: BTreeSet<usize> = flipped
            .iter()
            .flat_map(|&c| dependents[usize::from(c)].iter().copied())
            .collect();
        let mut region = Region {
            reads: flipped.iter().copied().collect(),
            roots: BTreeSet::new(),
        };
        for i in restyled {
            let e = &self.found.elements[i];
            region.reads.extend(&e.depends_on);
            let (there, hidden_there) = self.style_in(e, flipped, shown);
            let (here, hidden_here) = self.style_in(e, &[], shown);
            // Showing or hiding an element moves what follows it.
            if hidden_there != hidden_here {
                return None;
            }
            if there == here {
                continue;
            }
            if !repaints_only(&here, &there, classify(doc, e.node).is_some()) {
                return None;
            }
            // A collapsed table draws half of each cell's border in its
            // neighbour, and its own edges in the edge cells: the table is
            // what such a cell repaints.
            let from = if here.border_collapse == BorderCollapse::Collapse {
                std::iter::once(e.node)
                    .chain(doc.ancestors(e.node))
                    .find(|&n| {
                        self.cx.styles.style(n).is_some_and(|s| {
                            matches!(s.display, Display::Table | Display::InlineTable)
                        })
                    })
                    .unwrap_or(e.node)
            } else {
                e.node
            };
            let root = std::iter::once(from)
                .chain(doc.ancestors(from))
                .find(|n| markers.contains_key(&n.index()))?;
            region.roots.insert(root);
        }
        Some(region)
    }

    /// Whether `c` holds where `flipped` (sorted, as every world and batch
    /// is) differ from the document.
    fn holds(&self, c: u16, flipped: &[u16]) -> bool {
        self.conds[usize::from(c)].initial ^ flipped.binary_search(&c).is_ok()
    }

    /// Every combination of flipped conditions some element depends on,
    /// the document's (none flipped) first, then by how many flip; at most
    /// [`MAX_WORLDS`] of them.
    ///
    /// Hideable elements that number or count make groups as well: a
    /// sibling's marker or `counter()` depends on how many of them show at
    /// once, which no single element's own combinations cover. Each
    /// numbered list is a group, and the page's counters one more. A group
    /// is added only when all its worlds fit beside the elements' own, the
    /// one that adds the fewest new worlds first.
    fn worlds(
        &mut self,
        excluded: &BTreeSet<u16>,
        shown: &HashMap<NodeId, Display>,
    ) -> Vec<Vec<u16>> {
        let counts = |s: &ComputedStyle| {
            !s.counter_reset.is_empty()
                || !s.counter_increment.is_empty()
                || !s.counter_set.is_empty()
        };
        let numbered = |s: &ComputedStyle| {
            s.display == Display::ListItem
                && !matches!(
                    s.list_style_type,
                    ListStyleType::Disc
                        | ListStyleType::Circle
                        | ListStyleType::Square
                        | ListStyleType::DisclosureClosed
                        | ListStyleType::DisclosureOpen
                        | ListStyleType::None
                )
        };
        let by_node: HashMap<NodeId, &[Box<ComputedStyle>]> = self
            .found
            .elements
            .iter()
            .map(|e| (e.node, e.by_mask.as_slice()))
            .collect();
        let doc = self.cx.doc;
        let styles = self.cx.styles;
        // A list item's number counts only its siblings, so each list is a
        // group of its own, and only when its markers show numbers. A
        // counter is page-wide: one group, which takes in the blocks that
        // hide a counting element with themselves too. Each group keeps its
        // list, so a warning about it points there.
        let mut groups: BTreeMap<Option<usize>, (Option<NodeId>, BTreeSet<u16>)> = BTreeMap::new();
        for e in &self.found.elements {
            let Some(&display) = shown.get(&e.node) else {
                continue;
            };
            let deps = e
                .depends_on
                .iter()
                .copied()
                .filter(|c| !excluded.contains(c));
            if doc.descendants(e.node).any(|d| {
                styles.computed(d).is_some_and(|s| counts(&s.style))
                    || by_node.get(&d).is_some_and(|m| m.iter().any(|s| counts(s)))
            }) {
                groups.entry(None).or_default().1.extend(deps.clone());
            }
            if display == Display::ListItem
                && let Some(list) = doc.parent_element(e.node)
                && (e.by_mask.iter().any(|s| numbered(s))
                    || doc
                        .children(list)
                        .any(|c| styles.computed(c).is_some_and(|s| numbered(&s.style))))
            {
                groups
                    .entry(Some(list.index()))
                    .or_insert_with(|| (Some(list), BTreeSet::new()))
                    .1
                    .extend(deps);
            }
        }
        fn subsets(deps: &[u16]) -> impl Iterator<Item = (usize, Vec<u16>)> + '_ {
            (0..1usize << deps.len()).map(move |mask| {
                let mut w: Vec<u16> = deps
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| mask & 1 << i != 0)
                    .map(|(_, c)| *c)
                    .collect();
                w.sort_unstable();
                (w.len(), w)
            })
        }
        // A box whose level a condition changes lifts its block by what the
        // stacking contexts around it allow, which other conditions change:
        // each combination of the two is a world of its own.
        let contexts: HashMap<NodeId, &[u16]> = self
            .found
            .elements
            .iter()
            .filter(|e| matches!(restacks(&e.by_mask), Restacks::Subtree))
            .map(|e| (e.node, e.depends_on.as_slice()))
            .collect();
        let mut each: BTreeSet<Vec<u16>> = BTreeSet::new();
        for e in &self.found.elements {
            let mut deps: Vec<u16> = e.depends_on.clone();
            if !contexts.is_empty() && changes_level(&e.by_mask) {
                for a in doc.ancestors(e.node) {
                    deps.extend(contexts.get(&a).copied().unwrap_or_default());
                }
            }
            deps.retain(|c| !excluded.contains(c));
            deps.sort_unstable();
            deps.dedup();
            each.insert(deps);
        }
        // Each element's own worlds, as on a page with no groups: a group
        // never takes their place.
        let (worlds, more) = fewest_flips(&each, MAX_WORLDS);
        let mut set: BTreeSet<(usize, Vec<u16>)> =
            worlds.into_iter().map(|w| (w.len(), w)).collect();
        if more {
            self.diags.warning(
                "css",
                None,
                format!(
                    "classes and states combine in more than {MAX_WORLDS} ways; \
                     only {MAX_WORLDS} are converted"
                ),
            );
            // The cut takes combinations first, but past one world each it
            // takes classes and states whole, which the warning above hides.
            let eligible: BTreeSet<u16> = each.iter().flatten().copied().collect();
            let left_out = eligible
                .iter()
                .filter(|&&c| !set.contains(&(1, vec![c])))
                .count();
            if left_out > 0 {
                self.diags.warning(
                    "css",
                    None,
                    format!(
                        "{left_out} of {} classes and states left out even on their own: \
                         only {} fit beside the document",
                        eligible.len(),
                        MAX_WORLDS - 1
                    ),
                );
            }
        }
        // A group goes in whole or not at all: a part of its worlds would
        // number some combinations and not others. Each step takes the
        // group that adds the fewest worlds not yet in the set and still
        // fits, so a large group the elements' own worlds mostly cover
        // goes before smaller ones that cost more; ties keep page order.
        type Group = (Option<NodeId>, Vec<u16>);
        let (groups, too_large): (Vec<Group>, Vec<Group>) = groups
            .into_values()
            .filter(|(_, g)| g.len() > 1)
            .map(|(line, g)| (line, g.into_iter().collect()))
            // 2^10 is past MAX_WORLDS on its own.
            .partition(|g: &Group| g.1.len() <= 9);
        let mut left_out = too_large;
        // A world's flipped conditions, keyed by how many there are.
        type World = (usize, Vec<u16>);
        let fresh = |set: &BTreeSet<World>, g: &[u16]| -> Vec<World> {
            subsets(g).filter(|w| !set.contains(w)).collect()
        };
        // Page order, each group with the worlds it would add.
        let mut pending: Vec<(Group, Vec<World>)> = groups
            .into_iter()
            .map(|g| {
                let new = fresh(&set, &g.1);
                (g, new)
            })
            .collect();
        while let Some(i) = pending
            .iter()
            .enumerate()
            .filter(|(_, (_, new))| set.len() + new.len() <= MAX_WORLDS)
            .min_by_key(|(i, (_, new))| (new.len(), *i))
            .map(|(i, _)| i)
        {
            let ((_, added), new) = pending.remove(i);
            set.extend(new);
            // Only a group that shares a condition gains worlds from it.
            for ((_, g), new) in &mut pending {
                if g.iter().any(|c| added.binary_search(c).is_ok()) {
                    *new = fresh(&set, g);
                }
            }
        }
        left_out.extend(pending.into_iter().map(|(g, _)| g));
        // One warning per group, at its list. Groups of one size would
        // otherwise read the same and count as one, so a list that shares
        // its line also says which one it is.
        let lists: Vec<NodeId> = left_out.iter().filter_map(|(list, _)| *list).collect();
        let mut places = which_on_line(doc, &lists);
        for (list, group) in left_out {
            let line = list.and_then(|l| crate::boxes::node_line(doc, l));
            let which = list.and_then(|l| places.remove(&l)).unwrap_or_default();
            self.diags.warning(
                "css",
                line,
                format!(
                    "{} classes and states show or hide numbered elements{which}; a marker or counter is right only while one of them differs from the document",
                    group.len()
                ),
            );
        }
        set.into_iter().take(MAX_WORLDS).map(|(_, w)| w).collect()
    }

    fn emit_world(
        cx: &Inputs<'_>,
        styles: &StyleMap,
        across: &Across,
        collapsed: HashSet<NodeId>,
        diags: &mut Diagnostics,
    ) -> Emitted {
        #[cfg(test)]
        PAGE_EMISSIONS.with(|c| c.set(c.get() + 1));
        let tree = box_tree(cx, styles, Some(&collapsed), diags);
        let body = cx.doc.body().and_then(|b| styles.style(b));
        let mut emitter = Emitter::new(cx.doc, styles, cx.options, diags, cx.wanted);
        emitter.images = cx.images.clone();
        emitter.background_images = cx.background_images.clone();
        emitter.unserved_backgrounds = cx.unserved_backgrounds.clone();
        emitter.media = cx.media.clone();
        emitter.runtime_dom = cx.runtime_dom;
        // As in `plain`: a `<details>` alone is no script.
        emitter.scripted = cx.scripts.is_some_and(|s| !s.inputs.is_empty());
        if let Some(scripts) = cx.scripts {
            emitter.open_elements = scripts.analysis.open_elements;
            emitter.hides_items = scripts.analysis.touches_inline_style;
            emitter.writes_z_index = scripts.analysis.writes_z_index;
            emitter.script_hides = scripts.display_writes();
            emitter.rules_hide.clone_from(&scripts.rules_hide);
            emitter.sheet_vars.clone_from(&scripts.sheet_vars);
            emitter.gains.clone_from(&scripts.gains.nodes);
            emitter.live_tables.clone_from(&scripts.live_tables);
            emitter.gains_any_empty = scripts.gains.any_empty;
            // A row's `style` counts toward what its cells paint later.
            emitter.cascade_rules = scripts.analysis.static_tables;
        }
        emitter.by_path = cx.scripts.is_some_and(|s| s.analysis.dispatch_by_path);
        emitter.tap_heard = cx.scripts.map(|s| s.tap_heard(cx.doc)).unwrap_or_default();
        emitter.script_attrs = cx
            .scripts
            .is_some_and(|s| s.analysis.reads_attributes || s.analysis.needs_cascade());
        emitter.markers = true;
        if let Some(probe) = cx.probe {
            emitter.no_carry = true;
            emitter.inline_items = probe.inline_items.clone();
            emitter.made_tables.clone_from(&probe.nodes);
        }
        for id in cx.probe.iter().flat_map(|p| &p.reserved) {
            emitter.ids.reserve(id);
        }
        emitter.sticky = across.sticky.clone();
        emitter.strips = across.strips.clone();
        emitter.plain_edges = across.plain_edges.clone();
        emitter.shares = across.shares.clone();
        emitter.restacks = across.restacks.clone();
        emitter.hideable = across.hideable.clone();
        emitter.restack_contexts = across.contexts.clone();
        emitter.collapsed = collapsed.clone();
        let root = match cx.component {
            Some(root) => emitter.component(tree.as_ref(), root),
            None => emitter.document(tree.as_ref(), body),
        };
        cx.svgs.borrow_mut().append(&mut emitter.svgs);
        let emitted = Emitted {
            root,
            targets: std::mem::take(&mut emitter.targets),
            forms: std::mem::take(&mut emitter.forms),
            imports: std::mem::take(&mut emitter.imports),
            ids: std::mem::take(&mut emitter.ids),
            inline_covered: std::mem::take(&mut emitter.inline_covered),
        };
        drop(emitter);
        drop(tree);
        emitted
    }

    /// The conditions `change` depends on, ordered for the ternary: the
    /// owner's, then its ancestors' nearest first, then the rest.
    #[allow(clippy::too_many_arguments)]
    fn dependencies(
        &mut self,
        change: &Change,
        path: &Path,
        diffs: &Diffs,
        lattice: &Lattice,
        markers: &HashMap<usize, Path>,
        sources: &mut Sources,
        root: &mut Object,
        ids: &mut Ids,
    ) -> Option<Vec<u16>> {
        // A condition matters when flipping it alone changes the value
        // somewhere; being flipped together with one that does is not
        // enough (`.a.on + .b` makes `b` depend on `a`, not on `b`'s
        // next sibling).
        let value = |w: usize| {
            (w == 0 || diffs.known(path, w)).then(|| change.worlds.get(&w).unwrap_or(&change.base))
        };
        let mut deps = BTreeSet::new();
        // Two worlds where the value is not set apart both have the
        // document's, so only a pair with one of those can differ.
        for &w in change.worlds.keys() {
            let above = lattice.up[w].iter().map(|&(c, o)| (w, c, o));
            let below = lattice.down[w].iter().map(|&(c, l)| (l, c, w));
            for (lower, c, upper) in above.chain(below) {
                if deps.contains(&c) {
                    continue;
                }
                if let Some(here) = value(lower)
                    && value(upper).is_some_and(|there| there != here)
                {
                    deps.insert(c);
                }
            }
        }
        let mut usable = Vec::new();
        for c in deps {
            if sources.source(self, c, markers, root, ids).is_some() {
                usable.push(c);
            }
        }
        if usable.is_empty() {
            return None;
        }
        let doc = self.cx.doc;
        let rank = |c: &u16| -> usize {
            let node = node_of(&self.conds[usize::from(*c)].cond);
            let Some(owner) = change.owner else {
                return usize::MAX;
            };
            let mut at = Some(owner);
            let mut depth = 0;
            while let Some(n) = at {
                if n == node {
                    return depth;
                }
                depth += 1;
                at = doc.parent(n);
            }
            usize::MAX
        };
        usable.sort_by_key(|c| (rank(c), *c));
        Some(usable)
    }

    #[allow(clippy::too_many_arguments)]
    fn binding(
        &mut self,
        order: &[u16],
        path: &Path,
        prop: &str,
        change: &Change,
        diffs: &Diffs,
        worlds: &[Vec<u16>],
        index: &HashMap<&[u16], usize>,
        sources: &Sources,
    ) -> Option<String> {
        let line = change.owner.and_then(|n| node_line(self.cx.doc, n));
        let mut missing = false;
        let mut text = |v: Option<Value>| -> Option<String> {
            let v = match v {
                Some(v) => v,
                None => {
                    let d = default_value(&change.ty, prop);
                    if d.is_none() {
                        missing = true;
                    }
                    d?
                }
            };
            literal(&v)
        };
        // The value where exactly `flipped` (sorted) differ from the document.
        let value = |flipped: &[u16]| -> Option<Value> {
            // A world that agrees on `order`, with the fewest others flipped:
            // exactly `flipped`, when that is a world, as no other has fewer.
            if let Some(&w) = index.get(flipped)
                && (w == 0 || diffs.known(path, w))
            {
                return change.worlds.get(&w).unwrap_or(&change.base).clone();
            }
            let agreeing = worlds
                .iter()
                .enumerate()
                .filter(|(w, set)| {
                    (*w == 0 || diffs.known(path, *w))
                        && order.iter().all(|c| set.contains(c) == flipped.contains(c))
                })
                .min_by_key(|(_, set)| set.len())
                .map(|(w, _)| w);
            if let Some(w) = agreeing {
                return change.worlds.get(&w).unwrap_or(&change.base).clone();
            }
            let best = worlds
                .iter()
                .enumerate()
                .filter(|(w, set)| {
                    set.iter().all(|c| flipped.contains(c)) && (*w == 0 || diffs.known(path, *w))
                })
                .max_by_key(|(_, set)| set.len())
                .map_or(0, |(w, _)| w);
            if best == 0 {
                change.base.clone()
            } else {
                match change.worlds.get(&best) {
                    Some(v) => v.clone(),
                    None => change.base.clone(),
                }
            }
        };
        let mut leaves: HashMap<Vec<u16>, Option<String>> = HashMap::new();
        for mask in 0..1usize << order.len() {
            let mut flipped: Vec<u16> = order
                .iter()
                .enumerate()
                .filter(|(i, c)| (mask & 1 << i != 0) != self.conds[usize::from(**c)].initial)
                .map(|(_, c)| *c)
                .collect();
            flipped.sort_unstable();
            let t = text(value(&flipped));
            leaves.insert(holds_key(order, mask), t);
        }
        if missing || leaves.values().any(Option::is_none) {
            let what = change
                .owner
                .map_or_else(|| "an element".to_owned(), |n| describe(self.cx.doc, n));
            self.diags.info(
                "css",
                line,
                format!("`{prop}` of {what} changes under a class or state but has no QML form here; it keeps the document's value"),
            );
            return None;
        }
        let leaves: HashMap<Vec<u16>, String> = leaves
            .into_iter()
            .map(|(k, v)| (k, v.expect("checked")))
            .collect();
        Some(expand(order, 0, 0, &leaves, sources))
    }

    /// A `Behavior` for `prop` when its owner's style transitions it.
    fn behavior(&self, change: &Change, prop: &str, gate: bool) -> Option<Member> {
        if !self.cx.options.animations {
            return None;
        }
        let owner = change.owner?;
        let longhands = css_of(&change.ty, prop)?;
        let kind = change
            .worlds
            .values()
            .flatten()
            .chain(change.base.as_ref())
            .next()?;
        let animation = match kind {
            Value::Color(_) => "ColorAnimation",
            Value::Number(_) => "NumberAnimation",
            _ => return None,
        };
        let styles: Vec<&ComputedStyle> = match self.found.elements.iter().find(|e| e.node == owner)
        {
            Some(e) => e.by_mask.iter().map(|s| &**s).collect(),
            None => self.cx.styles.style(owner).into_iter().collect(),
        };
        let transition = styles.iter().find_map(|s| {
            s.transitions.iter().rev().find(|t| {
                t.property == "all"
                    || longhands.contains(&t.property.as_str())
                    || longhands
                        .iter()
                        .any(|l| l.starts_with(&format!("{}-", t.property)))
            })
        })?;
        if transition.duration_ms <= 0.0 {
            return None;
        }
        let duration = fmt_number(f64::from(transition.duration_ms.round()));
        let mut anim = Object::new(animation);
        anim.set(
            "duration",
            if gate {
                // The document's classes are set by the page's init, which
                // must not animate.
                Value::expr(format!("{ROOT_ID}.eldurAnimate ? {duration} : 0"))
            } else {
                Value::Number(f64::from(transition.duration_ms.round()))
            },
        );
        super::keyframes::set_easing(&mut anim, transition.easing, false);
        // A negative delay would start part way through, which QML cannot.
        if transition.delay_ms > 0.0 {
            let delay = fmt_number(f64::from(transition.delay_ms.round()));
            let mut pause = Object::new("PauseAnimation");
            pause.set(
                "duration",
                if gate {
                    Value::expr(format!("{ROOT_ID}.eldurAnimate ? {delay} : 0"))
                } else {
                    Value::Number(f64::from(transition.delay_ms.round()))
                },
            );
            let mut seq = Object::new("SequentialAnimation");
            seq.push_child(pause);
            seq.push_child(anim);
            anim = seq;
        }
        Some(Member::Behavior {
            property: prop.to_owned(),
            animation: anim,
        })
    }
}

/// The worlds one flipped condition apart.
struct Lattice {
    /// For each world, the conditions that flipped too make another world,
    /// and that world.
    up: Vec<Vec<(u16, usize)>>,
    /// For each world, the conditions it flips whose unflipping makes
    /// another world, and that world.
    down: Vec<Vec<(u16, usize)>>,
}

impl Lattice {
    fn of(worlds: &[Vec<u16>]) -> Self {
        let index: HashMap<&[u16], usize> = worlds
            .iter()
            .enumerate()
            .map(|(i, w)| (w.as_slice(), i))
            .collect();
        let mut up = vec![Vec::new(); worlds.len()];
        let mut down = vec![Vec::new(); worlds.len()];
        for (upper, set) in worlds.iter().enumerate() {
            for (at, &c) in set.iter().enumerate() {
                let mut without = set.clone();
                without.remove(at);
                if let Some(&lower) = index.get(without.as_slice()) {
                    up[lower].push((c, upper));
                    down[upper].push((c, lower));
                }
            }
        }
        Lattice { up, down }
    }
}

/// The key of a leaf: whether each condition of `order` holds.
fn holds_key(order: &[u16], mask: usize) -> Vec<u16> {
    order
        .iter()
        .enumerate()
        .filter(|(i, _)| mask & 1 << i != 0)
        .map(|(_, c)| *c)
        .collect()
}

/// Shannon expansion over `order[at..]`, `mask` holding the choices so far.
fn expand(
    order: &[u16],
    at: usize,
    mask: usize,
    leaves: &HashMap<Vec<u16>, String>,
    sources: &Sources,
) -> String {
    if at == order.len() {
        return leaves[&holds_key(order, mask)].clone();
    }
    let yes = expand(order, at + 1, mask | 1 << at, leaves, sources);
    let no = expand(order, at + 1, mask, leaves, sources);
    if yes == no {
        return yes;
    }
    let cond = sources.expr(order[at]);
    match (yes.as_str(), no.as_str()) {
        ("true", "false") => cond.to_owned(),
        ("false", "true") => negate(cond),
        _ => format!("{cond} ? {} : {}", group(&yes), group(&no)),
    }
}

fn negate(cond: &str) -> String {
    if cond.contains(' ') {
        return format!("!({cond})");
    }
    cond.strip_prefix('!')
        .map_or_else(|| format!("!{cond}"), str::to_owned)
}

fn group(e: &str) -> String {
    if e.contains(" ? ") {
        format!("({e})")
    } else {
        e.to_owned()
    }
}

/// `v` as a JavaScript expression.
fn literal(v: &Value) -> Option<String> {
    Some(match v {
        Value::Expr(e) => {
            let name = |s: &str| {
                s.chars()
                    .all(|c| c.is_alphanumeric() || c == '.' || c == '_')
            };
            // A name, or a call such as `Qt.vector2d(0, 2)`, binds tighter
            // than `?:`.
            let call = e.split_once('(').is_some_and(|(f, rest)| {
                name(f)
                    && rest
                        .strip_suffix(')')
                        .is_some_and(|a| !a.contains(['(', ')']))
            });
            if name(e) || call {
                e.clone()
            } else {
                format!("({e})")
            }
        }
        Value::String(s) => eldur_qml::quote_string(s),
        Value::Number(n) => fmt_number(*n),
        Value::Bool(b) => b.to_string(),
        Value::Color(c) => eldur_qml::quote_string(&c.to_qml_string()),
        Value::List(_) | Value::Object(_) | Value::Block(_) => return None,
    })
}

/// A QML property's value when it is not set, where the emitter leaves it
/// out at its default.
fn default_value(ty: &str, prop: &str) -> Option<Value> {
    let n = |v: f64| Some(Value::Number(v));
    match prop {
        "opacity" | "xScale" | "yScale" | "scale" => n(1.0),
        "visible" | "enabled" => Some(Value::Bool(true)),
        "clip" | "font.bold" | "font.italic" | "font.underline" | "font.strikeout" => {
            Some(Value::Bool(false))
        }
        "color" if ty == "Text" => Some(Value::Color(eldur_qml::Color::BLACK)),
        "color" if ty == "Rectangle" => Some(Value::Color(eldur_qml::Color::WHITE)),
        "border.color" => Some(Value::Color(eldur_qml::Color::BLACK)),
        "border.width" | "radius" | "spread" | "x" | "y" | "z" | "angle" | "rotation"
        | "font.letterSpacing" | "font.wordSpacing" | "topLeftRadius" | "topRightRadius"
        | "bottomLeftRadius" | "bottomRightRadius" => n(0.0),
        "font.weight" => n(400.0),
        "horizontalAlignment" => Some(Value::expr("Text.AlignLeft")),
        "offset" if ty == "RectangularShadow" => Some(Value::expr("Qt.vector2d(0, 0)")),
        p if p.starts_with("anchors.") && p.ends_with("Margin") => n(0.0),
        p if p.starts_with("Layout.") && p.ends_with("Margin") => n(0.0),
        "Layout.maximumWidth" | "Layout.maximumHeight" => {
            Some(Value::expr("Number.POSITIVE_INFINITY"))
        }
        // No custom properties of its own (`metadata::declare_vars`).
        "eldurVars" => Some(Value::expr("({})")),
        _ => None,
    }
}

/// What `fade_atomic` declares on a box in an inline element with an opacity:
/// unlike other declarations these differ between worlds, both ways.
const FADE_PARTS: [&str; 2] = ["eldurInlineFade", "eldurOwnOpacity"];

/// `obj`'s declaration of `name`, with its value.
fn declared<'o>(obj: &'o Object, name: &str) -> Option<(&'o Value, &'o Member)> {
    obj.members.iter().find_map(|m| match m {
        Member::PropertyDecl {
            name: n,
            value: Some(value),
            ..
        } if n == name => Some((value, m)),
        _ => None,
    })
}

/// The value of one of [`FADE_PARTS`] in the world `obj` was emitted for.
/// Where it isn't declared the fade is 1, and the box's own opacity is what
/// its opacity is with the fade taken out.
fn fade_part(obj: &Object, name: &str) -> Option<Value> {
    if let Some((value, _)) = declared(obj, name) {
        return Some(value.clone());
    }
    if name == FADE_PARTS[0] {
        return Some(Value::Number(1.0));
    }
    let number = |value: Option<&Value>| match value {
        None => Some(1.0),
        Some(Value::Number(n)) => Some(*n),
        Some(_) => None,
    };
    let opacity = number(obj.get("opacity"))?;
    let fade = number(declared(obj, FADE_PARTS[0]).map(|(v, _)| v))?;
    (fade > 0.0).then(|| Value::Number((opacity / fade * 1e6).round() / 1e6))
}

/// The CSS longhands a QML property of an object of type `ty` shows, for
/// matching `transition-property`.
fn css_of(ty: &str, prop: &str) -> Option<&'static [&'static str]> {
    Some(match (ty, prop) {
        (_, "opacity") => &["opacity"],
        ("Text", "color") => &["color"],
        ("Rectangle", "color") => &["background-color"],
        ("RectangularShadow", "color" | "blur" | "spread") => &["box-shadow"],
        (_, "border.color") => &["border-top-color", "border-color"],
        (_, "border.width") => &["border-top-width", "border-width"],
        (
            _,
            "radius" | "topLeftRadius" | "topRightRadius" | "bottomLeftRadius"
            | "bottomRightRadius",
        ) => &["border-top-left-radius", "border-radius"],
        ("Translate", "x" | "y") | ("Scale", "xScale" | "yScale") | ("Rotation", "angle") => {
            &["transform"]
        }
        _ => return None,
    })
}

/// Pads `transform` and `box-shadow` lists to one shape across `styles`, so
/// each combination emits the same objects.
fn normalize(styles: &mut [Box<ComputedStyle>]) {
    if let Some(template) = styles
        .iter()
        .map(|s| s.transform.clone())
        .max_by_key(Vec::len)
        .filter(|t| !t.is_empty())
    {
        let identity: Vec<TransformFn> = template.iter().map(identity_of).collect();
        for s in styles.iter_mut() {
            if s.transform.is_empty() {
                s.transform = identity.clone();
            }
        }
    }
    let outer = |s: &ComputedStyle| s.box_shadow.iter().filter(|s| !s.inset).count();
    let most = styles.iter().map(|s| outer(s)).max().unwrap_or(0);
    for s in styles.iter_mut() {
        for _ in outer(s)..most {
            s.box_shadow.push(Shadow {
                offset_x: 0.0,
                offset_y: 0.0,
                blur: 0.0,
                spread: 0.0,
                color: Rgba::TRANSPARENT,
                inset: false,
            });
        }
    }
}

fn identity_of(f: &TransformFn) -> TransformFn {
    match f {
        TransformFn::Translate(..) | TransformFn::TranslateCalc(..) => {
            TransformFn::Translate(LengthPercentage::ZERO, LengthPercentage::ZERO)
        }
        TransformFn::Scale(..) => TransformFn::Scale(1.0, 1.0),
        TransformFn::Rotate(_) => TransformFn::Rotate(0.0),
        TransformFn::Skew(..) => TransformFn::Skew(0.0, 0.0),
        TransformFn::Matrix(_) => TransformFn::Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
        TransformFn::Unsupported(t) => TransformFn::Unsupported(t.clone()),
    }
}

/// A drawn border or an outline is an object of its own, and states change the
/// values of the objects a box has in all of them. When they disagree on either,
/// the box keeps the plain border every combination can express.
fn outline_changes(styles: &[Box<ComputedStyle>]) -> bool {
    styles
        .iter()
        .any(|s| s.outline != styles[0].outline || s.outline_offset != styles[0].outline_offset)
}

fn edges_change_form(styles: &[Box<ComputedStyle>]) -> bool {
    styles
        .iter()
        .any(|s| super::decoration::needs_drawn_border(s))
        && styles
            .iter()
            .any(|s| s.border != styles[0].border || s.border_radius != styles[0].border_radius)
}

/// The sides to draw as strips in every combination, when the
/// combinations disagree on how the borders are drawn (one uniform
/// `border`, or strips on the visible sides).
fn border_strips(styles: &[Box<ComputedStyle>]) -> Option<[bool; 4]> {
    let form = |s: &ComputedStyle| {
        let b = &s.border;
        let sides = [&b.top, &b.right, &b.bottom, &b.left];
        let visible = sides.map(super::decoration::is_visible);
        let uniform = visible[0] && sides.iter().all(|side| **side == *sides[0]);
        (uniform, visible)
    };
    let first = form(&styles[0]);
    if styles.iter().all(|s| form(s) == first) {
        return None;
    }
    let mut union = [false; 4];
    for s in styles {
        for (u, v) in union.iter_mut().zip(form(s).1) {
            *u |= v;
        }
    }
    Some(union)
}

/// Which boxes a class or state would make rise out of their block in
/// one combination and not in another, which a single shape can't hold.
enum Restacks {
    No,
    /// The box rises in some combinations (`rises_in_flow`), and in the
    /// others not.
    Box,
    /// And the boxes in it: it is a stacking context in some combinations
    /// and not in others, which decides whether what it holds may rise past
    /// it, or it is out of flow in some, or it has no box in some, and a
    /// hidden box's kids rise in no combination.
    Subtree,
}

/// The first `max` subsets of any of `each` (each sorted), by size and then
/// in order, and whether there are more. Subsets are made in that order, so
/// the work stops with the last one kept rather than after all `2^n`.
pub(super) fn fewest_flips(each: &BTreeSet<Vec<u16>>, max: usize) -> (Vec<Vec<u16>>, bool) {
    let mut kept: BTreeSet<(usize, Vec<u16>)> = BTreeSet::from([(0, Vec::new())]);
    let most = each.iter().map(Vec::len).max().unwrap_or(0);
    for size in 1..=most {
        for deps in each.iter().filter(|d| d.len() >= size) {
            let mut pick: Vec<usize> = (0..size).collect();
            loop {
                let w = (size, pick.iter().map(|&i| deps[i]).collect::<Vec<u16>>());
                // The rest of this size are later still.
                if kept.len() > max && kept.last().is_some_and(|last| w >= *last) {
                    break;
                }
                kept.insert(w);
                if kept.len() > max + 1 {
                    kept.pop_last();
                }
                if !next_pick(&mut pick, deps.len()) {
                    break;
                }
            }
        }
        // Every larger subset comes after the ones kept.
        if kept.len() > max {
            break;
        }
    }
    let more = kept.len() > max;
    let worlds = kept.into_iter().take(max).map(|(_, w)| w).collect();
    (worlds, more)
}

/// The next `pick.len()` of `0..n` in order, or false after the last.
fn next_pick(pick: &mut [usize], n: usize) -> bool {
    let k = pick.len();
    for i in (0..k).rev() {
        if pick[i] < n - k + i {
            pick[i] += 1;
            for j in i + 1..k {
                pick[j] = pick[j - 1] + 1;
            }
            return true;
        }
    }
    false
}

fn restacks(styles: &[Box<ComputedStyle>]) -> Restacks {
    let first = &styles[0];
    let gone = |s: &ComputedStyle| {
        s.display == Display::None || s.visibility == eldur_css::Visibility::Collapse
    };
    let rises = super::lists::rises_in_flow;
    if styles.iter().any(|s| {
        s.z_index.is_some() != first.z_index.is_some()
            || s.position != first.position
            || crate::boxes::is_context_at_auto(s) != crate::boxes::is_context_at_auto(first)
            || gone(s) != gone(first)
    }) {
        Restacks::Subtree
    } else if styles.iter().any(|s| rises(s) != rises(first)) {
        Restacks::Box
    } else {
        Restacks::No
    }
}

/// Whether the box's level differs between combinations, or whether it
/// rises out of its block in some and not in others.
fn changes_level(styles: &[Box<ComputedStyle>]) -> bool {
    !matches!(restacks(styles), Restacks::No)
        || styles.iter().any(|s| s.z_index != styles[0].z_index)
}

/// Whether some combination paints the box, or they differ in what makes
/// a wrapper (padding, border, shadow, radius).
fn is_sticky(styles: &[Box<ComputedStyle>]) -> bool {
    let paints = |s: &ComputedStyle| {
        !s.background_color.is_transparent()
            || [
                &s.border.top,
                &s.border.right,
                &s.border.bottom,
                &s.border.left,
            ]
            .iter()
            .any(|b| super::decoration::is_visible(b))
    };
    let first = &styles[0];
    styles.iter().any(|s| paints(s))
        && styles.iter().any(|s| {
            s.background_color != first.background_color
                || s.border != first.border
                || s.padding != first.padding
                || s.box_shadow != first.box_shadow
                || s.border_radius != first.border_radius
        })
        || styles.iter().any(|s| s.padding != first.padding)
}

/// Where each condition is read from.
#[derive(Default)]
struct Sources {
    /// `None`: the condition has no QML source here.
    exprs: BTreeMap<u16, Option<String>>,
    /// `cls_` properties to declare, by the path of the object.
    classes: BTreeMap<Path, (NodeId, BTreeSet<String>)>,
    /// Where an inline element with no item of its own binds its classes
    /// ([`carried_marker`]), by its node's index.
    carried: HashMap<usize, Path>,
    /// Their properties to declare there, by the path of the box.
    carried_classes: BTreeMap<Path, BTreeMap<NodeId, BTreeSet<String>>>,
    /// Hover/press handlers to add: path, handler type, id.
    handlers: BTreeMap<Path, Vec<(&'static str, String)>>,
    /// What takes the focus by `tabindex`, with no control's policy to do it.
    focusable: BTreeMap<Path, NodeId>,
    /// Some style follows the focus, so a click on nothing has to take it away.
    reads_focus: bool,
    /// Controls that must report hover.
    hover_enabled: BTreeSet<Path>,
    /// Elements that read their place: path, node, and whether the
    /// same-tag place is read too.
    positions: BTreeMap<Path, (NodeId, bool)>,
    /// A probe emission: bindings read [`token`]s, and `locals` has what
    /// each stands for inside its element's template.
    probe: bool,
    locals: BTreeMap<u16, String>,
}

impl Sources {
    fn expr(&self, c: u16) -> &str {
        self.exprs[&c].as_deref().expect("usable condition")
    }

    fn source(
        &mut self,
        dynamic: &mut Dynamic<'_, '_>,
        c: u16,
        markers: &HashMap<usize, Path>,
        root: &mut Object,
        ids: &mut Ids,
    ) -> Option<&str> {
        if !self.exprs.contains_key(&c) {
            let made = self.make(dynamic, c, markers, root, ids);
            self.exprs.insert(c, made);
        }
        self.exprs[&c].as_deref()
    }

    fn make(
        &mut self,
        dynamic: &mut Dynamic<'_, '_>,
        c: u16,
        markers: &HashMap<usize, Path>,
        root: &mut Object,
        ids: &mut Ids,
    ) -> Option<String> {
        let doc = dynamic.cx.doc;
        let cond = &dynamic.conds[usize::from(c)].cond;
        let node = node_of(cond);
        // `run` leaves out conditions without an item.
        let carried = !markers.contains_key(&node.index());
        let path = markers
            .get(&node.index())
            .or_else(|| self.carried.get(&node.index()))?
            .clone();
        let path = &path;
        let obj = object_at(root, path)?;
        let id = match &obj.id {
            Some(id) => id.clone(),
            None => {
                let hint = doc
                    .element(node)
                    .and_then(|e| e.classes().next().map(str::to_owned))
                    .or_else(|| doc.element(node).map(|e| e.local_name().to_owned()))
                    .unwrap_or_else(|| "item".to_owned());
                let id = ids.claim(&hint);
                obj.id = Some(id.clone());
                id
            }
        };
        let control = classify(doc, node);
        let expr = match cond {
            Condition::Class { class, .. } if carried => {
                self.carried_classes
                    .entry(path.clone())
                    .or_default()
                    .entry(node)
                    .or_default()
                    .insert(class.clone());
                format!("{id}.{}", crate::metadata::carried_class_prop(node, class))
            }
            _ if carried => return None,
            Condition::Class { class, .. } => {
                self.classes
                    .entry(path.clone())
                    .or_insert_with(|| (node, BTreeSet::new()))
                    .1
                    .insert(class.clone());
                format!("{id}.{}", crate::metadata::class_prop(class))
            }
            Condition::State { state, .. } => match (state, control) {
                (PseudoState::Hover, Some(_)) => {
                    self.hover_enabled.insert(path.clone());
                    format!("{id}.hovered")
                }
                (PseudoState::Hover, None) => {
                    let handler = ids.claim(&format!("{id} hover"));
                    self.handlers
                        .entry(path.clone())
                        .or_default()
                        .push(("HoverHandler", handler.clone()));
                    format!("{handler}.hovered")
                }
                (PseudoState::Active, _) => {
                    // Passive: it does not take the press from a TapHandler
                    // or MouseArea a script listens on. It also stays when the
                    // mouse leaves still held, which a control's `pressed` does
                    // not; that says a held Space.
                    let handler = ids.claim(&format!("{id} press"));
                    self.handlers
                        .entry(path.clone())
                        .or_default()
                        .push(("PointHandler", handler.clone()));
                    if control.is_some() {
                        format!("{handler}.active || {id}.pressed")
                    } else {
                        format!("{handler}.active")
                    }
                }
                (PseudoState::FocusVisible, Some(Control::Button { .. })) => {
                    format!("{id}.visualFocus")
                }
                (PseudoState::Focus | PseudoState::FocusVisible, focusing) => {
                    self.reads_focus = true;
                    if focusing.is_none() {
                        self.focusable.insert(path.clone(), node);
                    }
                    format!("{id}.activeFocus")
                }
                (PseudoState::Checked, _) => format!("{id}.checked"),
                (PseudoState::Disabled, _) => format!("!{id}.enabled"),
                (PseudoState::PlaceholderShown, _) => format!("{id}.text === \"\""),
                (PseudoState::Invalid, _) => broken_constraint(&id, doc.element(node)?, control)?,
                (PseudoState::Valid, _) => {
                    negate(&broken_constraint(&id, doc.element(node)?, control)?)
                }
                (PseudoState::FocusWithin, _) => {
                    self.reads_focus = true;
                    let mut holders = Vec::new();
                    for inner in focusable_within(doc, node) {
                        let Some(inner_path) = markers.get(&inner.index()) else {
                            continue;
                        };
                        let Some(held) = object_at(root, inner_path) else {
                            continue;
                        };
                        let inner_id = match &held.id {
                            Some(have) => have.clone(),
                            None => {
                                let made = ids.claim("within");
                                held.id = Some(made.clone());
                                made
                            }
                        };
                        holders.push(format!("{inner_id}.activeFocus"));
                    }
                    if holders.is_empty() {
                        return None;
                    }
                    holders.join(" || ")
                }
                (PseudoState::Visited, _) => return None,
            },
            Condition::Structural { test, .. } => {
                let of_type = &mut self
                    .positions
                    .entry(path.clone())
                    .or_insert((node, false))
                    .1;
                *of_type |= test.of_type();
                structural_expr(*test, &id)
            }
        };
        if self.probe {
            self.locals.insert(c, expr);
            return Some(token(c));
        }
        Some(expr)
    }

    /// Adds what the conditions read: `cls_` properties, handlers and
    /// `hoverEnabled`. Deepest paths first, since a declaration shifts the
    /// members of its object.
    fn apply(
        self,
        root: &mut Object,
        doc: &Document,
        styles: &StyleMap,
        diags: &mut Diagnostics,
        qt_takes_focus: bool,
    ) {
        let mut paths: BTreeSet<&Path> = self.classes.keys().collect();
        paths.extend(self.carried_classes.keys());
        paths.extend(self.handlers.keys());
        paths.extend(self.hover_enabled.iter());
        paths.extend(self.positions.keys());
        paths.extend(self.focusable.keys());
        for path in paths.into_iter().rev() {
            let Some(obj) = object_at(root, path) else {
                continue;
            };
            for (ty, id) in self.handlers.get(path).into_iter().flatten() {
                obj.push_child(Object::new(*ty).with_id(id.clone()));
            }
            if self.hover_enabled.contains(path) {
                obj.set("hoverEnabled", true);
            }
            // What a `tabindex` made focusable already has its handler, and
            // with a negative one is no tab stop.
            if let Some(&node) = self.focusable.get(path)
                && !obj.members.iter().any(|m| match m {
                    Member::Property { name, .. } => name == "activeFocusOnTab",
                    Member::Child(child) => *child == takes_focus_on_tap(),
                    _ => false,
                })
            {
                if qt_takes_focus {
                    obj.set("activeFocusOnTab", true);
                    obj.push_child(takes_focus_on_tap());
                }
                accessible::describe_interactive(obj, doc, styles, node, diags);
            }
            if let Some((node, classes)) = self.classes.get(path) {
                crate::metadata::declare_classes(obj, doc, *node, classes);
            }
            for (node, classes) in self.carried_classes.get(path).into_iter().flatten() {
                crate::metadata::declare_carried_classes(obj, doc, *node, classes);
            }
            if let Some(&(node, of_type)) = self.positions.get(path) {
                crate::metadata::declare_position(obj, doc, node, of_type);
            }
        }
        // A scroller takes the focus of a click on nothing by itself.
        if self.reads_focus && !self.probe && !has_scroll_input(root) {
            blurs_on_tap(root);
        }
    }
}

/// What a `tabindex` made focusable. Where Qt takes the focus (`qt_takes_focus`,
/// see `Emitter::qt_takes_focus`) the item is a stop in its chain, or with a
/// negative `tabindex` takes the focus on a press alone; where the runtime
/// does, the element only says what it is, the press being the runtime's. A
/// control has its own policy either way.
pub(super) fn takes_focus_by_tabindex(
    obj: &mut Object,
    doc: &Document,
    styles: &StyleMap,
    node: NodeId,
    diags: &mut Diagnostics,
    qt_takes_focus: bool,
) {
    let Some(element) = doc.element(node) else {
        return;
    };
    let Some(index) = element
        .attr("tabindex")
        .and_then(|t| t.trim().parse::<i32>().ok())
    else {
        return;
    };
    if matches!(
        element.local_name(),
        "button" | "input" | "select" | "textarea" | "a" | "summary"
    ) {
        return;
    }
    if qt_takes_focus {
        if index >= 0 {
            obj.set("activeFocusOnTab", true);
        }
        obj.push_child(takes_focus_on_tap());
    }
    accessible::describe_interactive(obj, doc, styles, node, diags);
}

/// A tap on nothing takes the focus away, which is no control: what the
/// handler is in is out of the accessibility tree. A window has no
/// `Accessible` of its own to say so, so an item filling it holds the
/// handler, under everything else, giving the focus to what it fills. Any
/// other root is an item that says nothing to an assistive technology
/// unless it has an `Accessible` member: then it already says what it is.
fn blurs_on_tap(root: &mut Object) {
    if root.type_name == "ApplicationWindow" {
        let mut tap = Object::new("TapHandler");
        tap.set("onTapped", Value::expr("parent.parent.forceActiveFocus()"));
        let mut fill = Object::new("Item");
        fill.set("anchors.fill", Value::expr("parent"));
        fill.set("Accessible.ignored", true);
        fill.push_child(tap);
        let first = root
            .members
            .iter()
            .position(|m| matches!(m, Member::Child(_)))
            .unwrap_or(root.members.len());
        root.members.insert(first, Member::Child(fill));
        return;
    }
    if !root
        .members
        .iter()
        .any(|m| matches!(m, Member::Property { name, .. } if name.starts_with("Accessible.")))
    {
        root.set("Accessible.ignored", true);
    }
    root.push_child(takes_focus_on_tap());
}

fn takes_focus_on_tap() -> Object {
    let mut tap = Object::new("TapHandler");
    tap.set("onTapped", Value::expr("parent.forceActiveFocus()"));
    tap
}

fn has_scroll_input(obj: &Object) -> bool {
    obj.type_name == "EldurScrollInput"
        || obj.members.iter().any(|m| match m {
            Member::Child(child) => has_scroll_input(child),
            _ => false,
        })
}

fn no_item(doc: &Document, cond: &Condition, diags: &mut Diagnostics) {
    let (node, what) = match cond {
        Condition::Class { node, class } => (*node, format!("class `{class}`")),
        Condition::State { node, state } => (*node, format!("`{}`", state_name(*state))),
        Condition::Structural { node, test } => (*node, format!("`{}`", structural_name(*test))),
    };
    diags.info(
        "css",
        node_line(doc, node),
        format!(
            "styles under {what} of {} are left out: it has no item of its own",
            describe(doc, node)
        ),
    );
}

fn state_name(state: PseudoState) -> &'static str {
    match state {
        PseudoState::Hover => ":hover",
        PseudoState::Active => ":active",
        PseudoState::Focus => ":focus",
        PseudoState::FocusVisible => ":focus-visible",
        PseudoState::FocusWithin => ":focus-within",
        PseudoState::Checked => ":checked",
        PseudoState::Disabled => ":disabled",
        PseudoState::Visited => ":visited",
        PseudoState::PlaceholderShown => ":placeholder-shown",
        PseudoState::Valid => ":valid",
        PseudoState::Invalid => ":invalid",
    }
}

/// `node` and what inside it can hold the focus: QML's `activeFocus` says so of
/// the one item only, so `:focus-within` asks each.
fn focusable_within(doc: &Document, node: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack = vec![node];
    while let Some(at) = stack.pop() {
        if classify(doc, at).is_some() {
            out.push(at);
        }
        stack.extend(doc.element_children(at));
    }
    out.sort_by_key(|n| n.index());
    out
}

/// When `id`, an item for `element`, breaks a constraint of its attributes:
/// `None` if nothing there can. `minlength` is left out: it only counts once a
/// person has edited, which no property says.
fn broken_constraint(id: &str, element: &Element, control: Option<Control>) -> Option<String> {
    if element.has_attr("disabled") || element.has_attr("readonly") {
        return None;
    }
    let required = element.has_attr("required");
    match control? {
        Control::CheckBox | Control::Radio if required => Some(format!("!{id}.checked")),
        Control::Select if required => Some(format!("{id}.currentText === \"\"")),
        Control::Text | Control::TextArea => {
            let text = format!("{id}.text");
            let mut broken = Vec::new();
            if required {
                broken.push(format!("{text} === \"\""));
            }
            let test = match element.attr("type").map(str::to_ascii_lowercase).as_deref() {
                Some("email") => Some(EMAIL.to_owned()),
                Some("url") => Some(URL.to_owned()),
                _ => None,
            };
            if let Some(test) = test {
                broken.push(format!("{text} !== \"\" && !{test}.test({text})"));
            }
            if let Some(pattern) = element.attr("pattern") {
                broken.push(format!(
                    "{text} !== \"\" && !new RegExp({}).test({text})",
                    super::controls::js_string(&format!("^(?:{pattern})$"))
                ));
            }
            (!broken.is_empty()).then(|| broken.join(" || "))
        }
        _ => None,
    }
}

// WHATWG's valid e-mail address, and a scheme for a URL.
const EMAIL: &str = r"/^[a-zA-Z0-9.!#$%&'*+\/=?^_`{|}~-]+@[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?(?:\.[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?)*$/";
const URL: &str = r"/^[a-zA-Z][a-zA-Z0-9+.-]*:\S*$/";

/// For each of `lists` that shares its start line with other elements of
/// its tag, or with one of `lists` of another tag, which of them it is: its
/// tag and its place among that tag's elements on the line, in document
/// order. A minified page starts every list on one line, and warnings that
/// read the same at one line count as one; the tag keeps an `<ol>` apart
/// from a numbered `<ul>` that is the only one of its tag there too. One
/// walk of the document serves every list.
fn which_on_line(doc: &Document, lists: &[NodeId]) -> HashMap<NodeId, String> {
    let key = |n: NodeId| doc.element(n).map(|e| (e.line, e.local_name()));
    let wanted: HashSet<_> = lists.iter().filter_map(|&l| key(l)).collect();
    if wanted.is_empty() {
        return HashMap::new();
    }
    let mut tags_on_line: HashMap<u64, usize> = HashMap::new();
    for (line, _) in &wanted {
        *tags_on_line.entry(*line).or_default() += 1;
    }
    let mut same: HashMap<(u64, &str), Vec<NodeId>> = HashMap::new();
    for d in doc.descendants(doc.root()) {
        if let Some(k) = key(d).filter(|k| wanted.contains(k)) {
            same.entry(k).or_default().push(d);
        }
    }
    lists
        .iter()
        .filter_map(|&l| {
            let k = key(l)?;
            let on_line = same.get(&k)?;
            let i = on_line.iter().position(|&d| d == l)?;
            let shared = on_line.len() > 1 || tags_on_line.get(&k.0).is_some_and(|&n| n > 1);
            shared.then(|| {
                (
                    l,
                    format!(
                        " in `<{}>` {} of {} on this line",
                        k.1,
                        i + 1,
                        on_line.len()
                    ),
                )
            })
        })
        .collect()
}

#[cfg(test)]
mod fewest_flips_tests {
    use std::collections::BTreeSet;

    use super::fewest_flips;

    /// Every subset of each, smallest first: what `fewest_flips` keeps the
    /// start of without making the rest.
    fn all_flips(each: &[Vec<u16>]) -> Vec<Vec<u16>> {
        let mut set = BTreeSet::new();
        set.insert((0, Vec::new()));
        for deps in each {
            for mask in 0..1usize << deps.len() {
                let w: Vec<u16> = (0..deps.len())
                    .filter(|i| mask & 1 << i != 0)
                    .map(|i| deps[i])
                    .collect();
                set.insert((w.len(), w));
            }
        }
        set.into_iter().map(|(_, w)| w).collect()
    }

    #[test]
    fn the_worlds_kept_are_the_ones_with_fewest_flips() {
        let each: Vec<Vec<u16>> =
            vec![vec![0, 1, 2, 5], vec![1, 3, 4], vec![2, 6, 7, 8, 9], vec![]];
        let all = all_flips(&each);
        let set: BTreeSet<Vec<u16>> = each.iter().cloned().collect();
        for max in [1, 2, 5, 9, 17, 40, all.len() - 1, all.len(), all.len() + 3] {
            let (kept, more) = fewest_flips(&set, max);
            assert_eq!(kept, all[..max.min(all.len())], "first {max}");
            assert_eq!(more, all.len() > max, "more than {max}");
        }
    }
}
