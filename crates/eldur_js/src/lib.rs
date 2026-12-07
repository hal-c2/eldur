//! JavaScript for Eldur: the page's scripts, parsed with oxc and
//! rewritten to run in QML's JavaScript engine.
//!
//! How the output runs: all classic scripts of a page become one JS
//! resource, `page.js`, imported by the generated `Main.qml` as
//! `import "page.js" as Page` (no `.pragma library`, so its code sees the
//! QML ids of the component that imports it). DOM look-ups that can be
//! resolved at conversion time become those ids; the rest go through the
//! page realm, `eldur_realm.js` ([`REALM_JS`]), imported from `page.js` with
//! `.import "eldur_realm.js" as Eldur`, which reaches the runtime,
//! `eldur_runtime.js` ([`RUNTIME_JS`]), through its port
//! (docs/spec/script-worker.md).
//!
//! Two passes, because the converter must know which elements scripts
//! touch (to give them ids and the right QML type) before it builds QML,
//! and the rewrite needs those ids:
//! 1. [`analyze`] finds every DOM query and event binding.
//! 2. [`rewrite`] produces `page.js` given a [`DomResolver`].
//!
//! The public API in this file is the contract the converter is written
//! against. Add to it freely; change or remove items only with the lead's
//! agreement.

/// The runtime every generated `page.js` imports: timers, a minimal
/// `Element` wrapper over QML items for what cannot be resolved statically,
/// `console`, `localStorage`, events. Written to the output directory next
/// to `page.js`.
///
/// `eldur_dom.js` (documents that are never drawn, and what the drawn one
/// shares with them) is part of the same library.
pub const RUNTIME_JS: &str = concat!(
    include_str!("eldur_runtime.js"),
    include_str!("eldur_dom.js")
);

/// The page realm every generated `page.js` imports as `Eldur`
/// (`eldur_realm.js`, docs/spec/script-worker.md): the page's side of the
/// split, which reaches the runtime ([`RUNTIME_JS`], the document host) only
/// through its port. Written whole next to `page.js`.
pub const REALM_JS: &str = include_str!("eldur_realm.js");

/// The font module generated pages and the runtime import (`eldur_fonts.js`).
pub const FONTS_JS: &str = include_str!("eldur_fonts.js");

/// How a script snippet was embedded in the HTML document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptKind {
    /// `<script>` / `<script src>` without `type=module`.
    Classic,
    /// `<script type="module">`: imports are inlined when they resolve
    /// to files given to the converter, else reported.
    Module,
    /// A module no `<script>` holds: a file a module script reached by a
    /// static import or any script by a literal `import()`, which the
    /// converter read beside its importer (`name` is its resolved URL or path,
    /// as for `<script src>`). It runs as a dependency of a module that imports
    /// it statically, or on the first `import()` of it, never at a place on the
    /// page.
    ImportedModule,
    /// An event handler attribute: `<button onclick="go(this)">`.
    /// `element` is the converter's key for the element (its QML id once
    /// resolved through [`DomResolver::element`]).
    HandlerAttribute { element: ElementKey, event: String },
    /// An event handler attribute of `<body>` or `<frameset>` that is the
    /// window's handler (HTML's window-reflecting body element event
    /// handlers): `<body onload="go()">` sets `window.onload`. `this` in it
    /// is the window.
    WindowHandlerAttribute { event: String },
}

impl ScriptKind {
    /// Whether the script is a module (its imports and exports mean something).
    pub fn is_module(&self) -> bool {
        matches!(self, ScriptKind::Module | ScriptKind::ImportedModule)
    }
}

/// Opaque key the converter uses for a DOM element (it is the
/// `eldur_dom::NodeId` index, kept as a number so this crate does not depend
/// on the DOM).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ElementKey(pub u32);

/// One script or inline event handler attribute extracted from a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptInput {
    /// Raw JavaScript source text.
    pub source: String,
    /// File path/URL or `inline script #N` / `onclick of <button id=x>`.
    pub name: String,
    /// Execution mode of the script.
    pub kind: ScriptKind,
    /// 1-based line in the HTML where inline code starts (for diagnostics).
    pub line_offset: u32,
    /// The converter's answer for each module specifier this script names
    /// ([`module_requests`]): the [`ScriptInput::name`] of the module it read,
    /// or `None` when nothing could be read there. Only the converter knows
    /// where an inline script or a handler lives, and what a server rooted
    /// somewhere returns, so its answer is taken as is; a specifier it did not
    /// answer is looked up by name among the scripts.
    pub imports: Vec<(String, Option<String>)>,
}

