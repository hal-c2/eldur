# Design: Storybook components to Ljós

Status: Slices 1–4 built (see §11) · Branch: `storybook-components-to-ljos`

A design system written for the web (React, Vue, Svelte, Angular, web
components) usually has a Storybook: every component, rendered alone, in the
states its authors care about, with its props described as `args` and
`argTypes`. This document says how Eldur turns a Storybook into Ljós
components: one `.ljos` file per component, with properties for its props
and signals for its callbacks, and a gallery of every story to check it
against.

Eldur so far converts a *page* into a *window*. Here it converts *several
renderings of one component* into *one component*. The page converter does
the HTML/CSS → QML mapping for each rendering. What is new is how the input
is captured, the component root, and the step that merges renderings into
properties and bindings.

---

## 0. Decisions in brief

1. **Capture in Chromium, convert offline.** Stories are framework bundles
   that Eldur's script support (classic scripts against `eldur_runtime.js`)
   will never run. A Node + Playwright script (`tools/storybook/capture.mjs`)
   drives Storybook's own preview in Chromium and writes a *capture*: each
   rendering as a static HTML snapshot (DOM plus the style sheets' rules,
   no scripts) and a `capture.json` manifest. Everything after that is Rust,
   deterministic, and runs without a browser. Corpus cases are captures.
2. **Storybook's runtime is the interface.** The capture reads the story
   index (`index.json`), each story's `args`/`argTypes`/`parameters` from
   the preview, changes args with the preview's `updateStoryArgs` event
   and waits for `storyRendered`. It does not parse `*.stories.tsx`. That
   works for every framework Storybook supports, and docgen has already
   turned TypeScript prop types into `argTypes` (a union of string
   literals arrives as `options`, §1).
3. **Explore args one at a time.** Besides the authored stories, the
   capture renders each component's args story again for each arg value:
   each enum option, each boolean flipped, a probe string for each string
   arg, two probe numbers for each number arg. Every other arg stays at the
   base. The number of renderings grows with the number of arg values, not
   with their product (§3).
4. **Style sheets are kept as rules.** The snapshot carries every rule of
   every sheet, from `cssRules` (so CSS-in-JS rules added with
   `insertRule`, and constructed sheets, are not lost), not computed styles.
   `:hover`, `:focus`, `:active` and `:disabled` then go through the
   converter's existing state variants (`docs/design/dynamic-styles.md`).
5. **Callbacks are found by probing.** A function arg (`onClick`, or any arg
   Storybook marks as an action) is replaced in the capture with a
   recorder. The capture dispatches the matching event on each interactive
   element and records which element fires which arg. The component gets
   `signal clicked()` and the element's handler emits it (§4.4).
6. **Component root.** A new `RootKind::Component` makes the component's
   own element, inside the story's decorators, the QML root, sized to its
   content. There is no
   window, `Flickable` or canvas background. `layout: 'fullscreen'` and
   block-level roots fill their parent's width (§4.1).
7. **Merge by aligning QML trees.** Each rendering of a component is
   converted to an `eldur_qml::Document`. The renderings are aligned
   object by object. A value that changes with one arg becomes a binding on
   that arg's property. An object that exists in only some renderings gets
   `visible:`. A shape that cannot be aligned becomes a `Loader` over
   inline components, with a diagnostic (§4).
8. **Ljós owns `.ljos`.** Eldur writes Qt QML. When `ljos` is found,
   `ljos migrate --write` lowers it to Ljós's API and renames it `.ljos`.
   Ljós's lowering is the single authority for that dialect, and Eldur
   does not duplicate it.
9. **Generated, then owned.** Unlike `Main.qml`, a component is meant to be
   edited. Eldur records what it wrote, in `eldur-storybook.json`, and does
   not overwrite a component file that was changed since. It says so and
   writes the new version beside it (`Button.eldur.qml`).
