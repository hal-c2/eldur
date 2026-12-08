//! CSS Cascade Level 5, custom properties & `var()` substitution, inheritance,
//! computed-value fix-ups (CSS Display 3 §2.7), pseudo-elements, and state variants.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;

use eldur_dom::{Document, Element, LocalName, NodeId, QualName, ns};

use crate::media::MediaQueryList;
use crate::parse::{
    CustomDeclValue, DeclValue, LayerSegment, ParsedDecl, contains_var_function,
    find_next_var_call, parse_inline_style, parse_var_call_bounds,
};
use crate::properties::{self, ComputeContext, CssWide, Longhand, PropertyKind};
use crate::selectors::{
    DynamicFact, DynamicFacts, MatchContext, PseudoElement, RuleIndex, Selector, Specificity,
    StateReach, compute_ancestor_blooms, matches_selector, note_state_reach,
};
use crate::{
    ComputedStyle, Diagnostic, Display, ElementStyle, Float, FontFace, Keyframe, Origin, Overflow,
    Position, PseudoState, StateVariant, StyleMap, Stylesheet, Viewport, ua,
};

const MAX_VAR_EXPANSION_BYTES: usize = 65_536;

/// Known CSS property names probed via `properties::longhands_of` so every
/// longhand implemented by `properties.rs` participates in inheritance and
/// `initial` resets without matching on `Longhand` enum variants.
const PROBED_CSS_PROPERTIES: &[&str] = &[
    "display",
    "position",
    "top",
    "right",
    "bottom",
    "left",
    "z-index",
    "float",
    "box-sizing",
    "width",
    "height",
    "min-width",
    "min-height",
    "max-width",
    "max-height",
    "aspect-ratio",
    "margin",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "padding",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "border",
    "border-top",
    "border-right",
    "border-bottom",
    "border-left",
    "border-width",
    "border-style",
    "border-color",
    "border-radius",
    "border-top-left-radius",
    "border-top-right-radius",
    "border-bottom-right-radius",
    "border-bottom-left-radius",
    "outline",
    "outline-width",
    "outline-style",
    "outline-color",
    "outline-offset",
    "flex",
    "flex-grow",
    "flex-shrink",
    "flex-basis",
    "flex-direction",
    "flex-wrap",
    "flex-flow",
    "justify-content",
    "align-items",
    "align-self",
    "align-content",
    "justify-items",
    "justify-self",
    "gap",
    "row-gap",
    "column-gap",
    "order",
    "grid-template-columns",
    "grid-template-rows",
    "grid-template-areas",
    "grid-auto-flow",
    "grid-auto-columns",
    "grid-auto-rows",
    "grid-column",
    "grid-column-start",
    "grid-column-end",
    "grid-row",
    "grid-row-start",
    "grid-row-end",
    "background",
    "background-color",
    "background-image",
    "background-size",
    "background-position",
    "background-repeat",
    "background-origin",
    "background-clip",
    "background-attachment",
    "object-fit",
    "text-shadow",
    "object-position",
    "box-shadow",
    "opacity",
    "overflow",
    "overflow-x",
    "overflow-y",
    "transform",
    "transform-origin",
    "object-fit",
    "filter",
    "color",
    "font",
    "font-family",
    "font-size",
    "font-weight",
    "font-style",
    "font-variant",
    "line-height",
    "letter-spacing",
    "word-spacing",
    "text-align",
    "text-indent",
    "text-transform",
    "white-space",
    "word-break",
    "overflow-wrap",
    "word-wrap",
    "text-shadow",
    "direction",
    "visibility",
    "cursor",
    "pointer-events",
    "list-style",
    "list-style-type",
    "list-style-position",
    "list-style-image",
    "user-select",
    "text-decoration",
    "text-decoration-line",
    "text-decoration-color",
    "text-decoration-style",
    "text-overflow",
    "vertical-align",
    "transition",
    "animation",
    "content",
    "counter-reset",
    "counter-increment",
    "counter-set",
    "border-collapse",
    "border-spacing",
    "caption-side",
    "table-layout",
];

fn statically_known_longhands() -> &'static [Longhand] {
    static KNOWN: OnceLock<Vec<Longhand>> = OnceLock::new();
    KNOWN.get_or_init(|| {
        let mut set = BTreeSet::new();
        for &name in PROBED_CSS_PROPERTIES {
            for l in properties::longhands_of(name) {
                set.insert(l);
            }
        }
        set.into_iter().collect()
    })
}

// ---------------------------------------------------------------------------
// Cascade Layer Ordering (CSS Cascade Level 5 §6.4.3)
// ---------------------------------------------------------------------------

/// Lexicographic layer sort key `[idx_0, idx_1, ..., u32::MAX]`.
///
/// Using `u32::MAX` as the terminator means:
/// - Sublayer `A.B` (`[0, 0, MAX]`) sorts BEFORE direct rules in `A` (`[0, MAX]`).
/// - Earlier layer `A` (`[0, MAX]`) sorts BEFORE later layer `C` (`[1, MAX]`).
/// - Every layered rule (`[i, ..., MAX]` with `i < MAX`) sorts BEFORE unlayered
///   rules (`[MAX]`).
///
/// For `!important` declarations, comparing keys in reverse order inverts all three
/// relationships automatically as required by CSS Cascade 5 §6.4.3.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct LayerOrderKey(Vec<u32>);

impl LayerOrderKey {
    fn unlayered() -> Self {
        Self(vec![u32::MAX])
    }
}

#[derive(Default)]
struct LayerTreeNode {
    index_by_segment: HashMap<LayerSegment, u32>,
    children: Vec<LayerTreeNode>,
}

impl LayerTreeNode {
    fn register_path(&mut self, path: &[LayerSegment]) {
        let Some((first, rest)) = path.split_first() else {
            return;
        };
        let idx = match self.index_by_segment.get(first).copied() {
            Some(existing) => existing,
            None => {
                let next_idx = self.children.len() as u32;
                self.index_by_segment.insert(first.clone(), next_idx);
                self.children.push(Self::default());
                next_idx
            }
        };
        if !rest.is_empty() {
            self.children[idx as usize].register_path(rest);
        }
    }

    fn key_for_path(&self, path: Option<&[LayerSegment]>) -> LayerOrderKey {
        let Some(segs) = path.filter(|p| !p.is_empty()) else {
            return LayerOrderKey::unlayered();
        };
        let mut out = Vec::with_capacity(segs.len() + 1);
        let mut cur = self;
        for seg in segs {
            let Some(&idx) = cur.index_by_segment.get(seg) else {
                break;
            };
            out.push(idx);
            cur = &cur.children[idx as usize];
        }
        out.push(u32::MAX);
        LayerOrderKey(out)
    }
}

// ---------------------------------------------------------------------------
// Cascade Precedence Keys & Indexed Rules
// ---------------------------------------------------------------------------

/// Origin + importance tier (CSS Cascade 5 §6.1):
/// `UaNormal < AuthorNormal < AuthorImportant < UaImportant`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum OriginTier {
    UaNormal = 0,
    AuthorNormal = 1,
    AuthorImportant = 2,
    UaImportant = 3,
}

impl OriginTier {
    fn of(origin: Origin, important: bool) -> Self {
        match (origin, important) {
            (Origin::UserAgent, false) => Self::UaNormal,
            (Origin::Author, false) => Self::AuthorNormal,
            (Origin::Author, true) => Self::AuthorImportant,
            (Origin::UserAgent, true) => Self::UaImportant,
        }
    }

    fn origin(self) -> Origin {
        match self {
            Self::UaNormal | Self::UaImportant => Origin::UserAgent,
            Self::AuthorNormal | Self::AuthorImportant => Origin::Author,
        }
    }

    fn is_important(self) -> bool {
        matches!(self, Self::AuthorImportant | Self::UaImportant)
    }
}

/// Identifies a cascade layer bucket for `revert-layer` rollback.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LayerBucket {
    tier: OriginTier,
    is_inline_style: bool,
    layer_key: LayerOrderKey,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CascadeKey {
    tier: OriginTier,
    is_inline_style: bool,
    layer_key: LayerOrderKey,
    specificity: Specificity,
    order: u32,
}

impl CascadeKey {
    fn bucket(&self) -> LayerBucket {
        LayerBucket {
            tier: self.tier,
            is_inline_style: self.is_inline_style,
            layer_key: self.layer_key.clone(),
        }
    }
}

impl Ord for CascadeKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.tier
            .cmp(&other.tier)
            .then_with(|| self.is_inline_style.cmp(&other.is_inline_style))
            .then_with(|| {
                if self.tier.is_important() {
                    // `!important` declarations invert cascade layer precedence!
                    other.layer_key.cmp(&self.layer_key)
                } else {
                    self.layer_key.cmp(&other.layer_key)
                }
            })
            .then_with(|| self.specificity.cmp(&other.specificity))
            .then_with(|| self.order.cmp(&other.order))
    }
}

impl PartialOrd for CascadeKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone)]
struct IndexedRule<'a> {
    origin: Origin,
    layer_key: LayerOrderKey,
    specificity: Specificity,
    base_order: u32,
    declarations: &'a [ParsedDecl],
}

pub(crate) struct CascadeEngine<'a> {
    pub(crate) doc: &'a Document,
    viewport: &'a Viewport,
    initial_style: ComputedStyle,
    ancestor_blooms: Vec<u64>,
    /// Bloom bits of every class a condition may add (`conditional_styles`),
    /// so ancestors' assumed classes pass the filter. 0 in the base cascade.
    pub(crate) dynamic_bloom: u64,
    /// Per node (by index; empty in the base cascade): classes a condition
    /// may add to it, whose rule buckets must be visited too.
    pub(crate) dynamic_classes: Vec<Vec<String>>,
    element_rules: RuleIndex<IndexedRule<'a>>,
    pseudo_rules: RuleIndex<(PseudoElement, IndexedRule<'a>)>,
    variant_prefixes: RuleIndex<PseudoState>,
    /// How far each state some selector reads can reach; see [`StateReach`].
    state_reach: BTreeMap<PseudoState, StateReach>,
    inline_styles: Vec<Vec<ParsedDecl>>,
    hint_styles: Vec<Vec<ParsedDecl>>,
    /// All active longhands sorted by `(properties::priority(l), l)`.
    ordered_longhands: Vec<Longhand>,
    /// Subset of `ordered_longhands` where `properties::is_inherited(l)` is true.
    inherited_longhands: Vec<Longhand>,
}

/// Everything the cascade needs before visiting elements.
pub(crate) struct Prepared<'a> {
    pub(crate) engine: CascadeEngine<'a>,
    diagnostics: Vec<Diagnostic>,
    keyframes: BTreeMap<String, Vec<Keyframe>>,
    font_faces: Vec<FontFace>,
}

/// The base cascade's per-element results.
pub(crate) struct BasePass {
    pub(crate) styles: Vec<Option<ElementStyle>>,
    pub(crate) hidden: Vec<Option<ElementStyle>>,
    element_cascades: Vec<Option<ElementCascade>>,
    pub(crate) root_font_size: f32,
    variant_candidates: BTreeSet<(NodeId, PseudoState)>,
}

/// `<font>`'s attributes as the declarations they are presentational hints for
/// (WHATWG HTML §15.3.4). `None` for any other element.
fn font_hints(elem: &eldur_dom::Element) -> Option<String> {
    if !elem.is_html() || elem.local_name() != "font" {
        return None;
    }
    let mut hints = String::new();
    if let Some(face) = elem.attr("face") {
        hints.push_str(&format!("font-family:{face};"));
    }
    if let Some(color) = elem.attr("color") {
        hints.push_str(&format!("color:{color};"));
    }
    let size = elem.attr("size").map(str::trim).and_then(|size| {
        let digits = size.trim_start_matches(['+', '-']);
        let n: i32 = digits.parse().ok()?;
        Some(match size.as_bytes().first() {
            Some(b'+') => 3 + n,
            Some(b'-') => 3 - n,
            _ => n,
        })
    });
    if let Some(size) = size {
        const NAMES: [&str; 7] = [
            "x-small",
            "small",
            "medium",
            "large",
            "x-large",
            "xx-large",
            "xxx-large",
        ];
        let at = size.clamp(1, 7) as usize - 1;
        hints.push_str(&format!("font-size:{};", NAMES[at]));
    }
    Some(hints)
}

/// `<img>`'s and `<video>`'s `width` and `height` attributes as the
/// `width`/`height` declarations they are presentational hints for (WHATWG
/// HTML §15.4.3), so that any author rule beats them, `auto` included.
/// `None` for any other element, or one with neither attribute.
fn dimension_hints(elem: &eldur_dom::Element) -> Option<String> {
    if !elem.is_html() || !matches!(elem.local_name(), "img" | "video") {
        return None;
    }
    let hints: String = ["width", "height"]
        .iter()
        .filter_map(|name| Some(format!("{name}:{};", dimension(elem.attr(name)?)?)))
        .collect();
    (!hints.is_empty()).then_some(hints)
}

/// A dimension value as CSS (WHATWG HTML §2.3.4.4, rules for parsing
/// dimension values): leading digits and a fraction, `%` after them making it
/// a percentage; whatever follows is ignored (`80px` is 80).
fn dimension(value: &str) -> Option<String> {
    let (number, percent) = dimension_parts(value)?;
    Some(format!("{number}{}", if percent { "%" } else { "px" }))
}

/// An HTML dimension value (WHATWG HTML §2.3.4.4): a length in px or a
/// percentage.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HtmlDimension {
    Length(f32),
    Percentage(f32),
}

/// Parses `value` by the rules for parsing dimension values (WHATWG HTML
/// §2.3.4.4), the rule `<img>`'s `width` and `height` are hints with and map
/// to `aspect-ratio` with (§15.4.3): `80junk` is 80, `60e1` is 60, `+80` and
/// `.5` are no dimension.
pub fn html_dimension(value: &str) -> Option<HtmlDimension> {
    let (number, percent) = dimension_parts(value)?;
    let n = number.parse().ok()?;
    Some(if percent {
        HtmlDimension::Percentage(n)
    } else {
        HtmlDimension::Length(n)
    })
}