/// A DOM query found in the scripts with a literal argument.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DomQuery {
    /// `document.getElementById(id)`.
    ById(String),
    /// `querySelector` (first match).
    Selector(String),
    /// `querySelectorAll`, `getElementsByClassName`, `getElementsByTagName`
    /// (selector text built from the latter two).
    SelectorAll(String),
}

/// Whether a DOM event of this type goes on to the target's ancestors.
#[must_use]
pub fn bubbles(event: &str) -> bool {
    matches!(
        event,
        "click"
            | "dblclick"
            | "input"
            | "change"
            | "submit"
            | "reset"
            | "keydown"
            | "keyup"
            | "keypress"
            | "focusin"
            | "focusout"
            | "mousedown"
            | "mouseup"
            | "mousemove"
            | "mouseover"
            | "mouseout"
            | "pointerdown"
            | "pointerup"
            | "touchstart"
            | "touchend"
            | "contextmenu"
            | "wheel"
    )
}

/// Static summary of DOM queries, mutations, writes and event listeners found across scripts.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Analysis {
    /// Every literal DOM query, deduplicated, in first-seen order.
    pub queries: Vec<DomQuery>,
    /// Event types listened for, per query (`addEventListener`, `onX =`).
    pub listened: Vec<(DomQuery, String)>,
    /// Scripts create or move elements (`createElement`, `innerHTML =`,
    /// `appendChild`, …): the converter must give the affected containers a
    /// runtime-mutable form (see `docs/spec/dom-api.md`).
    pub mutates_dom: bool,
    /// Element properties written per query (`textContent`, `value`,
    /// `style.color`, `classList`, `hidden`, …), so the converter can make
    /// the corresponding QML properties writable/bound.
    pub writes: Vec<(DomQuery, String)>,
    /// Syntax errors and unsupported-feature warnings discovered during analysis.
    pub diagnostics: Vec<Diagnostic>,
    /// Every class write site, in source order (`docs/design/dynamic-styles.md` §9.1).
    pub class_writes: Vec<ClassWrite>,
    /// Every `document.createElement("<literal>")` site, and every element
    /// written literally in markup given to `innerHTML` or
    /// `insertAdjacentHTML`, in source order.
    pub created: Vec<CreatedElement>,
    /// Scripts reach elements by runtime selectors, traversal, `matches`/`closest`,
    /// event targets, or mutate the DOM: every element needs `eldurTag`/`eldurClasses`.
    pub runtime_dom: bool,
    /// Some handler can hear an event that started on another element, so
    /// every listener goes through the runtime's one dispatch path rather
    /// than a QML handler of its own. The converter sets this.
    pub dispatch_by_path: bool,
    /// A bubbling event is listened for on something no literal query names
    /// (`document`, `window`, `event.target`, a created element).
    pub listens_unresolved: bool,
    /// Every event a script's `addEventListener` or `on*` property names, on
    /// any target, and those of the page's `on*` attributes.
    pub heard_events: BTreeSet<String>,
    /// A listener whose event no literal names, or `addEventListener` used
    /// other than by calling it: it may hear anything.
    pub hears_unnamed_events: bool,
    /// A script calls `getSelection`.
    pub reads_text_selection: bool,
    /// Elements whose children scripts insert, remove, replace or reorder
    /// (the receiver of `appendChild`, `insertBefore`, `removeChild`,
    /// `append`, `replaceChildren`, `innerHTML =`, `textContent =`, …), in
    /// first-seen order. Elements the analysis cannot follow are left out.
    pub mutated_parents: Vec<ElementRef>,
    /// Elements given a node or markup analysis cannot name (`list.appendChild(
    /// helper())`, `el.innerHTML = html`), which may be a block. `Unknown` when
    /// the receiver is itself out of reach. Created elements it can name are in
    /// their [`CreatedElement::parents`].
    pub opaque_inserts: Vec<ElementRef>,
    /// Elements scripts remove or put siblings beside (`remove()`,
    /// `before`, `after`, `replaceWith`, `outerHTML =`): their parents'
    /// children change.
    pub mutated_siblings: Vec<ElementRef>,
    /// Queries whose answer can change while the page runs, so `rewrite` sends
    /// them to the runtime rather than answering from the original document.
    pub live_queries: Vec<DomQuery>,
    /// Elements whose text scripts assign (`textContent =`, `innerText =`).
    /// That removes an element's element children, which only the converter,
    /// holding the document, can see: it calls
    /// [`Analysis::mark_all_queries_live`] if one has any.
    pub text_writes: Vec<ElementRef>,
    /// Scripts can read attributes the markup wrote (`getAttribute`, `dataset`,
    /// `[attr]` selectors, `matches`): every element needs `eldurAttrs`.
    pub reads_attributes: bool,
    /// Analysis cannot name what some element is or what classes it gets
    /// (`createElement(tag)`, `el.className = name`, a variable reassigned to
    /// another created element, markup with a computed tag or class), so no
    /// template can be written for it and the runtime resolves it from the
    /// page's rules.
    pub open_elements: bool,
    /// Some script reads a member called `content`: a `<template>`'s contents
    /// have to be there to clone.
    pub reads_template_content: bool,
    /// Some script asks `getComputedStyle`, which is answered from the cascade.
    pub reads_computed_style: bool,
    /// Some script reaches an inline style or `hidden`: clearing either leaves
    /// what the rules say, so the runtime needs them.
    pub touches_inline_style: bool,
    /// Some script writes an inline `z-index`, or an inline property it does
    /// not name: the level it gives a box is over the box's place in the
    /// flow, which the runtime cannot tell without the page's rules.
    pub writes_z_index: bool,
    /// Some script writes an inline property only a generic box answers to, so
    /// the item an id names may be replaced: its queries stay live.
    pub adopts_for_inline: bool,
    /// Some script reaches a static table's structure: what its rows and
    /// sections paint follows from the rules at run time.
    pub static_tables: bool,
    /// Every id a script gives an element, when it says a literal one.
    pub written_ids: BTreeSet<String>,
    /// A lookup whose id or selector is computed: any element may be what it finds.
    pub computed_lookups: bool,
    /// A lookup by a tag or selector a script computes, which may find the
    /// page's own `<script>` elements, as an id it computes cannot.
    pub computed_tag_lookups: bool,
    /// Some script walks the document or looks it up by a tag, class or
    /// selector only known at run time: every element, empty or in the head,
    /// may be what it reaches.
    pub walks_document: bool,
    /// Some script gives an element an id no literal names.
    pub writes_computed_id: bool,
    /// Every attribute other than `id`, `class` and `style` a script sets or
    /// removes by name, lower case, `dataset` writes as their `data-` names.
    pub written_attributes: BTreeSet<String>,
    /// Some script writes an attribute no literal names.
    pub writes_computed_attribute: bool,
    /// Some script reads `document.styleSheets`, whose sheets are the page's
    /// `<style>` elements: they need items.
    pub reads_style_sheets: bool,
    /// The name [`free_runtime_name`] gave a classic script's top-level
    /// `Eldur`: the window's `Eldur` is still that binding. The converter
    /// sets this.
    pub renamed_runtime_global: Option<String>,
}

