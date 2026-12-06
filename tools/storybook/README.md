# Storybook capture

Slice 1 of [`docs/design/storybook.md`](../../docs/design/storybook.md). It
drives a Storybook's own preview in headless Chromium and writes what Eldur
needs to turn the Storybook's components into QML:

- static HTML snapshots of each story;
- renderings with one arg varied at a time;
- screenshots;
- the action wiring.

It needs Node and Playwright's Chromium, nothing else. Storybook itself is
not installed: the capture talks to the preview a Storybook already serves.

```
node tools/storybook/capture.mjs <storybook-url-or-static-dir> -o <capture-dir>
    [--components <name,...>] [--stories <id,...>]
    [--max-samples-per-component 64] [--viewport 1280x800]
    [--no-shared-sheets] [--pairs <json-or-file>] [--timeout-ms 15000]
    [--max-asset-mb 64] [--quiet]
```

- **Source.** The source is a Storybook URL (`https://…/`, or its
  `iframe.html` / `index.html`) or a static build directory
  (`storybook-static/`). A static directory is served on a loopback port
  for the length of the run.
- **`--components`.** It takes titles (`Components/Button`), a title's
  last segment (`Button`), or that segment in PascalCase (`TextField` for
  `Text Field`).
  - Titles below a matching one (`Components/Button/Features`) are visited
    too.
  - Such a title is kept only when its stories turn out to render the same
    component, so `Components/Button/Set` with its own `ButtonSet` is left
    out.
- **`--stories`.** It takes story ids.
- **Requests.** They are sequential: one preview page, one story at a
  time. The capture reads `index.json` (or `stories.json`), `project.json`
  and the assets the snapshots reference, and nothing else.