/// The number's text and whether a `%` follows it, for [`dimension`] and
/// [`html_dimension`].
fn dimension_parts(value: &str) -> Option<(&str, bool)> {
    let value = value.trim_start_matches([' ', '\t', '\n', '\x0c', '\r']);
    let int = value.bytes().take_while(u8::is_ascii_digit).count();
    if int == 0 {
        return None;
    }
    let rest = &value[int..];
    // A `.` is passed over even with no digits after it (`50.%` is 50%), but
    // is no part of the number then, which CSS would not parse.
    let (number_len, unit_at) = match rest.strip_prefix('.') {
        Some(after) => match after.bytes().take_while(u8::is_ascii_digit).count() {
            0 => (int, int + 1),
            n => (int + 1 + n, int + 1 + n),
        },
        None => (int, int),
    };
    Some((&value[..number_len], value[unit_at..].starts_with('%')))
}

/// An `<svg>`'s `width` and `height` attributes as the `width` and `height`
/// properties they are presentation attributes for (SVG 2 §8.1, §6.6): a flex
/// row doesn't stretch a 16×16 icon. A bare number is in px. Anything but one
/// length or `auto` is dropped, as Chromium ignores it, and never reaches the
/// declaration text: `width="16;display:none"` adds no declaration.
fn svg_hints(elem: &eldur_dom::Element) -> Option<String> {
    if !elem.is_svg() || elem.local_name() != "svg" {
        return None;
    }
    let mut hints = String::new();
    for name in ["width", "height"] {
        if let Some(value) = elem.attr(name).and_then(svg_length_hint) {
            hints.push_str(&format!("{name}:{value};"));
        }
    }
    Some(hints)
}

/// A presentation attribute's value as one CSS length, percentage or `auto`
/// (SVG 2 §4.6.1): a number, then a unit of letters or `%`, px when none.
/// Whether the unit is one CSS knows is left to the declaration's parser.
fn svg_length_hint(value: &str) -> Option<String> {
    let value = value.trim_matches([' ', '\t', '\n', '\x0c', '\r']);
    if value.eq_ignore_ascii_case("auto") {
        return Some("auto".into());
    }
    let bytes = value.as_bytes();
    let digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let mut at = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let int = digits(at);
    at += int;
    let mut frac = 0;
    if bytes.get(at) == Some(&b'.') {
        frac = digits(at + 1);
        if frac > 0 {
            at += 1 + frac;
        }
    }
    if int + frac == 0 {
        return None;
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(at + 1), Some(b'+' | b'-')));
        let exp = digits(at + 1 + sign);
        if exp > 0 {
            at += 1 + sign + exp;
        }
    }
    let (number, unit) = value.split_at(at);
    let unit = match unit {
        "" => "px",
        "%" => "%",
        u if u.bytes().all(|b| b.is_ascii_alphabetic()) => u,
        _ => return None,
    };
    Some(format!("{number}{unit}"))
}

pub(crate) fn compute_styles(
    doc: &Document,
    sheets: &[Stylesheet],
    viewport: &Viewport,
) -> StyleMap {
    compute_styles_walking(doc, sheets, viewport, VariantWalk::Reach)
}

/// Which elements a state variant cascades again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VariantWalk {
    /// Those the state's selectors can reach (`StateReach`).
    Reach,
    /// Every element, which the reach must agree with (tests only).
    #[cfg_attr(not(test), allow(dead_code))]
    Document,
}

pub(crate) fn compute_styles_walking(
    doc: &Document,
    sheets: &[Stylesheet],
    viewport: &Viewport,
    walk: VariantWalk,
) -> StyleMap {
    let _memo = properties::ParseMemo::enter();
    let Prepared {
        engine,
        diagnostics,
        keyframes,
        font_faces,
    } = prepare(doc, sheets, viewport);
    let BasePass {
        styles,
        hidden,
        element_cascades,
        root_font_size,
        variant_candidates,
    } = engine.base_pass();

    // 5. Dynamic state variants (`StyleMap::variants`).
    let mut variants = Vec::new();
    for (cond_node, state) in variant_candidates {
        // Without a box in the base style nothing can be compared yet, but a
        // script may show it: the condition stays listed, and what it changes
        // comes from `conditional_styles`, together with what shows it.
        if styles
            .get(cond_node.index())
            .and_then(Option::as_ref)
            .is_none()
        {
            variants.push(StateVariant {
                node: cond_node,
                state,
                changed: Vec::new(),
            });
            continue;
        }
        let reach = match walk {
            VariantWalk::Reach => engine.state_reach.get(&state).copied().unwrap_or_default(),
            VariantWalk::Document => StateReach::Document,
        };
        let start = engine.variant_start(cond_node, reach, &styles);
        let changed_when = |holds: bool| {
            let mut facts = DynamicFacts::default();
            facts.set(cond_node, DynamicFact::State(state), Some(holds), 0);
            let mut variant_root_fs = root_font_size;
            let mut changed: Vec<(NodeId, Box<ComputedStyle>)> = Vec::new();
            for &node in &start.nodes {
                engine.compute_variant_subtree(
                    node,
                    &facts,
                    start.parent_style,
                    start.enclosing_box_display,
                    &mut variant_root_fs,
                    &styles,
                    &mut changed,
                );
            }
            changed
        };
        let mut changed = changed_when(true);
        // Already so in the document: what shows is what leaving the state takes away.
        if changed.is_empty() && state.starts_from_the_document() {
            changed = changed_when(false);
        }

        if !changed.is_empty() {
            variants.push(StateVariant {
                node: cond_node,
                state,
                changed,
            });
        }
    }

    StyleMap {
        styles,
        hidden,
        parent_elements: engine.parent_elements(),
        element_cascades: std::sync::Arc::new(element_cascades),
        root_font_size,
        viewport: viewport.clone(),
        variants,
        keyframes,
        font_faces,
        diagnostics,
    }
}

/// The `nodes` whose `display` is still `none` with their own `style`
/// attribute's `display` (its text too) and their `hidden` attribute taken
/// away: what the stylesheets alone make of their own `display`.
pub(crate) fn rules_hide(
    doc: &Document,
    sheets: &[Stylesheet],
    viewport: &Viewport,
    nodes: &BTreeSet<NodeId>,
) -> BTreeSet<NodeId> {
    if nodes.is_empty() {
        return BTreeSet::new();
    }
    let _memo = properties::ParseMemo::enter();
    let mut doc = doc.clone();
    for &node in nodes {
        // Only elements have attributes; anything else stays as it is.
        let _ = doc.remove_attribute(node, "hidden");
        // The attribute reads as a script's cleared display leaves it, so a
        // selector on its text sees what the page's would.
        if let Some(style) = doc
            .element(node)
            .and_then(|e| e.attr("style"))
            .and_then(without_display)
        {
            let name = QualName::new(None, ns!(), LocalName::from("style"));
            let _ = doc.set_attribute(node, name, style);
        }
    }
    let mut prepared = prepare(&doc, sheets, viewport);
    for &node in nodes {
        if let Some(decls) = prepared.engine.inline_styles.get_mut(node.index()) {
            decls.retain(|d| !declares_display(d));
        }
    }
    let base = prepared.engine.base_pass();
    nodes
        .iter()
        .copied()
        .filter(|node| {
            let i = node.index();
            base.styles
                .get(i)
                .and_then(Option::as_ref)
                .or_else(|| base.hidden.get(i).and_then(Option::as_ref))
                .is_some_and(|s| s.style.display == Display::None)
        })
        .collect()
}

