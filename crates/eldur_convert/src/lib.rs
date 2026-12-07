//! HTML + CSS + JS → QML.
//!
//! Pipeline (see `docs/ARCHITECTURE.md`):
//!
//! 1. `eldur_dom::Document::parse` — the DOM.
//! 2. `eldur_css::collect_stylesheets` + `compute_styles` — computed styles.
//! 3. `eldur_js::analyze` — which elements scripts touch.
//! 4. Box tree: elements with `display != none` become boxes (block,
//!    inline run, flex/grid container, table, replaced, control), with
//!    anonymous boxes where CSS needs them and whitespace collapsed.
//! 5. QML tree: each box picks its QML form (`docs/spec/layout.md`,
//!    `docs/spec/html-elements.md`, `docs/spec/css-properties.md`).
//! 6. `eldur_js::rewrite` — `page.js`, with ids from step 5.
//! 7. `eldur_qml` prints `Main.qml`.
//!
//! The public API in this file is the contract the CLI is written against.
//! Add to it freely; change or remove items only with the lead's agreement.

use std::path::PathBuf;

pub use eldur_css::{Viewport, quoted_reference};

/// Options that change the output (they are part of the cache key; keep
/// `Debug` output stable).
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// Viewport media queries and `vw`/`vh` are evaluated against; also the
    /// window's initial size.
    pub viewport: Viewport,
    /// Root of `Main.qml`: an `ApplicationWindow` (runnable with `qml6`), an
    /// `Item` (to embed), or one element as a component ([`RootKind::Component`]).
    pub root: RootKind,
    /// Emit `// <div class="card">` comments above converted elements.
    pub source_comments: bool,
    /// Bind the styles static elements have under conditions: `:hover`,
    /// `:focus`, `:active`, `:checked` and `:disabled`, and classes the
    /// page's scripts write (else the document's styles are all there is).
    /// Also gates templates for elements scripts create
    /// (`docs/design/dynamic-styles.md` §14, decision 1).
    pub state_variants: bool,
    /// Turn CSS transitions/animations into QML Behaviors/animations.
    pub animations: bool,
    /// Write `eldur_runtime.js` and `eldur_fonts.js` whole, not only what the
    /// page's QML and scripts reach: for a host that calls into them itself.
    pub whole_runtime: bool,
    /// Names a host calls itself in the runtime or the font module
    /// (`document` for `Eldur.document`, `family` for `EldurFonts.family`),
    /// kept with what the page reaches.
    pub runtime_uses: Vec<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            viewport: Viewport::default(),
            root: RootKind::Window,
            source_comments: true,
            state_variants: true,
            animations: true,
            whole_runtime: false,
            runtime_uses: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RootKind {
    #[default]
    Window,
    Item,
    /// One element of the page as a reusable component: the element marked
    /// `data-eldur-root` (else the first element of `#storybook-root`, or
    /// of `<body>` on a page without one) is the root object, `id: root`,
    /// with no window, scrolling surface or canvas around it. The rest of the page is styled
    /// but not emitted, so what the root inherits from it is resolved into
    /// the component. See [`convert_component`] and
    /// `docs/design/storybook.md` §4.1.
    Component,
}

/// Where the page's sub-resources come from. The CLI implements it over
/// the file system (recording every read for the build cache); tests
/// implement it over a map.
pub trait Resources {
    /// Reads a resource referenced from the page as `url` (relative to
    /// `base`, the URL of the document or style sheet that references it).
    /// Returns its resolved name and bytes.
    fn read(&mut self, url: &str, base: &str) -> Option<Resource>;

    /// Reads `url` against each of `bases` in turn and returns the first
    /// answer: one lookup whose base is not known (a `background-image`,
    /// whose computed style no longer says which sheet it came from). A
    /// resolver that reports what it could not read reports nothing of this
    /// lookup when a base serves it. By default, [`Resources::read`] for
    /// each base.
    fn read_any(&mut self, url: &str, bases: &[&str]) -> Option<Resource> {
        bases.iter().find_map(|base| self.read(url, base))
    }

    /// Whether this resolver fetches `http(s)` URLs itself, under a policy
    /// of its own (what it may reach, how much). An absolute reference it
    /// does not serve was then refused or failed, and is not handed to Qt
    /// to load in its place, which would apply none of that policy. By
    /// default `false`: Qt loads a remote reference the resolver leaves.
    fn fetches_web(&self) -> bool {
        false
    }

    /// Where Qt's player may stream `url` from: an absolute URL (not
    /// `data:`) a `<video>` or `<audio>` plays, which is not downloaded, as
    /// a browser does not download a stream whole. `None` when this resolver
    /// refuses it: the element then has no source. A resolver that fetches
    /// the web checks it under its own policy (what it may reach, where
    /// its redirects lead) and returns the URL to hand Qt, the one it
    /// checked. By default, a resolver that does not fetch the web leaves
    /// `url` to Qt as it is, and one that does ([`Resources::fetches_web`])
    /// refuses it, since Qt would load it under none of its rules.
    fn stream(&mut self, url: &str) -> Option<String> {
        (!self.fetches_web()).then(|| url.to_owned())
    }

    /// Whether the `<video>` or `<audio>` file at `url` (absolute, as
    /// [`Resources::stream`] is given it) is read with [`Resources::read`]
    /// and copied beside the page instead of streamed. A resolver whose
    /// rules Qt's player could not keep at run time says so: the player
    /// follows a redirect, looks a name up again and sends no credentials of
    /// the resolver's, so a file that must stay within what the resolver
    /// reaches or is let in to is fetched by it, under its bounds, and
    /// played from the copy. A file it does not serve leaves the element
    /// without a source. By default `false`: streamed.
    fn copies_media(&self, _url: &str) -> bool {
        false
    }