10. **Checked against Chromium.** Every authored story with args is
    instantiated from the merged component with those args. It is rendered
    in ljos (then qml6) and compared with the capture's screenshot by the
    visual harness. That checks the merge, not only the conversion.

---

## 1. What a Storybook gives us

A Storybook, whether a dev server (`storybook dev`, usually
`http://localhost:6006`) or a static build (`storybook build` →
`storybook-static/`), serves:

- `index.json` (`stories.json` before 7.0): every entry's `id`
  (`components-button--default`), `title` (`Components/Button`), `name`,
  `type` (`story` or `docs`), `tags`, `importPath`, and in 8.x and later
  `componentPath` when the stories file names its component.
- `project.json`: the Storybook version, renderer and framework. A
  Storybook 10 with the components manifest also serves
  `manifests/components.json`, with each component's docgen and each
  story's source snippet. The capture reads it when it is there and needs
  none of it.
- `iframe.html?id=<id>&viewMode=story`: one story rendered alone, in
  `#storybook-root` (`#root` before 7.0).
- In that frame, `window.__STORYBOOK_PREVIEW__`, whose story store gives
  each story's `args`, `initialArgs`, `argTypes` (with `options`,
  `control`, `type`, `action`, `defaultValue`/`table.defaultValue`) and
  `parameters` (`layout`, `backgrounds`, `viewport`). The addons channel
  (`window.__STORYBOOK_ADDONS_CHANNEL__`) takes `updateStoryArgs`,
  `resetStoryArgs` and `updateGlobals`, and emits `storyRendered`, after the
  story's `play` function if it has one.

Checked on 2026-12-06 against two public Storybook 10 builds, Primer React
(`primer.style/react/storybook`, MIT) and Carbon React
(`react.carbondesignsystem.com`, Apache-2.0):

- `__STORYBOOK_PREVIEW__.currentRender.story` has `initialArgs`,
  `argTypes`, `parameters`, `component` and `componentId`, and
  `storyStoreValue.args.get(id)` has the current args.
- An enum is not typed as one. Primer's `variant` is `type: { name:
  'string' }` with `options: ['default', 'primary', 'danger', 'invisible',
  'link']` and a radio control. Its `leadingVisual` is `type: { name:
  'object' }` with icon names as `options`, mapped to React elements. Any
  argType with `options` is therefore an enum, whatever its type. An
  options-mapped object arg is explored option by option, like any enum,
  and that is how icon slots show up (§4.5).
- `updateStoryArgs` re-renders in place and `storyRendered` follows
  (Primer's `variant: 'danger'` gives `data-variant="danger"`).
- Decorators wrap the component. Primer's button sits four `<div>`s deep
  (`ThemeProvider`, `story-wrap`, `BaseStyles`, a loading wrapper), and the
  theme's custom properties are set on those wrappers. The component's
  root is therefore not `#storybook-root`'s child (§2.1).
- Neither declares action args. Callbacks are probed when a story has them
  (`fn()` args, or argTypes with `action`), and a story without them gets
  only what its elements give (a `<button>` is a `Button` with
  `clicked`).

Stories come in two kinds, and real design systems have many of both.
Primer's `Components/Button` has `Playground`, driven by twelve args, and
`Components/Button/Features` has one story per feature (`Danger`,
`Disabled`, …), each rendering fixed props.

- **Args stories** show one instance driven by args. They define the
  component's API and are what the merge works from.
- **Render stories** show compositions. They are converted as they are,
  into static gallery pages (§5). Once nested components are recognised
  (§7), their instances become uses of the merged components.

A component is what a story's `component` is. The capture visits a
Storybook's stories in one preview page (switching with `setCurrentStory`)
and keys components by identity, so Primer's `Components/Button` and
`Components/Button/Features` are one component. Stories whose `component`
is unset fall back to their `title`'s first segments (`Components/Button`).
The component's name is its docgen `displayName`, else the title's last
segment (`Forms/Text Field` → `TextField`).