impl Analysis {
    /// A listener for `event` may exist, on whatever target.
    #[must_use]
    pub fn may_hear(&self, event: &str) -> bool {
        self.hears_unnamed_events || self.heard_events.contains(event)
    }

    /// The runtime has to compute some element's style itself: to read it back,
    /// or to place what a script creates among the page's margins.
    #[must_use]
    pub fn needs_cascade(&self) -> bool {
        self.open_elements
            || self.reads_computed_style
            || self.touches_inline_style
            || self.static_tables
            || !self.created.is_empty()
    }

    /// Every query becomes live: the converter found a mutation the script
    /// alone does not show.
    pub fn mark_all_queries_live(&mut self) {
        self.live_queries.clone_from(&self.queries);
        self.runtime_dom |= !self.live_queries.is_empty();
    }

    /// Every query goes to the runtime, as page code in the realm names no
    /// item (`docs/spec/script-worker.md`). A lookup by id finds the element by
    /// its name alone; a selector is matched by the runtime over every
    /// element, which then needs its tag and classes.
    pub fn send_all_queries_to_runtime(&mut self) {
        self.live_queries.clone_from(&self.queries);
        self.runtime_dom |= self
            .live_queries
            .iter()
            .any(|q| !matches!(q, DomQuery::ById(_)));
    }
}

/// A created element (`document.createElement` call site) as analysis predicts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CreatedId(pub u32);