    /// Whether this resolver has itself reported why it did not serve
    /// `url`, asked for against `base` ([`Resources::read`], or
    /// [`Resources::stream`] for an absolute `url`). The converter then
    /// adds no warning of its own for that file, which would name it a
    /// second time and without the reason. By default `false`.
    fn reported(&self, _url: &str, _base: &str) -> bool {
        false
    }

    /// The media type the resource read as `resolved` (a
    /// [`Resource::resolved`]) was served with: the essence of its MIME
    /// type, lower case and without parameters (`text/css`), when this
    /// resolver knows it (an HTTP response's `Content-Type`, a `data:`
    /// URL's type). `None` is unknown, and a style sheet of unknown type is
    /// applied, as a local file is. By default `None`.
    ///
    /// A style sheet served as anything but `text/css` is not applied in a
    /// document that is not in quirks mode (HTML, "link type stylesheet").
    fn media_type(&mut self, resolved: &str) -> Option<String> {
        let _ = resolved;
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource {
    /// Resolved path/URL (used in diagnostics and as base for its own
    /// relative references).
    pub resolved: String,
    pub bytes: Vec<u8>,
}

/// Resources that are never found (for converting a single string).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoResources;

impl Resources for NoResources {
    fn read(&mut self, _url: &str, _base: &str) -> Option<Resource> {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub html: String,
    /// URL or path of the HTML document (base for relative references).
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    /// `html`, `css`, `js` or `qml`; `fetch` for what a resolver that fetches
    /// (`eldur_fetch`) reports.
    pub stage: &'static str,
    pub source: String,
    pub line: Option<u32>,
    pub message: String,
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sev = match self.severity {
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Error => "error",
        };
        write!(f, "{sev}[{}]: {}", self.stage, self.source)?;
        if let Some(line) = self.line {
            write!(f, ":{line}")?;
        }
        write!(f, ": {}", self.message)
    }
}

/// A file to write, relative to the output directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputFile {
    pub path: PathBuf,
    pub contents: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Output {
    /// Always `Main.qml` (the component, with [`RootKind::Component`]);
    /// plus `page.js` and `eldur_runtime.js` when the page has scripts,
    /// and copies of local images/fonts it uses under `assets/`
    /// (referenced relatively from the QML).
    pub files: Vec<OutputFile>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Output {
    /// `Main.qml` as text.
    #[must_use]
    pub fn main_qml(&self) -> Option<&str> {
        self.files
            .iter()
            .find(|f| f.path == std::path::Path::new("Main.qml"))
            .and_then(|f| std::str::from_utf8(&f.contents).ok())
    }
}

/// Converts one HTML document. Never fails: what cannot be converted is
/// approximated or dropped, with a diagnostic.
#[must_use]
pub fn convert(input: &Input, options: &Options, resources: &mut dyn Resources) -> Output {
    pipeline::convert(input, options, resources)
}

/// What [`convert_component`] makes of a page: one element of it as a QML
/// component.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ComponentOutput {
    /// The component: its root object is the root element's own, `id: root`.
    pub document: eldur_qml::Document,
    /// For each emitted QML object made from an element carrying
    /// `data-eldur-node`, its path of child indices from the root (index
    /// among the object's `Member::Child` entries, in order) and the
    /// attribute's value. In document order of the objects.
    pub provenance: Vec<(Vec<usize>, String)>,
    /// Everything except the component's own QML: runtime js, `Eldur*.qml`
    /// helpers, assets.
    pub files: Vec<OutputFile>,
    pub diagnostics: Vec<Diagnostic>,
}

/// Converts one element of a page into a QML component
/// ([`RootKind::Component`], whatever `options.root` says). Never fails: a
/// page without a root element gives an empty `Item` and an error
/// diagnostic.
///
/// The component is the box of the element marked `data-eldur-root`; when
/// no element is, the first element child of `#storybook-root`, or of
/// `<body>` on a page without one, with a warning.
/// `data-eldur-root="fullscreen"`, or a `<body>` with Storybook's
/// `sb-main-fullscreen` class, makes it fill the width it is given, as a
/// block-level root does: its `implicitWidth` is the width it had at
/// `options.viewport`. Any other root fits its content. Scripts
/// are not converted: a component is what the page showed.
/// `data-eldur-root` and `data-eldur-node` match attribute selectors as
/// any attribute does, and are never written to the QML.
#[must_use]
pub fn convert_component(
    input: &Input,
    options: &Options,
    resources: &mut dyn Resources,
) -> ComponentOutput {
    let options = Options {
        root: RootKind::Component,
        ..options.clone()
    };
    pipeline::convert_component(input, &options, resources)
}

/// Converts an HTML string with no sub-resources (tests, quick use).
#[must_use]
pub fn convert_str(html: &str, options: &Options) -> Output {
    convert(
        &Input {
            html: html.to_owned(),
            url: "index.html".to_owned(),
        },
        options,
        &mut NoResources,
    )
}

mod boxes;
mod component;
mod diag;
mod emit;
mod filter;
mod images;
pub use images::percent_decoded;
mod metadata;
mod paint_values;
mod pipeline;
mod scripts;
mod ua_rules;
mod web_fonts;