Its *args story* is chosen by trying. Candidates go in order of how many
args they set. The first candidate where changing an arg changes the
rendering wins. A story whose `render` ignores its args never does.

## 2. The capture

`node tools/storybook/capture.mjs <storybook-url-or-dir> -o <capture-dir>`
(a static directory is served on a loopback port for the run).

```
capture/
  capture.json
  stories/<story-id>.html          authored story, base args
  stories/<story-id>.png           its Chromium screenshot (verification)
  samples/<story-id>/<n>.html      arg exploration renderings
  assets/…                         images and fonts the snapshots reference
```

`capture.json` (versioned; `eldur_storybook` refuses a major version it
does not know):

```json
{
  "version": 1,
  "storybook": { "version": "8.6.19", "renderer": "react" },
  "viewport": { "width": 1280, "height": 800 },
  "components": [{
    "name": "Button",
    "titles": ["Components/Button", "Components/Button/Features"],
    "argsStory": "components-button--playground",
    "argTypes": {
      "variant": { "kind": "enum", "options": ["default", "primary", "danger", "invisible", "link"], "default": "default" },
      "disabled": { "kind": "boolean", "default": false },
      "children": { "kind": "string", "default": "Button" },
      "onClick": { "kind": "action" }
    },
    "stories": [{
      "id": "components-button--playground", "name": "Playground",
      "kind": "args", "args": { "variant": "default", "disabled": false },
      "layout": "padded", "html": "stories/components-button--playground.html",
      "png": "stories/components-button--playground.png"
    }],
    "samples": [{
      "html": "samples/components-button--playground/3.html",
      "args": { "variant": "danger", "disabled": false },
      "varied": "variant"
    }],
    "actions": [{ "arg": "onClick", "event": "click", "node": "n4" }]
  }]
}
```

### 2.1 Snapshots

A snapshot is an HTML document that Eldur's page converter can read as it
is:

- The `<html>`/`<body>` attributes and classes (theme classes such as
  `data-theme="dark"` live there), and `#storybook-root`'s subtree,
  decorators included: their custom properties and inherited styles are
  part of what the component looks like.
- The component's root element is marked `data-eldur-root`. With React, it
  is the first host node under the fiber whose `type` is the story's
  `component` (as on Carbon). Vue has `__vueParentComponent` and Angular
  has `ng.getComponent`. Otherwise, as on Primer, whose story names no
  `component` the fiber can match, it is the structural choice: go down
  from `#storybook-root` through elements that have a single element
  child and are the same in every rendering of the component. Stop at the
  first that differs between renderings, or that has several
  children.
- One `<style>` per sheet, its text rebuilt from `cssRules` in order, with
  `url()`s rewritten to the copied assets. `<link rel=stylesheet>` to
  fonts stays a link if it is cross-origin and unreadable.
- Form state the DOM does not carry as attributes (`value`, `checked`,
  `selected`, `indeterminate`) is written back as attributes, so the
  converter sees what Chromium showed.
- Every element gets `data-eldur-node="n<k>"`, numbered in tree order.
  Probed actions (§0.5) and the merge's provenance refer to it.
  The converter ignores it in output.
- No scripts. A story that works only with its scripts (a dropdown opened
  by its `play` function, say) is captured in the state Chromium shows.
  Its other states come from other stories.

Shadow DOM (web components) is written as declarative shadow roots
(`<template shadowrootmode="open">`) holding the shadow root's sheets. Eldur
does not build shadow trees yet: `eldur_dom` keeps such a `<template>` as
an inert fragment and `eldur_css` matches `:host` against nothing. Web
component libraries therefore need declarative shadow DOM in `eldur_dom`
and shadow-scoped cascade in `eldur_css`, as the HTML and CSS Scoping
specifications define them. That is a slice of its own (§10), not
a capture-side rewrite of selectors.

### 2.2 Exploring args

For a component's args story, with base args B (its `initialArgs`, unset
args filled from each argType's default):