/// An element a script refers to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ElementRef {
    /// A static element found by a literal query.
    Query(DomQuery),
    /// An element created by script at a known site.
    Created(CreatedId),
    /// `event.target`, `this`, untracked variables.
    Unknown,
}

/// Classes a script adds, removes or assigns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassWrite {
    /// The element whose classes change.
    pub target: ElementRef,
    /// Literal class names involved (each may end up present or absent), sorted.
    pub names: Vec<String>,
    /// Part of the value is not a literal (`'chat ' + role`, `` `toast ${t}` ``, a variable).
    pub open: bool,
    /// `className =` / `setAttribute("class")`: replaces the whole set.
    pub assigns: bool,
    /// Originating [`ScriptInput::name`].
    pub source: String,
    /// 1-based line in the HTML.
    pub line: Option<u32>,
}

/// An element a script creates, with what it is like when inserted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedElement {
    /// The call site's id; [`ElementRef::Created`] refers to it.
    pub id: CreatedId,
    /// Lower-case tag name.
    pub tag: String,
    /// `<input>` type set by the script, if literal.
    pub input_type: Option<String>,
    /// Every complete class set the element can have when inserted (sorted, deduplicated).
    pub class_sets: Vec<Vec<String>>,
    /// Part of some class value is not a literal.
    pub open_classes: bool,
    /// Where it is inserted.
    pub parents: Vec<ElementRef>,
    /// Originating [`ScriptInput::name`].
    pub source: String,
    /// 1-based line in the HTML of the `createElement` call.
    pub line: Option<u32>,
}

/// What the converter made of an element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QmlTarget {
    /// Converter's element key.
    pub key: ElementKey,
    /// Sanitized QML `id` emitted in `Main.qml`.
    pub qml_id: String,
    /// QML component family chosen for the element.
    pub kind: TargetKind,
}

/// The QML type family of a converted element; decides how `textContent`,
/// `value`, `checked`, `style.*` map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetKind {
    /// `Text` (text property `text`).
    Text,
    /// A box (`Rectangle`/`Item`/layout) whose text content is one child
    /// `Text` with id `<qml_id>Text` when it has text.
    Box,
    /// `TextField` (`text`, `placeholderText`, `readOnly`, `enabled`).
    TextField,
    /// `TextArea`.
    TextArea,
    /// `CheckBox` (`checked`).
    CheckBox,
    /// `RadioButton` (`checked`).
    RadioButton,
    /// `ComboBox` (`currentIndex`, `currentText`, model of option texts).
    ComboBox,
    /// `Slider` / `SpinBox` (`value`, `from`, `to`, `stepSize`).
    Range,
    /// `Button` (`text`, `enabled`, `onClicked`).
    Button,
    /// `Image` (`source`).
    Image,
    /// A `<video>` or `<audio>`: a box holding a `MediaPlayer` (and a
    /// `VideoOutput`), whose properties and methods are the runtime's
    /// media element's.
    Media,
    /// `ProgressBar` (`value`, `from`, `to`).
    Progress,
    /// `<input type=file>`: a `Button` that opens a `FileDialog`. Its
    /// `value` and `files` are the runtime's, which reads the files chosen.
    File,
}

/// Lets the rewrite map DOM queries to QML ids. Implemented by the
/// converter.
pub trait DomResolver {
    /// Whether an element's `Text` can hold generated text a script must not
    /// read or overwrite, so its text goes through the runtime.
    fn text_has_generated_parts(&self) -> bool {
        false
    }

    /// All elements a query matches, in document order.
    fn resolve(&self, query: &DomQuery) -> Vec<QmlTarget>;
    /// The target for a handler attribute's element (`this` in handler code).
    fn element(&self, key: ElementKey) -> Option<QmlTarget>;
    /// What a query matches in the document as written, even when `resolve`
    /// declines to answer because the query is live. For wiring that has to
    /// exist before the page runs, such as a generated event handler.
    fn original(&self, query: &DomQuery) -> Vec<QmlTarget> {
        self.resolve(query)
    }
    /// Whether page code may name a QML item. Not in realm mode
    /// (`docs/spec/script-worker.md`): `this` in handler code is then the
    /// node the dispatch calls it with, never the element's item.
    fn names_items(&self) -> bool {
        true
    }
}

