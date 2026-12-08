//! CSS for Eldur: parsing (swc_css_parser), selector matching against
//! an [`eldur_dom::Document`], the cascade, inheritance and computed values.
//!
//! The public API in this file is the contract the converter is written
//! against. Add to it freely; change or remove items only with the lead's
//! agreement.

pub mod values;

pub use cascade::{HtmlDimension, html_dimension};

pub use inline_rules::{CounterRule, InlineRule, PaintValue, PseudoPart, PseudoRule, RuntimeRule};

pub use values::*;

use std::collections::{BTreeMap, BTreeSet};

use eldur_dom::{Document, NodeId};

/// Where a style sheet came from (CSS Cascade 4 §6.2). User style sheets
/// are not modelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Origin {
    UserAgent,
    Author,
}

/// How serious a [`Diagnostic`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// Valid CSS this converter cannot express in QML (or only roughly).
    Unsupported,
    /// Invalid CSS a browser would drop too.
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    /// Where the style sheet came from: a file path/URL, `<style>#2`, or
    /// `style attribute of <div id=x>`.
    pub source: String,
    /// 1-based line within that source, when known.
    pub line: Option<u32>,
    pub message: String,
}

/// A parsed style sheet, ready for matching. Opaque: build it with
/// [`Stylesheet::parse`].
#[derive(Debug, Clone)]
pub struct Stylesheet {
    pub origin: Origin,
    /// Base for resolving relative `url()`s in this sheet.
    pub base_url: Option<String>,
    /// Name used in diagnostics.
    pub source_name: String,
    pub(crate) inner: parse::Sheet,
}

impl Stylesheet {
    /// Parses CSS text with CSS Syntax 3 error recovery: invalid
    /// declarations and rules are dropped (and reported), never the sheet.
    #[must_use]
    pub fn parse(
        text: &str,
        origin: Origin,
        source_name: &str,
        base_url: Option<&str>,
    ) -> (Self, Vec<Diagnostic>) {
        parse::parse_stylesheet(text, origin, source_name, base_url)
    }
}

/// The browser's default style sheet: the CSS from the WHATWG HTML
/// "Rendering" section (§15), trimmed to what the converter can use.
#[must_use]
pub fn user_agent_stylesheet() -> &'static Stylesheet {
    ua::stylesheet()
}

/// The environment media queries and viewport units are evaluated in.
#[derive(Debug, Clone, PartialEq)]
pub struct Viewport {
    pub width: f32,
    pub height: f32,
    pub prefers_dark: bool,
    pub prefers_reduced_motion: bool,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            width: 1280.0,
            height: 800.0,
            prefers_dark: false,
            prefers_reduced_motion: false,
        }
    }
}

/// Fetches a linked style sheet's text by its (unresolved) `href` and the
/// document's base URL. `None` when it cannot be read; that is reported.
pub trait StylesheetLoader {
    fn load(&mut self, href: &str) -> Option<LoadedSheet>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedSheet {
    pub text: String,
    /// Resolved URL or path, used as the sheet's base and source name.
    pub url: String,
}

/// Collects the author style sheets of `doc` in document order: `<style>`
/// elements and `<link rel="stylesheet" href>` (through `loader`), honouring
/// their `media` attribute against `viewport`, following `@import`
/// (through `loader`, cycles broken). `style` attributes are not sheets;
/// [`compute_styles`] reads them.
#[must_use]
pub fn collect_stylesheets(
    doc: &Document,
    loader: &mut dyn StylesheetLoader,
    viewport: &Viewport,
) -> (Vec<Stylesheet>, Vec<Diagnostic>) {
    collect::collect_stylesheets(doc, loader, viewport)
}

/// Dynamic pseudo-classes the converter can turn into QML states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PseudoState {
    Hover,
    Active,
    Focus,
    FocusVisible,
    FocusWithin,
    Checked,
    Disabled,
    Visited,
    PlaceholderShown,
    Valid,
    Invalid,
}

impl PseudoState {
    /// What the document itself says until something changes it, as against a
    /// state nothing is in when a page loads.
    #[must_use]
    pub fn starts_from_the_document(self) -> bool {
        matches!(
            self,
            Self::Checked | Self::Disabled | Self::PlaceholderShown | Self::Valid | Self::Invalid
        )
    }
}