| argType | Renderings |
|---|---|
| boolean | B with the arg flipped |
| enum (`options`, select/radio/inline-radio control) | B with each other option |
| string / text control | B with a probe string, `Eldur·probe·<arg>` |
| number / range | B with two probe values (base + 1, base × 2 + 3; within `min`/`max` when given) |
| object, array, color, date, node | none; the arg stays at its base, and the merge reports it as not exposed |
| action / function | none (probed instead, §0.5) |

The capture stops at a cap (default 64 renderings per component) and says
which args it left unexplored.

## 3. Why one at a time is enough to start, and where it is not

Most design-system props affect disjoint properties. `variant` sets
colours, `size` sets padding and font size, and `disabled` sets opacity.
One-at-a-time sampling finds each property's dependence on each arg
exactly when that holds. When two args change the *same* property of the
*same* object (`variant` and `disabled` both set the background), the value
for the combination is unknown. The merge then:

1. writes the binding with the later arg (in argTypes order) deciding over
   the earlier one, as the most likely CSS (`.btn:disabled` after
   `.btn-primary`),
2. reports `warning[storybook]: Button.background.color depends on variant
   and disabled; their combination was not sampled`, and
3. lists the pair in `capture-requests.json`. Run against a live
   Storybook, `eldur storybook` captures those pairs and merges again (§6).

Authored stories often cover combinations (`Disabled` with `variant:
'primary'`). The verification (§0.10) compares them, so a wrong guess
shows up as a failing story, not as a silent difference.

## 4. The merge

### 4.1 Component root

`RootKind::Component` (added to `eldur_convert::RootKind`) and a new entry
point:

```rust
pub struct ComponentOutput {
    pub document: eldur_qml::Document,
    /// For each QML object (by path of child indices from the root), the
    /// `data-eldur-node` of the element it was made from.
    pub provenance: Vec<(Vec<usize>, String)>,
    pub files: Vec<OutputFile>,          // runtime, Eldur*.qml, assets
    pub diagnostics: Vec<Diagnostic>,
}

pub fn convert_component(input: &Input, options: &Options,
                         resources: &mut dyn Resources) -> ComponentOutput;
```

The root is the box of the element marked `data-eldur-root` (§2.1). The
whole document is still styled, so custom properties and inherited
values from the decorators reach it. Inherited properties (font, colour)
that the root gets from its ancestors are resolved into the root, so the
component looks the same in any parent. The ancestors themselves are not
emitted.

- `layout: 'centered'` or `'padded'` with an inline-level root (inline,
  inline-block, inline-flex, a `<button>`): sized to content
  (`implicitWidth`/`implicitHeight`).
- A block-level root, or `layout: 'fullscreen'`: `implicitWidth` from
  Chromium's rendered width, and the width is the parent's to set.

As built (slice 2):

- **Which element.** The first element marked `data-eldur-root`; a second
  marked element gets a warning. Without one, the first element child of
  `#storybook-root` that generates a box, or of `<body>` on a page with no
  `#storybook-root`, with a warning that counts the elements left out. An
  empty `#storybook-root`, or a marked root with `display: none`, is an
  error and the component is an empty `Item { id: root }`.
