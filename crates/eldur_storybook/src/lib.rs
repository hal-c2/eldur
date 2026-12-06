//! Storybook components to QML: the capture format and the merge
//! (`docs/design/storybook.md`, §2 and §4.2–4.5).
//!
//! A Storybook component is captured as several renderings of its args
//! story: the base args, then each arg changed alone. Each rendering is
//! converted to an [`eldur_qml::Document`] by `eldur_convert`. [`merge`]
//! turns those documents into one component: a property per arg, bindings
//! where a value depends on args, a signal per action, `visible:` for
//! objects present in only some renderings, and a `Loader` where the shape
//! itself changes.
//!
//! # Alignment
//!
//! Renderings are aligned against the base, object by object, from the root
//! down. Children are aligned by the longest common subsequence of a key:
//! the QML type, and the tag and first class of the element the converter
//! made the object from, which it writes in the comment before each child
//! (`// <button class="storybook-button ...">`). Provenance (`data-eldur-node`)
//! is not part of the key, as the capture numbers nodes in tree order, so an
//! element that appears in one rendering renumbers every later one; it is
//! used to find where an action fires. Each later rendering is aligned
//! against the union of the earlier ones, so a child seen in any rendering
//! keeps its place among its siblings.
//!
//! Between two matched children, one unmatched child on each side made from
//! the same tag or with the same first class (`<input class="form-control">`
//! and `<textarea class="form-control">`), or both without a comment, is one
//! element whose QML type changed: the two become *shapes* of one slot. An
//! object value (`background: Item {…}` against `background: Rectangle {…}`)
//! whose type changes is a slot of shapes too. Anything else unmatched is an
//! object present in some renderings only.
//!
//! Ids are made stable: the base's ids are kept, an object matched in
//! another rendering takes its match's id, and every expression of that
//! rendering is rewritten with it (whole identifiers, outside strings, not
//! after a `.`). An object no earlier rendering has keeps its id, suffixed
//! when the name is taken.
//!
//! # Bindings
//!
//! Each property's values are split into literals (numbers, strings,
//! colours, booleans) and the expression text between them. When the text
//! is the same in every rendering, each literal is bound on its own, so
//! `Math.min(implicitWidth, 120)` against `Math.min(implicitWidth, 96)`
//! gives `Math.min(implicitWidth, root.size === "small" ? 96 : 120)`.
//! Otherwise the whole values are bound. Per arg kind:
//!
//! - boolean: `root.disabled ? y : x`.
//! - enum: a ternary when one value differs from the base
//!   (`root.size === "small" ? 12 : 14`, or a `||` of options sharing it),
//!   otherwise `({ "small": 12, "large": 16 })[root.size] ?? 14`.
//! - string: when a value holds the probe text `Eldur·probe·<arg>`, the value
//!   is a template of the arg (`"Say " + root.label`); an upper- or
//!   lower-cased probe gives `.toUpperCase()`/`.toLowerCase()`.
//! - number: `a * root.count + b` when the base and the samples are
//!   collinear (a note when there are only two points), otherwise a lookup of
//!   the sampled values and a warning.
//!
//! Booleans read as conditions (`root.loading`, `!root.disabled`) rather than
//! ternaries of `true` and `false`. A template or a fit is the fallback the
//! discrete args override. When two args change the same literal, the later
//! in argTypes order decides (§3), a warning names both and a
//! [`CaptureRequest`] asks for the pair.
//!
//! A property set in some renderings only takes its Qt default in the others
//! when the merge knows it (`visible`, `opacity`, `font.bold`, `Layout.*`, an
//! `Item`'s `implicitWidth`, …). Otherwise, on an item, a `Binding { target;
//! property; value; when }` child sets it in the renderings that set it, and
//! Qt gives its own default back in the others (a `Text`'s `lineHeight`, a
//! control's `implicitWidth`); elsewhere the renderings without it are left
//! out of its binding, with a warning. A declared property's value is bound
//! over the renderings that declare it only, as nothing else reads it.
//! Functions, handlers and behaviours that differ between renderings keep
//! the first rendering's, with a warning.
//!
//! # Properties
//!
//! An arg named `children` is `text` when it is a string, `content`
//! otherwise; other names are made lower camel case identifiers. A name the
//! root's Qt type already has (inherited ones included, from Qt's
//! `.qmltypes`), or one of `size`, `color`, `visible`, `enabled`, `font`, is
//! prefixed with the component's name (`buttonSize`), with a note. When the
//! root's own property of the plain name ends up bound to exactly that arg
//! (a Button's `text: root.buttonText` for an arg `children`), the arg *is*
//! that property: no declaration, the base value as its default. An arg whose
//! name does not clash (a Button's `label`) is declared even when the root
//! binds a property of its own to it (`text: root.label`), as the Storybook
//! name is the component's API. Types: boolean → `bool`,
//! string → `string`, number → `real`, enum → `string` (`real` or `var` for
//! options that are not all strings). Defaults are the base args. Args of
//! unsupported kinds are not exposed, with a note.
//!
//! `disabled` on a root that is a Qt Quick Controls control also sets
//! `enabled: !root.disabled`.
//!
//! # Signals
//!
//! An action arg `onClick` is `signal clicked()`, `onValueChange` is
//! `valueChanged`, `onFooBar` is `fooBar`. It is emitted from every object
//! whose provenance, in any rendering, is the action's node (each shape of a
//! slot): `onClicked` on an object with a
//! `clicked` signal (a `Button`, a `MouseArea`), `onToggled`, `onTextEdited`,
//! `onEditingFinished`, `onMoved` or `onActivated` for change and input
//! events on controls with those signals, and otherwise, for a click, a
//! `TapHandler` added to the object. When the node is the root itself and its
//! type already has the signal (a `Button` root's `clicked`), nothing is
//! declared: the native signal is the component's. A signal name the root
//! has for something else is prefixed like a property. An action never seen
//! to fire, or whose node the merge cannot find, is declared and reported as
//! not connected.
//!
//! # Structure
//!
//! An object present in some renderings only gets `visible:` with the
//! condition under which it is there, and-ed with its own `visible` binding.
//! A slot with shapes becomes a `Loader` whose `sourceComponent` picks one of
//! several `Component { … }` objects (one per shape, declared on the
//! component's root), with a warning; the shapes' `Layout.*` and `anchors.*`
//! move to the `Loader`, and a shape's reads of them read the `Loader`'s. The
//! `Loader` takes the element's id (`email`) and each shape is
//! `email<Type>` (`emailTextField`), so what referred to the element from
//! outside refers to the `Loader`; a member read that way which `Loader`
//! does not have (`email.eldurCarry`) is declared on it, typed as the shapes
//! declare it, and fed by a `Binding` in each shape, which `qmllint` can
//! check where `email.item.eldurCarry` it cannot. The components then read
//! the root's ids, so the document has `pragma ComponentBehavior: Bound`.
//! When the root's own type changes, the root is an `Item` sized by its
//! `Loader`. `Component` objects rather than inline `component` declarations
//! are used, as `eldur_qml` has no member for the latter; they behave the
//! same here.
//!
//! A shape is built from the renderings it appears in only: what those never
//! vary (a `TextArea` that was only rendered with the base args) stays a
//! literal.
//!
//! Renderings that change more than one arg from the base (combination
//! samples, §3) are left out of this merge, with a note.

