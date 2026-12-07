# Architecture

Eldur turns a static web page (HTML5, CSS, classic JavaScript) into a
QML application for Qt 6.11 that looks and behaves like the page did in a
browser at a given viewport, and stays readable and editable QML.

The project was formerly html-2-qml.

## Goals

1. **Faithful.** At the conversion viewport, the QML window should look like
   Chromium's rendering of the page (measured, see *Quality*).
2. **Idiomatic.** Output uses QtQuick Layouts, anchors and bindings the way a
   QML developer would write them, so it stays responsive and editable. No
   absolute pixel dumps, no WebEngine, no "one big RichText".
3. **Honest.** What cannot be converted is reported as a diagnostic, never
   silently dropped.
4. **Fast and incremental.** Converting an unchanged page is a cache hit.

## Crates

```mermaid
flowchart LR
    cli[eldur_cli<br/>eldur binary] --> convert[eldur_convert]
    cli --> cache[eldur_cache]
    cli --> fetch[eldur_fetch<br/>ureq + rustls]
    fetch --> convert
    convert --> dom[eldur_dom<br/>html5ever]
    convert --> css[eldur_css<br/>swc_css_parser]
    convert --> js[eldur_js<br/>oxc]
    convert --> qml[eldur_qml<br/>model + writer]
    css --> dom
```