/// The custom properties an author or UA rule declares on each of `nodes`,
/// as the stylesheets alone make them: with each node's own `style`
/// attribute's custom properties taken away, so what a script's
/// `removeProperty` falls back to. `None` for one that computes to the
/// guaranteed-invalid value (`initial`). Inherited ones aren't named: they
/// follow the parent's.
pub(crate) fn sheet_custom_properties(
    doc: &Document,
    sheets: &[Stylesheet],
    viewport: &Viewport,
    computed: &StyleMap,
    nodes: &BTreeSet<NodeId>,
) -> BTreeMap<NodeId, BTreeMap<String, Option<String>>> {
    if nodes.is_empty() {
        return BTreeMap::new();
    }
    let _memo = properties::ParseMemo::enter();
    let mut prepared = prepare(doc, sheets, viewport);
    let match_ctx = MatchContext { doc, dynamic: None };
    let declared: BTreeMap<NodeId, BTreeMap<String, Option<String>>> = nodes
        .iter()
        .filter_map(|&node| {
            let rules = prepared.engine.rule_custom_declared(node, &match_ctx);
            (!rules.is_empty()).then_some((node, rules))
        })
        .collect();
    // A node's own `style` attribute changes what a pass gives it only for a
    // name both declare where the rule's value is computed here (a `var()`
    // stays as written). Any other name reads the same with the attribute
    // as without: `inherit` takes the parent's, which keeps its attribute.
    let custom_names = |decls: Option<&Vec<ParsedDecl>>| -> BTreeSet<String> {
        decls
            .into_iter()
            .flatten()
            .filter_map(|d| match &d.value {
                DeclValue::Custom { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect()
    };
    let needs_pass: Vec<NodeId> = declared
        .iter()
        .filter(|(node, rules)| {
            let own = custom_names(prepared.engine.inline_styles.get(node.index()));
            rules.iter().any(|(name, written)| {
                own.contains(name) && !written.as_deref().is_some_and(contains_var_function)
            })
        })
        .map(|(&node, _)| node)
        .collect();
    // Stripping a node's attribute reaches only it and what is under it, so
    // nodes neither of which is under the other share one pass. A node's
    // pass is the number of its ancestors that need one too: nodes at the
    // same such depth are never under one another, and the passes are as
    // many as such nodes nest, not as many as there are.
    let needing: std::collections::HashSet<NodeId> = needs_pass.iter().copied().collect();
    let mut groups: Vec<Vec<NodeId>> = Vec::new();
    for node in needs_pass {
        let depth = walked_ancestors(doc, node)
            .filter(|a| needing.contains(a))
            .count();
        if groups.len() <= depth {
            groups.resize_with(depth + 1, Vec::new);
        }
        groups[depth].push(node);
    }
    let mut stripped: BTreeMap<NodeId, BTreeMap<String, String>> = BTreeMap::new();
    for group in groups {
        let own: Vec<_> = group
            .iter()
            .map(|node| prepared.engine.inline_styles.get(node.index()).cloned())
            .collect();
        for node in &group {
            if let Some(decls) = prepared.engine.inline_styles.get_mut(node.index()) {
                decls.retain(|d| !matches!(d.value, DeclValue::Custom { .. }));
            }
        }
        let base = prepared.engine.base_pass();
        for (node, own) in group.into_iter().zip(own) {
            let i = node.index();
            if let (Some(decls), Some(own)) = (prepared.engine.inline_styles.get_mut(i), own) {
                *decls = own;
            }
            let custom = base
                .styles
                .get(i)
                .and_then(Option::as_ref)
                .or_else(|| base.hidden.get(i).and_then(Option::as_ref))
                .map(|s| s.style.custom_properties.clone())
                .unwrap_or_default();
            stripped.insert(node, custom);
        }
    }
    declared
        .into_iter()
        .map(|(node, rules)| {
            let custom = stripped.remove(&node).or_else(|| {
                computed
                    .computed(node)
                    .map(|s| s.style.custom_properties.clone())
            });
            let values = rules
                .into_iter()
                .map(|(name, written)| {
                    // A `var()` stays one, for the runtime to resolve
                    // against what an ancestor holds after a script's write.
                    let value = match written {
                        Some(tokens) if contains_var_function(&tokens) => Some(tokens),
                        _ => custom.as_ref().and_then(|c| c.get(&name)).cloned(),
                    };
                    (name, value)
                })
                .collect();
            (node, values)
        })
        .collect()
}

/// `node`'s ancestors, each one counted in the tests that pin how many the
/// pass grouping walks.
fn walked_ancestors(doc: &Document, node: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    doc.ancestors(node).inspect(|_| {
        #[cfg(test)]
        crate::work::count_ancestor_step();
    })
}

/// `style` as clearing its `display` leaves it: unchanged when it declares
/// none, else the declarations CSSOM keeps, each `name: value;` (measured in
/// Chromium 158: `display: none; color: red;` reads `color: red;`). A custom
/// property's value goes back as Chromium writes it; another's stays as
/// written, so one CSSOM would normalize (`0` as `0px`) can still differ.
fn without_display(style: &str) -> Option<String> {
    let serialized: Vec<String> = kept_declarations(style)?
        .into_iter()
        .filter(|(name, _, _)| name != "display")
        .map(|(name, value, important)| match important {
            true => format!("{name}: {value} !important;"),
            false => format!("{name}: {value};"),
        })
        .collect();
    Some(serialized.join(" "))
}

/// The declarations CSSOM keeps of `style`, each `(name, value, important)`
/// in the order it writes them back, the important ones last, or `None`
/// when none is `display`. It keeps only the ones it parsed: not one holding
/// a bad string, a bad url, a closer of no open block or a `!` other than a
/// last `!important` (CSS Syntax 3, 5.4.6), and not an empty one but a
/// custom property's. A name declared twice stays once, where it was
/// declared last, unless only the first is important. Measured in Chromium
/// 158, the cases in `cascade/style_display_chromium.rs`.
fn kept_declarations(style: &str) -> Option<Vec<(String, String, bool)>> {
    let mut kept: Vec<(String, String, bool)> = Vec::new();
    for part in declarations(style) {
        let Some((colon, raw_colon)) = part.colon else {
            continue;
        };
        let (name, value) = (part.text[..colon].trim(), part.text[colon + 1..].trim());
        // Only a `!` outside strings and blocks with nothing but `important`
        // after it makes one important.
        let important = part
            .bang
            .filter(|&bang| custom_value(&part.raw[bang + 1..]).eq_ignore_ascii_case("important"));
        if part.bad || part.bangs > usize::from(important.is_some()) {
            continue;
        }
        let custom = name.starts_with("--");
        let value = match (custom, important) {
            (true, _) => {
                custom_value(&part.raw[raw_colon + 1..important.unwrap_or(part.raw.len())])
            }
            (false, Some(_)) => strip_important(value).unwrap_or(value).to_owned(),
            (false, None) => value.to_owned(),
        };
        if value.is_empty() && !custom {
            continue;
        }
        let name = match custom {
            true => name.to_owned(),
            false => name.to_ascii_lowercase(),
        };
        let important = important.is_some();
        if !important && kept.iter().any(|(n, _, i)| *n == name && *i) {
            continue;
        }
        kept.retain(|(n, _, _)| *n != name);
        kept.push((name, value, important));
    }
    if !kept.iter().any(|(name, _, _)| name == "display") {
        return None;
    }
    let (normal, important): (Vec<_>, Vec<_>) = kept.into_iter().partition(|(_, _, i)| !*i);
    Some(normal.into_iter().chain(important).collect())
}

/// A custom property's value, its text after the `:` with comments kept, as
/// Chromium 158 writes it back: as written but for whitespace and comments
/// at either end, found reading `url(` as text (`url(a/*b)` goes back as
/// `url(a`, `url(a/*b*/c)` whole). A last `\` that escapes nothing turns
/// into the quote of a string it ends, else U+FFFD; but after a `/` one left
/// before a newline stays, with that newline.
fn custom_value(raw: &str) -> String {
    let at = |i: usize| raw[i..].chars().next();
    let (mut i, mut start, mut end) = (0, None, 0);
    // Whether the last token is a string the text ends, and its quote; or
    // a `\` no escape follows.
    let (mut open_quote, mut lone) = (None, false);
    while let Some(c) = at(i) {
        if raw[i..].starts_with("/*") {
            i = raw[i + 2..].find("*/").map_or(raw.len(), |j| i + j + 4);
            continue;
        }
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        start.get_or_insert(i);
        (open_quote, lone) = (None, false);
        i += c.len_utf8();
        if c == '"' || c == '\'' {
            loop {
                match at(i) {
                    None => {
                        open_quote = Some(c);
                        break;
                    }
                    Some(s) if s == c => {
                        i += 1;
                        break;
                    }
                    Some('\\') => i += 1 + at(i + 1).map_or(0, char::len_utf8),
                    Some(s) => i += s.len_utf8(),
                }
            }
        } else if c == '\\' {
            match at(i) {
                Some(e) if !is_newline(e) => i += e.len_utf8(),
                _ => lone = true,
            }
        }
        end = i;
    }
    let Some(start) = start else {
        return String::new();
    };
    let mut value = raw[start..end].to_owned();
    if value.ends_with('\\') {
        match at(end) {
            Some(newline) if lone && value.contains('/') => value.push(newline),
            _ => {
                value.pop();
                value.push(open_quote.unwrap_or('\u{fffd}'));
            }
        }
    }
    value
}

/// One declaration of a `style` attribute as [`declarations`] reads it.
struct Declaration {
    /// Its text, comments a space each.
    text: String,
    /// Its text as written, comments too.
    raw: String,
    /// Where its first `:` is in `text` and in `raw`.
    colon: Option<(usize, usize)>,
    /// Where its last `!` outside strings, escapes and blocks is in `raw`.
    bang: Option<usize>,
    /// It holds a bad string, a bad url or a closer of no open block.
    bad: bool,
    /// Its `!`s outside strings, escapes and blocks.
    bangs: usize,
}

/// A declaration's text as [`declarations`] reads it, with and without its
/// comments.
#[derive(Default)]
struct Texts {
    text: String,
    raw: String,
}

impl Texts {
    fn push(&mut self, c: char) {
        self.text.push(c);
        self.raw.push(c);
    }
}

impl Extend<char> for Texts {
    fn extend<I: IntoIterator<Item = char>>(&mut self, chars: I) {
        for c in chars {
            self.push(c);
        }
    }
}

/// The declarations of a `style` attribute as CSS Syntax 3 reads them: split
/// at a `;` outside strings, escapes, comments, `url(` tokens and `()`, `[]`
/// and `{}` blocks. Measured in Chromium 158, the cases in
/// `cascade/style_display_chromium.rs`.
fn declarations(style: &str) -> Vec<Declaration> {
    let mut parts = Vec::new();
    let mut out = Texts::default();
    let (mut colon, mut bang, mut bad, mut bangs) = (None, None, false, 0);
    // The closers of the blocks open here, innermost last: a `]` inside
    // `(` closes nothing, and one with no block open is a token.
    let mut closers = Vec::new();
    // Whether what came last continues a name, escapes included: in
    // `a\75 url(` the space ends the escape, so `url(` goes on `auurl`.
    let mut in_name = false;
    let mut chars = style.chars().peekable();
    while let Some(c) = chars.next() {
        // An unquoted `url(` reads to its `)` as one token, comments, quotes
        // and `;` too: `url(/*)` names `/*` (CSS Syntax 3, 4.3.6).
        if !in_name && let Some(name) = unquoted_url(c, &chars) {
            out.push(c);
            out.extend(chars.by_ref().take(name));
            out.extend(std::iter::from_fn(|| {
                chars.next_if(char::is_ascii_whitespace)
            }));
            // Past the spaces that may open and close it, a space before
            // more, a quote, `(`, a non-printable or an escaped newline
            // makes it a bad url (4.3.6).
            let mut spaced = false;
            while let Some(c) = chars.next() {
                out.push(c);
                match c {
                    ')' => break,
                    _ if c.is_ascii_whitespace() => {
                        spaced = true;
                        continue;
                    }
                    '\\' => match chars.next_if(|e| !is_newline(*e)) {
                        Some(e) => out.push(e),
                        None => bad = true,
                    },
                    '"' | '\'' | '(' => bad = true,
                    _ if is_non_printable(c) => bad = true,
                    _ => {}
                }
                bad |= spaced;
            }
            in_name = false;
            continue;
        }
        match c {
            '\\' => {
                // The whole escape, hex digits and the space after them too.
                let mut taken = 0;
                let read = ident_char(&mut std::iter::once(c).chain(chars.clone()), &mut taken);
                out.push(c);
                out.extend(chars.by_ref().take(taken - 1));
                in_name = read.is_some();
            }
            '"' | '\'' => {
                out.push(c);
                // A newline ends a string unescaped, a bad string, and is the
                // whitespace after it; the end of the text ends one well.
                loop {
                    let Some(s) = chars.next_if(|s| !is_newline(*s)) else {
                        bad |= chars.peek().is_some();
                        break;
                    };
                    out.push(s);
                    if s == c {
                        break;
                    }
                    if s == '\\'
                        && let Some(e) = chars.next()
                    {
                        out.push(e);
                        if e == '\r' {
                            out.extend(chars.next_if_eq(&'\n'));
                        }
                    }
                }
                in_name = false;
            }
            // A comment is a space between the tokens on either side.
            '/' if chars.peek() == Some(&'*') => {
                out.raw.push(c);
                out.raw.push(chars.next().unwrap_or('*'));
                let mut last = ' ';
                for c in chars.by_ref() {
                    out.raw.push(c);
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                in_name = false;
                out.text.push(' ');
            }
            ';' if closers.is_empty() => {
                parts.push(Declaration {
                    text: std::mem::take(&mut out.text),
                    raw: std::mem::take(&mut out.raw),
                    colon: colon.take(),
                    bang: bang.take(),
                    bad: std::mem::take(&mut bad),
                    bangs: std::mem::take(&mut bangs),
                });
                in_name = false;
            }
            _ => {
                match c {
                    '(' => closers.push(')'),
                    '[' => closers.push(']'),
                    '{' => closers.push('}'),
                    ')' | ']' | '}' => match closers.last() == Some(&c) {
                        true => _ = closers.pop(),
                        false => bad = true,
                    },
                    '!' if closers.is_empty() => {
                        bangs += 1;
                        bang = Some(out.raw.len());
                    }
                    ':' if colon.is_none() => colon = Some((out.text.len(), out.raw.len())),
                    _ => {}
                }
                // `#` and `@` lead a hash or at-keyword's name: `#url(` is
                // no `url(` token.
                in_name =
                    c.is_alphanumeric() || matches!(c, '-' | '_' | '#' | '@') || !c.is_ascii();
                out.push(c);
            }
        }
    }
    parts.push(Declaration {
        text: out.text,
        raw: out.raw,
        colon,
        bang,
        bad,
        bangs,
    });
    parts.retain(|part| !part.text.trim().is_empty());
    parts
}

/// A newline as CSS reads one: `\r` and form feed are preprocessed into it.
fn is_newline(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\x0c')
}

/// A character CSS Syntax 3 calls non-printable (4.2): a control other than
/// tab and the newlines, or delete.
fn is_non_printable(c: char) -> bool {
    matches!(c, '\0'..='\x08' | '\x0b' | '\x0e'..='\x1f' | '\x7f')
}

/// When `first` and then `rest`, outside a name, open an unquoted `url(`
/// token, how many of `rest` run to and with its `(`: the name `url` in any
/// case and written with any escapes (`\75rl(`, `u\72 l(`), then `(` and a
/// first non-space that is not a quote (`url("…")` is a function).
fn unquoted_url(first: char, rest: &std::iter::Peekable<std::str::Chars<'_>>) -> Option<usize> {
    if !matches!(first, 'u' | 'U' | '\\') {
        return None;
    }
    let mut it = std::iter::once(first).chain(rest.clone());
    let mut taken = 0;
    for want in ['u', 'r', 'l'] {
        if !ident_char(&mut it, &mut taken)?.eq_ignore_ascii_case(&want) {
            return None;
        }
    }
    (it.next()? == '(').then_some(())?;
    taken += 1;
    match it.find(|c| !c.is_ascii_whitespace()) {
        Some('"' | '\'') => None,
        _ => Some(taken - 1),
    }
}

pub(crate) fn leading_name(text: &str) -> (String, usize) {
    let mut name = String::new();
    let mut rest = text.chars();
    loop {
        let before = rest.clone();
        let more = before.clone().next().is_some_and(|c| {
            c == '\\' || c == '-' || c == '_' || c.is_alphanumeric() || !c.is_ascii()
        });
        let mut taken = 0;
        match more.then(|| ident_char(&mut rest, &mut taken)).flatten() {
            Some(c) => name.push(c),
            None => {
                rest = before;
                break;
            }
        }
    }
    (name, text.len() - rest.as_str().len())
}

/// The next character of a name as CSS reads it, with `\` escapes decoded:
/// up to six hex digits and one whitespace after them, or the character
/// itself. `taken` counts the characters it reads; `None` when none is left
/// or an escaped newline ends the name.
fn ident_char(it: &mut (impl Iterator<Item = char> + Clone), taken: &mut usize) -> Option<char> {
    let c = it.next()?;
    *taken += 1;
    if c != '\\' {
        return Some(c);
    }
    let mut hex = 0_u32;
    let mut digits = 0;
    while digits < 6 {
        match it.clone().next() {
            Some(h) if h.is_ascii_hexdigit() => {
                hex = hex * 16 + h.to_digit(16)?;
                digits += 1;
                it.next();
                *taken += 1;
            }
            _ => break,
        }
    }
    if digits == 0 {
        let e = it.next()?;
        *taken += 1;
        return (!is_newline(e)).then_some(e);
    }
    if let Some(w) = it.clone().next().filter(char::is_ascii_whitespace) {
        it.next();
        *taken += 1;
        // CR LF is one newline, so one whitespace.
        if w == '\r' && it.clone().next() == Some('\n') {
            it.next();
            *taken += 1;
        }
    }
    Some(
        char::from_u32(hex)
            .filter(|&c| c != '\0')
            .unwrap_or('\u{FFFD}'),
    )
}

/// `value` without a trailing `!important`, when it has one.
fn strip_important(value: &str) -> Option<&str> {
    let bang = value.rfind('!')?;
    value[bang + 1..]
        .trim()
        .eq_ignore_ascii_case("important")
        .then(|| value[..bang].trim_end())
}

fn declares_display(decl: &ParsedDecl) -> bool {
    match &decl.value {
        DeclValue::Expanded(l, _) | DeclValue::Wide(l, _) => *l == Longhand::Display,
        DeclValue::PendingVar { target, .. } => *target == Longhand::Display,
        DeclValue::Custom { .. } => false,
    }
}

/// Parses inline styles, orders layers and indexes the rules of `sheets`.
pub(crate) fn prepare<'a>(
    doc: &'a Document,
    sheets: &'a [Stylesheet],
    viewport: &'a Viewport,
) -> Prepared<'a> {
    let ua_sheet = ua::stylesheet();
    let mut longhand_set: BTreeSet<Longhand> =
        statically_known_longhands().iter().copied().collect();

    // 1. Parse inline `style` attributes once up front in document order, collecting
    //    their diagnostics and discovering any referenced longhands.
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut inline_styles: Vec<Vec<ParsedDecl>> = vec![Vec::new(); doc.len()];
    let mut hint_styles: Vec<Vec<ParsedDecl>> = vec![Vec::new(); doc.len()];
    for node in doc.descendants(doc.root()) {
        let Some(elem) = doc.element(node) else {
            continue;
        };
        let hints = font_hints(elem)
            .map(|h| (h, "<font> attributes"))
            .or_else(|| {
                dimension_hints(elem).map(|h| {
                    let source = if elem.local_name() == "img" {
                        "<img> attributes"
                    } else {
                        "<video> attributes"
                    };
                    (h, source)
                })
            })
            .or_else(|| svg_hints(elem).map(|h| (h, "<svg> attributes")));
        if let Some((hints, source)) = hints {
            let (decls, _) = parse_inline_style(&hints, source, Origin::Author);
            for d in &decls {
                record_decl_longhand(d, &mut longhand_set);
            }
            hint_styles[node.index()] = decls;
        }
        if let Some(style_attr) = elem.attr("style")
            && !style_attr.trim().is_empty()
        {
            let source_label = match elem.id() {
                Some(id) => format!("style attribute of <{} id={id}>", elem.local_name()),
                None => format!("style attribute of <{}>", elem.local_name()),
            };
            let (decls, diags) = parse_inline_style(style_attr, &source_label, Origin::Author);
            for d in &decls {
                record_decl_longhand(d, &mut longhand_set);
            }
            inline_styles[node.index()] = decls;
            diagnostics.extend(diags);
        }
    }

    // 2. Build the document-wide author `@layer` tree from all active layer
    //    registrations and rules in stylesheet order.
    let mut author_layers = LayerTreeNode::default();
    for sheet in sheets {
        if sheet.origin == Origin::Author {
            for reg in &sheet.inner.layer_registrations {
                if media_all_match(&reg.media, viewport) {
                    author_layers.register_path(&reg.path);
                }
            }
            for rule in &sheet.inner.rules {
                if media_all_match(&rule.media, viewport)
                    && let Some(path) = &rule.layer
                {
                    author_layers.register_path(path);
                }
            }
        }
    }

    // 3. Index active rules from the UA stylesheet and author stylesheets, and
    //    collect active `@keyframes` and `@font-face` rules.
    let mut element_rules: RuleIndex<IndexedRule<'_>> = RuleIndex::new();
    let mut pseudo_rules: RuleIndex<(PseudoElement, IndexedRule<'_>)> = RuleIndex::new();
    let mut variant_prefixes: RuleIndex<PseudoState> = RuleIndex::new();
    let mut state_reach: BTreeMap<PseudoState, StateReach> = BTreeMap::new();
    let mut keyframes: BTreeMap<String, Vec<Keyframe>> = BTreeMap::new();
    let mut font_faces: Vec<FontFace> = Vec::new();
    let mut next_order: u32 = 0;

    let all_sheets = std::iter::once(ua_sheet).chain(sheets.iter());
    for sheet in all_sheets {
        for rule in &sheet.inner.rules {
            if !media_all_match(&rule.media, viewport) {
                continue;
            }
            for d in &rule.declarations {
                record_decl_longhand(d, &mut longhand_set);
            }

            let layer_key = if sheet.origin == Origin::Author {
                author_layers.key_for_path(rule.layer.as_deref())
            } else {
                LayerOrderKey::unlayered()
            };

            let decl_count = (rule.declarations.len() as u32).max(1);
            for sel in &rule.selectors {
                let base_order = next_order;
                next_order = next_order.saturating_add(decl_count);

                let indexed = IndexedRule {
                    origin: sheet.origin,
                    layer_key: layer_key.clone(),
                    specificity: sel.specificity,
                    base_order,
                    declarations: &rule.declarations,
                };

                note_state_reach(sel, &mut state_reach);
                if let Some(pe) = sel.pseudo_element {
                    pseudo_rules.insert(sel.without_pseudo_element(), (pe, indexed));
                } else {
                    element_rules.insert(sel.clone(), indexed);
                }

                // Seed dynamic state variant candidates from author rules.
                if sheet.origin == Origin::Author {
                    for (prefix_sel, st) in sel.dynamic_variants() {
                        variant_prefixes.insert(prefix_sel, st);
                    }
                }
            }
        }

        if sheet.origin == Origin::Author {
            for kf in &sheet.inner.keyframes {
                if media_all_match(&kf.media, viewport) {
                    keyframes.insert(kf.name.clone(), kf.keyframes.clone());
                }
            }
            for ff in &sheet.inner.font_faces {
                if media_all_match(&ff.media, viewport) {
                    font_faces.push(ff.font_face.clone());
                }
            }
        }
    }

    let mut ordered_longhands: Vec<Longhand> = longhand_set.into_iter().collect();
    ordered_longhands.sort_by_key(|&l| (properties::priority(l), l));
    let inherited_longhands: Vec<Longhand> = ordered_longhands
        .iter()
        .copied()
        .filter(|&l| properties::is_inherited(l))
        .collect();

    let engine = CascadeEngine {
        doc,
        viewport,
        initial_style: ComputedStyle::default(),
        ancestor_blooms: compute_ancestor_blooms(doc),
        dynamic_bloom: 0,
        dynamic_classes: Vec::new(),
        element_rules,
        pseudo_rules,
        variant_prefixes,
        state_reach,
        inline_styles,
        hint_styles,
        ordered_longhands,
        inherited_longhands,
    };

    Prepared {
        engine,
        diagnostics,
        keyframes,
        font_faces,
    }
}

impl CascadeEngine<'_> {
    /// The custom properties the rules matching `node` declare, its
    /// `style` attribute's left out, each with the tokens the winning
    /// declaration wrote (`None` for a CSS-wide keyword).
    fn rule_custom_declared(
        &self,
        node: NodeId,
        match_ctx: &MatchContext<'_>,
    ) -> BTreeMap<String, Option<String>> {
        let mut won: BTreeMap<String, (CascadeKey, Option<String>)> = BTreeMap::new();
        let Some(elem) = self.doc.element(node) else {
            return BTreeMap::new();
        };
        let bloom = self.ancestor_blooms[node.index()] | self.dynamic_bloom;
        self.element_rules.for_each_candidate_with(
            elem,
            bloom,
            self.extra_classes(node),
            |sel, rule| {
                if matches_selector(sel, node, match_ctx) {
                    for (offset, decl) in rule.declarations.iter().enumerate() {
                        if let DeclValue::Custom { name, value } = &decl.value {
                            let key = CascadeKey {
                                tier: OriginTier::of(rule.origin, decl.important),
                                is_inline_style: false,
                                layer_key: rule.layer_key.clone(),
                                specificity: rule.specificity,
                                order: rule.base_order.saturating_add(offset as u32),
                            };
                            let tokens = match value {
                                CustomDeclValue::Tokens(t) => Some(t.clone()),
                                CustomDeclValue::Wide(_) => None,
                            };
                            if won.get(name).is_none_or(|(k, _)| *k < key) {
                                won.insert(name.clone(), (key, tokens));
                            }
                        }
                    }
                }
            },
        );
        won.into_iter()
            .map(|(name, (_, tokens))| (name, tokens))
            .collect()
    }

    fn extra_classes(&self, node: NodeId) -> &[String] {
        self.dynamic_classes
            .get(node.index())
            .map_or(&[], Vec::as_slice)
    }

    /// Visits the selector of every element rule that could match `node`,
    /// counting the classes conditions may add.
    pub(crate) fn for_each_element_selector(
        &self,
        node: NodeId,
        elem: &Element,
        mut visit: impl FnMut(&Selector),
    ) {
        let bloom = self.ancestor_blooms[node.index()] | self.dynamic_bloom;
        self.element_rules.for_each_candidate_with(
            elem,
            bloom,
            self.extra_classes(node),
            |sel, _| {
                visit(sel);
            },
        );
    }

    fn parent_elements(&self) -> Vec<Option<NodeId>> {
        let mut parent_elements = vec![None; self.doc.len()];
        for node in self.doc.descendants(self.doc.root()) {
            parent_elements[node.index()] = self.doc.parent_element(node);
        }
        parent_elements
    }

    /// The cascade of the document as loaded, in pre-order.
    pub(crate) fn base_pass(&self) -> BasePass {
        #[cfg(test)]
        crate::work::count_base_pass();
        let doc = self.doc;
        let mut styles: Vec<Option<ElementStyle>> = vec![None; doc.len()];
        let mut hidden: Vec<Option<ElementStyle>> = vec![None; doc.len()];
        let mut element_cascades: Vec<Option<ElementCascade>> = vec![None; doc.len()];
        let mut root_font_size: f32 = self.initial_style.font_size;
        let mut variant_candidates: BTreeSet<(NodeId, PseudoState)> = BTreeSet::new();

        for child in doc.element_children(doc.root()) {
            self.compute_base_subtree(
                child,
                None,
                None,
                &mut root_font_size,
                &mut styles,
                &mut hidden,
                &mut element_cascades,
                &mut variant_candidates,
            );
        }
        BasePass {
            styles,
            hidden,
            element_cascades,
            root_font_size,
            variant_candidates,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ElementCascade {
    /// Winning action from the full base cascade for each longhand that had
    /// at least one matching declaration on this element.
    base_actions: BTreeMap<Longhand, ResolvedAction>,
    /// Winning action from `Origin::UserAgent` declarations on this element,
    /// used when a keyframe rolls back author + animation origins via `revert`.
    ua_actions: BTreeMap<Longhand, ResolvedAction>,
}

fn parent_element_of(map: &StyleMap, node: NodeId) -> Option<NodeId> {
    map.parent_elements.get(node.index()).copied().flatten()
}

fn enclosing_box_display_of(map: &StyleMap, node: NodeId) -> Option<Display> {
    let mut cur = parent_element_of(map, node);
    while let Some(pid) = cur {
        let pstyle = map.style(pid)?;
        if pstyle.display != Display::Contents {
            return Some(pstyle.display);
        }
        cur = parent_element_of(map, pid);
    }
    None
}

fn element_cascade_of(map: &StyleMap, node: NodeId) -> Option<&ElementCascade> {
    map.element_cascades
        .get(node.index())
        .and_then(Option::as_ref)
}

/// Applies a [`Keyframe`]'s declarations on top of `node`'s base [`ComputedStyle`].
pub(crate) fn keyframe_style(
    map: &StyleMap,
    node: NodeId,
    keyframe: &Keyframe,
) -> Option<ComputedStyle> {
    let base = map.style(node)?;
    let parent_id = parent_element_of(map, node);
    let is_root = parent_id.is_none();
    let enclosing_box_display = enclosing_box_display_of(map, node);

    if keyframe.declarations.is_empty() {
        let mut style = base.clone();
        apply_box_fixups(&mut style, is_root, enclosing_box_display);
        return Some(style);
    }

    let parent_style = parent_id.and_then(|pid| map.style(pid));
    let elem_cascade = element_cascade_of(map, node);

    let mut style = base.clone();
    let initial = ComputedStyle::default();

    // First update any custom properties declared inside the keyframe.
    for (name, raw_val) in &keyframe.declarations {
        if properties::kind(name) == PropertyKind::Custom {
            if let Some(kw) = CssWide::parse(raw_val) {
                match kw {
                    CssWide::Initial => {
                        style.custom_properties.remove(name);
                    }
                    CssWide::Inherit | CssWide::Unset | CssWide::Revert => {
                        if let Some(v) = parent_style.and_then(|p| p.custom_properties.get(name)) {
                            style.custom_properties.insert(name.clone(), v.clone());
                        } else {
                            style.custom_properties.remove(name);
                        }
                    }
                    CssWide::RevertLayer => {
                        if let Some(v) = base.custom_properties.get(name) {
                            style.custom_properties.insert(name.clone(), v.clone());
                        } else {
                            style.custom_properties.remove(name);
                        }
                    }
                }
            } else if let Some(resolved) = substitute_from_map(raw_val, &style.custom_properties) {
                style.custom_properties.insert(name.clone(), resolved);
            } else {
                style.custom_properties.remove(name);
            }
        }
    }

    // Collect winning `(Longhand, ResolvedAction)` from the keyframe declarations in order.
    let mut winners: BTreeMap<Longhand, ResolvedAction> = BTreeMap::new();
    for (name, raw_val) in &keyframe.declarations {
        match properties::kind(name) {
            PropertyKind::Longhand(_) | PropertyKind::Shorthand => {
                let effective = if contains_var_function(raw_val) {
                    let Some(sub) = substitute_from_map(raw_val, &style.custom_properties) else {
                        for l in properties::longhands_of(name) {
                            winners.insert(l, ResolvedAction::Unset);
                        }
                        continue;
                    };
                    sub
                } else {
                    raw_val.clone()
                };

                if let Some(kw) = CssWide::parse(&effective) {
                    for l in properties::longhands_of(name) {
                        let act = match kw {
                            CssWide::Initial => ResolvedAction::Initial,
                            CssWide::Inherit => ResolvedAction::Inherit,
                            CssWide::Unset => ResolvedAction::Unset,
                            // CSS Cascade 5 §7.3.4 & §7.3.5 Note: `revert` in `@keyframes`
                            // collapses the animation and author origins, rolling back to UA.
                            CssWide::Revert => elem_cascade
                                .and_then(|c| c.ua_actions.get(&l).cloned())
                                .unwrap_or(ResolvedAction::Unset),
                            // CSS Cascade 5 §7.3.5: the animation origin forms its own cascade
                            // layer for `revert-layer`, rolling back to the element's base cascade.
                            CssWide::RevertLayer => elem_cascade
                                .and_then(|c| c.base_actions.get(&l).cloned())
                                .unwrap_or(ResolvedAction::Unset),
                        };
                        winners.insert(l, act);
                    }
                } else if let Ok(expanded) = properties::expand(name, &effective) {
                    for (l, val) in expanded {
                        winners.insert(l, ResolvedAction::Value(val));
                    }
                }
            }
            _ => {}
        }
    }

    let mut combined: BTreeMap<Longhand, ResolvedAction> = elem_cascade
        .map(|c| c.base_actions.clone())
        .unwrap_or_default();
    for (l, act) in winners {
        combined.insert(l, act);
    }

    let mut ordered: Vec<(Longhand, ResolvedAction)> = combined.into_iter().collect();
    ordered.sort_by_key(|(l, _)| (properties::priority(*l), *l));

    let mut effective_root_fs = if map.root_font_size > 0.0 {
        map.root_font_size
    } else {
        16.0
    };
    let mut root_fs_updated = !is_root;
    let mut settled = false;

    for (l, action) in ordered {
        if !settled && properties::priority(l) > 0 {
            properties::settle_font_size(&mut style);
            settled = true;
        }
        if !root_fs_updated && properties::priority(l) > 0 {
            effective_root_fs = style.font_size;
            root_fs_updated = true;
        }
        let ctx = ComputeContext {
            parent: parent_style,
            root_font_size: effective_root_fs,
            viewport: &map.viewport,
        };
        apply_resolved_action(&mut style, l, action, parent_style, &initial, &ctx);
    }
    if !settled {
        properties::settle_font_size(&mut style);
    }

    apply_box_fixups(&mut style, is_root, enclosing_box_display);

    Some(style)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ResolvedAction {
    Initial,
    Inherit,
    Unset,
    Value(String),
}

/// Where a state variant's walk starts: the subtrees it cascades again, and
/// what they inherit from outside, which the state cannot change.
struct VariantStart<'s> {
    nodes: Vec<NodeId>,
    parent_style: Option<&'s ComputedStyle>,
    enclosing_box_display: Option<Display>,
}

impl<'a> CascadeEngine<'a> {
    /// The subtrees a state of `node` can change: `node`'s, with its following
    /// siblings' when `reach` says so, or the whole document's. Elements
    /// outside them match the same rules in the state as without it, so their
    /// base styles are what the walk inherits.
    fn variant_start<'s>(
        &self,
        node: NodeId,
        reach: StateReach,
        base_styles: &'s [Option<ElementStyle>],
    ) -> VariantStart<'s> {
        let doc = self.doc;
        let whole = || VariantStart {
            nodes: doc.element_children(doc.root()).collect(),
            parent_style: None,
            enclosing_box_display: None,
        };
        let nodes: Vec<NodeId> = match reach {
            StateReach::Document => return whole(),
            StateReach::Subtree => vec![node],
            StateReach::FollowingSiblings => std::iter::once(node)
                .chain(
                    doc.next_siblings(node)
                        .filter(|&n| doc.element(n).is_some()),
                )
                .collect(),
        };
        let Some(parent) = doc.parent_element(node) else {
            // The root: its walk is the document's.
            return VariantStart {
                nodes,
                parent_style: None,
                enclosing_box_display: None,
            };
        };
        let base = |n: NodeId| {
            base_styles
                .get(n.index())
                .and_then(Option::as_ref)
                .map(|es| &es.style)
        };
        // A box for `node` means its ancestors have boxes too.
        let Some(parent_style) = base(parent) else {
            return whole();
        };
        // What `compute_variant_subtree` passes its children: the nearest box
        // up the tree that is not `display: contents`.
        let mut enclosing_box_display = None;
        let mut at = Some(parent);
        while let Some(a) = at {
            let Some(style) = base(a) else {
                return whole();
            };
            if style.display != Display::Contents {
                enclosing_box_display = Some(style.display);
                break;
            }
            at = doc.parent_element(a);
        }
        VariantStart {
            nodes,
            parent_style: Some(parent_style),
            enclosing_box_display,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_base_subtree(
        &self,
        node: NodeId,
        parent_node: Option<NodeId>,
        enclosing_box_display: Option<Display>,
        root_font_size: &mut f32,
        styles: &mut [Option<ElementStyle>],
        hidden: &mut [Option<ElementStyle>],
        element_cascades: &mut [Option<ElementCascade>],
        variant_candidates: &mut BTreeSet<(NodeId, PseudoState)>,
    ) {
        let Some(elem) = self.doc.element(node) else {
            return;
        };

        let is_root = self.doc.parent(node) == Some(self.doc.root());
        let match_ctx = MatchContext {
            doc: self.doc,
            dynamic: None,
        };

        let mut elem_cascade = ElementCascade::default();
        let elem_style = {
            let parent_style = parent_node
                .and_then(|pid| {
                    styles[pid.index()]
                        .as_ref()
                        .or(hidden[pid.index()].as_ref())
                })
                .map(|es| &es.style);
            self.compute_single_element(
                node,
                elem,
                is_root,
                parent_style,
                enclosing_box_display,
                root_font_size,
                &match_ctx,
                Some(&mut elem_cascade),
            )
        };

        // An element with `display: none` and its entire subtree have no box
        // (`None` in `styles`) but keep their computed values in `hidden`.
        let parent_hidden = parent_node.is_some_and(|pid| hidden[pid.index()].is_some());
        if parent_hidden || elem_style.style.display == Display::None {
            styles[node.index()] = None;
            element_cascades[node.index()] = None;
            // A script can show the subtree; its states must exist by then.
            let bloom = self.ancestor_blooms[node.index()];
            self.variant_prefixes
                .for_each_candidate(elem, bloom, |prefix_sel, &state| {
                    if matches_selector(prefix_sel, node, &match_ctx) {
                        variant_candidates.insert((node, state));
                    }
                });
            let child_box_display = Some(elem_style.style.display);
            hidden[node.index()] = Some(elem_style);
            for child in self.doc.element_children(node) {
                self.compute_base_subtree(
                    child,
                    Some(node),
                    child_box_display,
                    root_font_size,
                    styles,
                    hidden,
                    element_cascades,
                    variant_candidates,
                );
            }
            return;
        }

        // Check whether `node` is a candidate condition element for any dynamic state variant.
        let bloom = self.ancestor_blooms[node.index()];
        self.variant_prefixes
            .for_each_candidate(elem, bloom, |prefix_sel, &state| {
                if matches_selector(prefix_sel, node, &match_ctx) {
                    variant_candidates.insert((node, state));
                }
            });

        let child_box_display = if elem_style.style.display == Display::Contents {
            enclosing_box_display
        } else {
            Some(elem_style.style.display)
        };

        styles[node.index()] = Some(elem_style);
        element_cascades[node.index()] = Some(elem_cascade);

        for child in self.doc.element_children(node) {
            self.compute_base_subtree(
                child,
                Some(node),
                child_box_display,
                root_font_size,
                styles,
                hidden,
                element_cascades,
                variant_candidates,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_variant_subtree(
        &self,
        node: NodeId,
        facts: &DynamicFacts,
        parent_style: Option<&ComputedStyle>,
        enclosing_box_display: Option<Display>,
        root_font_size: &mut f32,
        base_styles: &[Option<ElementStyle>],
        changed: &mut Vec<(NodeId, Box<ComputedStyle>)>,
    ) {
        let Some(elem) = self.doc.element(node) else {
            return;
        };

        let is_root = self.doc.parent(node) == Some(self.doc.root());
        let match_ctx = MatchContext {
            doc: self.doc,
            dynamic: Some(facts),
        };

        let variant_elem_style = self.compute_single_element(
            node,
            elem,
            is_root,
            parent_style,
            enclosing_box_display,
            root_font_size,
            &match_ctx,
            None,
        );

        let base_computed = base_styles
            .get(node.index())
            .and_then(Option::as_ref)
            .map(|es| &es.style);

        match base_computed {
            Some(base_s) => {
                if &variant_elem_style.style != base_s {
                    changed.push((node, Box::new(variant_elem_style.style.clone())));
                }
            }
            None => {
                // Element had `display: none` in base style; record it if it became visible!
                if variant_elem_style.style.display != Display::None {
                    changed.push((node, Box::new(variant_elem_style.style.clone())));
                }
            }
        }

        if variant_elem_style.style.display == Display::None {
            return;
        }

        let child_box_display = if variant_elem_style.style.display == Display::Contents {
            enclosing_box_display
        } else {
            Some(variant_elem_style.style.display)
        };

        for child in self.doc.element_children(node) {
            self.compute_variant_subtree(
                child,
                facts,
                Some(&variant_elem_style.style),
                child_box_display,
                root_font_size,
                base_styles,
                changed,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compute_single_element(
        &self,
        node: NodeId,
        elem: &Element,
        is_root: bool,
        parent_style: Option<&ComputedStyle>,
        enclosing_box_display: Option<Display>,
        root_font_size: &mut f32,
        match_ctx: &MatchContext<'_>,
        cascade_out: Option<&mut ElementCascade>,
    ) -> ElementStyle {
        #[cfg(test)]
        crate::work::count_style_compute();
        let bloom = self.ancestor_blooms[node.index()] | self.dynamic_bloom;
        let extra_classes = self.extra_classes(node);
        let mut matched_decls: Vec<(CascadeKey, &DeclValue)> = Vec::new();

        self.element_rules
            .for_each_candidate_with(elem, bloom, extra_classes, |sel, rule| {
                if matches_selector(sel, node, match_ctx) {
                    for (offset, decl) in rule.declarations.iter().enumerate() {
                        let key = CascadeKey {
                            tier: OriginTier::of(rule.origin, decl.important),
                            is_inline_style: false,
                            layer_key: rule.layer_key.clone(),
                            specificity: rule.specificity,
                            order: rule.base_order.saturating_add(offset as u32),
                        };
                        matched_decls.push((key, &decl.value));
                    }
                }
            });

        // Before any rule of the page's, so that any rule beats it, a
        // layered one too (measured in Chromium: `@layer x { img { height:
        // auto } }` beats `<img height>`): the empty key sorts before every
        // layer.
        for (offset, decl) in self.hint_styles[node.index()].iter().enumerate() {
            let key = CascadeKey {
                tier: OriginTier::of(Origin::Author, false),
                is_inline_style: false,
                layer_key: LayerOrderKey(Vec::new()),
                specificity: Specificity::default(),
                order: offset as u32,
            };
            matched_decls.push((key, &decl.value));
        }

        let inline = &self.inline_styles[node.index()];
        let inline_base_order = u32::MAX - (inline.len() as u32) - 1;
        for (offset, decl) in inline.iter().enumerate() {
            let key = CascadeKey {
                tier: OriginTier::of(Origin::Author, decl.important),
                is_inline_style: true,
                layer_key: LayerOrderKey::unlayered(),
                specificity: Specificity::default(),
                order: inline_base_order.saturating_add(offset as u32),
            };
            matched_decls.push((key, &decl.value));
        }

        let mut style = self.resolve_declarations_to_style(
            &matched_decls,
            is_root,
            parent_style,
            enclosing_box_display,
            root_font_size,
            cascade_out,
        );

        // A `display: none` element keeps its pseudo-elements: a state or
        // a script that shows it draws them (it has no box until then).

        // Pseudo-elements (`::before`, `::after`, `::placeholder`, `::marker`).
        let mut before_decls: Vec<(CascadeKey, &DeclValue)> = Vec::new();
        let mut after_decls: Vec<(CascadeKey, &DeclValue)> = Vec::new();
        let mut placeholder_decls: Vec<(CascadeKey, &DeclValue)> = Vec::new();
        let mut marker_decls: Vec<(CascadeKey, &DeclValue)> = Vec::new();
        let mut first_letter_decls: Vec<(CascadeKey, &DeclValue)> = Vec::new();
        let supports_placeholder =
            elem.is_html() && matches!(elem.local_name(), "input" | "textarea");

        self.pseudo_rules
            .for_each_candidate_with(elem, bloom, extra_classes, |sel, (pe, rule)| {
                if *pe == PseudoElement::Placeholder && !supports_placeholder {
                    return;
                }
                if matches_selector(sel, node, match_ctx) {
                    let target_vec = match pe {
                        PseudoElement::Before => &mut before_decls,
                        PseudoElement::After => &mut after_decls,
                        PseudoElement::Placeholder => &mut placeholder_decls,
                        PseudoElement::Marker => &mut marker_decls,
                        PseudoElement::FirstLetter => &mut first_letter_decls,
                    };
                    for (offset, decl) in rule.declarations.iter().enumerate() {
                        let key = CascadeKey {
                            tier: OriginTier::of(rule.origin, decl.important),
                            is_inline_style: false,
                            layer_key: rule.layer_key.clone(),
                            specificity: rule.specificity,
                            order: rule.base_order.saturating_add(offset as u32),
                        };
                        target_vec.push((key, &decl.value));
                    }
                }
            });

        let pseudo_enclosing = if style.display == Display::Contents {
            enclosing_box_display
        } else {
            Some(style.display)
        };

        let before = if before_decls.is_empty() {
            None
        } else {
            let mut fs = *root_font_size;
            let ps = self.resolve_declarations_to_style(
                &before_decls,
                false,
                Some(&style),
                pseudo_enclosing,
                &mut fs,
                None,
            );
            (ps.content.is_some() && ps.display != Display::None).then(|| Box::new(ps))
        };

        let after = if after_decls.is_empty() {
            None
        } else {
            let mut fs = *root_font_size;
            let ps = self.resolve_declarations_to_style(
                &after_decls,
                false,
                Some(&style),
                pseudo_enclosing,
                &mut fs,
                None,
            );
            (ps.content.is_some() && ps.display != Display::None).then(|| Box::new(ps))
        };

        let placeholder = if placeholder_decls.is_empty() {
            None
        } else {
            let mut fs = *root_font_size;
            let ps = self.resolve_declarations_to_style(
                &placeholder_decls,
                false,
                Some(&style),
                None,
                &mut fs,
                None,
            );
            (ps.display != Display::None).then(|| Box::new(ps))
        };

        let marker = if marker_decls.is_empty() || style.display != Display::ListItem {
            None
        } else {
            let mut fs = *root_font_size;
            Some(Box::new(self.resolve_declarations_to_style(
                &marker_decls,
                false,
                Some(&style),
                pseudo_enclosing,
                &mut fs,
                None,
            )))
        };

        let first_letter = if first_letter_decls.is_empty() {
            None
        } else {
            let mut fs = *root_font_size;
            Some(Box::new(self.resolve_declarations_to_style(
                &first_letter_decls,
                false,
                Some(&style),
                pseudo_enclosing,
                &mut fs,
                None,
            )))
        };

        // Ensure `style.content` on regular elements doesn't leak onto non-pseudo elements
        // unless set directly, keeping `style` intact as computed.
        let _ = &mut style;

        ElementStyle {
            style,
            before,
            after,
            placeholder,
            marker,
            first_letter,
        }
    }

    fn resolve_declarations_to_style(
        &self,
        matched_decls: &[(CascadeKey, &DeclValue)],
        is_root: bool,
        parent_style: Option<&ComputedStyle>,
        enclosing_box_display: Option<Display>,
        root_font_size: &mut f32,
        mut cascade_out: Option<&mut ElementCascade>,
    ) -> ComputedStyle {
        let mut style = self.initial_style.clone();

        // 1. Inherit custom properties from parent, then cascade & resolve `--*` on this element.
        if let Some(p) = parent_style {
            style.custom_properties = p.custom_properties.clone();
        }

        let mut custom_candidates: HashMap<&str, Vec<(CascadeKey, &CustomDeclValue)>> =
            HashMap::new();
        // Each longhand's candidates, in the order the longhands are computed
        // (`ordered_longhands`); hashing the ~170 longhands every element
        // cascade costs more than the cascade itself.
        let mut longhand_candidates: Vec<(Longhand, (CascadeKey, LonghandCandidate<'_>))> =
            Vec::with_capacity(matched_decls.len());

        for (key, decl_val) in matched_decls {
            match decl_val {
                DeclValue::Custom { name, value } => {
                    custom_candidates
                        .entry(name.as_str())
                        .or_default()
                        .push((key.clone(), value));
                }
                DeclValue::Expanded(l, val) => {
                    longhand_candidates
                        .push((*l, (key.clone(), LonghandCandidate::Expanded(val.as_str()))));
                }
                DeclValue::Wide(l, kw) => {
                    longhand_candidates.push((*l, (key.clone(), LonghandCandidate::Wide(*kw))));
                }
                DeclValue::PendingVar {
                    target,
                    prop_name,
                    raw_value,
                } => {
                    longhand_candidates.push((
                        *target,
                        (
                            key.clone(),
                            LonghandCandidate::PendingVar {
                                prop_name: prop_name.as_str(),
                                raw_value: raw_value.as_str(),
                            },
                        ),
                    ));
                }
            }
        }

        if !custom_candidates.is_empty() {
            resolve_element_custom_properties(
                &mut style.custom_properties,
                parent_style.map(|p| &p.custom_properties),
                custom_candidates,
            );
        }

        // 2. Pre-copy all inherited active longhands from `parent_style`.
        if let Some(p) = parent_style {
            for &l in &self.inherited_longhands {
                properties::copy(&mut style, p, l);
            }
        }

        // 3. Compute winning longhands in `properties::priority` order.
        // A stable sort keeps the declarations' order among equal keys, as
        // sorting each longhand's own list did.
        longhand_candidates.sort_by(|(la, (ka, _)), (lb, (kb, _))| {
            (properties::priority(*la), *la, ka).cmp(&(properties::priority(*lb), *lb, kb))
        });
        let (longhands, candidates): (Vec<Longhand>, Vec<_>) =
            longhand_candidates.into_iter().unzip();
        let mut at = 0;
        let mut root_fs_updated = !is_root;
        let mut settled = false;
        for &l in &self.ordered_longhands {
            if !settled && properties::priority(l) > 0 {
                properties::settle_font_size(&mut style);
                settled = true;
            }
            if !root_fs_updated && properties::priority(l) > 0 {
                *root_font_size = style.font_size;
                root_fs_updated = true;
            }

            // A longhand the engine does not compute is left out, as before.
            let rank = |c: Longhand| (properties::priority(c), c);
            at += longhands[at..]
                .iter()
                .take_while(|&&c| rank(c) < rank(l))
                .count();
            let start = at;
            at += longhands[at..].iter().take_while(|&&c| c == l).count();
            if at > start {
                let cands = &candidates[start..at];
                let author = cands
                    .last()
                    .is_some_and(|(k, _)| k.tier.origin() == Origin::Author);
                style.author_background |= author && properties::is_background(l);
                style.author_border |= author && properties::is_border(l);
                let action = select_winning_longhand_action(l, cands, &style.custom_properties);
                if let Some(casc) = cascade_out.as_deref_mut() {
                    casc.base_actions.insert(l, action.clone());
                    let ua_cands: Vec<(CascadeKey, LonghandCandidate<'_>)> = cands
                        .iter()
                        .filter(|(k, _)| k.tier.origin() == Origin::UserAgent)
                        .cloned()
                        .collect();
                    if !ua_cands.is_empty() {
                        let ua_action =
                            select_winning_longhand_action(l, &ua_cands, &style.custom_properties);
                        casc.ua_actions.insert(l, ua_action);
                    }
                }
                let compute_ctx = ComputeContext {
                    parent: parent_style,
                    root_font_size: *root_font_size,
                    viewport: self.viewport,
                };
                apply_resolved_action(
                    &mut style,
                    l,
                    action,
                    parent_style,
                    &self.initial_style,
                    &compute_ctx,
                );
            }
        }
        if !root_fs_updated {
            *root_font_size = style.font_size;
        }

        // 4. CSS Display 3 §2.7 & CSS 2.2 §9.7 computed-value fix-ups.
        apply_box_fixups(&mut style, is_root, enclosing_box_display);

        style
    }
}

#[derive(Clone, Copy)]
enum LonghandCandidate<'a> {
    Expanded(&'a str),
    Wide(CssWide),
    PendingVar {
        prop_name: &'a str,
        raw_value: &'a str,
    },
}

fn select_winning_longhand_action(
    target: Longhand,
    sorted_cands: &[(CascadeKey, LonghandCandidate<'_>)],
    custom_props: &BTreeMap<String, String>,
) -> ResolvedAction {
    let mut idx = sorted_cands.len();
    while idx > 0 {
        idx -= 1;
        let (key, cand) = &sorted_cands[idx];
        match *cand {
            LonghandCandidate::Expanded(val) => {
                return ResolvedAction::Value(val.to_owned());
            }
            LonghandCandidate::Wide(kw) => match kw {
                CssWide::Initial => return ResolvedAction::Initial,
                CssWide::Inherit => return ResolvedAction::Inherit,
                CssWide::Unset => return ResolvedAction::Unset,
                CssWide::Revert => {
                    if key.tier.origin() == Origin::UserAgent {
                        return ResolvedAction::Unset;
                    }
                    // Roll back to highest-precedence UA-origin declaration.
                    while idx > 0 && sorted_cands[idx - 1].0.tier.origin() != Origin::UserAgent {
                        idx -= 1;
                    }
                }
                CssWide::RevertLayer => {
                    let cur_bucket = key.bucket();
                    while idx > 0 && sorted_cands[idx - 1].0.bucket() == cur_bucket {
                        idx -= 1;
                    }
                }
            },
            LonghandCandidate::PendingVar {
                prop_name,
                raw_value,
            } => {
                let Some(substituted) = substitute_from_map(raw_value, custom_props) else {
                    return ResolvedAction::Unset;
                };
                let trimmed = substituted.trim();
                if trimmed.is_empty() {
                    return ResolvedAction::Unset;
                }
                if let Some(kw) = CssWide::parse(trimmed) {
                    match kw {
                        CssWide::Initial => return ResolvedAction::Initial,
                        CssWide::Inherit => return ResolvedAction::Inherit,
                        CssWide::Unset => return ResolvedAction::Unset,
                        CssWide::Revert => {
                            if key.tier.origin() == Origin::UserAgent {
                                return ResolvedAction::Unset;
                            }
                            while idx > 0
                                && sorted_cands[idx - 1].0.tier.origin() != Origin::UserAgent
                            {
                                idx -= 1;
                            }
                            continue;
                        }
                        CssWide::RevertLayer => {
                            let cur_bucket = key.bucket();
                            while idx > 0 && sorted_cands[idx - 1].0.bucket() == cur_bucket {
                                idx -= 1;
                            }
                            continue;
                        }
                    }
                }
                return match &*properties::expand_shared(prop_name, trimmed) {
                    Ok(pairs) => pairs
                        .iter()
                        .find(|(lh, _)| *lh == target)
                        .map_or(ResolvedAction::Unset, |(_, val)| {
                            ResolvedAction::Value(val.clone())
                        }),
                    Err(_) => ResolvedAction::Unset,
                };
            }
        }
    }
    ResolvedAction::Unset
}

fn apply_resolved_action(
    style: &mut ComputedStyle,
    l: Longhand,
    action: ResolvedAction,
    parent_style: Option<&ComputedStyle>,
    initial_style: &ComputedStyle,
    compute_ctx: &ComputeContext<'_>,
) {
    let apply_unset = |dst: &mut ComputedStyle| {
        if properties::is_inherited(l)
            && let Some(p) = parent_style
        {
            properties::copy(dst, p, l);
        } else {
            properties::copy(dst, initial_style, l);
        }
    };

    match action {
        ResolvedAction::Initial => properties::copy(style, initial_style, l),
        ResolvedAction::Inherit => {
            if let Some(p) = parent_style {
                properties::copy(style, p, l);
            } else {
                properties::copy(style, initial_style, l);
            }
        }
        ResolvedAction::Unset => apply_unset(style),
        ResolvedAction::Value(val) => {
            let _ = (compute_ctx.root_font_size, compute_ctx.viewport);
            if properties::compute(style, l, &val, compute_ctx).is_err() {
                apply_unset(style);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Custom Properties Cascade, Cycle Elimination & `var()` Substitution
// ---------------------------------------------------------------------------

fn resolve_element_custom_properties(
    target_map: &mut BTreeMap<String, String>,
    inherited_map: Option<&BTreeMap<String, String>>,
    candidates: HashMap<&str, Vec<(CascadeKey, &CustomDeclValue)>>,
) {
    let mut pending_tokens: HashMap<String, String> = HashMap::new();

    for (name, mut cands) in candidates {
        cands.sort_by(|(ka, _), (kb, _)| ka.cmp(kb));
        let winner = select_winning_custom_decl(&cands);
        match winner {
            None | Some(CustomDeclValue::Wide(CssWide::Inherit | CssWide::Unset)) => {
                if let Some(inh_val) = inherited_map.and_then(|m| m.get(name)) {
                    target_map.insert(name.to_owned(), inh_val.clone());
                } else {
                    target_map.remove(name);
                }
            }
            Some(CustomDeclValue::Wide(CssWide::Initial)) => {
                // `initial` on a custom property sets it to the guaranteed-invalid value.
                target_map.remove(name);
            }
            Some(CustomDeclValue::Wide(CssWide::Revert | CssWide::RevertLayer)) => {
                target_map.remove(name);
            }
            Some(CustomDeclValue::Tokens(raw)) => {
                if !contains_var_function(raw) {
                    target_map.insert(name.to_owned(), raw.clone());
                } else {
                    // Remove any inherited value while pending so guaranteed-invalid
                    // does not accidentally fall back to parent's value instead of `unset`!
                    target_map.remove(name);
                    pending_tokens.insert(name.to_owned(), raw.clone());
                }
            }
        }
    }

    if pending_tokens.is_empty() {
        return;
    }

    // Build directed `var()` dependency edges across `pending_tokens` (including
    // references inside fallback arguments, per CSS Custom Properties 1 §2.1).
    let mut edges: HashMap<String, Vec<String>> = HashMap::with_capacity(pending_tokens.len());
    for (prop, raw) in &pending_tokens {
        let mut refs = Vec::new();
        collect_all_var_references(raw, &mut refs);
        edges.insert(prop.clone(), refs);
    }

    // Mark every custom property that lies on a directed cycle (`prop ->+ prop`)
    // as guaranteed-invalid before substituting `var()`s.
    let mut cycled: HashSet<String> = HashSet::new();
    for start in pending_tokens.keys() {
        if can_reach_self(start, &edges) {
            cycled.insert(start.clone());
        }
    }
    for bad in &cycled {
        pending_tokens.remove(bad);
        target_map.remove(bad);
    }

    // `pending_tokens` is now a DAG; resolve with memoization.
    let mut memo: HashMap<String, Option<String>> = HashMap::with_capacity(pending_tokens.len());
    let keys: Vec<String> = pending_tokens.keys().cloned().collect();
    for k in keys {
        if let Some(val) = resolve_dag_var(&k, &pending_tokens, target_map, &mut memo) {
            target_map.insert(k, val);
        } else {
            target_map.remove(&k);
        }
    }
}

fn select_winning_custom_decl<'a>(
    sorted_cands: &[(CascadeKey, &'a CustomDeclValue)],
) -> Option<&'a CustomDeclValue> {
    let mut idx = sorted_cands.len();
    while idx > 0 {
        idx -= 1;
        let (key, val) = &sorted_cands[idx];
        match val {
            CustomDeclValue::Wide(CssWide::Revert) => {
                if key.tier.origin() == Origin::UserAgent {
                    return None;
                }
                while idx > 0 && sorted_cands[idx - 1].0.tier.origin() != Origin::UserAgent {
                    idx -= 1;
                }
            }
            CustomDeclValue::Wide(CssWide::RevertLayer) => {
                let cur_bucket = key.bucket();
                while idx > 0 && sorted_cands[idx - 1].0.bucket() == cur_bucket {
                    idx -= 1;
                }
            }
            other => return Some(other),
        }
    }
    None
}

fn collect_all_var_references(s: &str, out: &mut Vec<String>) {
    let mut pos = 0usize;
    while let Some(var_idx) = find_next_var_call(s, pos) {
        let args_start = var_idx + 4;
        let Some((first_arg, close_idx)) = parse_var_call_bounds(s, args_start) else {
            break;
        };
        let name = first_arg.trim();
        if name.starts_with("--") && !out.iter().any(|existing| existing == name) {
            out.push(name.to_owned());
        }
        // Inspect fallback arguments recursively as well.
        let after_first = args_start + first_arg.len();
        if after_first < close_idx {
            collect_all_var_references(&s[after_first + 1..close_idx], out);
        }
        pos = close_idx + 1;
    }
}

fn can_reach_self(start: &str, edges: &HashMap<String, Vec<String>>) -> bool {
    let Some(initial_neighbors) = edges.get(start) else {
        return false;
    };
    let mut visited: HashSet<&str> = HashSet::new();
    let mut stack: Vec<&str> = initial_neighbors.iter().map(String::as_str).collect();
    while let Some(cur) = stack.pop() {
        if cur == start {
            return true;
        }
        if !visited.insert(cur) {
            continue;
        }
        if let Some(next_list) = edges.get(cur) {
            for n in next_list {
                stack.push(n.as_str());
            }
        }
    }
    false
}

fn resolve_dag_var(
    name: &str,
    pending: &HashMap<String, String>,
    resolved_base: &BTreeMap<String, String>,
    memo: &mut HashMap<String, Option<String>>,
) -> Option<String> {
    if let Some(cached) = memo.get(name) {
        return cached.clone();
    }
    if let Some(raw) = pending.get(name) {
        let res = substitute_with_lookup(raw, &mut |dep| {
            resolve_dag_var(dep, pending, resolved_base, memo)
        });
        // Check whether a CSS-wide keyword resulted from `var()` substitution on a custom prop.
        let final_res = match res {
            Some(s) if CssWide::parse(&s) == Some(CssWide::Initial) => None,
            other => other,
        };
        memo.insert(name.to_owned(), final_res.clone());
        return final_res;
    }
    resolved_base.get(name).cloned()
}

pub(crate) fn substitute_from_map(
    raw: &str,
    custom_props: &BTreeMap<String, String>,
) -> Option<String> {
    substitute_with_lookup(raw, &mut |name| custom_props.get(name).cloned())
}

fn substitute_with_lookup<F>(raw: &str, lookup: &mut F) -> Option<String>
where
    F: FnMut(&str) -> Option<String>,
{
    let mut out = String::with_capacity(raw.len());
    let mut pos = 0usize;

    while let Some(var_idx) = find_next_var_call(raw, pos) {
        out.push_str(&raw[pos..var_idx]);
        if out.len() > MAX_VAR_EXPANSION_BYTES {
            return None;
        }

        let args_start = var_idx + 4;
        let (first_arg, close_idx) = parse_var_call_bounds(raw, args_start)?;
        let var_name = first_arg.trim();
        let after_first = args_start + first_arg.len();
        let fallback_slice = (after_first < close_idx).then(|| &raw[after_first + 1..close_idx]);

        if let Some(val) = lookup(var_name) {
            push_token_safe(&mut out, &val);
        } else {
            let fb = fallback_slice?;
            let resolved_fb = substitute_with_lookup(fb, lookup)?;
            push_token_safe(&mut out, resolved_fb.trim());
        }

        if out.len() > MAX_VAR_EXPANSION_BYTES {
            return None;
        }
        pos = close_idx + 1;
    }

    out.push_str(&raw[pos..]);
    if out.len() > MAX_VAR_EXPANSION_BYTES {
        return None;
    }
    Some(out)
}

/// Appends substituted token text, inserting an ASCII space only when adjacent
/// identifier/number/dimension bytes would otherwise merge into a single token.
fn push_token_safe(dst: &mut String, piece: &str) {
    if piece.is_empty() {
        return;
    }
    if let (Some(&last_b), Some(&first_b)) = (dst.as_bytes().last(), piece.as_bytes().first())
        && is_token_join_hazard(last_b)
        && is_token_join_hazard(first_b)
    {
        dst.push(' ');
    }
    dst.push_str(piece);
}

fn is_token_join_hazard(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'%' | b'#') || b >= 0x80
}

// ---------------------------------------------------------------------------
// Computed-Value Box Fix-ups (CSS Display Level 3 §2.7 & CSS 2.2 §9.7)
// ---------------------------------------------------------------------------

fn apply_box_fixups(
    style: &mut ComputedStyle,
    is_root: bool,
    enclosing_box_display: Option<Display>,
) {
    // A `visible` axis beside one that scrolls, `hidden` included, computes to
    // `auto` (CSS Overflow 3 §3.1), with `display: none` too; `clip` stays.
    let scrolls = |o| matches!(o, Overflow::Hidden | Overflow::Scroll | Overflow::Auto);
    if style.overflow_x == Overflow::Visible && scrolls(style.overflow_y) {
        style.overflow_x = Overflow::Auto;
    } else if style.overflow_y == Overflow::Visible && scrolls(style.overflow_x) {
        style.overflow_y = Overflow::Auto;
    }
    if style.display == Display::None {
        return;
    }

    let is_abs_or_fixed = matches!(style.position, Position::Absolute | Position::Fixed);
    if is_abs_or_fixed {
        style.float = Float::None;
    }

    let is_flex_or_grid_item = matches!(
        enclosing_box_display,
        Some(Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid)
    );

    if is_root || is_abs_or_fixed || style.float != Float::None || is_flex_or_grid_item {
        style.blockified_inline = matches!(style.display, Display::Inline | Display::InlineBlock);
        style.display = blockify_display(style.display, is_root);
    }
}

fn blockify_display(d: Display, is_root: bool) -> Display {
    match d {
        Display::None => Display::None,
        // `display: contents` blockifies to `block` on the root element, but remains
        // `contents` on non-root elements (their children become the flex/grid items).
        Display::Contents => {
            if is_root {
                Display::Block
            } else {
                Display::Contents
            }
        }
        Display::InlineFlex => Display::Flex,
        Display::InlineGrid => Display::Grid,
        Display::InlineTable => Display::Table,
        Display::Inline
        | Display::InlineBlock
        | Display::TableRowGroup
        | Display::TableHeaderGroup
        | Display::TableFooterGroup
        | Display::TableRow
        | Display::TableCell
        | Display::TableColumnGroup
        | Display::TableColumn
        | Display::TableCaption => Display::Block,
        Display::Block
        | Display::Flex
        | Display::Grid
        | Display::FlowRoot
        | Display::ListItem
        | Display::Table => d,
    }
}

fn media_all_match(media_stack: &[MediaQueryList], viewport: &Viewport) -> bool {
    media_stack.iter().all(|m| m.matches(viewport))
}

fn record_decl_longhand(decl: &ParsedDecl, out: &mut BTreeSet<Longhand>) {
    match &decl.value {
        DeclValue::Expanded(l, _) | DeclValue::Wide(l, _) => {
            out.insert(*l);
        }
        DeclValue::PendingVar { target, .. } => {
            out.insert(*target);
        }
        DeclValue::Custom { .. } => {}
    }
}

/// The page's cascade layers as numbers: a higher one wins among normal
/// declarations.
pub(crate) struct LayerRanks {
    tree: LayerTreeNode,
    keys: Vec<LayerOrderKey>,
}

impl LayerRanks {
    pub(crate) fn rank(&self, path: &[LayerSegment]) -> Option<u32> {
        let key = self.tree.key_for_path(Some(path));
        self.keys
            .iter()
            .position(|k| *k == key)
            .and_then(|at| u32::try_from(at).ok())
    }
}

pub(crate) fn layer_ranks(sheets: &[Stylesheet], viewport: &Viewport) -> LayerRanks {
    let mut tree = LayerTreeNode::default();
    let author = || sheets.iter().filter(|s| s.origin == Origin::Author);
    for sheet in author() {
        for reg in &sheet.inner.layer_registrations {
            if media_all_match(&reg.media, viewport) {
                tree.register_path(&reg.path);
            }
        }
        for rule in &sheet.inner.rules {
            if media_all_match(&rule.media, viewport)
                && let Some(path) = &rule.layer
            {
                tree.register_path(path);
            }
        }
    }
    let mut keys: Vec<LayerOrderKey> = author()
        .flat_map(|s| s.inner.rules.iter())
        .filter_map(|r| r.layer.as_deref())
        .map(|path| tree.key_for_path(Some(path)))
        .collect();
    keys.sort();
    keys.dedup();
    LayerRanks { tree, keys }
}

#[cfg(test)]
mod sheet_vars_work;
#[cfg(test)]
#[rustfmt::skip]
mod style_display_chromium;
#[cfg(test)]
mod variant_work;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Length, LengthAuto, LengthPercentage, Rgba, Size};

    /// Clearing `display` writes the normal declarations, then the
    /// important ones, and a later normal one never replaces an important
    /// one: what Chromium 158 writes back for each.
    #[test]
    fn clearing_display_writes_back_what_chromium_writes() {
        for (style, chromium) in [
            (
                "color:red !important;display:none;color:blue",
                "color: red !important;",
            ),
            ("--a:x !important;--a:y;display:none", "--a: x !important;"),
            ("--a:y;--a:x !important;display:none", "--a: x !important;"),
            (
                "--a:x !important;--a:y !important;display:none",
                "--a: y !important;",
            ),
            (
                "--a:x !important;--b:x;display:none;color:red",
                "--b: x; color: red; --a: x !important;",
            ),
        ] {
            assert_eq!(without_display(style).as_deref(), Some(chromium), "{style}");
        }
    }

    /// Each recorded `style` text declares `display` here when it does in
    /// Chromium: the tokenizer's edges by name, then seed 51's generated run.
    #[test]
    fn a_style_attribute_declares_display_where_chromium_reads_one() {
        use super::style_display_chromium::{GENERATED, NAMED};
        let differ: Vec<_> = NAMED
            .iter()
            .chain(GENERATED)
            .filter(|(style, written)| without_display(style).as_deref() != *written)
            .collect();
        assert!(
            differ.is_empty(),
            "{} of {} recorded texts differ from Chromium (text, what Chromium writes back): {differ:#?}",
            differ.len(),
            NAMED.len() + GENERATED.len(),
        );
    }

    #[test]
    fn blockification_rules_per_css_display_3() {
        let mut s = ComputedStyle {
            display: Display::Inline,
            position: Position::Absolute,
            float: Float::Left,
            ..ComputedStyle::default()
        };
        apply_box_fixups(&mut s, false, None);
        assert_eq!(s.display, Display::Block);
        assert_eq!(s.float, Float::None);

        let mut flex_child = ComputedStyle {
            display: Display::InlineFlex,
            ..ComputedStyle::default()
        };
        apply_box_fixups(&mut flex_child, false, Some(Display::Flex));
        assert_eq!(flex_child.display, Display::Flex);

        let mut floated = ComputedStyle {
            display: Display::Inline,
            float: Float::Right,
            ..ComputedStyle::default()
        };
        apply_box_fixups(&mut floated, false, None);
        assert_eq!(floated.display, Display::Block);
        assert_eq!(floated.float, Float::Right);

        let mut root_contents = ComputedStyle {
            display: Display::Contents,
            ..ComputedStyle::default()
        };
        apply_box_fixups(&mut root_contents, true, None);
        assert_eq!(root_contents.display, Display::Block);
    }

    #[test]
    fn a_visible_axis_beside_a_scrolling_one_computes_to_auto() {
        // Chromium 158's getComputedStyle for each: a `visible` axis beside a
        // `hidden`, `scroll` or `auto` one is `auto` (CSS Overflow 3 §3);
        // `clip` stays, and so does `visible` beside it.
        use Overflow::{Auto, Clip, Hidden, Scroll, Visible};
        let cases: &[(&str, Overflow, Overflow)] = &[
            ("overflow-x:hidden", Hidden, Auto),
            ("overflow-y:hidden", Auto, Hidden),
            ("overflow-x:visible;overflow-y:scroll", Auto, Scroll),
            ("overflow-x:clip", Clip, Visible),
            ("overflow-x:clip;overflow-y:auto", Clip, Auto),
            ("overflow-x:scroll;overflow-y:clip", Scroll, Clip),
            ("overflow:hidden", Hidden, Hidden),
        ];
        let body: String = cases
            .iter()
            .enumerate()
            .map(|(i, (style, _, _))| format!("<div id=\"d{i}\" style=\"{style}\"></div>"))
            .collect();
        let doc = Document::parse(&format!("<!doctype html><body>{body}</body>"));
        let map = compute_styles(&doc, &[], &Viewport::default());
        for (i, (style, x, y)) in cases.iter().enumerate() {
            let id = format!("d{i}");
            let s = map
                .style(doc.element_by_id(&id).expect("div"))
                .expect("style");
            assert_eq!((s.overflow_x, s.overflow_y), (*x, *y), "{style}");
        }
        // A box that is not drawn has no style in the map; its pair is still
        // computed, as `getComputedStyle` gives it.
        let mut none = ComputedStyle {
            display: Display::None,
            overflow_x: Hidden,
            ..ComputedStyle::default()
        };
        apply_box_fixups(&mut none, false, None);
        assert_eq!((none.overflow_x, none.overflow_y), (Hidden, Auto));
    }

    #[test]
    fn font_attributes_are_presentational_hints() {
        // Chromium's box for p115r in tests/inline_runs/chromium.json is 11 high: 10 px.
        let doc = Document::parse(
            r#"<!doctype html><body><font id="a" size="1" color="red" face="serif">x</font>
            <font id="b" size="7" style="font-size:20px">y</font></body>"#,
        );
        let map = compute_styles(&doc, &[], &Viewport::default());
        let of = |id: &str| map.style(doc.element_by_id(id).expect(id)).expect(id);
        assert_eq!(of("a").font_size, 10.0);
        assert_eq!(of("a").font_family, vec!["serif".to_owned()]);
        assert_eq!(of("b").font_size, 20.0);
    }

    #[test]
    fn html_dimension_values_parse_as_html_parses_them() {
        use HtmlDimension::{Length, Percentage};
        assert_eq!(html_dimension("80junk"), Some(Length(80.0)));
        assert_eq!(html_dimension(" 30.5"), Some(Length(30.5)));
        assert_eq!(html_dimension("60e1"), Some(Length(60.0)));
        assert_eq!(html_dimension("45."), Some(Length(45.0)));
        assert_eq!(html_dimension("40.5px"), Some(Length(40.5)));
        assert_eq!(html_dimension("50%"), Some(Percentage(50.0)));
        assert_eq!(html_dimension("50.%"), Some(Percentage(50.0)));
        assert_eq!(html_dimension("+80"), None);
        assert_eq!(html_dimension(".5"), None);
        assert_eq!(html_dimension(""), None);
    }

    #[test]
    fn img_dimension_attributes_are_presentational_hints() {
        let doc = Document::parse(
            r#"<!doctype html><body>
            <img id="a" width="400" height="400" style="width:100%;height:auto">
            <img id="b" width="400" height=" 30.5px">
            <img id="c" width="50%" height="x">
            <img id="d" class="auto" width="120" height="400">
            <img id="e" width="50.%" height="50."></body>"#,
        );
        let css = "@layer base { .auto { height: auto } }";
        let (sheet, _) = Stylesheet::parse(css, Origin::Author, "hints.css", None);
        let map = compute_styles(&doc, &[sheet], &Viewport::default());
        let of = |id: &str| map.style(doc.element_by_id(id).expect(id)).expect(id);
        assert_eq!(of("a").height, Size::Auto);
        assert_eq!(
            of("a").width,
            Size::Length(Length::Linear(LengthPercentage::percent(100.0)))
        );
        assert_eq!(of("b").width, Size::Length(Length::px(400.0)));
        assert_eq!(of("b").height, Size::Length(Length::px(30.5)));
        assert_eq!(
            of("c").width,
            Size::Length(Length::Linear(LengthPercentage::percent(50.0)))
        );
        assert_eq!(of("c").height, Size::Auto);
        assert_eq!(of("d").height, Size::Auto, "a layered rule beats a hint");
        assert_eq!(of("d").width, Size::Length(Length::px(120.0)));
        // As Chromium: a `.` with no digits after it still comes before the unit.
        assert_eq!(
            of("e").width,
            Size::Length(Length::Linear(LengthPercentage::percent(50.0)))
        );
        assert_eq!(of("e").height, Size::Length(Length::px(50.0)));
    }

    #[test]
    fn svg_size_attributes_are_presentational_hints() {
        // Chromium: a 16×16 svg in a stretching flex row stays 16 high.
        let doc = Document::parse(
            r#"<!doctype html><body><svg id="a" width="16" height="16"></svg>
            <svg id="b" width="50%" height="2em" style="height:20px"></svg>
            <svg id="c" width="wide"></svg>
            <svg id="d" width="16;display:none" height=" 8 "></svg>
            <svg id="e" width="1e1" height="1.5e"></svg></body>"#,
        );
        let map = compute_styles(&doc, &[], &Viewport::default());
        let of = |id: &str| map.style(doc.element_by_id(id).expect(id)).expect(id);
        assert_eq!(of("a").width, Size::Length(Length::px(16.0)));
        assert_eq!(of("a").height, Size::Length(Length::px(16.0)));
        // A percentage stays one; the style attribute wins over the hint.
        assert!(matches!(&of("b").width, Size::Length(l) if l.as_px().is_none()));
        assert_eq!(of("b").height, Size::Length(Length::px(20.0)));
        assert_eq!(of("c").width, Size::Auto);
        // One length or nothing: the rest of the value declares nothing.
        assert_ne!(of("d").display, crate::Display::None);
        assert_eq!(of("d").width, Size::Auto);
        assert_eq!(of("d").height, Size::Length(Length::px(8.0)));
        assert_eq!(of("e").width, Size::Length(Length::px(10.0)));
        assert_eq!(of("e").height, Size::Auto, "`e` is no unit");
    }

    #[test]
    fn a_layered_rule_beats_a_presentational_hint() {
        // Chromium: `@layer theme { svg { width: 32px } }` draws a
        // `<svg width=16>` 32 wide, and `<font size=7>` takes a layered size.
        let doc = Document::parse(
            r#"<!doctype html><body><svg id="a" width="16" height="16"></svg>
            <font id="f" size="7">x</font></body>"#,
        );
        let css = "@layer theme { svg { width: 32px } font { font-size: 11px } }";
        let (sheet, diags) = Stylesheet::parse(css, Origin::Author, "test.css", None);
        assert!(diags.is_empty(), "{diags:?}");
        let map = compute_styles(&doc, &[sheet], &Viewport::default());
        let of = |id: &str| map.style(doc.element_by_id(id).expect(id)).expect(id);
        assert_eq!(of("a").width, Size::Length(Length::px(32.0)));
        assert_eq!(of("a").height, Size::Length(Length::px(16.0)));
        assert_eq!(of("f").font_size, 11.0);
    }

    #[test]
    fn ua_defaults_cascade_layers_vars_and_state_variants() {
        let doc = Document::parse(
            r#"<!doctype html>
            <html>
              <head><title>Hidden Title</title></head>
              <body>
                <h1 id="h1">Title</h1>
                <div id="hidden-div" hidden><span id="inside-hidden">x</span></div>
                <div id="card" class="card">
                  <span id="title" class="title">Card Title</span>
                </div>
                <button id="btn" class="btn" style="margin-top: 12px">Go</button>
              </body>
            </html>"#,
        );

        let css = r#"
            @layer theme, components;
            @layer components {
                .btn { color: rgb(10, 20, 30); margin-top: 4px; }
            }
            @layer theme {
                .btn { color: rgb(200, 0, 0) !important; }
            }
            :root {
                --brand: rgb(0, 128, 255);
                --bad-a: var(--bad-b, red);
                --bad-b: var(--bad-a, blue);
            }
            .card {
                display: flex;
                color: var(--brand);
                margin-top: var(--bad-a);
            }
            .card:hover .title {
                color: rgb(255, 100, 0);
            }
            .btn:hover {
                margin-top: 24px;
            }
        "#;

        let (sheet, diags) = Stylesheet::parse(css, Origin::Author, "test.css", None);
        assert!(diags.is_empty(), "unexpected parse diags: {diags:?}");
        let vp = Viewport::default();
        let map = compute_styles(&doc, &[sheet], &vp);
        assert!(
            map.diagnostics.is_empty(),
            "unexpected cascade diags: {:?}",
            map.diagnostics
        );

        // UA defaults: body margin-top == 8px, h1 font-size == 2em == 32px, hidden == None.
        let body = doc.body().expect("body");
        assert_eq!(
            map.style(body).expect("body style").margin.top,
            LengthAuto::Length(crate::Length::px(8.0))
        );
        let h1 = doc.element_by_id("h1").expect("h1");
        assert_eq!(map.style(h1).expect("h1 style").font_size, 32.0);

        let hidden_div = doc.element_by_id("hidden-div").expect("hidden-div");
        let inside_hidden = doc.element_by_id("inside-hidden").expect("inside-hidden");
        assert!(map.get(hidden_div).is_none());
        assert!(map.get(inside_hidden).is_none());

        // `.card` has `--brand` resolved, `--bad-a` cycle -> unset (0px), and flex child `.title`
        // blockified from inline -> block!
        let card = doc.element_by_id("card").expect("card");
        let title = doc.element_by_id("title").expect("title");
        assert_eq!(
            map.style(card).expect("card style").color,
            Rgba::new(0, 128, 255, 255)
        );
        assert_eq!(
            map.style(card).expect("card style").margin.top,
            LengthAuto::Length(crate::Length::px(0.0))
        );
        assert_eq!(
            map.style(title).expect("title style").display,
            Display::Block
        );

        // `@layer theme` was declared BEFORE `components`, so its `!important` beats `components`,
        // and inline `style="margin-top: 12px"` beats normal `.btn { margin-top: 4px }` AND
        // even beats `.btn:hover { margin-top: 24px }` (normal selector vs inline style)!
        let btn = doc.element_by_id("btn").expect("btn");
        assert_eq!(
            map.style(btn).expect("btn style").color,
            Rgba::new(200, 0, 0, 255)
        );
        assert_eq!(
            map.style(btn).expect("btn style").margin.top,
            LengthAuto::Length(crate::Length::px(12.0))
        );

        // State variants: `.card:hover` changes `#title`'s color!
        let card_variants: Vec<&StateVariant> = map.variants_of(card).collect();
        assert_eq!(card_variants.len(), 1);
        assert_eq!(card_variants[0].state, PseudoState::Hover);
        assert_eq!(card_variants[0].changed.len(), 1);
        assert_eq!(card_variants[0].changed[0].0, title);
        assert_eq!(
            card_variants[0].changed[0].1.color,
            Rgba::new(255, 100, 0, 255)
        );
    }

    #[test]
    fn keyframe_style_box_fixups_positioned_floated_root_flex_and_grid_items() {
        let doc = Document::parse(
            r#"<!doctype html><html id="root"><body>
                <div id="abs-el"></div>
                <div id="fixed-el"></div>
                <div id="float-el"></div>
                <div id="flex-parent" style="display: flex"><span id="flex-item"></span></div>
                <div id="grid-parent">
                    <span id="grid-item"></span>
                    <div id="contents-wrap"><span id="contents-grid-item"></span></div>
                </div>
            </body></html>"#,
        );
        let css = r#"
            @keyframes inline-kf {
                to { display: inline; }
            }
            @keyframes abs-kf {
                to { position: absolute; }
            }
        "#;
        let (sheet, _) = Stylesheet::parse(css, Origin::Author, "kf_box.css", None);
        let mut map = compute_styles(&doc, &[sheet], &Viewport::default());
        let kf = map.keyframes["inline-kf"][0].clone();
        let abs_kf_rule = map.keyframes["abs-kf"][0].clone();

        let root = doc.element_by_id("root").expect("root");
        let abs_el = doc.element_by_id("abs-el").expect("abs-el");
        let fixed_el = doc.element_by_id("fixed-el").expect("fixed-el");
        let float_el = doc.element_by_id("float-el").expect("float-el");
        let flex_item = doc.element_by_id("flex-item").expect("flex-item");
        let grid_parent = doc.element_by_id("grid-parent").expect("grid-parent");
        let grid_item = doc.element_by_id("grid-item").expect("grid-item");
        let contents_wrap = doc.element_by_id("contents-wrap").expect("contents-wrap");
        let contents_grid_item = doc
            .element_by_id("contents-grid-item")
            .expect("contents-grid-item");

        // Configure position/float/grid states supported on ComputedStyle in Part A.
        let abs_base = &mut map.styles[abs_el.index()]
            .as_mut()
            .expect("element style")
            .style;
        abs_base.position = Position::Absolute;
        abs_base.float = Float::Left;

        let fixed_base = &mut map.styles[fixed_el.index()]
            .as_mut()
            .expect("element style")
            .style;
        fixed_base.position = Position::Fixed;
        fixed_base.float = Float::Left;

        let float_base = &mut map.styles[float_el.index()]
            .as_mut()
            .expect("element style")
            .style;
        float_base.position = Position::Static;
        float_base.float = Float::Left;

        map.styles[grid_parent.index()]
            .as_mut()
            .expect("element style")
            .style
            .display = Display::Grid;
        map.styles[contents_wrap.index()]
            .as_mut()
            .expect("element style")
            .style
            .display = Display::Contents;

        // 1. position: absolute + float: left + keyframe display: inline -> blockified, float: none
        let abs_kf = map.keyframe_style(abs_el, &kf).expect("abs kf");
        assert_eq!(abs_kf.display, Display::Block);
        assert_eq!(abs_kf.float, Float::None);

        // 2. position: fixed + float: left + keyframe display: inline -> blockified, float: none
        let fixed_kf = map.keyframe_style(fixed_el, &kf).expect("fixed kf");
        assert_eq!(fixed_kf.display, Display::Block);
        assert_eq!(fixed_kf.float, Float::None);

        // 3. float: left (static) + keyframe display: inline -> blockified, float stays left
        let float_kf = map.keyframe_style(float_el, &kf).expect("float kf");
        assert_eq!(float_kf.display, Display::Block);
        assert_eq!(float_kf.float, Float::Left);

        // 3b. float: left (static) + keyframe position: absolute -> float: none (CSS 2.1 §9.7)
        let float_abs_kf = map
            .keyframe_style(float_el, &abs_kf_rule)
            .expect("float abs kf");
        assert_eq!(float_abs_kf.position, Position::Absolute);
        assert_eq!(float_abs_kf.float, Float::None);

        // 4. Root element + keyframe display: inline -> blockified
        let root_kf = map.keyframe_style(root, &kf).expect("root kf");
        assert_eq!(root_kf.display, Display::Block);

        // 5. Flex item + keyframe display: inline -> blockified
        let flex_kf = map.keyframe_style(flex_item, &kf).expect("flex kf");
        assert_eq!(flex_kf.display, Display::Block);

        // 6. Grid item (direct and via display: contents) + keyframe display: inline -> blockified
        let grid_kf = map.keyframe_style(grid_item, &kf).expect("grid kf");
        assert_eq!(grid_kf.display, Display::Block);
        let contents_grid_kf = map
            .keyframe_style(contents_grid_item, &kf)
            .expect("contents grid kf");
        assert_eq!(contents_grid_kf.display, Display::Block);
    }

    #[test]
    fn keyframe_style_independent_maps_and_clones_do_not_cross_contaminate() {
        let doc_a =
            Document::parse(r#"<!doctype html><html><body><h1 id="t">A</h1></body></html>"#);
        let doc_b =
            Document::parse(r#"<!doctype html><html><body><span id="t">B</span></body></html>"#);
        let target_a = doc_a.element_by_id("t").expect("target_a");
        let target_b = doc_b.element_by_id("t").expect("target_b");
        assert_eq!(target_a.index(), target_b.index());

        let css_a = r#"
            @layer base {
                #t { color: rgb(10, 20, 30); }
            }
            #t {
                display: inline;
                color: rgb(100, 110, 120);
                font-size: 20px;
                margin-top: 2em;
            }
            @keyframes kf-revert {
                to { display: revert; font-size: revert; }
            }
            @keyframes kf-revert-layer {
                to { color: revert-layer; font-size: revert-layer; }
            }
        "#;
        let css_b = r#"
            @layer base {
                #t { color: rgb(40, 50, 60); }
            }
            #t {
                display: block;
                color: rgb(200, 210, 220);
                font-size: 12px;
                margin-top: 3em;
            }
            @keyframes kf-revert {
                to { display: revert; font-size: revert; }
            }
            @keyframes kf-revert-layer {
                to { color: revert-layer; font-size: revert-layer; }
            }
        "#;

        let (sheet_a, _) = Stylesheet::parse(css_a, Origin::Author, "a.css", None);
        let (sheet_b, _) = Stylesheet::parse(css_b, Origin::Author, "b.css", None);

        let map_a = compute_styles(&doc_a, &[sheet_a], &Viewport::default());
        let map_b = compute_styles(&doc_b, &[sheet_b], &Viewport::default());

        assert_eq!(map_a.parent_elements.len(), doc_a.len());
        assert_eq!(map_a.element_cascades.len(), doc_a.len());
        assert_eq!(map_b.parent_elements.len(), doc_b.len());
        assert_eq!(map_b.element_cascades.len(), doc_b.len());

        let kf_rev_a = map_a.keyframes["kf-revert"][0].clone();
        let kf_layer_a = map_a.keyframes["kf-revert-layer"][0].clone();
        let kf_rev_b = map_b.keyframes["kf-revert"][0].clone();
        let kf_layer_b = map_b.keyframes["kf-revert-layer"][0].clone();

        // Interleaved queries across map_a and map_b:
        let a_rev_1 = map_a.keyframe_style(target_a, &kf_rev_a).expect("a_rev_1");
        let b_rev_1 = map_b.keyframe_style(target_b, &kf_rev_b).expect("b_rev_1");
        let a_layer_1 = map_a
            .keyframe_style(target_a, &kf_layer_a)
            .expect("a_layer_1");
        let b_layer_1 = map_b
            .keyframe_style(target_b, &kf_layer_b)
            .expect("b_layer_1");

        // h1 UA has display: block and font-size: 2em (32px); author margin-top: 2em -> 64px
        assert_eq!(a_rev_1.display, Display::Block);
        assert_eq!(a_rev_1.font_size, 32.0);
        assert_eq!(
            a_rev_1.margin.top,
            crate::LengthAuto::Length(crate::Length::px(64.0))
        );
        // span has no UA display/font-size rules (unset -> inline, 16px); margin-top: 3em -> 48px
        assert_eq!(b_rev_1.display, Display::Inline);
        assert_eq!(b_rev_1.font_size, 16.0);
        assert_eq!(
            b_rev_1.margin.top,
            crate::LengthAuto::Length(crate::Length::px(48.0))
        );

        // revert-layer in keyframes rolls back to each map's own base cascade winner
        assert_eq!(a_layer_1.color, Rgba::new(100, 110, 120, 255));
        assert_eq!(a_layer_1.font_size, 20.0);
        assert_eq!(
            a_layer_1.margin.top,
            crate::LengthAuto::Length(crate::Length::px(40.0))
        );
        assert_eq!(b_layer_1.color, Rgba::new(200, 210, 220, 255));
        assert_eq!(b_layer_1.font_size, 12.0);
        assert_eq!(
            b_layer_1.margin.top,
            crate::LengthAuto::Length(crate::Length::px(36.0))
        );

        // Clone map_a, drop the original map_a, and interleave with map_b again.
        let map_a_clone = map_a.clone();
        drop(map_a);

        let b_rev_2 = map_b.keyframe_style(target_b, &kf_rev_b).expect("b_rev_2");
        let a_clone_rev = map_a_clone
            .keyframe_style(target_a, &kf_rev_a)
            .expect("a_clone_rev");
        let a_clone_layer = map_a_clone
            .keyframe_style(target_a, &kf_layer_a)
            .expect("a_clone_layer");

        assert_eq!(b_rev_2, b_rev_1);
        assert_eq!(a_clone_rev, a_rev_1);
        assert_eq!(a_clone_layer, a_layer_1);
    }
}