/// A function in `page.js` the converter wires to a QML signal handler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventBinding {
    /// Resolved QML element receiving the signal handler.
    pub target: QmlTarget,
    /// DOM event type: `click`, `input`, `change`, `keydown`, ….
    pub event: String,
    /// Function in `page.js` taking one argument, a DOM-like event object
    /// built by the QML handler with `Eldur.event(...)`; call it as
    /// `Page.<function>(Eldur.event("click", <qml_id>, mouse))`.
    pub function: String,
}

/// Rewritten `page.js` output along with initialization hook, static event bindings, and diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JsOutput {
    /// Contents of `page.js`.
    pub page_js: String,
    /// Function in `page.js` to call from `Component.onCompleted` of the
    /// root (runs top-level statements, `DOMContentLoaded` and `load`
    /// listeners in order). `None` when there is nothing to run.
    pub init_function: Option<String>,
    /// Static event bindings (handler attributes, `addEventListener` and
    /// `onX =` on resolved targets).
    pub bindings: Vec<EventBinding>,
    /// The `bindings` functions that hand the event to listeners added with
    /// `Eldur.listen`, which can also connect the signal itself: their QML
    /// handler must check `Eldur.connected(<qml_id>, <event>)`.
    pub redispatching_slots: Vec<String>,
    /// Syntax errors and unsupported-feature warnings encountered during rewrite.
    pub diagnostics: Vec<Diagnostic>,
}

/// Severity of a JavaScript conversion diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// Valid JS that will not work (or only partly) in QML.
    Unsupported,
    /// A syntax error; that script is skipped.
    Error,
}

/// A diagnostic emitted while analyzing or rewriting page scripts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// Error or unsupported-feature warning level.
    pub severity: Severity,
    /// Originating [`ScriptInput::name`].
    pub source: String,
    /// 1-based line number adjusted by [`ScriptInput::line_offset`].
    pub line: Option<u32>,
    /// Human-readable description of the issue.
    pub message: String,
}

/// Pass 1: parse every script with oxc and find DOM queries and bindings.
#[must_use]
pub fn analyze(scripts: &[ScriptInput]) -> Analysis {
    analyze::analyze(scripts)
}

/// The module specifiers a script asks for by a literal: those of its static
/// `import`s and `export … from`s when it is a module, and of every `import()`
/// whose specifier is a string or a template with no substitutions, in source
/// order, each once. The converter reads the files they name ([`ScriptKind::ImportedModule`]).
/// A script that does not parse asks for nothing.
#[must_use]
pub fn module_requests(input: &ScriptInput) -> Vec<String> {
    parse::module_requests(input)
}

/// The URLs a script points a frame or an object at by a literal (a string,
/// or a template with no substitutions): `x.src = …`, `x.data = …` and
/// `x.setAttribute("src" | "data", …)`, in source order, each once. What
/// they name is not known to be a frame's: the converter reads each and keeps
/// what is markup. A script that does not parse asks for nothing.
#[must_use]
pub fn frame_requests(input: &ScriptInput) -> Vec<String> {
    parse::frame_requests(input)
}

/// The handlers a script sets as event handler content attributes by a
/// literal, `x.setAttribute("on…", "…")`, in source order, each once. Nothing
/// compiles source at run time, so the converter compiles these beforehand.
#[must_use]
pub fn handler_sources(input: &ScriptInput) -> Vec<String> {
    parse::handler_sources(input)
}

/// Whether a module specifier names a file relative to its importer or to the
/// site's root (`./x.js`, `../x.js`, `/x.js`), the only kind a page without an
/// import map can load. Bare names (`lodash`) and other hosts (`//cdn/x.js`,
/// `https://…`) are not.
#[must_use]
pub fn is_path_specifier(specifier: &str) -> bool {
    specifier.starts_with("./")
        || specifier.starts_with("../")
        || (specifier.starts_with('/') && !specifier.starts_with("//"))
}

pub use named::resolve_named_elements;
pub use runtime_name::{FreedRuntimeName, free_runtime_name};
pub use shake::{library_names, shake_library};
pub use write::written_markup;

/// Pass 2: rewrite all scripts into one `page.js`.
#[must_use]
pub fn rewrite(
    scripts: &[ScriptInput],
    analysis: &Analysis,
    resolver: &dyn DomResolver,
) -> JsOutput {
    rewrite::rewrite(scripts, analysis, resolver)
}

use std::collections::BTreeSet;

mod analyze;
mod computed;
mod edit;
mod legacy;
mod lower;
mod named;
mod parse;
mod resolve;
mod rewrite;
mod runtime_name;
mod shake;
mod write;