/// The styles of `node`'s subtree when `node` is in `state`, as far as they
/// differ from the base styles.
#[derive(Debug, Clone, PartialEq)]
pub struct StateVariant {
    /// Element whose state is the condition (may be an ancestor of the
    /// styled element: `.card:hover .title`).
    pub node: NodeId,
    pub state: PseudoState,
    /// Every element in `node`'s subtree (including `node`) whose computed
    /// style differs in that state, with its full style in that state.
    pub changed: Vec<(NodeId, Box<ComputedStyle>)>,
}

/// A boolean fact about one element that scripts or the user can change
/// (`docs/design/dynamic-styles.md` §3).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Condition {
    /// `node` has class `class`.
    Class { node: NodeId, class: String },
    /// `node` is in `state`.
    State { node: NodeId, state: PseudoState },
    /// `node`'s place among its siblings matches `position`; for the
    /// children of containers scripts insert into or remove from.
    Structural { node: NodeId, test: Structural },
}

/// A structural pseudo-class without an `of S` filter: a test on an
/// element's place among its parent's element children.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Structural {
    FirstChild,
    LastChild,
    OnlyChild,
    /// `:nth-child(An+B)`.
    NthChild {
        a: i32,
        b: i32,
    },
    /// `:nth-last-child(An+B)`.
    NthLastChild {
        a: i32,
        b: i32,
    },
    FirstOfType,
    LastOfType,
    OnlyOfType,
    NthOfType {
        a: i32,
        b: i32,
    },
    NthLastOfType {
        a: i32,
        b: i32,
    },
}

impl Structural {
    /// Whether the test counts only siblings with the element's tag.
    #[must_use]
    pub fn of_type(self) -> bool {
        matches!(
            self,
            Self::FirstOfType
                | Self::LastOfType
                | Self::OnlyOfType
                | Self::NthOfType { .. }
                | Self::NthLastOfType { .. }
        )
    }

    /// Whether an element at 1-based `index` of `count` siblings passes
    /// (both counted among same-tag siblings when [`Self::of_type`]).
    #[must_use]
    pub fn matches(self, index: u32, count: u32) -> bool {
        let index = i64::from(index);
        let last = i64::from(count) - index + 1;
        let nth = |a: i32, b: i32, idx: i64| {
            selectors::NthFormula { a, b }.matches(i32::try_from(idx).unwrap_or(i32::MAX))
        };
        match self {
            Self::FirstChild | Self::FirstOfType => index == 1,
            Self::LastChild | Self::LastOfType => last == 1,
            Self::OnlyChild | Self::OnlyOfType => index == 1 && last == 1,
            Self::NthChild { a, b } | Self::NthOfType { a, b } => nth(a, b, index),
            Self::NthLastChild { a, b } | Self::NthLastOfType { a, b } => nth(a, b, last),
        }
    }
}