- **Width.** `implicitWidth` is the root's border-box width at the
  conversion viewport, computed by walking its ancestors' widths, margins,
  borders and padding (Eldur's own layout, which the e2e tests hold to
  Chromium's). An ancestor that lays its children out other than as
  blocks (flex, grid, table) or a floating root stops the walk at that
  ancestor's content width, with a note. A root whose object is a layout
  (`ColumnLayout`, which computes its own implicit size) is wrapped in an
  `Item` that carries the width.
- **Fullscreen.** `data-eldur-root="fullscreen"` (a token of the
  attribute's value), or Storybook's `sb-main-fullscreen` class on
  `<body>`. It gives an inline-level root the full available width too.
- **Placement.** The margins, `x`/`y`, anchors and `Layout.*` that placed
  the root in its parent's flow are dropped: they are the user's.
- **Ids.** `root` is reserved, as in a page. The root object gets
  `id: root`; an id it already had (its element's, or one a state
  binding needed) is renamed with every reference to it. Every other id
  is claimed from the same per-file set as in a page, so ids stay unique
  within the file.
- **Nothing around it.** No window, `Flickable`, scroll bars or canvas
  background. Absolute and fixed boxes whose containing block is the
  initial one are placed in an `Item { id: initialContainingBlock }`
  filling the root (fixed ones with a warning: there is no window to fix
  them to). Fragment links emit the root's `fragmentRequested(link)`
  signal, as there is no page to scroll. `QtQuick.Controls.Basic` and
  `QtQuick.Layouts` are imported only when the component uses them.
- **Scripts.** Left out, with one warning that counts the `<script>`s and
  event handler attributes; the story's behaviour comes from the merge's
  signals (§4.4).
- **`data-eldur-*`.** Never in the QML. `data-eldur-node` is read from
  the element, and `provenance` lists each object made from a marked
  element, by its path of indices among the `Member::Child`ren from the
  root (`[]` is the root). A marked element that becomes part of a text
  run (`<strong>` in a `<p>`) is not an object and has no entry.
- **`eldur convert --root component`** writes the component as
  `Main.qml`, as `convert` with `RootKind::Component` does; `qml6` and
  `ljos run` open it at its own size.
- **Not yet.** `vw`/`vh` lengths resolve against the root's size, not a
  window's. A `<details>` no longer toggles (its toggling is a script).
  Images and fonts the page uses outside the component are still written.

### 4.2 Alignment

The renderings of one component are aligned against the base rendering,
object by object, from the root down. Two objects match when their
`type_name` matches and the elements they came from have the same tag.
The tag and first class are read from the source comments the converter
writes on each object, not from provenance: a sample's provenance paths
shift when an element appears or disappears above them. An
object's children are aligned by the longest common subsequence of
(type, tag, first class) keys. That handles a child that appears in one
rendering (an icon with `loading`, an error message with `invalid`)
without misaligning its siblings.

Ids are made stable before merging. The base rendering's ids are kept,
and a matched object in another rendering is renamed to its match's id
(expressions in its members are rewritten with it).

### 4.3 Bindings

For each matched object and each property, collect its value in the base
and in each sampled rendering, and group the renderings that differ by the
arg they varied:

| Arg kind | Values | Binding |
|---|---|---|
| boolean | base `x`, flipped `y` | `root.disabled ? y : x` |
| enum | one per option | `({ primary: x, ghost: y })[root.variant] ?? x` when there are more than two distinct values, a ternary for two |
| string | the probe appears in the value | the value as a template with the probe replaced by `root.<arg>`. `text: "Eldur·probe·children"` becomes `text: root.text` |
| number | values at three points | `a * root.<arg> + b` when they are collinear, otherwise the sampled points as a lookup with a warning |
| any | the same in every rendering | the value, unchanged |

Values in `Value::Expr` that differ only in a number or a colour literal
are compared after the literal is factored out. `width: Math.min(implicitWidth, 120)`
against `Math.min(implicitWidth, 96)` gives `Math.min(implicitWidth,
root.size === "sm" ? 96 : 120)`, not a ternary of whole expressions.

Arg names become QML property names: `children` → `text` when it is a
string, otherwise `content` (§4.5). Names that clash with the root type's
own properties (`color`, `size`, `visible`, `enabled`, `font`) get the
component's prefix (`buttonSize`), with a note. Types: boolean → `bool`,
enum and string → `string`, number → `real`. Defaults are the base args.

`disabled` is special when the root is a control. It also binds the
root's `enabled: !root.disabled`, so Qt's own disabled handling and the
converter's `:disabled` state agree.

### 4.4 Signals

Each probed action `(arg, event, node)` becomes `signal <name>()` on the
root (`onClick` → `clicked`, `onChange` → `changed`, `onValueChange` →
`valueChanged`, `onOpenChange(open)` → `openChanged(bool open)` when the
recorder saw a boolean argument), emitted from the handler of the object
whose provenance is `node`: `onClicked: root.clicked()` on a `Button` or
`MouseArea`, `onTextEdited` on a `TextField`. An action the probe never saw
fire is declared and reported as not connected.

### 4.5 Structure

- An object present in some renderings only gets `visible:` with the
  condition under which it appeared. It is laid out as a Layout child, so
  an invisible one takes no space, as with `display: none`.
- An object whose type differs between renderings (an `<a>` when `href` is
  set, a `<button>` otherwise) cannot be aligned. The merge emits one
  `Component { id: … }` object per shape and a `Loader` choosing between
  them, and reports it. Each shape is merged only from the renderings that
  have that shape.
- `children` given as elements (a React node) cannot be explored with a
  probe string. Where a story sets it to markup, the subtree at that place
  becomes a `default property alias content: <slot>.data`, with a note
  that the story's own markup is in the gallery.

## 5. Output

`eldur storybook <capture-dir | storybook-url> -o <dir>`:

```
out/
  Button.qml … one per component (Button.ljos after migration)
  stories/ButtonVariants.qml       render stories, static
  Stories.qml                      a gallery: every story, by title
  Eldur*.qml, eldur_*.js, assets/  shared, each written once
  eldur-storybook.json             what was written, with hashes (§0.9)
```

`Stories.qml` lists every args story as an instance of its component with
the story's args (`Button { variant: "danger"; text: "Delete" }`) and
every render story as its static page. It is the file to open in
`ljos run`.

Then, when `ljos` is found (on `PATH`, or as `mise run dev` finds it), run
`ljos migrate --write` on the output and report what it lowered. With
`--ljos never`, or without `ljos`, the QML stays as it is and the report
says how to migrate.

## 6. With a live Storybook

Given a URL, `eldur storybook` runs the capture (Node and Playwright's
Chromium must be present; the CLI says so when they are not), merges, and
captures again for any `capture-requests.json` (§3). It stops after two
rounds. A capture directory alone is never re-captured.

## 7. Later

- **Nested components.** A render story's buttons should be `Button { … }`,
  not copies of a button's tree. React marks each DOM node with its fiber
  (`__reactFiber$…`), and Vue with `__vueParentComponent`. The capture can
  record, per node, which component rendered it when the renderer exposes
  that. The merge then replaces each such subtree with an instance whose
  args are read from the fiber's props. Without that information,
  structural matching against the merged component's renderings is the
  fallback.
- **Themes.** A toolbar global (`globals.theme`) that switches a theme
  class changes CSS custom properties. Capturing each value and diffing the
  custom properties gives a `Theme` singleton (Ljós has one,
  `Theme.surfaceRaised`) instead of literal colours.
- **Interaction states beyond CSS.** Storybook's `play` functions open
  menus and type into fields. Each authored story is one state today.
  Grouping a component's stories into QML `states` is possible once
  stories can be matched to a component state.

## 8. Testing

- **Capture:** `tools/storybook/test_capture.mjs` against a small
  Storybook fixture built once and checked in as a static build
  (`tests/storybook/fixture-static/`), with its sources beside it so it can
  be rebuilt. Its stories are Storybook's own template stories (MIT;
  `Button`, `Header`, `Page`), plus a few written for cases those lack:
  an action arg, an options-mapped icon arg, a render story, and a
  component behind a decorator.
- **Trials:** only public, open-source Storybooks, in
  `docs/trials/storybook.md` as `docs/trials/ljos-dev.md` is: Primer React
  (MIT, React, CSS modules, decorators without a fiber-visible
  `component`) and Carbon React (Apache-2.0, React, Sass, fiber-visible
  `component`) first. GitLab UI (MIT, Vue) and a web component library
  follow once their slices land.
- **Component root:** corpus-style cases in `tests/storybook/components/`
  (one snapshot each), checked by `qmllint` and loaded in ljos and qml6.
- **Merge:** `eldur_storybook` unit tests on hand-written `Document`s, plus
  insta snapshots of whole captures (`tests/storybook/captures/<name>/`)
  → merged components. Each snapshot's components load in qml6 and ljos
  off-screen without warnings, and are instantiated with every authored
  story's args.
- **Parity:** `mise run visual -- --storybook <capture>` scores every args
  story (merged component with the story's args) against its PNG.

## 9. Contract additions

Additions only:

- `eldur_convert`: `RootKind::Component`, `ComponentOutput`,
  `convert_component`.
- `eldur_convert`: the `data-eldur-node` attribute is read for provenance and
  not emitted.
- New crate `eldur_storybook`: `Capture` (serde, the §2 format),
  `ComponentSpec::from_capture`, `Rendering`, and
  `merge(&ComponentSpec, &Rendering, &[Rendering]) -> Merged`. The merge
  works on converted documents; the CLI does the converting. `Merged`
  carries the document, diagnostics, capture requests, and the properties
  and signals each arg became.
- `eldur_cli`: the `storybook` subcommand.

Adding a variant to `RootKind` breaks an exhaustive `match` in another
crate. `eldur_cli` matches on it (`convert_cmd.rs`, the CLI's tests).
It gets the new arm in the same change, and `--root component` comes
with it.

## 10. Slices

The slices touch disjoint files, so they can be built in parallel once
§4.1's signature is fixed.

1. **Capture**: `tools/storybook/capture.mjs`, the format, the fixture
   Storybook, and its tests.
2. **Component root**: `RootKind::Component`, `convert_component`,
   provenance, and the root sizing rules.
3. **Merge**: `eldur_storybook`, covering alignment, bindings, signals and
   structure, tested on hand-written captures.
4. **CLI and output**: `eldur storybook`, the gallery, `ljos migrate`, and
   the overwrite guard.
5. **Verification**: the visual harness's `--storybook` mode.
6. **Shadow DOM**: declarative shadow roots in `eldur_dom` and
   shadow-scoped cascade (`:host`, `::slotted`, `::part`) in `eldur_css`.
   Web component libraries (Lit, Shoelace, Material Web) need it, and
   React, Vue and Svelte libraries do not.
7. **Later** (§7): nested components, themes, and states.

## 11. As built (slices 1–4)

Where the implementation departs from, or settles, the text above.

**Capture** (`tools/storybook/`, documented in its README):

- Linked style sheets are written once to the capture directory and shared
  by every snapshot (`--inline-sheets` opts out). Inlined sheets came to
  51 MB for Primer's Button alone. Cross-origin sheets are fetched and
  stored like same-origin ones.
- The args story is one that uses its args, preferring the export or name
  `Playground`, then `Default`, then `Primary` or `Basic`, then the one with
  the most args. The most-args rule alone picked Carbon's
  `IconButtonWithBadge`.
- A story counts as rendered when Storybook's `storyRendered` has fired and
  `currentRender.isPending()` is false. The event fires before `afterEach`.
- Carbon registers its own action handlers, so actions are recorded by key
  and parameters as the page reports them.
- `--pairs <json>` renders the args story with two args changed, for the
  capture requests of §3. Those samples carry both arg names. The CLI
  re-captures with the requested pairs up to twice.
- The story stage is placed away from the cursor, so that no sample
  renders hovered.
- The sample cap counts samples, not stories. `--components` ignores case.

**CLI** (`eldur storybook`, `crates/eldur_cli/src/storybook_cmd/`):

- A component whose `argsStory` is null gets no merged file. Its stories
  are static pages, with a note.
- `stories/` has its own copy of the support files, since the stories are
  loaded from there.
- `Stories.qml` is a `Window` that imports `"stories"` and instantiates
  each story directly rather than through a `Loader`. An args story is an
  instance of the merged component only when its args are all properties
  of that component and its own conversion equals the merged rendering
  with the same args. Otherwise it shows its own rendering: Carbon's
  `IconButton` sets an arg not in `argTypes`, and Carbon's `Skeleton`
  renders `ButtonSkeleton`.
- Headers say the file was generated and may be edited. The guard writes a
  `.eldur.qml` or `.eldur.ljos` file beside a changed or unrecorded file,
  and `--force` overwrites it.
- A reserved or taken name gets a numeric suffix, and an empty name
  becomes `Unnamed`.

**Merge** (`eldur_storybook::merge`):

- A shape `Loader` takes the place, size and ids of the object it
  replaces. A read through a `Loader` falls back to the member's default
  when the shape is not loaded, and an id inside a list value is made
  unique.
- A two-arg sample is merged as an override around the one-arg binding:
  `({ "a|b": v })[a + "|" + b] ?? <one-arg binding>`. A combination of
  more than two args is left out, with a note.
- A property set in only some renderings keeps Qt's default in the others
  rather than the value of one of them. An unset enum arg is `null`.
  Identical samples are merged once.
- A condition on an arg is the shortest that holds over its sampled
  values: a threshold (`count > 0`), `!= null`, or the shorter of an
  in-set or not-in-set test. On Primer's Button this cut the `===` tests
  from 314 to 48 and the longest condition from 726 to 314 characters.

**Verification** (`--verify auto|always|never`): each rendering is
reproduced by instantiating the merged component in qml6 with the
rendering's args and comparing the item tree with the rendering's own
conversion. A rendering is named by the args it changes from the arg
types' defaults. A gallery instance that does not reproduce its story
falls back to the story's own rendering, with a note.

**Trials (Button only):**

| Storybook | `--verify` instances | `--verify` renderings | `ljos check` | `ljos migrate` lowers |
|---|---|---|---|---|
| Primer | 1 of 1 | 118 of 119 | 0 errors, 83 warnings | 1 of 41 files |
| Carbon | 7 of 7 | 51 of 51 | 0 errors | 11 of 14 files |
| fixture | 3 of 3 | 11 of 11 | | |

- qmllint is clean and qml6 loads both galleries without warnings.
- Primer's Playground, the instance of the merged Button, renders at the
  browser's size in ljos.
- Carbon's Radius has square corners, which is right: Chromium computes
  `--cds-button-radius: max` as 0.

**Open problems:**

- **Merge:** Primer's `loading=true` rendering is the one that does not
  reproduce. Inline SVG files are named by a hash of their markup, which
  includes React's generated ids (`:r5e:`, `:r5b:`), so the same spinner
  gets a different file in each rendering. The name should come from the
  markup without its generated ids (`eldur_dom`).
- **Converter:**
  - A `ColumnLayout` or `RowLayout` in which no child fills is kept by
    `ljos migrate`: Qt spreads the free room over the children and
    Ljós's `Column`/`Row` leave it at the end. CSS leaves it at the end
    too, so the converter should give such a layout a filling child.
  - The cascade has no `fill` or `stroke`, so an SVG that inherits
    `currentColor` from them paints in its default colour (Carbon's
    `IconButtonWithBadge`).
  - An element with `tabindex="-1"` is still a tab stop on pages laid out
    by path.
  - `EldurLines`'s `Component.onCompleted` takes about 47 ms on Primer's
    gallery, over ljos's 32 ms soft budget.
- **ljos** (filed in hal-c2/ljos-ui):
  - #1048: `ljos render` leaves a root `Window`'s `color` out of the PNG.
  - #1049: a `Binding` on `"Accessible.name"` fails at run time.
  - `ljos migrate` keeps most of Primer's files: #1050 (a member of a
    declared `property font`, in `EldurLines.qml`), #1051 (`Layout.row`
    in a `GridLayout`), #1052 (a `Layout.*` size that is a binding),
    #1053 (a filling layout nested in another).