- **`--no-shared-sheets`.** See [Sheets](#sheets). `--shared-sheets`, the
  default now, is still accepted.
- **`--pairs`.** See [Pairs](#pairs).
- **`--timeout-ms`.** It bounds each wait for a story to render.
- **`--max-asset-mb`.** An image, font or sheet larger than this is left
  out, with an `asset` failure. The download stops at the cap.
- **Tests.** `mise run storybook:test` runs `test_capture.mjs`
  (node:test) offline against [`fixtures/preview/`](fixtures/preview), a
  fake preview. The fake implements, in plain DOM, the part of Storybook's
  preview API the capture uses. The browser tests skip without Playwright's
  Chromium and say so. With `ELDUR_REQUIRE_PLAYWRIGHT=1` they fail instead.

## The capture directory

```
capture/
  capture.json
  stories/<story-id>.html          the story with its own args
  stories/<story-id>.png           its Chromium screenshot (verification)
  samples/<story-id>/<n>.html      renderings of the args story, one arg (or a --pairs pair) varied
  assets/<sha256-16><ext>          images, fonts and sheets (sheets inline with --no-shared-sheets)
```

The capture directory is self-contained: every reference in a snapshot is
relative to it, so it can be moved or archived as is.

## capture.json

This is format version 1, as §2 of the design specifies. Fields marked
**+** are additions to §2's example. Everything §2 shows is there under the
same name and in the same place.

```jsonc
{
  "version": 1,
  "storybook": {
    "version": "10.1.4",          // project.json's storybookVersion, or null
    "renderer": "react",          // project.json's renderer, "@storybook/" removed, or null
    "framework": "@storybook/react-vite"  // + project.json's framework name, or null
  },
  "viewport": { "width": 1280, "height": 800 },
  "components": [ /* see below */ ],
  "source": "https://…/",         // + what was captured, as given
  "options": {                    // + the options of the run
    "components": ["Components/Button"],
    "stories": [],
    "maxSamplesPerComponent": 64,
    "sharedSheets": true,
    "pairs": []                   // the --pairs pairs, as {component, args}
  },
  "failures": [ /* + see Failures */ ],
  "stats": {                      // +
    "seconds": 25.8,              // wall time of the run
    "assetBytes": 1153024,        // bytes written to assets/
    "lostCssRules": 0             // style rules dropped, see Sheets
  }
}
```

### A component

```jsonc
{
  "name": "Button",
  "titles": ["Components/Button", "Components/Button/Features"],
  "argsStory": "components-button--playground",   // null when no story's args drive it
  "argTypes": { "variant": { /* see below */ } },
  "stories": [ /* see below */ ],
  "samples": [ /* see below */ ],
  "actions": [ /* see below */ ],
  "unexplored": [ { "arg": "icon", "reason": "kind" } ]   // + see Exploring args
}
```

**`name`.** It is the component's `displayName` or function name when the
story names a `component`. Otherwise it is the PascalCase last segment of
the shortest title. Names are unique within a capture: a second `Button`
becomes `Button2`.

**How stories are grouped.**

- Stories whose `component` is the same object are one component.
- After a page reload the object is a new one, so the name plus a hash of
  the function source matches it again.
- A story with no `component` (Primer names none) is grouped by its title.
  Such a title group merges into a group whose title is a prefix of it.

**`argsStory`.**

- **Kind.** Each story is tried: up to three of its explorable args are
  changed one at a time, and if the rendering changes the story is an
  `args` story. Otherwise it is a `render` story, which ignores its args
  (galleries such as `Variants` or `Sizes`).
- **Choice.** Among the `args` stories, one whose name or export name is
  `Playground` wins, then `Default`, then `Primary` or `Basic` (case,
  spaces, `-` and `_` ignored); without one, the story with the most
  `initialArgs`. A gallery that declares many args but ignores them is a
  `render` story and never chosen. The name comes first because a variant
  can declare more args than the story meant for trying them (Carbon's
  `IconButtonWithBadge` and its `Default`).

### An argType

```jsonc
{
  "kind": "enum",                  // see Arg kinds
  "options": ["sm", "md", "lg"],   // enum only
  "default": "md",                 // the base value (the args story's arg, else defaultValue, else the docs default)
  "control": "radio",              // + the control's type; false when the control is disabled
  "type": "string",                // + argTypes[].type.name
  "min": 0, "max": 10,             // + number controls
  "mapped": true                   // + the option names map to values the preview holds (icons, elements)
}
```

**`default`.**

- It is absent when nothing gives a value.
- An enum default that is none of the options is dropped. For example, a
  docs summary of `Size.md` names no option.
- For a `mapped` enum, `options` and `default` are the option *names*.
  Updating an arg with a name is what the Storybook controls panel does too.

### A story

```jsonc
{
  "id": "components-button--playground",
  "name": "Playground",
  "kind": "args",                  // "args" or "render", see argsStory
  "args": { "variant": "default" },// the story's args as rendered (JSON-safe copy)
  "layout": "padded",              // parameters.layout, "padded" when unset
  "html": "stories/components-button--playground.html",
  "png": "stories/components-button--playground.png",
  "title": "Components/Button",    // + the story's title
  "root": "n7",                    // + data-eldur-node of the component's root
  "rootVia": "react-fiber",        // + how the root was found, see Roots
  "play": false,                   // + the story has a play function
  "error": "…"                     // + only when its play function threw (the snapshot is what it left)
}
```

**`args` copies.** The copy is JSON-safe: functions, elements, React
elements, non-finite numbers and objects that are not plain are left out,
and nesting stops at depth 6.

### A sample

```jsonc
{
  "html": "samples/components-button--playground/3.html",
  "args": { "variant": "danger", "disabled": false },  // the base args with `varied` set
  "varied": "variant",
  "value": "danger",               // + the value `varied` was set to
  "changed": true,                 // + the rendering differs from the args story's
  "root": "n7",                    // +
  "rootVia": "structural",         // +
  "error": "…"                     // + only when the play function threw
}
```

A **pair sample** (from `--pairs`) has no `varied` or `value`, so §2's
readers take it for a combination sample:

```jsonc
{
  "html": "samples/components-button--playground/9.html",
  "args": { "variant": "danger", "size": "lg", "disabled": false },
  "pair": ["variant", "size"],     // + the two args set
  "values": ["danger", "lg"],      // + their values, in that order
  "changed": true, "root": "n7", "rootVia": "structural"
}
```

`n` counts up from 1 across the component's samples. A sample whose
`changed` is false is kept: it says that the arg has no visible effect at
that base.

### An action

```jsonc
{ "arg": "onClick", "event": "click", "node": "n7", "key": "Enter", "params": ["event"] }
```

- **`key`** is an addition. It is present only for `keydown`/`keyup`, and
  holds the `KeyboardEvent.key` that fired it.
- **`params`** is also an addition. It lists the kind of each argument the
  callback received:
  - `"event"`, `"element"`, `"array"`, `"object"` or `"null"`;
  - or the argument's `typeof`.
- **Missing `params`.** `params` is absent when the call was seen only
  through Storybook's action channel. This happens when a story renders its
  own `action()` handler instead of the arg, as Carbon's Button does for
  `onClick`.

### Failures

A failure never stops the run. It is recorded and the run goes on:

```jsonc
{ "stage": "render", "story": "…", "event": "storyThrewException", "message": "…" }
```

Each `stage` carries these fields besides `message`:

| `stage` | When | Fields |
|---|---|---|
| `render` | A story errored, threw, is missing, or did not finish rendering within `--timeout-ms` (`event`: `storyErrored`, `storyThrewException`, `storyMissing`, `timeout`, `meta`, `evaluate`). The story is left out. | `story`, `event` |
| `trial` | Changing or resetting an arg while deciding the story's kind failed. | `story`, `arg`, `event` |
| `sample` | Rendering a sample failed. The arg is listed as unexplored with reason `error`. | `story`, `arg`, `value`, `event` |
| `pair` | Rendering a pair sample failed. The pair is listed as unexplored with reason `error`. | `story`, `arg` (`a,b`), `value` (`[a, b]`), `event` |
| `actions` | The action probe could not run. | `story`, `event` |
| `asset` | An asset or sheet could not be fetched, or is larger than `--max-asset-mb`. The snapshot keeps its absolute URL. | `url` |

**Timeouts and reloads.** After a timeout or a dead page, the preview
page is reloaded and the run goes on with the next story.

**Play functions.** A play function that throws (`playFunctionThrewException`)
is not a failure. The rendering it left is captured, with `error` set.

## Exploring args

Each argType has one of these kinds. They follow §2.2, from the
argType's `action`, `options`, `control.type` and `type.name`, in the
order the table gives:

| Kind | From | Renderings |
|---|---|---|
| `action` | `action`, `type.name: function`, or a function in the story's args | none; probed instead |
| `enum` | `options`, or `type.name: enum` with values | the base with each other option |
| `boolean` | control or type `boolean` | the base flipped |
| `string` | control `text` or type `string` | the base with `Eldur·probe·<arg>` |
| `number` | control `number`/`range` or type `number` | base + 1 and base × 2 + 3, within `min`/`max`, the base itself dropped |
| `color`, `date` | the control | none |
| `array` | the type | none |
| `node` | `type.name: other` whose value names a node, element, JSX, VNode or slot | none |
| `object` | anything else | none |

**Samples.**

- The samples are renderings of the args story, made through the preview's
  `updateStoryArgs` with one arg changed from the base.
- The base is the story's args, with each unset arg at its `default`.
- After each arg the story is reset to its base.

**Why an arg goes unexplored.** `unexplored` lists each arg left
unexplored, with its reason:

- `kind`: one of the kinds without renderings.
- `cap`: its renderings would take the component past
  `--max-samples-per-component`. An arg is explored whole or not at all.
  A later arg with fewer values may still fit.
- `error`: a sample of it failed (see Failures).
- `no-args-story`: the component has no args story.

**What the cap counts.** It counts samples only. The authored stories are
always captured.

### Pairs

`--pairs` takes JSON, or a file of it: `[{"component": "Button", "args":
["variant", "size"]}, …]`, or `{"requests": [...]}`. It is the shape of
the `capture-requests.json` that `eldur storybook` writes when the merge
could not tell from one-at-a-time samples which of two args sets a property
(§3), and other keys there are ignored. `component` is the capture's name
for the component (`components[].name`).

- For each pair of the component's args story, every combination of the two
  args' values is rendered: the base value and the values the arg's kind
  explores (§2.2), the other args at the base.
- The pair samples come after the one-at-a-time ones and count separately
  against `--max-samples-per-component`: a pair whose combinations do not
  fit is left whole.
- A pair left out is listed in `unexplored` as `{ "pair": [a, b], "reason":
  … }`: `kind` (an arg is unknown or not explorable), `cap` or `error`.

## Snapshots

A snapshot is a static HTML document that `eldur convert` reads as is
(`--root item` for a component).

**What is kept.**

- The `<html>` and `<body>` elements with their attributes, where theme
  classes live.
- `#storybook-root`, decorators included, and any other body children
  that are not Storybook's: portals such as tooltips and dialogs.

**What is dropped.**

- Storybook's chrome: body children with an `sb-` class or a `storybook-`
  id, other than the root.
- Scripts and `<noscript>`.
- `on*` attributes, `javascript:` URLs and `nonce`.

**Numbering.** Every element gets `data-eldur-node="n<k>"` in tree order,
counted over what the snapshot keeps:

- `<html>` is `n0`, `<head>` is `n1`, `<body>` is `n2`;
- `#storybook-root` usually comes next;
- elements in a shadow root are numbered where they occur, after their
  host.

`actions[].node` and `root` refer to these numbers.

**Form state** the DOM does not carry as attributes (`value`, `checked`,
`selected`, `indeterminate`) is written back as attributes.

**Images.** An image's `currentSrc` becomes its `src`, and `srcset`,
`sizes` and `loading` are dropped: the snapshot shows what Chromium chose.

**Shadow roots** are written as declarative ones, `<template
shadowrootmode="open">`, holding their own sheets (adopted ones included).

**Motion.** Animations, transitions and the caret are disabled while
capturing, so a snapshot shows the end state. The capture's own sheet is
not part of the snapshot.

### Roots

The component's root element carries `data-eldur-root`. `rootVia` says how
it was found, in this order of preference:

1. **`react-fiber`.** This is the first host element under the fiber whose
   `type` or `elementType` is the story's `component`. It is found from
   `#storybook-root`'s `__reactContainer$…` (React 18/19).
2. **`vue`.** This is the element whose `__vueParentComponent` has the
   story's component as its type.
3. **`angular`.** This is the first element whose `ng.getComponent` is an
   instance of the story's component.
4. **`custom-element`.** When the story's `component` is a tag name (the
   web-components renderer), this is the first element with that tag.
5. **`structural`.** This is §2.1's choice, made once per component and
   then applied to each rendering (see below).
6. **`container`.** This is `#storybook-root`, used when nothing else
   applies.

**The structural choice.** The renderings compared are the args story and
its samples, or all its stories when there is no args story.

- **The spine.** Each rendering's spine is the chain of only children
  from `#storybook-root` down. It ends at an element with several children,
  or with non-blank text beside its child.
- **Each element.** For each element the spine records:
  - its signature: the tag and attributes as the snapshot writes them,
    sorted, without `data-eldur-node`;
  - whether it is a wrapper: a `div`, `span`, `section`, `main`, `article`,
    `aside` or `center` with no `role` or `tabindex`;
  - whether it has a single child: one element child, no non-blank text,
    no shadow root.
- **The level.** It is the first depth at which:
  - a rendering has no element;
  - the signatures differ;
  - or the element is not a single-child wrapper.

  Each rendering's root is its spine's element at that level. A rendering
  that departs from the reference spine sooner, such as a gallery, stops at
  the element where it departs.

**What the spine data gives.** On Primer, whose stories name no
`component`, the structural root is Button's own
`div[data-loading-wrapper]`. That is right, since it is part of what Button
renders, not a decorator. On Carbon the root is the `<button>`, found
through the fiber.

### Sheets

**How sheets are rebuilt.** Each sheet the document uses becomes one
`<style>` in `<head>`, in document order. Its text is rebuilt from
`cssRules`, so rules added with `insertRule` (CSS-in-JS) and adopted sheets
are included. `@import`ed sheets are inlined in place, wrapped in their
`@media`/`@supports`/`@layer`.

**`var()` shorthands.**

- Chromium's CSSOM cannot serialize a shorthand whose value holds a
  `var()` when a later declaration of the same rule sets one of its
  longhands. It writes the longhands with empty values
  (`background-image: ;`).
- Such a rule is rebuilt from the sheet's source text instead. The capture
  keeps the text passed to `insertRule` and `replace`/`replaceSync`. It
  also reads a `<style>`'s text, and the fetched text of a linked sheet.
- A rule that cannot be recovered is written as Chromium serializes it,
  blanked longhands included, and counted in `stats.lostCssRules`. On
  Primer and Carbon the count is 0.
- An empty custom property (`--x: ;`, the space-toggle idiom) is a valid
  value, not a blanked one, and is kept as it is.

**URLs.** `url()`s in sheets and `style` attributes, and image and poster
URLs, are resolved against the document and copied into
`assets/<sha256-16><ext>`, once per capture. `data:` URLs stay inline.

**Unreadable sheets.**

- A sheet the page cannot read (cross-origin, as with Google Fonts) is
  fetched in Node and inlined.
- A cross-origin `@import` is handled the same way.
- If the fetch fails, the sheet stays a `<link>`, and the `@import` stays
  an `@import`, with the absolute URL.

**Shared sheets.** Each head `<style>` is moved into
`assets/<sha256-16>.css` and linked. The same sheet is then stored once
per capture rather than once per snapshot.

- This matters on large design systems: Carbon's sheets are 1.4 MB per
  snapshot, about 64 MB for one component.
- `--no-shared-sheets` keeps an inline `<style>` per sheet, as §2.1
  specifies; sharing became the default so a capture of a design system
  stays small enough to convert.
- `eldur convert` reads linked sheets from local files.
- Shadow roots keep their sheets inline.

### Screenshots

`stories/<id>.png` is a Chromium screenshot of the story with its own args,
for verification:

- It is cropped to the root's border box.
- When the root has no box, the crop falls back to `#storybook-root`.
- A `fullscreen` story keeps the whole viewport.

Samples have no screenshots.

## Actions

Action args are probed on the args story (§0.5). Each action arg is set to
a recorder through `updateStoryArgs`. Then, at every element of the story
(interactive ones first, at most 300), the probe dispatches these events:

- `pointerdown`, `mousedown`, `pointerup`, `mouseup`, `click`;
- `mouseover`, `mouseout`;
- `focus`, `blur`;
- `keydown` with `Enter`, `keyup` with `Enter`, `keydown` with Space and
  `keydown` with `Escape`;
- `input` and `change` on form fields;
- `submit` on forms.

**Calls also counted.** Calls reported on Storybook's action channel
(`storybook/actions/action-event`) count as well. These come from stories
that wire `action()` themselves.

**Which element is reported.** Only the outermost element that fires an
arg for an event is kept. A click on a button's label bubbles to the
button, whose handler it is.

**Containment.** Default actions (navigation, form submission) are
prevented, and `window.open` is stubbed, while probing.

## How the preview is driven

The capture uses the preview's runtime rather than reloading
`iframe.html?id=…` for every rendering:

- the addons channel (`__STORYBOOK_ADDONS_CHANNEL__`), with
  `setCurrentStory`, `updateStoryArgs` and `resetStoryArgs`, and the
  lifecycle events;
- `__STORYBOOK_PREVIEW__`, with `currentRender` and `storyStoreValue`.

**When a rendering is done.**

- `storyRendered` is emitted before the render has finished: Storybook
  runs `afterEach` after it.
- Switching stories while the render is still pending makes Storybook
  reload the page.
- So after the event the capture also waits until
  `currentRender.isPending()` is false.
- Then it waits for fonts, images and two animation frames without DOM
  changes before it snapshots.

This surface is not a public API. The trials ran it on Storybook 10
builds. `fixtures/preview/iframe.html` documents the exact part the capture
relies on, and the tests run against it.