mod bind;
mod capture;
mod expr;
mod merge;
mod names;
pub mod parity;
mod qt_types;

#[cfg(test)]
mod qml_read;

use std::collections::BTreeMap;
use std::fmt;

pub use capture::{
    Action, ArgKind, ArgType, ArgTypes, CAPTURE_VERSION, Capture, CaptureComponent, CaptureError,
    Sample, Story, StoryKind, StorybookInfo, Viewport,
};
pub use merge::merge;

/// One rendering of a component's args story, converted.
#[derive(Debug, Clone, PartialEq)]
pub struct Rendering {
    /// Every arg the rendering was made with.
    pub args: BTreeMap<String, serde_json::Value>,
    /// The arg changed from the base; `None` for the base itself, and for a
    /// sample whose arg the merge should work out from `args`.
    pub varied: Option<String>,
    pub document: eldur_qml::Document,
    /// For each QML object, by its path of child indices (among
    /// `Member::Child` entries) from the root, the `data-eldur-node` of the
    /// element it was made from.
    pub provenance: Vec<(Vec<usize>, String)>,
}

/// What the merge needs to know about a component besides its renderings.
#[derive(Debug, Clone, PartialEq)]
pub struct ComponentSpec {
    /// The QML type name (`Button`); also the prefix for names that clash.
    pub name: String,
    /// In capture order: a later arg decides over an earlier one.
    pub arg_types: Vec<(String, ArgType)>,
    pub actions: Vec<Action>,
}

impl ComponentSpec {
    #[must_use]
    pub fn from_capture(component: &CaptureComponent) -> Self {
        Self {
            name: component.name.clone(),
            arg_types: component.arg_types.0.clone(),
            actions: component.actions.clone(),
        }
    }
}

/// The merged component.
#[derive(Debug, Clone, PartialEq)]
pub struct Merged {
    pub document: eldur_qml::Document,
    pub diagnostics: Vec<Diagnostic>,
    /// Arg combinations a second capture should render (§3,
    /// `capture-requests.json`).
    pub capture_requests: Vec<CaptureRequest>,
    /// The property each explorable arg is, in argTypes order: what a user
    /// of the component sets to give it a story's args.
    pub properties: Vec<ArgProperty>,
    /// The signal each action arg is, in the order they are declared.
    pub signals: Vec<ArgSignal>,
}

/// An arg as a property of the merged component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArgProperty {
    pub arg: String,
    /// `label`, a prefixed name when the plain one is taken on the root
    /// (`buttonWidth`), or the root's own property (`text`).
    pub property: String,
    /// The QML type of the declaration: `bool`, `string`, `real` or `var`.
    pub ty: String,
    pub kind: ArgKind,
}

/// An action arg as a signal of the merged component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArgSignal {
    pub arg: String,
    /// The declared signal, or the root's own (`clicked`).
    pub signal: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

/// A note about the merge. Its own type rather than `eldur_convert`'s, so
/// the merge does not depend on the converter; the stage is always
/// `storybook`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    /// What it is about: the component, `Button.background.color` for a
    /// property, or an arg.
    pub subject: String,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sev = match self.severity {
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Error => "error",
        };
        write!(f, "{sev}[storybook]: {} {}", self.subject, self.message)
    }
}

/// Two args that change the same property, whose combination was not
/// sampled.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct CaptureRequest {
    pub component: String,
    /// In argTypes order.
    pub args: [String; 2],
    /// The properties that depend on both (`Button.background.color`).
    pub properties: Vec<String>,
}