/// The styles of every element some condition affects, for each combination of the
/// conditions it depends on.
#[derive(Debug, Clone, Default)]
pub struct ConditionalStyles {
    pub conditions: Vec<Condition>,
    pub elements: Vec<ElementConditional>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ElementConditional {
    pub node: NodeId,
    /// Indices into `conditions` (at most 6; see `diagnostics` when capped).
    pub depends_on: Vec<u16>,
    /// `2^depends_on.len()` styles; bit `i` of the index = `depends_on[i]` holds.
    /// Index 0 is not the base style when a class is present initially:
    /// bits are "holds", not "differs from the document".
    pub by_mask: Vec<Box<ComputedStyle>>,
}

/// All computed styles of one element.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ElementStyle {
    pub style: ComputedStyle,
    /// `::before` / `::after`, only when their `content` is not `none`.
    pub before: Option<Box<ComputedStyle>>,
    pub after: Option<Box<ComputedStyle>>,
    /// `::placeholder` styles inputs' placeholder text.
    pub placeholder: Option<Box<ComputedStyle>>,
    /// `::marker` rules of a `list-item`, when there are any. The marker's
    /// content is derived by the converter from `list_style_*`.
    pub marker: Option<Box<ComputedStyle>>,
    /// `::first-letter`, when a rule styles it.
    pub first_letter: Option<Box<ComputedStyle>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Keyframe {
    /// 0.0 ..= 1.0
    pub offset: f32,
    /// Declarations at this keyframe as computed-style deltas: property
    /// name (CSS longhand) and the computed style with them applied on top
    /// of the animated element's base style is produced by
    /// [`StyleMap::keyframe_style`]. Here they are kept as text.
    pub declarations: Vec<(String, String)>,
    pub easing: Option<Easing>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FontFace {
    pub family: String,
    /// `url()`s in `src`, in order, unresolved.
    pub sources: Vec<String>,
    pub weight: Option<u16>,
    pub italic: bool,
    pub base_url: Option<String>,
}

/// The result of the cascade over a whole document.
#[derive(Debug, Clone, Default)]
pub struct StyleMap {
    /// Indexed by `NodeId::index()`; `None` for non-elements and for
    /// elements under a `display: none` ancestor (they have no box).
    pub(crate) styles: Vec<Option<ElementStyle>>,
    /// Styles of the elements `styles` leaves out because they are or are
    /// inside `display: none`; see [`StyleMap::computed`].
    pub(crate) hidden: Vec<Option<ElementStyle>>,
    pub(crate) parent_elements: Vec<Option<NodeId>>,
    /// Shared with the copies [`StyleMap::with_styles`] makes: a copy for
    /// each combination of states must not copy every element's cascade.
    pub(crate) element_cascades: std::sync::Arc<Vec<Option<cascade::ElementCascade>>>,
    pub(crate) root_font_size: f32,
    pub(crate) viewport: Viewport,
    pub variants: Vec<StateVariant>,
    pub keyframes: BTreeMap<String, Vec<Keyframe>>,
    pub font_faces: Vec<FontFace>,
    pub diagnostics: Vec<Diagnostic>,
}

impl StyleMap {
    /// Computed styles of an element (`None` for text, comments, and
    /// elements that are or are inside `display: none`).
    #[must_use]
    pub fn get(&self, node: NodeId) -> Option<&ElementStyle> {
        self.styles.get(node.index()).and_then(Option::as_ref)
    }

    /// Computed styles of any element, including those that are or are
    /// inside `display: none` (as CSSOM `getComputedStyle` reports them), so
    /// that elements a script shows later can be styled. `None` only for
    /// non-elements. For rendered elements this is [`StyleMap::get`].
    #[must_use]
    pub fn computed(&self, node: NodeId) -> Option<&ElementStyle> {
        self.get(node)
            .or_else(|| self.hidden.get(node.index()).and_then(Option::as_ref))
    }

    #[must_use]
    pub fn style(&self, node: NodeId) -> Option<&ComputedStyle> {
        self.get(node).map(|s| &s.style)
    }

    /// A copy with `overrides` as the computed styles of those elements, as
    /// in one combination of [`ConditionalStyles`]. An element moves in or
    /// out of [`StyleMap::get`], with its subtree, as its own or an
    /// ancestor's `display` becomes or stops being `none`.
    #[must_use]
    pub fn with_styles(
        &self,
        overrides: impl IntoIterator<Item = (NodeId, ComputedStyle)>,
    ) -> StyleMap {
        let mut map = self.clone();
        for (node, style) in overrides {
            let i = node.index();
            if let Some(Some(e)) = map.styles.get_mut(i) {
                e.style = style;
            } else if let Some(Some(e)) = map.hidden.get_mut(i) {
                e.style = style;
            }
        }
        let len = map.styles.len().max(map.hidden.len());
        map.styles.resize(len, None);
        map.hidden.resize(len, None);
        let mut rendered: Vec<Option<bool>> = vec![None; len];
        for i in 0..len {
            // The chain up to an element whose status is known.
            let mut chain = Vec::new();
            let mut at = Some(i);
            let mut above = true;
            while let Some(j) = at {
                if let Some(known) = rendered[j] {
                    above = known;
                    break;
                }
                chain.push(j);
                at = map
                    .parent_elements
                    .get(j)
                    .copied()
                    .flatten()
                    .map(NodeId::index);
            }
            for &j in chain.iter().rev() {
                let shown = map.styles[j]
                    .as_ref()
                    .or(map.hidden[j].as_ref())
                    .is_none_or(|e| e.style.display != Display::None);
                above = above && shown;
                rendered[j] = Some(above);
            }
        }
        for (i, shown) in rendered.into_iter().enumerate() {
            match shown {
                Some(true) if map.styles[i].is_none() => map.styles[i] = map.hidden[i].take(),
                Some(false) if map.styles[i].is_some() => map.hidden[i] = map.styles[i].take(),
                _ => {}
            }
        }
        map
    }

    /// Variants whose condition element is `node`.
    pub fn variants_of(&self, node: NodeId) -> impl Iterator<Item = &StateVariant> {
        self.variants.iter().filter(move |v| v.node == node)
    }

    /// The computed style of `node` with a keyframe's declarations applied.
    #[must_use]
    pub fn keyframe_style(&self, node: NodeId, keyframe: &Keyframe) -> Option<ComputedStyle> {
        cascade::keyframe_style(self, node, keyframe)
    }
}

/// Runs the cascade: the UA sheet, then `sheets` in order, then each
/// element's `style` attribute; `!important` reversed per origin; ties by
/// specificity then order. Then inheritance and computed values.
#[must_use]
pub fn compute_styles(doc: &Document, sheets: &[Stylesheet], viewport: &Viewport) -> StyleMap {
    cascade::compute_styles(doc, sheets, viewport)
}

/// Cascade under every combination of `conditions` (scope: node, subtree,
/// following siblings and their subtrees).
///
/// An element depends on the conditions in scope that its rules' selectors
/// read, and on its parent's (inheritance); conditions that never change its
/// computed style are left out, and so are elements that depend on none.
/// Elements are in document order. A condition not combined for an element
/// (past the cap of 6) keeps its document value there.
#[must_use]
pub fn conditional_styles(
    doc: &Document,
    sheets: &[Stylesheet],
    viewport: &Viewport,
    conditions: &[Condition],
) -> ConditionalStyles {
    conditional::conditional_styles(doc, sheets, viewport, conditions)
}

/// Whether `node` is in `state` as the document stands, before anyone touches it.
#[must_use]
pub fn state_in_document(doc: &Document, node: NodeId, state: PseudoState) -> bool {
    selectors::state_in_document(doc, node, state)
}

/// Whether a `style` attribute on its own says `display: none`: its winning
/// valid `display` declaration, an important one over a normal one and then
/// the last, as the cascade picks it.
#[must_use]
pub fn style_attribute_hides(style: &str) -> bool {
    style_attribute_hides_with(style, &BTreeMap::new())
}

/// [`style_attribute_hides`], with a `display` that names a custom property
/// resolved through `custom`, the element's computed custom properties
/// ([`ComputedStyle::custom_properties`]). A `var()` that resolves to nothing
/// leaves `display` unset, so the attribute doesn't hide.
#[must_use]
pub fn style_attribute_hides_with(style: &str, custom: &BTreeMap<String, String>) -> bool {
    use parse::{DeclValue, ParsedDecl};
    use properties::Longhand;
    let (decls, _) = parse::parse_inline_style(style, "style attribute", Origin::Author);
    let mut won: Option<&ParsedDecl> = None;
    for decl in &decls {
        let display = match &decl.value {
            DeclValue::Expanded(l, _) | DeclValue::Wide(l, _) => *l == Longhand::Display,
            DeclValue::PendingVar { target, .. } => *target == Longhand::Display,
            DeclValue::Custom { .. } => false,
        };
        if display && (decl.important || !won.is_some_and(|w| w.important)) {
            won = Some(decl);
        }
    }
    match won.map(|d| &d.value) {
        Some(DeclValue::Expanded(_, value)) => value.trim().eq_ignore_ascii_case("none"),
        Some(DeclValue::PendingVar { raw_value, .. }) => {
            cascade::substitute_from_map(raw_value, custom)
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("none"))
        }
        _ => false,
    }
}

/// The custom properties the rules matching each of `nodes` declare, valued
/// as the stylesheets alone make them, the node's own `style` attribute's
/// taken away: what a script's `removeProperty` on the attribute leaves,
/// and which values the element declares rather than inherits. `None` for
/// one that computes to the guaranteed-invalid value. `computed` is the
/// page's cascade, reused when no attribute overrides a rule.
#[must_use]
pub fn sheet_custom_properties(
    doc: &Document,
    sheets: &[Stylesheet],
    viewport: &Viewport,
    computed: &StyleMap,
    nodes: &BTreeSet<NodeId>,
) -> BTreeMap<NodeId, BTreeMap<String, Option<String>>> {
    cascade::sheet_custom_properties(doc, sheets, viewport, computed, nodes)
}

/// The custom properties a `style` attribute declares, parsed as the
/// cascade parses it: a `;` or `:` inside a string or `url()` is part of
/// its value.
#[must_use]
pub fn style_attribute_custom_names(style: &str) -> BTreeSet<String> {
    let (decls, _) = parse::parse_inline_style(style, "style attribute", Origin::Author);
    decls
        .into_iter()
        .filter_map(|d| match d.value {
            parse::DeclValue::Custom { name, .. } => Some(name),
            _ => None,
        })
        .collect()
}

/// The `nodes` the stylesheets would still hide with their own `style`
/// attribute's `display` and their `hidden` attribute taken away, so a script
/// clearing either leaves them hidden by an author rule's `display: none`.
#[must_use]
pub fn rules_hide(
    doc: &Document,
    sheets: &[Stylesheet],
    viewport: &Viewport,
    nodes: &BTreeSet<NodeId>,
) -> BTreeSet<NodeId> {
    cascade::rules_hide(doc, sheets, viewport, nodes)
}

/// Classes some selector in `sheets` names.
#[must_use]
pub fn styled_classes(sheets: &[Stylesheet]) -> BTreeSet<String> {
    conditional::styled_classes(sheets)
}

/// The rules of `sheets` and the user agent's that set what inline text paints
/// with, in cascade order, for the runtime to re-evaluate on the elements a
/// script changes (`docs/spec/dom-api.md`, Inline nodes).
#[must_use]
pub fn inline_rules(sheets: &[Stylesheet], viewport: &Viewport) -> Vec<InlineRule> {
    inline_rules::inline_rules(sheets, viewport)
}

/// The rules of `sheets` and the user agent's in cascade order, with everything
/// the runtime can apply to an element whose class it only learns when a script
/// runs (`docs/spec/dom-api.md`, Created elements).
#[must_use]
pub fn runtime_rules(sheets: &[Stylesheet], viewport: &Viewport) -> Vec<RuntimeRule> {
    inline_rules::runtime_rules(sheets, viewport)
}

/// Parses one value of `background-image`, `box-shadow` or `transform` for the
/// runtime. `None` when it is invalid, or depends on the element it lands on.
#[must_use]
pub fn parse_paint_value(property: &str, text: &str, viewport: &Viewport) -> Option<PaintValue> {
    inline_rules::parse_paint_value(property, text, viewport)
}

/// A whole `background` value's `(image, colour)` longhands.
#[must_use]
pub fn background_parts(value: &str) -> Option<(Option<String>, Option<String>)> {
    inline_rules::background_parts(value)
}

/// The inline text `::before` and `::after` rules generate, which the runtime
/// follows when a script changes what an element's classes match.
pub fn pseudo_rules(sheets: &[Stylesheet], viewport: &Viewport) -> Vec<PseudoRule> {
    inline_rules::pseudo_rules(sheets, viewport)
}

/// The `counter-reset`, `counter-increment` and `counter-set` of each
/// selector, for the runtime to number generated text with.
#[must_use]
pub fn counter_rules(sheets: &[Stylesheet], viewport: &Viewport) -> Vec<CounterRule> {
    inline_rules::counter_rules(sheets, viewport)
}

/// The structural pseudo-classes (without `of S`) some selector in `sheets`
/// uses: the [`Condition::Structural`]s worth asking about.
#[must_use]
pub fn structural_pseudos(sheets: &[Stylesheet]) -> BTreeSet<Structural> {
    conditional::structural_pseudos(sheets)
}

/// Elements on which having `class` would change which rules match (§2.2), and,
/// for an element known to have classes `known`, the classes that co-occur with
/// them in a compound selector (`open` completion).
#[must_use]
pub fn class_candidates(doc: &Document, sheets: &[Stylesheet], class: &str) -> Vec<NodeId> {
    conditional::class_candidates(doc, sheets, class)
}

/// Classes that appear in a compound selector together with one of `known`
/// or with the tag `tag`, other than `known` themselves.
#[must_use]
pub fn open_class_candidates(
    sheets: &[Stylesheet],
    tag: &str,
    known: &[String],
) -> BTreeSet<String> {
    conditional::open_class_candidates(sheets, tag, known)
}

/// The `href` of the document's first `<base>` element, as written: the base
/// URL (HTML §2.5.1) its relative URLs resolve against, the style sheets'
/// and also `<script src>` and `<img src>`. `None` when there is none.
#[must_use]
pub fn document_base_href(doc: &Document) -> Option<String> {
    collect::find_document_base_href(doc)
}

/// `reference` as a message quotes it: without the query and fragment,
/// which can carry a signed token, and without a user name and password; a
/// long `data:` URL by its start. Every diagnostic that names a reference
/// quotes it this way, so none shows a secret its URL held, whether the page
/// was read from disk or fetched, relative, absolute or scheme-relative.
#[must_use]
pub fn quoted_reference(reference: &str) -> String {
    let reference = reference.trim();
    if reference
        .get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"))
    {
        let start: String = reference.chars().take(48).collect();
        return if start.len() < reference.len() {
            format!("{start}…")
        } else {
            start
        };
    }
    let cut = reference.split(['?', '#']).next().unwrap_or(reference);
    // The authority follows a `//` at the start or right after a scheme.
    let authority = cut.find("//").filter(|&at| {
        let before = &cut[..at];
        before.is_empty()
            || before.strip_suffix(':').is_some_and(|scheme| {
                scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                    && scheme
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
            })
    });
    let Some(at) = authority.map(|at| at + 2) else {
        return cut.to_owned();
    };
    let end = cut[at..].find('/').map_or(cut.len(), |slash| at + slash);
    match cut[at..end].rfind('@') {
        Some(user) => format!("{}{}", &cut[..at], &cut[at + user + 1..]),
        None => cut.to_owned(),
    }
}

/// `href` resolved against `base` as a `<link href>` is: unchanged when it
/// has a scheme or there is no base; otherwise joined to the base's
/// directory, which may itself be relative (then so is the result) or carry
/// a `scheme://origin`. Its query and fragment are kept.
#[must_use]
pub fn resolve_url(base: Option<&str>, href: &str) -> String {
    collect::resolve_href(base, href)
}

/// The name `text` starts with as CSS reads it, escapes decoded, and how many
/// bytes of `text` it takes: `a\.b` is "a.b", `\31 x` is "1x", `\ ` is " ".
/// What reads a selector's ids and classes by hand needs this to see the
/// names its rules match.
#[must_use]
pub fn leading_name(text: &str) -> (String, usize) {
    cascade::leading_name(text)
}

/// Elements matching `selector` in document order, as `querySelectorAll`
/// would return them for a page in its initial state (no hover/focus/active).
/// `None` when the selector does not parse.
#[must_use]
pub fn query_selector_all(doc: &Document, selector: &str) -> Option<Vec<NodeId>> {
    let list = selectors::parse_selector_list_str(selector);
    if list.invalid {
        return None;
    }
    Some(
        doc.descendants(doc.root())
            .filter(|&node| doc.element(node).is_some() && matches_any(doc, node, &list))
            .collect(),
    )
}

/// Whether `node` matches `selector` (initial state). `None` when it does not parse.
#[must_use]
pub fn element_matches(doc: &Document, node: NodeId, selector: &str) -> Option<bool> {
    let list = selectors::parse_selector_list_str(selector);
    if list.invalid {
        return None;
    }
    Some(matches_any(doc, node, &list))
}

/// A selector whose conditions on some attributes are taken as met, whatever
/// those attributes' values: what it can match once a script sets them.
#[derive(Debug, Clone)]
pub struct AnyAttributeSelector(Vec<selectors::Selector>);

impl AnyAttributeSelector {
    /// `None` when `selector` does not parse, or has no condition on an
    /// attribute `written` names (by its lower-case name).
    #[must_use]
    pub fn new(selector: &str, written: &dyn Fn(&str) -> bool) -> Option<Self> {
        let list = selectors::parse_selector_list_str(selector);
        if list.invalid {
            return None;
        }
        let mut named = false;
        let relaxed = list
            .selectors
            .iter()
            .filter(|sel| sel.pseudo_element.is_none())
            .map(|sel| {
                let (sel, n) = selectors::relax_attributes(sel, written);
                named |= n;
                sel
            })
            .collect();
        named.then_some(Self(relaxed))
    }

    /// Whether `node` matches under some value of those attributes, the page
    /// otherwise as loaded.
    #[must_use]
    pub fn matches(&self, doc: &Document, node: NodeId) -> bool {
        let ctx = selectors::MatchContext { doc, dynamic: None };
        self.0
            .iter()
            .any(|sel| selectors::matches_selector(sel, node, &ctx))
    }
}

fn matches_any(doc: &Document, node: NodeId, list: &selectors::ConvertedSelectorList) -> bool {
    let ctx = selectors::MatchContext { doc, dynamic: None };
    // A selector ending in a pseudo-element selects that pseudo-element,
    // never an element (Selectors API: `p::before` matches nothing).
    list.selectors
        .iter()
        .filter(|sel| sel.pseudo_element.is_none())
        .any(|sel| selectors::matches_selector(sel, node, &ctx))
}

mod cascade;
mod collect;
mod conditional;
mod inline_rules;
mod media;
mod parse;
mod properties;
mod selectors;
mod ua;
#[cfg(test)]
mod work;