| Crate | Does | Built on |
|---|---|---|
| `eldur_dom` | WHATWG parsing into an arena DOM (`NodeId`) | html5ever 0.40 (own `TreeSink`) |
| `eldur_css` | Style sheets, selector matching, cascade, inheritance, computed values, `:hover`-style state variants | swc_css_parser 26, csscolorparser |
| `eldur_js` | Script analysis and rewrite into `page.js`; the `eldur_runtime.js` shim | oxc 0.144 (same as ljos-ui) |
| `eldur_qml` | QML document model and formatter | — |
| `eldur_convert` | Box tree and the HTML/CSS → QML mapping | the above |
| `eldur_cache` | Content-addressed build cache (BLAKE3) | blake3 (ideas from ljos-ui) |
| `eldur_fetch` | A page given by `http(s)` URL and its sub-resources, as `eldur_convert::Resources`, bounded | ureq 3 on rustls (ring, the platform's verifier), url, data-url |
| `eldur_cli` | `eldur convert/watch/check/storybook` | clap, notify |

Why these parsers: html5ever is the spec-complete HTML parser (MIT/Apache).
swc_css_parser implements CSS Syntax 3 error recovery (a bad declaration
drops that declaration, not the sheet) and gives a typed selector AST
(Apache-2.0); raffia was tried and fails whole sheets. Servo's `selectors`,
`cssparser` and `stylo`, and `lightningcss`, are MPL-2.0 and are not used.
oxc is what ljos-ui already uses.

## Input

`eldur_convert::convert` reads nothing itself: an `Input` (the HTML and its
URL) and a `Resources`, which returns each referenced file given the
reference as written and the URL of the document or sheet holding it.
References resolve as a browser's do: against the sheet for `@import` and
`url()`, against `<base href>` (else the page) for `<link>`, `<script src>`
and `<img src>`.

- A local file: `eldur_cli::FsResources` reads the file system, with
  `--site-root` for root-relative URLs, and reads no network.
- An `http(s)` URL: `eldur_fetch::HttpResources` fetches the page
  (`fetch_page`; its `Input::url` is where redirects end) and each
  reference over HTTP(S), decodes `data:` URLs, and refuses other schemes.
  It follows redirects itself (at most 10, to http or https only). It is
  bounded by `Limits`: a timeout per request, a size cap per resource and
  in total (decoded `data:` URLs and bodies that break off included), and
  a cap on the number of requests, each redirect hop one (by default
  30 s, 16 MiB, 64 MiB and 256). `eldur convert` sets the first three with
  `--fetch-timeout`, `--max-resource-size` and `--max-total-size`; a large
  file is still one request, so the count has no option. The total counts
  the page and every other file, so a total not given is the default plus
  the file limit when that is raised past its default: raising the file
  limit alone lets one file that large through beside up to 64 MiB of the
  rest. A total given is the total. A reference
  that fails or is refused is a `warning[fetch]` naming its URL, and one a
  bound refused names the bound (`Limit`), which the CLI follows with the
  option that raises it (`HttpResources::diagnostics_with`); only the
  page failing is an error. The converter adds no warning of its own for
  an `<img>`, poster or media file the resolver reported
  (`Resources::reported`), so each is named once, with why. Credentials in the page's URL go to its origin
  only and are in no URL it reports. It reaches only the public
  internet (`Reach::Public`): the page, a reference or a redirect hop that
  leads to this machine, a private network or a link-local address is
  refused, a name checked against every address it resolves to and
  connected only to those that pass; `Reach::Any` (`eldur convert
  --allow-private-hosts`) is for a development server or an intranet.
  Absolute `<img>` and `background-image` URLs are fetched and copied too;
  one a fetching resolver refused is not handed to Qt
  (`Resources::fetches_web`); with a local page, whose resolver fetches
  nothing, Qt loads them. Under `Reach::Public` every `<video>` and
  `<audio>` file is fetched and copied as well, within the same `Limits`
  (one past them is a `warning[fetch]` naming its URL and the limit, and
  its element has no source): Qt's player follows redirects and looks
  names up again at run time, where no check of the resolver's holds, so
  it plays the copy and makes no request. Under `Reach::Any` media is
  streamed (`Resources::stream`), but for a file of the page's origin when
  the page's URL gave credentials: the player has none, and no URL handed
  to it may carry them, so that file is fetched with them and copied
  (`Resources::copies_media`). `MixedResources` puts it beside a local
  resolver for a library user whose local page references the web;
  everything in a fetched document or sheet goes to the web side, and a
  background whose sheet is unknown is tried against the fetched bases
  only once one is among them, so fetched content never reads local
  files. `convert_url` is the whole round. The files of each `@font-face`
  the page's styles name (every face, on a page with scripts) are read the
  same way, in the order of `src` up to the first TrueType or OpenType one,
  written under `assets/`, and loaded by a `FontLoader` on the root, which
  registers itself with `eldur_fonts.js`
  (`crates/eldur_convert/src/web_fonts.rs`).

`eldur convert <url>` takes only an input spelled `http://` or `https://`
(`https:report.html` is a file). It writes to `<host>-<last path
segment's stem>_qml/` or `<host>_qml/` (a port after the host, the name
cut to 200 bytes), prints the URL
without credentials, query or fragment, skips the conversion cache (what a server answers cannot be
fingerprinted without fetching it again), and `eldur watch <url>` is an
error.

## Pipeline

1. **Parse** the HTML (`eldur_dom`).
2. **Style**: collect `<style>`, `<link rel=stylesheet>`, `@import`; run the
   cascade with the UA sheet; compute values (`eldur_css::compute_styles`).
   Media queries are evaluated against `Options::viewport`.
3. **Analyse scripts** (`eldur_js::analyze`): which elements scripts query,
   write and listen to.
4. **Box tree** (`eldur_convert::boxes`): one box per rendered element;
   `display: contents` boxes dissolve; inline runs are gathered into
   *inline formatting contexts*; mixed block/inline children get anonymous
   block boxes; whitespace is collapsed per `white-space`; `::before` and
   `::after` become boxes; list markers are generated.
5. **Emit QML** (`eldur_convert::emit`): every box chooses a QML form (below).
6. **Rewrite scripts** (`eldur_js::rewrite`) with the ids chosen in step 5.
7. **Print** `Main.qml`, `page.js`, `eldur_runtime.js`, `assets/`. A page gets
   only what it uses: the browser's rules for elements it has or its scripts
   can make, the runtime's and the font module's top-level declarations its
   QML and scripts reach (`eldur_js::shake_library`; `Options::whole_runtime`
   writes them whole), and the `Eldur*.qml` components its QML or what is left
   of the runtime makes.

## Mapping decisions

These are the defaults every emitter follows; `docs/spec/*.md` has the
per-property and per-element detail.

**Window.** The root is an `ApplicationWindow` sized to the viewport, titled
from `<title>`, coloured with the canvas background (the root element's
background, or body's when the root has none, CSS Backgrounds 3 §2.11.2). The
colour is a property of the window's own, `eldurCanvas`, which the window's
`color` and its `background` item read and the runtime writes when a script
moves the root's scheme. The background item paints it because a picture of the
window's content (`grabToImage`, `ljos render`) leaves the window colour out;
the property, because ljos reads a window's `color` as transparent. A
`Flickable` with `ScrollBar.vertical` fills it; the body box is its content,
`width: flickable.width`. A page whose URL has a fragment (`Input::url`, which
`fetch_page` keeps it on) opens scrolled to its target, and follows the target
as the layout settles, until the reader scrolls (`openAtFragment`).

**Block flow → `ColumnLayout`.** A block container lays out its block
children in a `ColumnLayout` with `spacing: 0`; each child gets
`Layout.fillWidth: true` unless it has a definite width, and its margins as
`Layout.topMargin`/`bottomMargin`/`leftMargin`/`rightMargin`. Adjacent
vertical margins are collapsed at conversion time (both lengths in px:
`max`; otherwise the larger is kept and a diagnostic noted). `margin: 0
auto` with a width centres with `Layout.alignment: Qt.AlignHCenter`.

**Box decoration → wrapper.** A box with a background, border, radius,
padding, shadow, `overflow` other than visible, or that is the containing
block of absolutely positioned descendants becomes a `Rectangle` (or `Item`
when nothing is painted) whose content layout is anchored inside with
`anchors.fill: parent` and margins = padding + border width, and whose
`implicitWidth`/`implicitHeight` are the content's implicit size plus those
margins. Otherwise the box is just its layout (no extra `Item`).

**Inline formatting context → one `Text`.** A run of inline content of one
font becomes one `Text { textFormat: Text.StyledText; wrapMode: Text.Wrap }` with
`Layout.fillWidth: true`, using StyledText tags for `b/strong/i/em/u/s/a/
br` and `<font color>` for colour changes. Links get
`onLinkActivated: (link) => Qt.openUrlExternally(link)`. The run is split
into separate items only when an inline box needs something StyledText cannot
draw: background, border, padding, a script or `:hover` target. The block's font, colour, line
height, alignment and letter spacing go on the `Text`. A run holding
an atomic box (a replaced element, a control, `inline-block`) is laid out by
`EldurLines.qml`, written beside `Main.qml`: the text between boxes stays whole
`Text` runs and the boxes sit on CSS line boxes (`docs/spec/layout.md` §2). So is
a run whose font size, family, line height or `vertical-align` gives it other
metrics than its neighbours: one `EldurRun` per run, at its exact size, on line
boxes computed as Chromium does (`docs/spec/layout.md` §1.3). A script changing
such a run moves the paragraph to the same layouter when it runs.

**Flexbox → `RowLayout`/`ColumnLayout`, `Flow` for wrapping.** `gap` →
`spacing`; `flex-grow` > 0 → `Layout.fillWidth/fillHeight` with
`Layout.horizontalStretchFactor`/`verticalStretchFactor` for ratios;
`justify-content` → leading/trailing/between spacer `Item`s with
`Layout.fill*`; `align-items`/`align-self` → `Layout.alignment`;
`*-reverse` → children emitted in reverse; `order` → children sorted.

**Grid → `GridLayout`.** `columns` from the explicit track count; `fr` tracks
via fill + stretch factors; explicit placement via `Layout.row/column/
rowSpan/columnSpan`; `grid-template-areas` resolved to placements.

**Tables → `GridLayout`** with `colspan`/`rowspan`; `border-collapse`
approximated.

**Positioning.** `relative` → `transform: Translate`; `absolute` → a child of
the containing block's wrapper (outside its layout), or with no positioned or
transformed ancestor of the initial containing block's item in the Flickable,
placed with `x`/`y`/`width` bindings or anchors from `top/right/bottom/left`;
`fixed` → where an absolute box in its place would be, so it stacks with
the page, in a frame that takes back the scroll and the block's place in the
page (over the window, outside the Flickable, only when a clipping item would
hold it), unless a transformed ancestor holds it; `sticky` → `EldurSticky`, a `Translate` held
against the nearest scrollport within its containing block. `z-index` → `z`.

**Replaced elements.** `img` → `Image` (`fillMode` from `object-fit`,
intrinsic size read from the file header, `asynchronous: true`);
`video/audio` → diagnostic placeholder; inline `svg` → saved as
`assets/*.svg` and shown with `Image`; `canvas` → `Canvas` with a
diagnostic.

**Forms → QtQuick.Controls.Basic.** `input[type=text…]` → `TextField`,
`textarea` → `TextArea`, checkbox/radio → `CheckBox`/`RadioButton`, `select`
→ `ComboBox`, range → `Slider`, number → `SpinBox`, `button`/submit →
`Button`, `progress` → `ProgressBar`. The page's CSS restyles them through
`background:`/`contentItem:` only where it sets visible properties.

**Units.** CSS px = QML logical px. `%` of the containing block →
`parent.width * f` bindings (or `Layout.preferredWidth` with fill); `vw/vh`
→ `window.width`/`window.height` bindings; `em/rem` resolved to px.
Colours → `"#rrggbb"`/`"#aarrggbb"` (QML puts alpha first).

**Dynamic pseudo-classes → bindings.** For each `StateVariant`
(`.btn:hover`), the condition element gets a `HoverHandler`/`TapHandler`
(or uses the control's own `hovered`/`pressed`/`activeFocus`/`checked`),
and each changed property becomes a conditional binding
(`color: btnHover.hovered ? "#0056b3" : "#007bff"`).

**Transitions → `Behavior`**, `@keyframes` → `SequentialAnimation` of
`PropertyAnimation`s with `loops`, on closed pages; open pages use the runtime's
engine instead. See
`spec/animations.md`, also for scrolling and timers.

**Scripts.** `page.js` holds every classic script; statically resolvable DOM
access becomes direct id access; event handlers become QML signal
handlers that call `Page.<fn>(Eldur.event(...))`; the rest goes through
`eldur_runtime.js` (`docs/spec/dom-api.md`).

**Ids.** HTML `id`s become sanitized QML ids (`main-nav` → `mainNav`, made
unique); elements scripts or state variants refer to get generated ids
(`div3`); everything else has none.

**Media → QtMultimedia.** `<video>` is its box holding a `VideoOutput` fed by
a `MediaPlayer`, `<audio>` a `MediaPlayer` alone, each with an `AudioOutput`;
`import QtMultimedia` is written only when the page has one. The box is sized
as a replaced element with no natural size (300×150, its poster's, or its
attributes' ratio), and says where its parts are (`eldurPlayer`,
`eldurVideoOutput`, `eldurPoster`) for the runtime's `HTMLMediaElement`, whose
`srcObject` takes a camera through a `CaptureSession`. `navigator.mediaDevices`
is QtMultimedia's `MediaDevices`, `Camera` and `AudioInput`, each made when a
script first asks, so a runtime without one fails at that call, saying so
(`docs/spec/dom-api.md` §15).

## Build cache

Borrowed from ljos-ui:

- *Compile cache*: `.cargo/config.toml` (machine-local) sends rustc through
  the shared sccache at `/run/media/…/sccache`, incremental off, 12 jobs;
  `target/` and `TMPDIR` live on the big disk. Worker checkouts share the
  sccache and use their own target directories.
- *Conversion cache* (`eldur_cache`): BLAKE3 hashes of every input the
  conversion read, keyed by entry file + converter version + options;
  outputs stored content-addressed; size+mtime as a fast path before
  hashing. `eldur watch` uses `Fingerprints` so touching or re-saving a
  file without changes does nothing. A page given by URL is not cached
  (see Input).

## Quality

1. Unit tests per crate; `insta` snapshots for the corpus in
   `tests/corpus/<case>/index.html` → `Main.qml`.
2. Every snapshot passes `qmllint` and loads in `qml6` off-screen with no
   warnings (`mise run qml:check`).
3. Visual parity (`tools/visual/`): Chromium (Playwright) screenshots the
   page, `qml6` off-screen screenshots the QML at the same size; a
   perceptual diff score per case is tracked so regressions show.
4. Model review: independent reviewers (Opus/Sonnet) read diffs and
   screenshot pairs; Haiku does bulk spec work.
