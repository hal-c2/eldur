# DOM & Web API Mapping to QML (`eldur_js`)

This specification defines the subset of Browser DOM, Event, and Web APIs supported by Eldur when rewriting JavaScript (`crates/eldur_js/src/lower.rs`) for execution in Qt 6.11 QML/V4 (`crates/eldur_js/src/eldur_runtime.js`), how each construct is lowered or shimmed, and what is unsupported and why.

---

## 1. Architecture Overview

JavaScript in HTML documents is transformed into two QML-compatible artifacts:
1. **`page.js`**: A `.pragma library` (or QML-imported script) containing the rewritten user code, top-level declarations, generated event handler functions (`__eldur_on_<event>_<id>`), and an initialization entry point (`__eldur_init(rootItem)`).
2. **`eldur_runtime.js` (`Eldur`)**: A `.pragma library` runtime helper providing:
   - Timer polyfills (`setTimeout`, `setInterval`, `requestAnimationFrame`) backed by one `QtQuick.Timer` and a queue by due time, and a `FrameAnimation` (`animations.md`).
   - `localStorage` (backed by `QtQuick.LocalStorage` SQLite with in-memory fallback) and `sessionStorage` (in-memory `Map`).
   - `fetch()` polyfill backed by QML's built-in `XMLHttpRequest`.
   - Dynamic DOM tree walk, CSS selector matching (`tag`, `#id`, `.class1.class2`, `[attr]`, `[attr=val]`, `[attr^=val]`, `[attr$=val]`, `[attr*=val]`, `[attr~=val]`, `[attr|=val]`, descendant `A B`, child `A > B`, and comma-separated selector lists), `classList`, `dataset`, `style`, `getComputedStyle`, dynamic `addEventListener` / `removeEventListener` / `dispatchEvent`, `EventTarget`, typed `Event` constructors, and `Element` wrapper (`Eldur.wrap(item)`).

`page.js` imports the page realm, `eldur_realm.js`, as `Eldur`; the realm
forwards to the runtime (`docs/spec/script-worker.md`). Page code never
names a QML item:
- Every DOM query on a page with scripts goes to the runtime
  (`Analysis::send_all_queries_to_runtime`): a literal
  `document.getElementById('save-btn')` is `Eldur.document.getElementById('save-btn')`,
  never `save_btn` or `Eldur.wrap(save_btn)`. No query is answered by a
  handle the converter computed (`script-worker.md` § No precomputed handles).
- `this` in a handler attribute is the node the runtime's dispatch calls
  the handler with (`DomResolver::names_items`).
- The converter's analysis decides only what each element carries for the
  runtime. `Analysis::live_queries` and `runtime_dom` say which lookups and
  selectors scripts make: an element looked up by id carries its
  `objectName`; a selector query, or a listener that can hear another
  element, gives every element its tag, classes and slot.

The static lowerings below (§4.1, the static event fast path in §7.3) are
those of the resolver API (`DomResolver`, passed to `eldur_js::rewrite`) for a
resolver that answers a query with a `QmlTarget`. The converter's resolver
does not, so its output has none of them.

---

## 2. Document Query & Creation APIs

| Browser API | Static Lowering (when selector is literal & unique) | Runtime Fallback (`eldur_runtime.js`) | Status |
| :--- | :--- | :--- | :--- |
| `document.getElementById(id)` | Elided or replaced with `<qml_id>` | `Eldur.document.getElementById(id)` (searches QML `children` tree by `objectName == id`) | Supported & tested |
| `document.querySelector(sel)` | Elided or replaced with `<qml_id>` | `Eldur.document.querySelector(sel)` (supports compound `tag#id.cls[attr]`, `A B`, `A > B`, comma lists) | Supported & tested |
| `document.querySelectorAll(sel)` | `[<qml_id_1>, <qml_id_2>, ...].map(Eldur.wrap)` | `Eldur.document.querySelectorAll(sel)` (`NodeList` with `.item()`, `.forEach()`, `.entries()`, `.keys()`, `.values()`) | Supported & tested |
| `document.getElementsByClassName(cls)` | Static list if known, else runtime | `Eldur.document.getElementsByClassName(cls)` (`HTMLCollection` with `.item()`, `.namedItem()`, `forEach === undefined`) | Supported & tested |
| `document.getElementsByTagName(tag)` | Static list if known, else runtime | `Eldur.document.getElementsByTagName(tag)` (`HTMLCollection` with `.item()`, `.namedItem()`, `forEach === undefined`) | Supported & tested |
| `el.querySelector(sel)` / `el.querySelectorAll(sel)` | `Eldur.wrap(<id>).querySelector(sel)` / `querySelectorAll(sel)` | `Eldur.wrap(el).querySelector(sel)` / `querySelectorAll(sel)` (`NodeList`) | Supported & tested |
| `el.getElementsByClassName(cls)` / `el.getElementsByTagName(tag)` | `Eldur.wrap(<id>).getElementsByClassName(cls)` / `getElementsByTagName(tag)` | `Eldur.wrap(el).getElementsByClassName(cls)` / `getElementsByTagName(tag)` (`HTMLCollection`) | Supported & tested |
| `el.matches(sel)` | `Eldur.wrap(<id>).matches(sel)` | `Eldur.wrap(el).matches(sel)` | Supported & tested |
| `el.closest(sel)` | `Eldur.wrap(<id>).closest(sel)` | `Eldur.wrap(el).closest(sel)` (walks self then ancestors via `_logicalParent`) | Supported & tested |
| `el.contains(other)` | `Eldur.wrap(<id>).contains(other)` | `Eldur.wrap(el).contains(other)` (true if `other === el` or descendant) | Supported & tested |
| `document.body` / `document.documentElement` | Root content `QmlTarget` (`root` or `body`) | `Eldur.document.body` / `Eldur.document.documentElement` (`Eldur.wrap(root)`) | Supported & tested |
| `document.head` | `Eldur.document.head` | Synthetic `<head>` element wrapper | Supported & tested |
| `document.title` (get / set) | `Eldur.getTitle()` / `Eldur.setTitle(val)` | Reads/writes `root.title`: the `ApplicationWindow`'s, or with `--root item` the root `Item`'s `property string title` (from `<title>`, `""` without one). Each page keeps its own while a later page is up, and has it again when that page goes | Supported & tested |
| `document.activeElement` | `Eldur.document.activeElement` | Focused QML item (`activeFocus` or `focus`) wrapped in `Eldur.wrap`, defaulting to `document.body` | Supported & tested |
| `document.hidden` / `document.visibilityState` | `Eldur.document.hidden` / `Eldur.document.visibilityState` | `false` / `"visible"` (unless root window is hidden) | Supported & tested |
| `document.createElement(tag)` | `Eldur.document.createElement(tag)` | Dynamically creates QML item via `Qt.createQmlObject` wrapped in `Eldur.wrap` | Supported & tested |
| `document.createTextNode(text)` | `Eldur.document.createTextNode(text)` | Dynamically creates QML `Text` item wrapped in `Eldur.wrap` | Implemented (untested) |
| `document.createDocumentFragment()` | `Eldur.document.createDocumentFragment()` | Lightweight fragment container (`nodeType === 11`); children splice into parent on insertion | Supported & tested |

Runtime selector matching inspects `objectName` for `#id`, `eldurTag` (with QML type-name inference fallback for common controls) for tag selectors, and `eldurClasses` / `cls_<name>` booleans for class selectors. On a converted page whose scripts reach elements at run time, `eldur_convert` emits `eldurTag` and `eldurClasses` on every element that has its own QML object (see [Section 11](#converter-metadata-eldur_convert)).

---

## 3. Element Properties & Attributes

### 3.1 Text & Value Properties

Mapping depends on the `TargetKind` of the resolved `QmlTarget`:

| DOM Property | `TargetKind::Text` / `Button` | `TargetKind::Box` (`Rectangle` / `Item`) | `TargetKind::TextField` / `TextArea` | `TargetKind::CheckBox` / `RadioButton` | `TargetKind::Select` (`ComboBox`) | `TargetKind::Range` (`Slider` / `SpinBox`) / `Progress` |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `el.textContent` / `el.innerText` | `<id>.text` | `<id>Text.text` (or `Eldur.getText(<id>)` / `Eldur.setText(<id>, v)`) | `<id>.text` | `<id>.text` | `<id>.currentText` | N/A |
| `el.innerHTML` (read) | `<id>.text` | `Eldur.getInnerHTML(<id>)` | `<id>.text` | `<id>.text` | `<id>.currentText` | N/A |
| `el.innerHTML = html` | `Eldur.setInnerHTML(<id>, html)` | `Eldur.setInnerHTML(<id>, html)` (parses simple tags or sets RichText) | N/A | N/A | N/A | N/A |
| `el.value` (read) | `Eldur.wrap(<id>).value` | `Eldur.wrap(<id>).value` | `<id>.text` | `<id>.value` (via `Eldur.wrap`, defaults to `"on"`) | `<id>.currentText` | `String(<id>.value)` for `Range` (`Slider`/`SpinBox`); `<id>.value` for `Progress` |
| `el.value = v` | `Eldur.wrap(<id>).value = v` | `Eldur.wrap(<id>).value = v` | `<id>.text = String(v)` | `Eldur.wrap(<id>).value = v` | `Eldur.selectByValue(<id>, v)` | `<id>.value = Number(v)` for `Range`; `Eldur.wrap(<id>).value = v` for `Progress` (and `++`, `+=`) |
| `el.checked` | N/A | N/A | N/A | `<id>.checked` | N/A | N/A |
| `el.disabled` | `!<id>.enabled` | `!<id>.enabled` | `!<id>.enabled` | `!<id>.enabled` | `!<id>.enabled` | `!<id>.enabled` |
| `el.hidden` | `Eldur.wrap(<id>).hidden` | `Eldur.wrap(<id>).hidden` | `Eldur.wrap(<id>).hidden` | `Eldur.wrap(<id>).hidden` | `Eldur.wrap(<id>).hidden` | `Eldur.wrap(<id>).hidden` |
| `el.placeholder` | N/A | N/A | `<id>.placeholderText` | N/A | N/A | N/A |
| `el.readOnly` | N/A | N/A | `<id>.readOnly` | N/A | N/A | N/A |
| `el.selectedIndex` | N/A | N/A | N/A | N/A | `<id>.currentIndex` | N/A |
| `el.min` / `el.max` / `el.step` | `Eldur.wrap(<id>).min` / `max` / `step` | `Eldur.wrap(<id>).min` / `max` / `step` | `Eldur.wrap(<id>).min` / `max` / `step` | N/A | N/A | Updates both `m.attrs` (`min`/`max`/`step`) and QML `<id>.from` / `<id>.to` / `<id>.stepSize` on `Slider` and `SpinBox` |

### 3.2 Reflected Properties, `a.href` Resolution, and Control Range Syncing

- **`a.href`, `img.src`, and Document Base URL Resolution (`Eldur.init(rootItem, baseUrl?)`)**:
  - `Eldur.init(rootItem, baseUrl?)` accepts an optional `baseUrl` parameter (or reads `rootItem.baseUrl` if present) and initializes `Eldur.location`.
  - `a.getAttribute("href")` and `img.getAttribute("src")` return the raw attribute string (and extract `href="..."` from `<a href="...">` inside QML `Text.text` when `eldur_convert` emits rich text).
  - `a.href` and `img.src` resolve the attribute against the document base URL configured via `Eldur.init(root, baseUrl)` or `root.baseUrl`:
    - Absolute URLs (`https://example.com`, `https://example.com/a/b/../c?q=1#h`) are normalized per URL rules (bare origins receive a trailing `/`, and `.` / `..` path segments are collapsed, working around Qt 6.11 V4's non-normalizing `new URL()`).
    - Non-hierarchical schemes (`mailto:`, `tel:`, `javascript:`, `data:`, `blob:`) are returned verbatim.
    - When `Eldur.init(root, baseUrl)` or `root.baseUrl` provides an `http:`/`https:`/`file:` base URL, relative URLs (`/path`, `sub/page.html`, `../up`, `?query`, `#hash`) on both `a.href` and `img.src` resolve against that base URL; if no base URL is configured, the raw attribute value is returned unchanged.
    - Assigning `location.href` (or calling `location.assign` / `location.replace`) with a non-hash URL logs a runtime warning (`console.warn`) and does **not** navigate or set the document base URL.
- **Range (`Slider`) and Number (`SpinBox`) `min` / `max` / `step` Syncing**:
  - Setting `el.min`, `el.max`, `el.step` or calling `el.setAttribute("min" | "max" | "step", v)` on a `Slider` (`<input type="range">`) or `SpinBox` (`<input type="number">`) updates the QML control's `from`, `to`, and `stepSize` properties in addition to storing the string attribute.
  - If an `<input>` created via `document.createElement("input")` has `min`/`max`/`step` set before `input.type = "range"` or `input.type = "number"`, those attributes are re-applied to the newly created `Slider` or `SpinBox` (`from`/`to`/`stepSize`).
- **`<progress>` `max` / `value` / `position`**:
  - The attributes are the state; the `ProgressBar`'s `to`, `value` and `indeterminate` follow every write or removal of either attribute.
  - `max` is the attribute parsed by HTML's rules for floating-point numbers (leading whitespace skipped, trailing text ignored) when that is above 0, otherwise 1. `value` is its attribute parsed the same way, 0 when absent or invalid, clamped to `[0, max]`; the attribute keeps what was written (`value = 2000` with `max` 1000 reads 1000, `getAttribute("value")` is `"2000"`). `position` is -1 without a `value` attribute, otherwise `value / max`.
  - Setting `max` to 0 or less does nothing; setting `value` below 0 writes `"0"`; a non-finite number for either throws Chromium's `TypeError`.
  - A bar converted without its attributes (`eldurAttrs`) takes `to`, `value` and `indeterminate` as what its attributes said; its `to` stands for `max` only until the page writes or removes a `max`. From then on a missing `max` is 1, as in a browser: `<progress max=20 value=10>` that loses its `max` reads `max` 1, `value` 1 and `position` 1, kept attributes or not, and `value` 10 again once its `max` is 20 again.
- **`<meter>` `value` / `min` / `max` / `low` / `high` / `optimum`** (HTML §4.10.14):
  - Each reads as a double: its attribute parsed as a float, else its default (`min` 0, `max` 1, `value` 0, `low` `min`, `high` `max`, `optimum` halfway), then clamped in the spec's order: `max` no less than `min`; `value`, `low` and `optimum` within `[min, max]`; `high` within `[low, max]`. `<meter min=10 max=5 value=20>` reads 10 for all six. So `m.value += 1` adds numbers.
  - Setting one writes the number to its attribute unclamped (`value = 250` with `max` 100 reads 100, `getAttribute("value")` is `"250"`); a non-finite number throws Chromium's `TypeError`. The `ProgressBar`'s `from`, `to` and `value` follow every write or removal.
  - A bar converted without its attributes takes `from`, `to` and `value` as its `min`, `max` and `value` until the page writes or removes that one.
  - Not yet: the bar's colour keeps the `low`, `high` and `optimum` it was converted with.

### 3.3 Geometry & Layout Read Properties

| DOM Property / Method | QML Lowering | Notes |
| :--- | :--- | :--- |
| `el.offsetWidth` / `el.clientWidth` | `<id>.width` | Read-only number |
| `el.offsetHeight` / `el.clientHeight` | `<id>.height` | Read-only number |
| `el.offsetLeft` | `<id>.x` | Read-only number |
| `el.offsetTop` | `<id>.y` | Read-only number |
| `el.scrollWidth` / `el.scrollHeight` | `Eldur.wrap(<id>).scrollWidth` / `scrollHeight` | Computes scrollable content extent across `Flickable`, `eldur_convert` clipped overflow containers (`clip: true` + inner layout `implicitWidth`/`implicitHeight`), and child bounds |
| `el.scrollTop` / `el.scrollLeft` | `Eldur.wrap(<id>).scrollTop` / `scrollLeft` | Clamps to `[0, scrollDim - clientDim]`, updates `Flickable` `contentY`/`contentX` or `eldur_convert` clipped inner layout `anchors.topMargin`/`leftMargin` (or direct child positions), and dispatches `scroll` |
| `el.getBoundingClientRect()` | `Eldur.getRect(<id>)` | Returns `{ x, y, left, top, width, height, right, bottom }` using `mapToItem(root, 0, 0)` |

### 3.4 `classList`, `className`, `dataset`, and Attributes

| Browser API | Lowering | Notes |
| :--- | :--- | :--- |
| `el.className` (get / set) | `Eldur.getClassName(<id>)` / `Eldur.setClassName(<id>, v)` | Reads/updates `eldurClasses` string and triggers style state re-evaluation |
| `el.classList.add(...c)` | `Eldur.classListAdd(<id>, ...c)` | Mutates `eldurClasses` and applies any class-bound properties |
| `el.classList.remove(...c)` | `Eldur.classListRemove(<id>, ...c)` | Mutates `eldurClasses` |
| `el.classList.toggle(c, force?)` | `Eldur.classListToggle(<id>, c, force)` | Returns boolean |
| `el.classList.contains(c)` | `Eldur.classListContains(<id>, c)` | Returns boolean |
| `el.classList.replace(oldC, newC)` | `Eldur.wrap(<id>).classList.replace(oldC, newC)` | Replaces `oldC` with `newC` and returns boolean |
| `el.dataset.<camelKey>` (get / set) | `Eldur.getDataset(<id>, "<camelKey>")` / `Eldur.setDataset(<id>, "<camelKey>", v)` | Backed by per-item metadata table initialized from HTML `data-*` attributes |
| `el.getAttribute(name)` | `Eldur.getAttribute(<id>, name)` | Special-cases `id`, `class`, `disabled`, `hidden`, `value`, `href`, `src`, `min`, `max`, `step`, `data-*`, plus arbitrary attributes |
| `el.setAttribute(name, val)` | `Eldur.setAttribute(<id>, name, val)` | Updates backing property (`from`/`to`/`stepSize`, `enabled`, `visible`, etc.) + attribute table |
| `el.removeAttribute(name)` | `Eldur.removeAttribute(<id>, name)` | Clears attribute and resets reflected boolean properties (`disabled`, `hidden`, `checked`, `readOnly`) |
| `el.hasAttribute(name)` | `Eldur.hasAttribute(<id>, name)` | Returns boolean |
| `el.toggleAttribute(name, force?)` | `Eldur.toggleAttribute(<id>, name, force)` | Toggles attribute presence and returns boolean |

---

## 4. Inline Style (`el.style.<prop>`), `style.cssText`, and `getComputedStyle`

On a page with cascade rules a script's `el.style.<prop>` holds over the class bindings until it is cleared. `style.display` goes through `Eldur.setStyle`, not `visible`, and a write that a static property cannot show adopts the element to the runtime path (`touches_inline_style`, `adopts_for_inline`). `el.hidden` reads and writes the attribute: revealing an element with inline `display:none` leaves it hidden, as in Chromium.

On a page without cascade rules a box the converter laid out among a block's lines (`EldurLines`, as a hidden `<video>` between text nodes is) takes a line of its own while a script's `style.display` is block-level (`block`, `flex`, `grid`, `table`, `list-item`, `flow-root`), and goes back on the lines when it is inline-level or cleared: `EldurLines.setBlockLevel(item, on, root)`, whose `root` says the display makes it a formatting context's root (`flow-root`, `flex`, `grid`, `table`), which no margin collapses through. A box whose margins put it in an item of its own (`eldurPlacesBox`) takes the line with that item, margins and all. Which of the two it is stays with the box: moved to other lines, it is placed there as its `display` says, and the lines it left forget it. Its vertical margins collapse with those of a block-level box beside it, not with the block's own (layout.md, *A block-level box on the lines*).

### 4.1 Static Property Lowering (when `el` is a resolved `QmlTarget`)

| `el.style.<prop>` | QML Property on `<id>` | Conversion Helper |
| :--- | :--- | :--- |
| `display` | `<id>.visible` | `val !== "none"` (reads as `<id>.visible ? "block" : "none"`) |
| `visibility` | `<id>.visible` | `val !== "hidden"` |
| `opacity` | `<id>.opacity` | `Eldur.cssNumber(val, 1)` |
| `backgroundColor` / `background` | `<id>.color` (on `Rectangle`) | `Eldur.cssColor(val)` |
| `color` | `<id>.color` (on `Text`) or `<id>Text.color` (on `Box`) | `Eldur.cssColor(val)` |
| `width` / `height` | `<id>.width` / `<id>.height` | `Eldur.cssPx(val)` (strips `"px"` suffix, parses float) |
| `minWidth` / `minHeight` / `maxWidth` / `maxHeight` | `<id>.Layout.minimumWidth` / etc. | `Eldur.cssPx(val)` |
| `left` / `top` | `<id>.x` / `<id>.y` | `Eldur.cssPx(val)` |
| `fontSize` | `<id>.font.pixelSize` | `Eldur.cssPx(val)` |
| `fontWeight` | `<id>.font.weight` / `<id>.font.bold` | `val === "bold" \|\| Number(val) >= 600` |
| `fontStyle` | `<id>.font.italic` | `val === "italic"` |
| `textAlign` | `<id>.horizontalAlignment` | `Eldur.cssTextAlign(val)` (`Text.AlignLeft`, `Text.AlignHCenter`, `Text.AlignRight`) |
| `borderRadius` | `<id>.radius` (on `Rectangle`) | `Eldur.cssPx(val)` |
| `borderColor` | `<id>.border.color` (on `Rectangle`) | `Eldur.cssColor(val)` |
| `borderWidth` | `<id>.border.width` (on `Rectangle`) | `Eldur.cssPx(val)` |
| `zIndex` | `<id>.z` | `Eldur.cssNumber(val, 0)` |

### 4.2 Style Helper Methods, `cssText`, and `getComputedStyle`

| Browser API | Lowering | Notes |
| :--- | :--- | :--- |
| `el.style.setProperty(name, val)` | `Eldur.wrap(<id>).style.setProperty(name, val)` | Supports both standard CSS properties (`background-color`, `width`, etc.) and CSS custom properties (`--*`) |
| `el.style.getPropertyValue(name)` | `Eldur.wrap(<id>).style.getPropertyValue(name)` | Reads custom properties (`--*`) or mapped inline style values |
| `el.style.removeProperty(name)` | `Eldur.wrap(<id>).style.removeProperty(name)` | Removes custom or inline property and returns previous value |
| `el.style.cssText` (get / set) | `Eldur.wrap(<id>).style.cssText` | The element's whole style declaration, the `style` attribute's part included. Reading gives `prop: value;` pairs joined by spaces, as Chromium does, so `cssText += "…"` appends. Setting replaces it: each declaration is applied through `setStyle`, and what the new text no longer names, the attribute's properties included, goes back to the cascade. No static diagnostic, since the runtime applies it like any `style.*` write. |
| `window.getComputedStyle(el)` / `getComputedStyle(el)` | `Eldur.getComputedStyle(el)` | Returns live-like style view with `getPropertyValue(name)` and camelCase properties (`display`, `visibility`, `opacity`, `width`, `height`, `color`, `backgroundColor`, `borderRadius`, `borderWidth`, `fontSize`) |

---

## 5. DOM Tree Traversal & Mutation

| Browser API | Lowering / Runtime Support |
| :--- | :--- |
| `el.parentElement` / `el.parentNode` | `Eldur.wrap(el).parentElement` (unwraps internal layout containers like `ColumnLayout`/`RowLayout`/`GridLayout` to the logical parent element) |
| `el.children` / `el.childNodes` | `Eldur.wrap(el).children` (`HTMLCollection` with `.item(i)`, `.namedItem(name)`, named/id properties, `forEach === undefined`) / `childNodes` (`NodeList` with `.item(i)`, `.forEach()`, `.entries()`, `.keys()`, `.values()`), skipping internal `<id>Text` label children on `Box` items |
| `el.childElementCount` | `Eldur.wrap(el).childElementCount` |
| `el.firstElementChild` / `el.lastElementChild` | `Eldur.wrap(el).firstElementChild` / `lastElementChild` |
| `el.firstChild` / `el.lastChild` | `Eldur.wrap(el).firstChild` / `lastChild` |
| `el.nextElementSibling` / `el.previousElementSibling` | `Eldur.wrap(el).nextElementSibling` / `previousElementSibling` |
| `el.nextSibling` / `el.previousSibling` | `Eldur.wrap(el).nextSibling` / `previousSibling` |
| `parent.appendChild(child)` | `Eldur.wrap(parent).appendChild(child)` (supports `DocumentFragment`) |
| `parent.removeChild(child)` | `Eldur.wrap(parent).removeChild(child)` |
| `parent.insertBefore(newNode, refNode)` | `Eldur.wrap(parent).insertBefore(newNode, refNode)` |
| `parent.replaceChild(newChild, oldChild)` | `Eldur.wrap(parent).replaceChild(newChild, oldChild)` |
| `parent.append(...nodesOrStrings)` | `Eldur.wrap(parent).append(...)` (converts string arguments to text nodes) |
| `parent.prepend(...nodesOrStrings)` | `Eldur.wrap(parent).prepend(...)` |
| `el.before(...nodesOrStrings)` / `el.after(...nodesOrStrings)` | `Eldur.wrap(el).before(...)` / `after(...)` |
| `el.replaceWith(...nodesOrStrings)` | `Eldur.wrap(el).replaceWith(...)` |
| `parent.replaceChildren(...nodesOrStrings)` | `Eldur.wrap(parent).replaceChildren(...)` |
| `el.insertAdjacentHTML(pos, html)` | `Eldur.wrap(el).insertAdjacentHTML(pos, html)` (`"beforebegin"`, `"afterbegin"`, `"beforeend"`, `"afterend"`) |
| `el.insertAdjacentElement(pos, targetEl)` | `Eldur.wrap(el).insertAdjacentElement(pos, targetEl)` |
| `el.insertAdjacentText(pos, text)` | `Eldur.wrap(el).insertAdjacentText(pos, text)` |
| `el.remove()` | `Eldur.wrap(el).remove()` (`item.parent = null; item.visible = false; item.destroy()`) |
| `el.cloneNode(deep?)` | `Eldur.wrap(el).cloneNode(deep)` (clones tag, classes, attributes, text/value, and optionally children) |

---

### 5.1 Containers a script fills

An element's form follows what it holds in the document, so the converter
looks for the boxes a script may put block children in (`Gains` in
`scripts.rs`): the parents of created non-inline elements, and receivers of a
node or markup analysis cannot name. A receiver analysis cannot name makes
every queried element without element children a candidate.

- A box with text or nothing gets a `ColumnLayout` below its `Text`; both take
  no height while empty, as an empty CSS box takes none.
- An empty flex container places its spacers at run time (`eldurPack`), and an
  empty grid gives each item its cell and column size (`eldurTracks`).
- A table with no rows stacks its sections. Created rows place their cells by
  coordinates, so a cell can span rows, and share the table's column solver
  (`docs/spec/layout.md`, §8).
- Elsewhere the runtime makes the column when a block arrives (`_appendTarget`).

Reading geometry (`getBoundingClientRect`, `offset*`, `client*`, `scroll*`,
`window.scrollX/Y`) first lays out what changed, as a browser does.

## 6. Focus, Blur, and Scrolling APIs

| Browser API | Static Lowering (on resolved `QmlTarget`) | Runtime Support (`eldur_runtime.js`) |
| :--- | :--- | :--- |
| `el.focus()` | `<id>.forceActiveFocus()` | `Eldur.focus(el)` (sets `focus = true`, calls `forceActiveFocus()`, updates `document.activeElement`, dispatches `focus` if not already focused) |
| `el.blur()` | `<id>.focus = false` | `Eldur.blur(el)` (sets `focus = false`, clears `document.activeElement`, dispatches `blur`) |
| `el.click()` | `Eldur.wrap(<id>).click()` | Dispatches cancelable bubbling `click` event on `el` |
| `window.scrollTo(x, y \| opts)` / `window.scroll(x, y \| opts)` | `Eldur.scrollTo(x, y)` | Updates `window.scrollX`/`scrollY` (`pageXOffset`/`pageYOffset`), syncs root `Flickable` (`contentX`/`contentY`) if present, and dispatches `scroll` |
| `window.scrollBy(dx, dy \| opts)` | `Eldur.scrollBy(dx, dy)` | Adds `(dx, dy)` to current window scroll position |
| `el.scrollTo(x, y \| opts)` / `el.scrollBy(dx, dy \| opts)` | `Eldur.wrap(<id>).scrollTo(...)` / `scrollBy(...)` | Updates element `scrollLeft`/`scrollTop` across `Flickable` (`contentX`/`contentY`) and `eldur_convert` clipped overflow containers (`anchors.leftMargin`/`topMargin`), clamping to `[0, scrollDim - clientDim]` and dispatching `scroll` |
| `el.scrollIntoView(arg?)` | `Eldur.wrap(<id>).scrollIntoView(arg)` | Scrolls window to element's mapped `(x, y)` coordinates |

---

## 7. Event Mapping

### 7.1 Supported Events & QML Signal Bindings

| DOM Event | `TargetKind` | QML Signal / Handler | Synthetic `event` Object Properties |
| :--- | :--- | :--- | :--- |
| `click` / `dblclick` | `Button` / `CheckBox` / `RadioButton` | `onClicked` / `clicked` | `{ type, target, currentTarget, button: 0, clientX, clientY, preventDefault(), stopPropagation(), stopImmediatePropagation(), defaultPrevented }` |
| `click` / `dblclick` | `Box` / `Text` / `Image` | Injected `MouseArea { anchors.fill: parent; onClicked / onDoubleClicked }` | `{ type, target, currentTarget, clientX: mouse.x, clientY: mouse.y, button: mouse.button, ... }` |
| `mousedown` / `mouseup` / `pointerdown` / `pointerup` / `touchstart` / `touchend` | `Button` / `MouseArea` | `pressed` / `released` | `{ type, target, currentTarget, ... }` |
| `contextmenu` | `MouseArea` | `canceled` / programmatic dispatch | `{ type: "contextmenu", target, currentTarget, ... }` |
| `input` | `TextField` / `TextArea` | `onTextEdited` / `textChanged` | `{ type: "input", target, currentTarget, data: <id>.text, ... }` |
| `input` / `change` | `Range` (`Slider` / `SpinBox`) | `onMoved` / `onValueModified` / `valueChanged` | `{ type, target, currentTarget, ... }` |
| `change` | `TextField` | `onEditingFinished` | `{ type: "change", target, currentTarget, ... }` |
| `change` | `CheckBox` / `RadioButton` | `onToggled` | `{ type: "change", target, currentTarget, ... }` |
| `change` | `Select` (`ComboBox`) | `onActivated` | `{ type: "change", target, currentTarget, ... }` |
| `submit` | `Box` (`<form>`) | Triggered when a submit `Button` inside the form is clicked or `Enter` is pressed in a form `TextField` | `{ type: "submit", target, currentTarget, preventDefault(), defaultPrevented }` |
| `keydown` / `keyup` / `keypress` | Any `Item` | `Keys.onPressed` / `Keys.onReleased` (`focus: true` enabled on target) | `{ type, key: Eldur.keyName(event.key, event.text), code: Eldur.keyCode(event.key), keyCode: Eldur.domKeyCode(event.key), ctrlKey, shiftKey, altKey, metaKey, repeat: event.isAutoRepeat, preventDefault() (sets event.accepted = true) }` |
| `focus` / `blur` / `focusin` / `focusout` | Any `Item` | `activeFocusChanged` and `focusChanged` (deduplicated per focus state transition) | `{ type, target, currentTarget }` |
| `mouseenter` / `mouseleave` / `mouseover` / `mouseout` | Any `Item` | `hoveredChanged` or `MouseArea { hoverEnabled: true; onEntered; onExited }` | `{ type, target, currentTarget }` |
| `DOMContentLoaded` / `load` | `document` / `window` | Executed at the end of `__eldur_init(root)` inside `Component.onCompleted` | `{ type: "DOMContentLoaded" \| "load", target: Eldur.document }` |
| `resize` | `window` | `root.widthChanged` / `root.heightChanged` | `{ type: "resize", target: Eldur.window }` |
| `scroll` | `window` / `el` | Dispatched on `scrollTo` / `scrollBy` / `scrollIntoView` | `{ type: "scroll", target }` |
| `hashchange` | `window` | Dispatched when `location.hash` changes | `{ type: "hashchange", target: Eldur.window }` |
| `popstate` | `window` | Dispatched on `history.back()` / `forward()` / `go()` | `{ type: "popstate", state, target: Eldur.window }` |
| `visibilitychange` | `document` | Dispatched if visibility state changes | `{ type: "visibilitychange", target: Eldur.document }` |

**Pages in one engine.** The runtime is one library per QML engine, so a host (a `StackView`, say) can have several converted pages alive at once. The page that is up is the newest one still alive: input and the host's events are its, and the host reads its `document.title`.

- **Input.** A page under it hears nothing from outside on its `document` and `window`: no key, not even one typed in it, and not its own root resized or scrolled, even by a script dispatching at it. A pointer or wheel in a window of its own reaches none of its elements either. An event under way when a listener makes another page runs none of its remaining `document` and `window` listeners, not even the rest of the list it was in, and a key whose `keydown` or `keypress` made another page goes no further. That holds even when the page it started on is the document again by then. A scroll queued by a page that goes before the next frame is not heard. A label of a page under it that Qt also gives a press to clicks nothing: the press is the document's.
- **A covered page's callbacks.** The covered page's own callbacks still run, each in that page's document, as each page has its own in a browser: its timers and animation frames, its promise jobs and `fetch` results, its mutation, resize and intersection observers (each measures in its page, and an intersection observer's viewport is its page's), its deferred `::before` and `::after` updates, the `close` and `toggle` events its dialogs and popovers fire after the call that asked, the style its writes leave pending, and the listeners on its elements that are registered at runtime, whoever dispatches at them. A statically bound listener (§7.3) runs only from its QML signal, so a host `dispatchEvent` on its element does not run it. A script's event at its root other than `resize` and `scroll` (`hashchange`, `message`, …) reaches its own `window` listeners. There `document.getElementById`, `querySelector`, `body` and `createElement` reach its own nodes, never the page on top, and an event they dispatch goes up to its own `document` and `window` listeners. The page on top still finds only its own nodes.
- **Pages that go.** A callback of a page that went is dropped, and its intervals leave the queue: nothing of it runs in the page on top.
- **Promise reactions.** A promise reaction with no handler, passing on a reason or a value with no `then` of a script's, runs no script and still settles the promise its `then` made, so a page still up that holds that promise hears it. One passing on a value whose `then` is a script's (a getter, a function other than the runtime's own, or a proxy whose trap throws while it is looked up) runs that script, so it is its page's and goes with it. The promise's other reactions are queued all the same.
- **Covered again.** When the pages over it go, it is the document again with its own listeners and title. A page that goes takes its listeners with it, also when nothing ran between it going and the next page being made.
- **Shared state and history.** Custom element definitions, the timer queue and the history list stay shared. The history stays out of the swap, as a frame's moves a browser's one history: a covered page's callback reads and moves it from where the page on top has it. A `pushState` there drops the entries after the current one and adds its own, and the page on top is on that entry afterwards, with its own `location`; its `back()` takes it to its own entry again. Each entry keeps the page that made it, and it stays that page's when a covered callback moves the history onto it. Going back or forward moves only the `location` of the page that goes: it is left at the address of its own latest entry up to the one the history is on, and where it was when it has none. `history.state`, and the `state` of the `popstate` that page gets, are the current entry's, whichever page made it. So the page on top that goes forward onto the covered page's entry keeps its own address and reads that entry's state.

### 7.2 Event Constructors & `EventTarget`

- `new Event(type, opts?)` and `new CustomEvent(type, opts?)` (with `detail`, `bubbles`, `cancelable`, `preventDefault()`, `stopPropagation()`, `stopImmediatePropagation()`, `defaultPrevented`).
- Typed event constructors: `new KeyboardEvent(type, opts?)`, `new MouseEvent(type, opts?)`, `new PointerEvent(type, opts?)`, `new FocusEvent(type, opts?)`, `new InputEvent(type, opts?)`, `new WheelEvent(type, opts?)`.
- `new EventTarget()`: standalone event target supporting `addEventListener`, `removeEventListener`, and `dispatchEvent`.
- A listener the runtime dispatches to (`Eldur.listen`, `Eldur.setOn`) that throws is reported, and the dispatch goes on (DOM §2.10, inner invoke): the next listeners run, the event's default follows unless it was cancelled (a file input's chooser opens), and `dispatchEvent` returns. The report is a cancelable `error` event at `window`, with `message` `Uncaught <String(error)>` and `error`, then, unless a listener cancelled it, `Uncaught <error>` and its stack on the console. A thrown value whose every property read throws (a revoked proxy) is reported the same way, as itself. One thrown while that `error` event is heard goes to the console only. One a listener throws in a page that has gone (destroyed while it was the document, with nothing ticking since) goes to the console only too: the page under it, the document once the gone one is let go, does not hear it. It is fired at `window` alone: `window` is its target, `this` and its one path entry, its capture and other listeners both run at the target, and the document does not hear it, so the window keeps its `error` listeners itself, not at the root where its other page events' are. `window.onerror` is called with `(message, filename, lineno, colno, error)`, and returning `true` cancels the event (HTML §8.1.8.1). The event has `ErrorEvent`'s fields, `filename`, `lineno` and `colno` being `""`, 0 and 0, but is a plain `Event`: a page cannot name `ErrorEvent`, which the lowering does not map (Known gap). A static fast-path handler (§7.3) is a QML handler, whose exception Qt prints as a warning.

### 7.3 Static vs. Dynamic Event Registration

1. **Inline HTML attributes** (`<button onclick="doWork(event)">`):
   - Extracted during HTML analysis (`extract_inline_handlers`).
   - Lowered into a generated function `function __eldur_attr_onclick_<id>(event) { doWork(event); }` in `page.js` and emitted as an `EventBinding`.
2. **`el.addEventListener(type, fn, opts?)` on a statically resolved `QmlTarget`**:
   - If the target has a single static listener and does not use `removeEventListener`, `dispatchEvent`, `{ once: true }`, or mixed `on<event>` + `addEventListener`, it takes the static fast path (`__eldur_on_<type>_<id>_<n>`).
   - Otherwise, all listeners on `(target, type)` are unified onto `Eldur.listen` / `Eldur.unlisten` / `Eldur.setOn` / `Eldur.dispatchEvent` with a single QML forwarding handler.
3. **`el.on<event> = fn`**:
   - Lowered to a reassignable handler slot or `Eldur.setOn(<id>, "<event>", fn)` when unified with `addEventListener`.

---

4. **Dispatch by path**: every page with scripts is `dispatch_by_path` (the realm mode above), so items 1–3 describe the resolver API, not the converter's output. Before realm mode, if a listener could hear another element (a bubbling listener on an element with element children, a listener on `document`, `window`, `body` or an unresolved element) or a script wants an inline node, the page is `dispatch_by_path`. Every listener, property and attribute handler of that page then goes through `Eldur.listen`/`Eldur.setOn`, in Chromium's order (a property or attribute keeps the place where it was first set). A handler attribute on an inline node has a root property `eldurNode<key>`, set from `Eldur.inlineNode(key)` at start. Other pages keep the static bindings above: nothing above the target listens, so nothing needs a path.

### 7.4 Unhandled Promise Rejections

The runtime's `Promise` (the page's `Promise`, and what every lowered `async`
function returns) tracks whether a rejected promise has a handler, as HTML's
"notify about rejected promises" does (HTML §8.1.7.3). A `then`, `catch` or
`finally` on a promise handles it, and so does a promise taking on its
outcome, whose own rejection is then the one told of: a chain reports once.

- **`unhandledrejection`.** At the end of the microtask checkpoint, each
  promise rejected there that is still unhandled is told of in a task of its
  own, after the tasks already queued (a `setTimeout(f, 0)` set before runs
  first). A cancelable `PromiseRejectionEvent` with `promise` and `reason` is
  fired at `window`, reaching `window.onunhandledrejection` and the window's
  listeners. Microtasks a listener queues run after it, before the report.
- **The report.** Unless a listener called `preventDefault()` (or the `on`
  handler returned `false`), the console gets
  `Uncaught (in promise) <String(reason)>`, then the reason's `stack` where it
  has one. A reason whose `toString` or `stack` throws is reported as
  `Uncaught (in promise) exception (value could not be formatted)`; Chromium
  shows a preview of the object there, and an object reason prints as
  `String()` gives it (`[object Object]`), not Chromium's preview. A
  listener that throws is reported as any listener's exception (§7.2) and
  the rejection is still reported; the listeners after it on the window
  run, as Chromium's do.
- **`rejectionhandled`.** A promise told of that gets a handler later fires a
  `rejectionhandled` (not cancelable) at `window` in a task, also when its
  `unhandledrejection` was prevented. One a listener handled while it was
  being told of fires none.
- **Pages.** A promise is the page's that was the document when it was made:
  it is told of at that page's `window`, also when that page is covered, and
  of a promise whose page has gone nothing is told or reported.
- **`new PromiseRejectionEvent(type, { promise, reason, ... })`** is the
  window's constructor; `promise` is required (`TypeError` as Chromium's), a
  value that is not a promise is taken as `Promise.resolve` takes it, and
  `instanceof PromiseRejectionEvent` holds.
- **Not tracked.** V4's own `Promise` is not the page's: a promise only a
  QML API returns is not tracked. The page's own code cannot make one, since
  `Promise` is the runtime's and V4 cannot parse an `async` function, so every
  one is lowered onto the runtime's (§9).

## 8. Timers, Storage, Network, Observers & Browser Globals

| Browser Global / API | Lowering in `page.js` | Implementation in `eldur_runtime.js` | Status |
| :--- | :--- | :--- | :--- |
| `setTimeout(fn, ms, ...args)` | `Eldur.setTimeout(fn, ms, ...args)` | Creates one-shot `QtQuick.Timer`, returns integer timer ID | Supported & tested |
| `clearTimeout(id)` | `Eldur.clearTimeout(id)` | Stops and destroys timer `id` | Supported & tested |
| `setInterval(fn, ms, ...args)` | `Eldur.setInterval(fn, ms, ...args)` | Creates repeating `QtQuick.Timer`, returns integer timer ID | Supported & tested |
| `clearInterval(id)` | `Eldur.clearInterval(id)` | Stops and destroys timer `id` | Supported & tested |
| `requestAnimationFrame(fn)` | `Eldur.requestAnimationFrame(fn)` | 16 ms one-shot `QtQuick.Timer` passing `Eldur.performance.now()` timestamp | Supported & tested |
| `cancelAnimationFrame(id)` | `Eldur.cancelAnimationFrame(id)` | Calls `clearTimeout(id)` | Supported & tested |
| `queueMicrotask(fn)` | `Promise.resolve().then(fn)` | Native V4 `Promise` microtask queue | Supported & tested |
| `performance.now()` | `Eldur.performance.now()` | `Date.now() - _startTime` | Supported & tested |
| `localStorage` | `Eldur.localStorage` | `getItem`, `setItem`, `removeItem`, `clear`, `key`, `length` backed by `QtQuick.LocalStorage` SQLite (with in-memory fallback) | Supported & tested |
| `sessionStorage` | `Eldur.sessionStorage` | Same API backed by in-memory object | Supported & tested |
| `fetch(url, opts?)` | `Eldur.fetch(url, opts)` | `Promise` wrapping QML `XMLHttpRequest`; supports `.ok`, `.status`, `.statusText`, `.headers.get()`, `.text()`, `.json()`, `.blob()`, `.arrayBuffer()`, `.bytes()`; a `Blob` body is sent as its bytes; a `blob:` URL is read from its Blob (§17) | Supported & tested |
| `alert(msg)` | `Eldur.alert(msg)` | Logs `[alert] <msg>` via `console.warn` and invokes optional alert hook | Supported & tested |
| `confirm(msg)` / `prompt(msg, def?)` | `Eldur.confirm(msg)` / `Eldur.prompt(msg, def)` | Logs unsupported warning and returns `false` / `null` (emits `Unsupported` diagnostic) | Stubbed & tested |
| `atob(s)` / `btoa(s)` | `Eldur.atob(s)` / `Eldur.btoa(s)` | Standard Web API Latin1 Base64 encode/decode | Supported & tested |
| `structuredClone(val)` | `Eldur.structuredClone(val)` | Recursive structural clone preserving arrays/dates/plain objects | Supported & tested |
| `window.innerWidth` / `window.innerHeight` | `Eldur.window.innerWidth` / `Eldur.window.innerHeight` | Reads `root.width` / `root.height` (fallback `1280` / `800`) | Supported & tested |
| `window.scrollX` / `scrollY` / `pageXOffset` / `pageYOffset` | `Eldur.window.scrollX` / `scrollY` / `pageXOffset` / `pageYOffset` | Tracks window scroll offset | Supported & tested |
| `window.devicePixelRatio` | `Eldur.window.devicePixelRatio` | `Qt.styleHints.mousePressAndHoldInterval ? 1 : 1` (defaults to `1`) | Supported & tested |
| `window.getComputedStyle(el)` | `Eldur.getComputedStyle(el)` | Computed style view for `el` | Supported & tested |
| `window.matchMedia(query)` | `Eldur.matchMedia(query)` | Evaluates `(min-width)`, `(max-width)`, `(min-height)`, `(max-height)`, and `(prefers-color-scheme: dark)` against `root` | Supported & tested |
| `location` (`href`, `origin`, `protocol`, `host`, `hostname`, `port`, `pathname`, `search`, `hash`, `assign`, `replace`, `reload`) | `Eldur.location` | Parses assigned URLs, serves as document base URL for `a.href`, and dispatches `hashchange` on `window` when `hash` changes (emits `Unsupported` static diagnostic because QML has no multi-page navigation) | Shimmed & tested |
| `history` (`state`, `length`, `pushState`, `replaceState`, `back`, `forward`, `go`) | `Eldur.history` | In-memory session history stack; updates `location` and dispatches `popstate` on `back()`/`forward()`/`go()` (emits `Unsupported` static diagnostic) | Shimmed & tested |
| `navigator` (`userAgent`, `language`, `languages`, `onLine`, `platform`, `clipboard.writeText`, `clipboard.readText`) | `Eldur.navigator` | In-memory async `Promise` clipboard + environment metadata (emits `Unsupported` static diagnostic) | Shimmed & tested |
| `navigator.mediaDevices` (`enumerateDevices`, `getUserMedia`, `getSupportedConstraints`, `devicechange`) | `Eldur.navigator.mediaDevices` | QtMultimedia's `MediaDevices`, `Camera` and `AudioInput` (§15); not a stub, so it adds no navigator diagnostic | Supported & tested |
| `MutationObserver` / `ResizeObserver` / `IntersectionObserver` | `Eldur.MutationObserver` / `Eldur.ResizeObserver` / `Eldur.IntersectionObserver` | Working observers. MutationObserver records attributes, childList and characterData changes made through the DOM API, honours its options and is notified in a microtask. ResizeObserver and IntersectionObserver (`root`, `rootMargin`, `thresholds`) measure in the frame after a change, driven by item signals, never polling, and notify on `observe()`. `disconnect()`, `unobserve()` and `takeRecords()` work. Compared with Chromium by `crates/eldur_convert/tests/observers_e2e.rs` | Supported & tested |
| `console.log` / `warn` / `error` / `info` / `debug` | Unchanged (native in QML) | `console.table` lowered to `Eldur.consoleTable` | Supported & tested |

---

## 9. JavaScript Language Lowering for Qt 6.11 V4

Qt 6.11's V4 engine supports ES2015–ES2020 core syntax (`let`, `const`, arrow functions, template literals, destructuring declarations, `for..of`, `Map`, `Set`, `Symbol`, `Promise`, optional chaining `?.`, nullish coalescing `??`) but lacks or has quirks with several newer constructs. `eldur_js` automatically lowers the following syntax into V4-safe ES6:

1. **Object Spread (`{ ...a, x: 1 }`)** → `Object.assign({}, a, { x: 1 })`.
2. **Object Rest Destructuring (`const { a, ...rest } = obj`)** → `const __eldur_tmp = obj, a = __eldur_tmp.a, rest = Eldur.objectRest(__eldur_tmp, ["a"])`.
3. **Logical Assignment Operators (`a &&= b`, `a ||= b`, `a ??= b`)** → `a && (a = b)`, `a || (a = b)`, `(a !== null && a !== undefined) ? a : (a = b)`.
4. **Optional Catch Binding (`try { ... } catch { ... }`)** → `try { ... } catch (__eldur_err) { ... }`.
5. **ES6 `class` Declarations with Public Instance/Static Fields** → Lowered by moving field initializers into the `constructor` (or after the class for `static` fields). Private `#fields` emit an `Unsupported` diagnostic.
6. **`async function` / `await` (simple linear & try/catch forms)** → Lowered to `.then()` chains where possible; complex control flow (`await` inside loops) emits an `Unsupported` diagnostic.
7. **ES Modules (`<script type="module">`, `import`, `export`)** → Local module scripts are topologically ordered and bundled into `page.js` with per-module hygienic symbol renaming (`__eldur_m<N>_<name>`); external URL `import`s emit an `Unsupported` diagnostic.
8. **A write to a property the page declares a setter for (`o.name = v`, `o["name"] = v`)** → `o[("name")] = v`, for every name a class or an object literal of the page has `set name()` for, unless the receiver is an element, `document` or `window`. Qt 6.12.0's V4 runs the setter and then throws `TypeError: Type error` when the assignment is strict (a class body, a module) and the setter gave the receiver a property it did not have, as a constructor's `this.connected = false` does; a key it cannot see as a name takes the path that does not throw. Qt 6.11 has not been checked for it.
9. **A binding a function names before the binding is declared (`const g = () => f(); const f = …;`)** → `let f = __eldur_tdz; const g = () => (f === __eldur_tdz ? __eldur_tdz_error("f") : f)(); f = …;`, in a function's body or a block in one: the binding is declared before the scope's first statement and assigned where it was declared (a `var` only from the function body itself). Qt 6.12.0 warns `qt.qml.usedbeforedeclared` for any name used before its declaration in the text, though a function that runs later finds it declared. Only declarations of one name with a value move, and only when every earlier use is inside a nested function: a direct use first is the page's `ReferenceError`, and keeps its warning. A moved `let` or `const` keeps its temporal dead zone as a lazy module's bindings do: it holds the uninitialized sentinel until the assignment its declaration became runs, and every reference that may run before then (any in a nested function or class, and its own initializer) is checked, so reading, `typeof` or writing it throws `ReferenceError`, as in a browser. References after the declaration in its own function stay plain. The page's top level is left as it is.

---

## 10. Unsupported APIs & Why

The following browser APIs are not supported in QML and emit `Diagnostic` entries (`Severity::Unsupported` or `Severity::Warning`) during `analyze()` / `rewrite()`:

- **Multi-window navigation & blocking modal dialogs (`window.open`, `window.close`, `window.print`, synchronous `confirm()`, `prompt()`)**: Qt Quick runs in a single off-screen or embedded QML scene without browser tab management or synchronous event-loop-blocking modal text prompts (`confirm` returns `false`, `prompt` returns `null`).
- **Dynamic code evaluation (`eval`, `new Function`)**: Disallowed for static analysis predictability and QML `.pragma library` scope isolation. Eval code is not lowered: it sees page.js's bindings under their emitted names, so a binding renamed to free the runtime's name (`Eldur`), or a module top-level binding renamed apart from another module's, is not found by its source name.
- **Background threads & network sockets (`Worker`, `SharedWorker`, `ServiceWorker`, `WebSocket`, `EventSource`, `BroadcastChannel`)**: Qt Quick's V4 JS environment does not expose Web Workers, Service Workers, or browser `WebSocket` constructors without additional C++ plugin modules.
- **Browser storage & binary databases (`IndexedDB`, `caches`, `cookie`)**: QML provides `QtQuick.LocalStorage` (used by `Eldur.localStorage`), not IndexedDB or HTTP cookie jars.
- **Web Components & Shadow DOM (`customElements`, `attachShadow`, `ShadowRoot`, `HTMLTemplateElement.content`)**: QML uses its own component system (`Component` / `Qt.createQmlObject`) rather than HTML Shadow DOM encapsulation.
- **Rich text selection ranges (`document.createRange`, `window.getSelection`, `Range`, `Selection`)**: QML `Text` and `TextField` do not expose DOM `Node`/character offset `Range` trees.
- **2D/WebGL Canvas (`canvas.getContext`, `WebGLRenderingContext`, `OffscreenCanvas`)**: `eldur_convert` maps `<canvas>` to a placeholder QML `Rectangle` rather than a full HTML5 `CanvasRenderingContext2D` / WebGL surface.
- **Real-time media beyond local capture (`getDisplayMedia`, `MediaRecorder`, `HTMLMediaElement.captureStream`, `canvas.captureStream`, Web Audio, and sending a microphone or playing received audio over an `RTCPeerConnection`)**: QtMultimedia has no screen-capture stream or audio graph a script could drive; `getDisplayMedia` and `captureStream` reject or throw `NotSupportedError` and warn once (§15). `RTCPeerConnection`, its data channels and a camera's video track work on Ljós's `Ljos.WebRtc` module and throw `NotSupportedError` where it is missing (§16).
- **Unsupported JS runtime intrinsics (`BigInt`, `WeakRef`, `FinalizationRegistry`, `Proxy`, private `#fields`)**: Not supported by Qt 6.11's V4 JavaScript engine.

---

## 11. Coverage

An item counts as tested only when a test checks its result. Across the **142** DOM & Web API table items in Sections 2–8 (and **149** total items including the **7** Section 9 language-lowering items):

- **Asserted by a `qml6` runtime test** (`crates/eldur_js/tests/qml_runtime.rs`): **106** DOM/Web API items (**113** including all 7 Section 9 lowering items)
- **Asserted only by a rewrite test** (`crates/eldur_js/tests/rewrite_tests.rs`): **10** items
- **Not asserted at all**: **26** items

| Section | Total Items | `qml6` Runtime Test | Rewrite Test Only | Not Asserted |
| :--- | ---: | ---: | ---: | ---: |
| 2. Document Query & Creation APIs | 18 | 15 | 1 | 2 |
| 3.1 Text & Value Properties | 12 | 12 | 0 | 0 |
| 3.3 Geometry & Layout Read Properties | 7 | 5 | 0 | 2 |
| 3.4 `classList`, `className`, `dataset`, and Attributes | 12 | 10 | 0 | 2 |
| 4.1 Static Inline Style Properties | 16 | 4 | 1 | 11 |
| 4.2 Style Helpers, `cssText`, and `getComputedStyle` | 5 | 5 | 0 | 0 |
| 5. DOM Tree Traversal & Mutation | 21 | 17 | 2 | 2 |
| 6. Focus, Blur, and Scrolling APIs | 7 | 6 | 1 | 0 |
| 7.1 Supported Events & QML Signal Bindings | 19 | 12 | 1 | 6 |
| 8. Timers, Storage, Network, Observers & Browser Globals | 25 | 20 | 4 | 1 |
| **Subtotal (Sections 2–8 DOM & Web APIs)** | **142** | **106** | **10** | **26** |
| 9. JS Language Lowering for Qt 6.11 V4 | 7 | 7 | 0 | 0 |
| **Total (Sections 2–9)** | **149** | **113** | **10** | **26** |

- **10 items asserted only by a rewrite test**: `document.body` / `document.documentElement`, `el.style.backgroundColor` / `background`, `el.insertAdjacentElement`, `el.insertAdjacentText`, `el.click()`, `mouseenter`/`mouseleave`/`mouseover`/`mouseout`, `cancelAnimationFrame`, `fetch`, `alert`, `confirm` / `prompt`.
- **26 items not asserted at all**: `document.head`, `document.createTextNode`, `el.offsetLeft`, `el.offsetTop`, `el.removeAttribute`, `el.hasAttribute`, `el.style.visibility`, `el.style.minWidth`/`minHeight`/`maxWidth`/`maxHeight`, `el.style.left`/`top`, `el.style.fontSize`, `el.style.fontWeight`, `el.style.fontStyle`, `el.style.textAlign`, `el.style.borderRadius`, `el.style.borderColor`, `el.style.borderWidth`, `el.style.zIndex`, `parent.removeChild`, `parent.insertBefore`, `mousedown`/`mouseup`/`pointerdown`/`pointerup`/`touchstart`/`touchend`, `contextmenu`, `change` on `TextField`, `submit`, `resize`, `visibilitychange`, `queueMicrotask`.

### Converter Metadata (`eldur_convert`)

What `eldur_convert` emits for the runtime (`docs/design/dynamic-styles.md` §7, §8.1):

| Name | On | When |
|---|---|---|
| `property string eldurTag` (lower-case tag) | every element with its own QML object | the page's analysis has `runtime_dom` (runtime selectors, traversal, `matches`/`closest`, event targets, or DOM mutation) |
| `property string eldurClasses` (the `class` attribute as written) | same, when the element has a non-empty `class` | same |
| `objectName` (the HTML id) | same, when the element has an `id` | same (and, as before, on every element a script reaches by a literal query) |
| `property bool cls_<s>` (initially whether the element has the class) | static elements a script writes classes on through a literal query, for each class it names | the page has class writes |
| `property var eldurStyledClasses` (sorted classes that selectors name) | root | `runtime_dom` |
| `property string baseUrl` | root | the page has any script |

`baseUrl` is the page's URL for `http(s)` inputs, `Qt.resolvedUrl("Main.qml")` for local inputs (the converted app, next to which assets are copied), and `<base href>` resolved against either. Pages with no element access beyond literal queries are byte-identical to before apart from `baseUrl`; pages without scripts are unchanged. Classes that sanitise to the same `cls_` name (`a-b`, `a_b`) get an `info[js]` diagnostic. Elements merged into a `StyledText` run have no object and no metadata.

Asserted end to end in qml6 against Chromium's answers for the same page (`crates/eldur_convert/tests/metadata_e2e.rs`, values recorded by `tests/metadata/chromium.mjs`): `el.matches` (class, tag and class, non-matching class and tag), `el.closest` (by class, by tag, no match → `null`) and reading `.id`/`.className` of the result, `classList.contains`, `classList.toggle` followed by `matches`, `document.querySelector` by class and by descendant class selector, `tagName`, `className`, `location.href`, and `a.href` for relative, `../` and `/` URLs, both from the page URL and from `<base href>`. For a local page `location.href` is the converted `Main.qml`, not the source file (dynamic-styles §14, decision 2).

Known gaps:
- Inline elements and options are nodes without objects: see §12.
- `cls_<s>` is not yet declared on elements reached without a literal query (`event.target`, `this`) or on created elements (dynamic-styles S6/S7).

## 12. Inline nodes

A run of inline content is one `Text`, so `<span id>`, `<b>`, inline `<a>`, and `<option>` have no QML object of their own. To a script they are still nodes. Measured against Chromium in `crates/eldur_convert/tests/inline_dom_e2e.rs`.

**Design.** The converter declares what is inside such a `Text` (or a select's `ComboBox`) as `readonly property string eldurInline`: the nodes as written, with attributes in order, and each element's computed style. Only pages whose scripts could reach these nodes get it: an inline element or option in the script's `wanted` set forces `runtime_dom`, and `eldurInline` follows `runtime_dom`. A page with no script emits what it did. The root's `eldurInlineRules` is the cascade's input for the properties a run can show (`eldur_css::inline_rules`), present when the page has a model, or a script that mutates the DOM and holds a block with its own text, since a created element may land there.

At run time each node is a JS object that passes `_isQObject`, so `wrap`, `_meta`, selector matching and the tree walks need no second path; the funnels (`getText`, `setText`, `setStyle`, `getAttribute`, the wrapper's mutators) start with a hook for it. Once a node changes, or a rule matching it does, the runtime writes the `Text`'s markup from the model. A `Text` nothing touched keeps the text the converter wrote, byte for byte.

Why this and not one QML object per element, or splitting the block whenever a script may touch it: `Text` is what wraps a line and shapes it across elements. One item per element breaks at element edges rather than mid-element and loses kerning and baseline agreement. Where a block's runs must differ (a font, a box), they go on an `EldurLines`, which breaks them as one paragraph; a script's inline elements join that line as nodes of a model too (`docs/design/dynamic-styles.md` §6.8). Virtual nodes keep paint identical until a script writes, and a write is one `Text` update, so the block's layout follows by itself.

**Style.** A node's computed value is the converter's until the signature of what matches it (rule indices, inline style, `hidden`) moves from its first value, or its parent's does. Then the runtime runs the cascade over `eldurInlineRules`: origin, `!important`, specificity, order, inheritance from the node's parent or the block's live font. Spares every page the cost until a write, and keeps the two cascades from disagreeing on values no script changed. Selector matching is the runtime's own (`_matchesList`), with a quick reject on the rule's last simple selector. Any class change, on any element, recomputes the rendered and the now-dirty runs.

**Hit testing.** A tap asks which node is under the point. `Text` has `linkAt` and nothing like `positionAt`. Making each run of the painted text a link would change its paint (link colour, what a tap does), so each model has a hidden copy, same width, font, wrap and line height, with every run a link named after its node. `linkAt` on the copy names the run; it is laid out by the same engine from the same text, so it is right on every line of a wrapped element, where measuring would not be. `getBoundingClientRect` scans the copy in 2 px steps, so an inline box's rectangle is approximate; the copy exists only once something asks.

**Events.** Not every handler under the point hears a tap: a link and a control take the press for themselves, and those that do hear hear separately. On a page that dispatches by path (below), the first to hear (`_beginTap`) finds the target and runs the whole path with one shared event; the rest find their turn taken. A control's `clicked`, once any click listener exists on the page, starts the path from the control, so an ancestor hears a control with no listener. A label's tap runs the label's click, then the control's unless prevented. Capture listeners run from the root down, then at the target in registration order, then bubbling from the target up. So `target`, `stopPropagation`, `stopImmediatePropagation` and `preventDefault` behave as in a browser. `onLinkActivated` and a bare link's `onTapped` check `preventDefault`.

**Hidden elements.** On a page with scripts an element under `display:none` is an item all the same, `visible: false`, so lookup, attributes, `textContent`, `dataset`, forms and events reach it; its rect, `offsetWidth`/`Height`, `offsetParent`, `clientWidth`/`Height` and `getClientRects` read as a browser's do for no box. A hidden phrasing element in text stays a node of the line's model; a hidden control there goes in the line's `EldurLines` so that showing it takes its place. A page with no script emits nothing for them. A closed `<details>` keeps its content's boxes, unpainted, as `content-visibility` does.

**A box joining a line of text.** A box a script adds beside the runs of one `Text`, or before one of them, makes each run an item of an `EldurLines` that takes the `Text`'s place in its element; whoever holds a node goes on meaning it.

**Writes.** `textContent`, `innerHTML` (a small inline-markup parser), `className`/`classList`, `style`, attributes, `hidden`, and `append`/`remove`/`insertBefore`/`replaceWith` and the rest. A created element is a QML object until it goes into a line of text, then becomes a node, keeping its wrapper; only tags that are inline by default do. That includes a template's line on a created block: its inline elements and text nodes are cut into runs there, as a written paragraph's are (`docs/design/dynamic-styles.md` §6.8). `createElement("option")` is a node from the start.

**Options.** Nodes of their select, with HTML's selectedness on the node: `selected`, `value`, `index`, `text`, `label`, `defaultSelected`, and on the select `options` (live, `length` truncates), `selectedOptions`, `add`, `remove(i)`, `item`, `new Option(...)`. A change rebuilds the `ComboBox`'s `model`; the user picking a line writes the flag back.

**Known gaps.**
- Whitespace-only text between elements makes no item. The converter records it on the element after it (`eldurWs`) and on the parent for what ends it (`eldurWsEnd`), so `textContent` and `childNodes` read it, markup a script gives keeps it too, and a removal leaves it behind. A `display:none` element no script names has no item, so it is neither text nor a child, and a `<script>` in the body adds no text.
- `innerText` follows the standard's rendered text collection by tag (`_itCollect`): a block by its tag, not a computed `display`. A text-only button whose `white-space` keeps spaces (`pre`, `pre-wrap`, `break-spaces`) keeps them in `innerText`, from its stylesheet or its `style` attribute, and a span in it that collapses its own reads them collapsed, as the label draws them (its Text node keeps them, and once a script writes that the label draws all by the button's). A span that keeps its spaces in a button that does not has them collapsed with the button's; any other element styled so still collapses them. Before the window shows, `visible` says nothing, so what a static `visibility` or collapse hides is read as shown then.
- On a page whose elements analysis can all name (§13) the table holds no `var()`; nested rules and `@layer` order come from the richer table only there too. `:is()` specificity takes the maximum for every match. `text-transform` is not applied to a rewritten run. `display: block` on an inline node paints it inline.
- A change to a real element's attribute, other than a class, does not recompute inline nodes.
- A `Text` shown as its one element's style goes back to the block's on first write, using what the converter computed; a later class change on the block is then read live.
- A node moved into a box that lays out only real items becomes a real item, as text and inline style: best effort. A text node leaves the text that drew it, and `textContent` and `childNodes` read the column in DOM order. On a page with no cascade, a text node in a column that holds only boxes is drawn in the default font, since no own text, line or rule there says the column's.
- `mouseover`, `mouseout`, `mouseenter`, `mouseleave` and `focus`/`blur` are heard on the element that listens; the path only serves click, input, change, keydown, keyup, submit, focusin and focusout, and only `click` and the key and form events are checked against Chromium.
- A radio's `preventDefault` unchecks it but does not recheck the radio it replaced. Enter in a text field fires `submit` but not a synthetic `click` on the submit button.
- A tap on a box that overflows its parent reaches only handlers on boxes containing the point; a created box gets its own handler for this, a static one does not.
- On a page not dispatching by path, a text field's static `change` listener still runs on `editingFinished`, edited or not.
- `<select>` change, `dblclick`, and controls added through `innerHTML` have no Chromium comparison; a control so added is not connected until a later listener sweeps the page.
- Created block children of a `<div>` that was empty at conversion are not stacked: the div is a `Text`, and they overlap at its top.
- `dataset` writes do not recompute styles.
- A button whose content is hidden as well as text (`Save<kbd hidden>`) holds only its text as nodes: the hidden element is in `textContent` but not in `childNodes`. A button whose `innerHTML` a script set to markup draws it but holds no nodes. Other text-only controls hold no child nodes. An `<input>` drawn as a button keeps drawing its value.
- A page's button whose `white-space` collapses spaces reads its markup's text collapsed in `textContent` (`<button>A  B</button>` reads "A B"); Text nodes a script gives it, and a button that keeps its spaces, read theirs whole, as Chromium's do.
- A button laid out as boxes (`display: flex` or `grid`) gives each of its child elements an object of its own, as in Chromium: `getElementById` reaches a `<span>` in it, and a write to that span's text shows in the pill and in the button's name.
- A void element (`<input>`, `<img>`, `<br>` and the rest) draws none of its children, as in Chromium, but holds none either: a node a script puts in one leaves where it was, and `childNodes` stays empty.
- A button named from its content reads its name again after a script changes that content, by the rules the converter used: `aria-hidden` content is left out, a node's own `aria-labelledby`, `aria-label` or `alt` stands for its content, and boxes stand apart. Markup a script writes into the button (`innerHTML`) is read by the same rules.

**Text-only buttons.** A button whose only content is text holds it as Text nodes of its own, made from what it draws when a script first asks: `childNodes`, `firstChild`, a node's `parentNode` and siblings read as Chromium's. `insertBefore`, `removeChild`, `appendChild` and `prepend` of text nodes change that list, and the button draws the list's text, joined, again after each change and after each write to a node's `data`. A node's `before`, `after` and `replaceWith` put text among the button's nodes, a node put before or in place of itself stays, and one moved into a fragment leaves the button. Writing the button's text whole (`textContent`, `innerText`, `innerHTML`) takes the old nodes out at the write, so writing to a node a script kept leaves the label alone. Given its own text again through `textContent` or `innerText`, a button holding that one node keeps it, as Chromium does; a nonempty `innerHTML` write always replaces the nodes. A button drawing markup from `innerHTML` holds no nodes (Known gap); text appended or prepended to it goes on the markup's end, escaped, so it draws literally. An element put beside one of its nodes goes into the button, with no exception; its text is not yet in the button's `textContent` (Known gap). Hidden content keeps its place in `textContent`, before or after the text, also once the node beside it goes.

**Boxes in inline elements.** A box the page made, or one already on the page (a control, an image, a block), that a script appends or inserts into an inline element goes there: on the element's line, between the runs Chromium puts it between, and its `parentNode` is that element. A created form control or image stays a box, also one a created inline element holds when that element goes in, as does a box of the page's own it took in: the box stays the element's, with its state; a created inline element becomes a node, and so does an inline element of the page's own it took in, also one that was an item of its own (a flex item), with elements or a box in its text, so it wraps with the line. Moved out again, below a box's own boxes, such a node is an item again, drawn on a line of its own after them. A block (by computed `display`, or by tag without a cascade) splits the line: it is a line-wide box in an `Item` of its own, so `EldurLines` itself lays out only atomic boxes. Nothing of the block's own is rebound there: a block of a set width keeps it, in the line and once moved out. A box in an element nested in the inline element is on the same line; one whose element holds nothing else keeps that element on the line; one in an element set to `display: none` leaves the line and comes back to its place when the element shows. A box's `before`, `after` and `replaceWith` put nodes among its element's, and a field there is in its element's form; in a disabled fieldset, it is disabled and left out of the form's entries unless it is in the first legend (Known gap: one a script puts in the legend still matches `:disabled`, since Qt passes the fieldset's state down). A box cut out of a line whose element a script removes is held by that element, off the page; when the element goes back in, its boxes come back with it, between the same runs, with their listeners and state (a field's value, a select's choice). The element moved elsewhere, into a fragment or another parent, takes its boxes with it, in order; a box taken out of a hidden element, or replaced in it, is no longer its, a box put before itself stays where it is, and an element off the page takes a box as any element does, the box drawn as one made on the page once the element goes back. A write to a text beside a box cuts the runs again around it.

**Created spans and markup.** A created element's text is its own Text node: once it is in a line, `span.childNodes[0].parentNode` is the span, whether it went in a paragraph, loose in the body, beside a block, or came from markup, and a write to its `data` shows. A node a script kept of a loose span is the one the span holds once it is in a line. `innerHTML` reads back as written until anything below changes, text moved from one child to another included. `innerHTML` on an element holding nodes and boxes serializes both in order; a void box serializes with no end tag.

**Lines with boxes.** Each run on an `EldurLines` line (layout.md §2) has its own inline model, so inline elements there are nodes as elsewhere, an empty `<span id>` included, and a run's text is a text node to a script, not an element. Changing text, adding, removing or hiding a box lays the line out again. A press goes to the piece under it. `textContent` on the block replaces everything and leaves the line in place.

## 13. Created elements

Whether a page's created elements are styled by templates or at run time is
decided per page, by `Analysis::open_elements`. It is set when analysis cannot
name what an element is or which classes it gets: `createElement(expr)`,
`el.className = expr` and other open class writes, a variable reassigned to
another `createElement`, markup with a variable inside a tag, or `cloneNode`
on anything but an element created at a site analysis can name.

**Closed pages** (no such site) keep their templates and variants. A template
can paint what one generic box cannot (gradients, shadows, transforms,
transitions, `:hover`), its output is what the corpus has always checked, and
pages that need nothing new keep their QML.

**Open pages** get `eldurOpenElements: true`, the rule table
(`eldur_css::runtime_rules`, `eldurInlineRules`: every declaration of a box or
text, with `var()` kept, nested selectors composed, `:is()` measured per part,
layer ranks, and `@media` settled at the conversion viewport), `eldurStyle` on
each element and `eldurLiteralClasses`. CSS parsing stays in the converter; the
`_g*` section of the runtime only matches and applies.

On an open page a created element is one generic box, with a synchronous pass
in JavaScript (`_gSettle`): Qt's layouts have no margin collapse, no baseline
line boxes and no answer to a read in the same tick. Each pass re-resolves
`_gMatched` by DOM place, inherits along the DOM parent, and places flow, flex,
grid, inline-block and out-of-flow children. An exact-key template stays only
when a matched rule needs what the box cannot paint (`_gTemplateFits`). A static
element whose matched rules change through a class with no literal variant is
adopted to the box form (`_gStaticChanges`, `_gAdopt`), as is a static empty
container filled with inline-level children (`_gFillsLine`).

**Known gaps.**

- A hidden `<td>` keeps its column.
- A grid with unequal tracks, spans, placeholders or a carrier row still gives a hidden item its cell.
- A created or static input switched to `display:block` on a line of text does not break the line.
- Hiding the focused element moves `activeElement` to `body` at once; Chromium keeps it until the next update.
- A flat `Text` with a script-made tall span gets padding, not per-line room: wrapped lines are approximate.
- A static fixed-size item moved into a grid takes no track position.
- On a page without a cascade `getBoundingClientRect` of a `Text` counts its baseline translate, about 1 px low.
- An inline element's rect is its font's ascent + descent around its run's baseline, as Chromium's (`tests/inline_runs_e2e.rs`). `getClientRects` follows Chromium's culled inline boxes: a span with no box of its own gives one rect per child unless a child differs in font. Generated content of the element's own font, as `<q>`'s quotes, is a child here: one rect for each quote and one for the text. Padding, border and generated text of another font give it a box.
- A `querySelectorAll` matching any element inside a single `Text` goes to the runtime, so those are found; a partial static list would have dropped them.
- A cell of a written collapsed table measures from its borders' first pixel, not their middle, and its first column and last row hold the table's outer half border too (whole pixels keep the borders sharp); a row made into it measures as its written rows. Columns of a static collapsed table do not share created borders.
- A written auto-layout table shares its spare width by its columns' max-content widths; Chromium weighs them otherwise (with 2px collapsed borders a 320px table's columns are 190 and 130 here, about 186 and 133 there): not yet understood.
- A closed page's template keeps the converter's picture, except its margins:
  after a script changes the tree, the runtime works out each changed column's
  gaps, collapse through parents included, and holds each by a binding that keeps
  the carry of a fractional height. `var()` in an inline rule is not seen.
- A generic box paints linear and radial gradients (one image over the padding
  box: `background-size`, `-position` and `-repeat` warn), box-shadow as bands of
  a hard or stepped edge, 2-D transforms, opacity and square overflow clips.
  Rounded clips of children, `filter`, `animation-name`, 3-D transform functions,
  and values only a script writes (the table holds what the sheets say) warn at
  run time, naming the element and property. Transitions run on background-color,
  opacity and transform, with Qt's nearest easing; others warn and apply at once.
- `:hover`, `:active`, `:focus`, `:checked` on a box or control of an open page;
  on a closed page only through a template. Table-family elements keep their old
  forms. A computed read of `em`-based shadows or transforms has no parsed value.
- Grid is column tracks with auto placement; explicit placement is not honoured.
- `font` shorthand holding `var()` is not expanded.
- `@media` is not re-evaluated on a live resize.
- Inline nodes in a box always sit in its `Text`, before its block children.
- Inline-level created elements directly under a static parent with static
  siblings, or under `body`, do not form lines with them.
- Normal line height comes from Qt's metrics: 17 at 16px where Chromium has 18.
- `QFont` loads whole pixels whatever it is asked (9.75pt, 10pt and 10.2pt all
  measure as pixelSize 13; `Qt.font({pixelSize: 13.5})` is 13). Control text is
  therefore painted at 13px against Chromium's 13.3333px. `getComputedStyle`
  reports the UA sheet's 13.3333px and `Arial`, and a control's box is scaled up
  to the width Chromium's text takes.
- Controls' defaults live in the UA sheet (`eldur_css/src/ua.rs`) and their
  sizing per family in `CONTROL_FONTS` (`emit/controls.rs`), handed to the
  runtime as `root.eldurControlFonts`. The native line a control paints while
  the page leaves its border and background to the UA is still written twice:
  `NATIVE_BORDER` in Rust, the created sources in the runtime.
- A SpinBox has no empty state: a `type=number` nobody wrote reads `""` and shows 0.

**Created elements on lines.** A created inline-level element under a static parent joins its line: a static `Text` becomes the line's first run, and an empty parent gets an anonymous line. Whitespace before the reference node becomes a text node there. A created `<span>` the rules make `inline-block` is a box even with no template for it. When the parent's Text was anchored across a padded box (an `<li>`'s), the line keeps the box's content width; it doesn't take the Text's, which on the line is only as wide as its words. Inline elements appended after a static box's own text (`<p>Total: </p>` then a `<span class="pill">`) continue that text's line, as Chromium places them. They do not when the rules make one a box. Those rules are matched again for the place the element is going into: the ones it matched before it had a parent miss selectors that reach through it (`.j span:not(.k)`). A created element whose content is its own `Text` (`textContent` set on a template's element) reports that text as its one child node, so `childNodes` and `firstChild` see what Chromium does. A created box's own children still use the older `_gLines` layouter, which does not place text beside boxes.

### 13.1 Nodes not drawn yet

Making a QML item and putting it in the page is the expensive part of a DOM
write (about a millisecond in ljos, plus the restyle of what is around it).
A script that puts a node in and takes it out again in the same turn, as
Acid3's test 26 does about 2,600 times, need not pay for it. So
`createTextNode`, and `createElement` of a plain inline tag (`a`, `span`, `b`,
`i`, `em`, `strong` and the other phrasing tags in `_LZ_TAGS`) on a converted
page, give the script a record: tag, text, attributes in order, children and
parent, and no QML item.

- **Inside other records** a record is put in, moved and taken out by
  changing the records alone.
- **Into a drawn element** whose children are plain nodes (a block or inline
  element, `_PEND_HOSTS`), `appendChild` and `insertBefore` with a record
  queue the insertion (`_pend`). The end of the turn (`Qt.callLater`) carries
  out what is still queued. `removeChild` of a queued record drops it from the
  queue, so no item is ever made for it.
- **Reads that see the queue** answer from it without drawing:
  `parentNode`, `childNodes`, `firstChild`, `lastChild`, `nextSibling`,
  `previousSibling` and `hasChildNodes` around the records, a record's own
  `data`, `textContent`, `nodeName` and attributes, and `getElementById` of
  an id no record holds.
- **Any other read or write** that depends on the drawn page first carries
  out the queue: a walk of the tree, a selector query, a style or size read,
  a structural change of drawn nodes, or a node handed to the runtime. A
  member a record does not answer itself (a listener, `getBoundingClientRect`,
  `style`) first draws the record. The record then becomes the drawn node's
  wrapper, the same object, so identity holds whichever way the node is
  reached.

`Eldur._itemsMade` counts the items `createElement` and `createTextNode`
made. `Eldur._itemsVisited` counts the tree items walked, and
`Eldur._itemsClimbed` the steps from an item up to its DOM parent. The
`tests/dom_speed/` pages assert all three: a pass of test 26 makes no item,
visits no part of the tree and climbs at most two items. `tests/dom_api/deferred_nodes.html` checks every
read above against Chromium.

**Lookups remember what they found.** `getElementById` and `document.body`
keep their last answer until the tree changes. Every structural write bumps
`_treeGen`, which empties the memo. A remembered item must still be live and
connected to the page; otherwise it is looked up again. Whether it is
connected is checked once a turn, not on every lookup: Qt destroys items only
between turns, and within a turn the runtime's own writes bump `_treeGen`. On
Acid3's page the climb to the document cost a lookup more than the rest of
it.

**What it does not cover.** Block elements, elements made with a namespace,
and nodes put into a table, a control or a written inline model are drawn at
once, as before. So is every insertion while a `MutationObserver` is
registered, since its records must come from the drawn change. A page that swaps its root while insertions are queued is
not tested.

## 14. Realistic pages

`crates/eldur_convert/tests/apps/` records nine small apps in Chromium and drives
the converted page through the same real input events; `apps_e2e.rs` holds what
still differs in `KNOWN`, with why, and fails if an entry stops differing.

What they brought:

- Writing a class, attribute or `dataset` on the root opens the page, and static
  boxes repaint in place when what matches them, or the variables a matching rule
  reads, change. Adopting them would lose their layout: their children are not live.
- `el.style.display` on a page with a cascade goes through `setStyle`, so the
  next restyle keeps it. A bare `visible` write was undone by it.
- `template.content` reads the template's markup, declared as `eldurHtmlTemplates`.
- `palette.buttonText` silently ignores an `rgb(...)` string, so a control's colour
  goes through `_gQtColor`. A created text leaf is painted from its cascade like a
  box, and `innerHTML` with block markup on a box holding only an empty `Text`
  replaces the box.
- A created control takes its border width and corner radius.
- `<details>`: the summary toggles it, `open` is a property and an attribute,
  `toggle` is sent, and the summary takes focus.
- `innerHTML` with block markup on a `Text` adopts it into a box.
- A line of nothing but controls lays out as a row, not as a stack. Other inline
  controls stay block-level (`no inline replaced elements yet`).
- An empty block a script wants takes no height until it holds text.
- A table a script may reach is emitted live (`docs/spec/layout.md`, §8): its
  rows and sections are objects, the table API and live collections work on
  them, and moving, hiding or restyling a row moves what is painted.
- `Array.prototype.sort` lowers to `Eldur.sort`: Qt's engine sorts unstably and
  its prototype cannot be patched.

Known gaps these pages show:

- A `::after` that depends on a class a script sets is not generated, so a sort
  arrow does not widen its column.
- An empty `<span id>` between buttons has no item, and the buttons stack.
- A span wrapped across lines measures the space hanging at the end of its first
  line, about one space wider than a browser says.
- `table.children` lists sections in display order: a `<tfoot>` written before
  its `<tbody>` reads after it.
- Collapsed borders stay with each cell as converted, and do not re-resolve when
  a sort moves cells with different borders.

## 15. Media elements and capture

`<video>` and `<audio>` are emitted as `docs/spec/html-elements.md` says; the
runtime makes their wrappers `HTMLVideoElement`/`HTMLAudioElement`, both
`HTMLMediaElement`s (`instanceof` works), driving the box's `eldurPlayer`.
`crates/eldur_convert/tests/media_e2e.rs` runs the pages in
`crates/eldur_convert/tests/media/` and compares what they log with what
Chromium logged (`chromium.json`, recorded by `gen.mjs`), line for line.

**HTMLMediaElement.** `play()` returns a `Promise` that settles as HTML
§4.8.11.8 says: it resolves at `playing`, and is rejected with
`NotSupportedError` when the element has no supported source, or with
`AbortError` when a `pause()`, a `load()` or a new `src`/`srcObject` comes
first. `pause()`, `load()`, `canPlayType()` (`maybe` for any `audio/` or `video/`
type, since Qt's decoders are the system's, `""` otherwise), and
`setSinkId()` (to an `audiooutput` device) work.
`paused`, `ended`, `autoplay`, `loop`, `muted`, `defaultMuted`, `volume`
(an `IndexSizeError` outside 0–1), `currentTime` (seeks), `duration` (`NaN`
before metadata, `Infinity` for a stream), `readyState`, `networkState`,
`error` (a `MediaError`-shaped `{code, message}`), `src`, `currentSrc`,
`srcObject`, `playbackRate`, and
`videoWidth`/`videoHeight` (0 until metadata) read and write as in a
browser. Events are fired as media element tasks, after the script that
caused them: `durationchange`, `loadedmetadata`, `loadeddata`, `canplay`,
`canplaythrough`, `play`, `playing`, `waiting`, `pause`, `ended`, `error`,
`timeupdate`, `volumechange`, `ratechange`, `seeking`, `seeked` and
`emptied`.
`on<event>` properties work as `addEventListener`.
A `src` attribute written by `setAttribute("src")` or `src = url` loads that
source (`emptied`, then the player's events), unless a `srcObject` is set,
which wins until it is cleared; setting `srcObject` to null runs the load
algorithm (§4.8.11.2), so the `src` it hid is loaded, and plays when
`autoplay` is set. `currentSrc` changes at
the write, where a browser changes it in the load's asynchronous part. A
player that loaded before the page first asked of its element reads as
ready (`readyState` from the player's status, `duration`), and the events
of that load are not fired again. An element given a stream shows its
camera and plays its microphone while it plays; paused, after the first
frame that gives it its size, it is taken off the session (or a received
track) and shows and plays nothing of the stream, whose tracks go on, and
`play()` gives it back. What Qt's `VideoOutput` shows once its source is
taken off is Qt's, where a browser keeps the last frame; an element paused
before it ever played keeps its video until its first frame, and so does a
paused element given a new `srcObject`: the last stream's `sourceRect`,
which Qt's FFmpeg backend can leave on the output, is not that frame; a
changed `sourceRect`, or the `VideoOutput` sink's next frame of a size, is
(an empty frame, which the renderer sends for a frame it could not decode
or as it hands the sink over, is not).

**navigator.mediaDevices.** `enumerateDevices()` lists QtMultimedia's
`MediaDevices` (`audioinput`, `videoinput`, `audiooutput`), as
`MediaDeviceInfo`s whose `deviceId` is Qt's device id as text and whose
`groupId` is the device's own (Qt groups none); labels are given as after a
grant, since nothing is asked. A `devicechange` event follows Qt's change
signals. `getUserMedia(constraints)` takes `audio` and `video` as `true` or
constraint objects and resolves to
a `MediaStream` of `MediaStreamTrack`s: a `Camera` for video, an
`AudioInput` for audio. Its rejections are `DOMException`s with the names
and messages Chromium gives: `NotFoundError` "Requested device not found"
when there is no such device (the realistic case on a machine with no
camera), `OverconstrainedError` (with `constraint`) for an exact constraint
no device meets, `NotReadableError` when a device does not start, and
`TypeError` for constraints that ask for nothing. `deviceId` chooses the
device (a string or `ideal` prefers, `exact` requires); other constraints
are kept (`getConstraints()`) but not checked against what the device can
do, and `getSupportedConstraints()` names only `deviceId` and `groupId`.
Every device is chosen before any is opened, so one missing fails the call.

**MediaStream, MediaStreamTrack.** `new MediaStream(tracks)`, `id`,
`active`, `getTracks`/`getVideoTracks`/`getAudioTracks`/`getTrackById`,
`addTrack`/`removeTrack`, `clone`; a track's `kind`, `id`, `label`,
`enabled`, `muted`, `readyState`, `stop()`,
`getSettings()`, `getCapabilities()`, `getConstraints()`,
`applyConstraints()` and `clone()`; `ended` is fired when its device fails
(not on `stop()`, Media Capture §4.3.1). A clone shares its original's
camera or microphone, which runs while any live, enabled track of it does:
stopping or disabling one leaves it on for the other, and it stops with the
last. An element shows only its own track's pictures: while that track is
disabled its `VideoOutput` is taken off the session and its frame cleared
(`clearOutput()`; a browser shows black frames), and once it has ended the
output is taken off, though a clone keeps the camera running. A device belongs to the page that asked for it: it runs on while that
page is covered, and is closed when the page goes, stopped or not. Setting a stream as
`srcObject` binds its camera to the element's `VideoOutput` through a
`CaptureSession` (and its microphone to an `AudioOutput`), replacing the
player; `videoWidth`/`videoHeight` are the size of the last frame the
camera delivered (0 before the first, which fires `loadedmetadata`). A stream an
`RTCPeerConnection` received shows its live video track in the element's
`VideoOutput` (`Ljos.WebRtc`'s `MediaTrack.videoOutput`, §16); its audio is
not played.

**DOMException.** A constructor with `name`, `message` and the legacy
`code`, an `Error` by its prototype, as the runtime's other rejections use.

**Runtimes without parts of QtMultimedia.** What a runtime lacks is found
by making it, never assumed: `MediaDevices` failing to be made means no
device is listed and `getUserMedia` rejects with `NotSupportedError`;
`AudioInput` failing (Ljós has none) makes an audio request reject with
`NotReadableError`. Each says so once with an `eldur:` warning.

**Scripts as elements.** A page's `<script>` elements are elements a script
can find (`getElementsByTagName("script")`, also by a computed tag or
selector, as the analytics snippet many pages carry has it), with
`parentNode`, `ownerDocument` and `document.head`. A `<script>` a script
makes and inserts is not run (`eldur` bundles the page's scripts at
conversion): it warns once, `eldur: a <script> a script makes is not run`,
and one with a `src` fires `error`, as a file that failed to load does.
As HTML §4.12.1.1 has it, a script is started when it goes into the
document with a `src` or text (its `text` is its child text content), or,
already in it with neither, when it is given a `src`; a started one, or one
the markup parser made, ignores a later `src`. Scripts made by `innerHTML`
are not run in a browser either and say nothing.

Known gaps: the controls are not drawn; only the first `<source>` is tried;
`<track>` is not shown; `loadstart`, `progress`, `suspend`, `stalled`,
`abort` and a video's `resize` are never fired (nor for a received
stream's video); `paused` is false at once when an autoplaying element is
given a stream, where Chromium waits for its first frame; size, frame-rate and
audio-processing constraints are not applied to the device. A page's `<script>` kept for a computed lookup
is an invisible `Text` holding its source, which a big inline script makes
costly to lay out.

## 16. Peer connections and data channels

`RTCPeerConnection`, `RTCDataChannel`, `RTCSessionDescription`,
`RTCIceCandidate`, `RTCPeerConnectionIceEvent`, `RTCDataChannelEvent`,
`RTCSctpTransport` and `RTCError` are runtime globals (bare and as `window.`
members), so a page's feature test (`if (window.RTCPeerConnection)`) finds
them on every runtime. The connection itself is Ljós's QML module
`Ljos.WebRtc 1.0` (`PeerConnection`, `DataChannel`), made with
`Qt.createQmlObject` by the first `new RTCPeerConnection()`. Where the module
is missing (qml6, a Ljós built without it) that `import` fails: the
constructor throws a `NotSupportedError` `DOMException`, says once
`eldur: this runtime has no Ljos.WebRtc module: RTCPeerConnection is not
supported`, and the page goes on running. `eldur` reports the same with an
`Unsupported` diagnostic wherever a script constructs one.

**Timing.** Every signal of the QML objects is handled as a task
(`setTimeout(…, 0)`), so an event is never fired, nor a promise settled,
inside the call that caused it, and microtasks run after each task, as
W3C WebRTC §4.4.1 queues them. Ljós tells a state change before it settles
the operation that changed it, so `signalingstatechange` comes before the
`setLocalDescription()` promise's reaction, as in a browser. A state
attribute reads the value its last event was fired for. An `on…` handler of a
connection, a channel or a transport runs where it was first set among the
listeners, and one set again after `null` runs after them (HTML §8.1.8.1).
A connection's tasks are the page's that made it, whichever page is on top
when Ljós tells of it: a covered page's channel opens in its own document,
and once that page has gone its connection's tasks are dropped. The
connection itself, and the tracks it sends, are that page's too: they stay
up while it is covered and go with it, closed or not.

**RTCPeerConnection.**

| W3C member | `Ljos.WebRtc` |
|---|---|
| `new RTCPeerConnection(config)` | `PeerConnection { iceServers, iceTransportPolicy, bundlePolicy }`; `config` null or undefined is `{}`; `iceServers` are passed on as given |
| `createOffer(options)`, `createAnswer(options)` | the method's request id; `resolved(id, {type, sdp})` resolves with an `RTCSessionDescription`, `rejected(id, name, message)` rejects with a `DOMException` |
| `setLocalDescription(desc)` | `desc` as `{type, sdp}` (an `RTCSessionDescription` or an init); no argument, null, or a `desc` whose `type` is missing or null is the implicit description (null) |
| `setRemoteDescription(desc)` | `desc` as `{type, sdp}`; no argument, null, or a `desc` whose `type` is missing or null rejects with a `TypeError` and nothing is asked of Ljós. Chromium rejects no argument with that `TypeError`, and null or `{}` with an `OperationError` |
| `addIceCandidate(candidate)` | `{candidate, sdpMid, sdpMLineIndex, usernameFragment}`; null, no argument, or an empty `candidate` is the end of candidates |
| `createDataChannel(label, init)` | `createDataChannel(label, init)`, wrapped as an `RTCDataChannel`; `InvalidStateError` on a closed connection, `TypeError` for a label or protocol over 65535 bytes |
| `close()` | `close()`; the states read `closed` at once and no event of the connection is fired, nor operation settled, after it (§4.4.1.6). Its channels close as Chromium's do, where the standard closes them at once without an event: their `readyState` holds, `send` still counts what it is given, and a task fires `closing` and `close` on each open channel this side made, the last made first, and only `close` on the others |
| `signalingState`, `iceGatheringState`, `iceConnectionState`, `connectionState` | the properties of the same names |
| `localDescription`, `remoteDescription`, `currentLocalDescription`, `pendingLocalDescription`, `currentRemoteDescription`, `pendingRemoteDescription` | the properties of the same names, as `RTCSessionDescription`s or null |
| `canTrickleIceCandidates` | the property |
| `sctp` | an `RTCSctpTransport` while `sctpState` is not empty, null before; its `state` and `statechange` follow `sctpState` |
| `getConfiguration()`, `setConfiguration(config)` | the configuration given, with its defaults; `iceServers`, `iceTransportPolicy` and `bundlePolicy` set again |
| `onicecandidate`, `icecandidate` | `iceCandidate(candidate)`: an `RTCPeerConnectionIceEvent` whose `candidate` is an `RTCIceCandidate`, or null once gathering is complete |
| `ondatachannel`, `datachannel` | `dataChannel(channel)`: an `RTCDataChannelEvent`; the channel's `open` follows it |
| `onnegotiationneeded`, `negotiationneeded` | `negotiationNeeded()` |
| `on…statechange` | `signalingstatechange`, `icegatheringstatechange`, `iceconnectionstatechange` and `connectionstatechange` follow the properties' change signals |

**RTCDataChannel.** `label`, `ordered`, `maxPacketLifeTime` and
`maxRetransmits` (null where Ljós says -1), `protocol`, `negotiated`, `id`
(null until chosen), `readyState` and `bufferedAmountLowThreshold` are the
`DataChannel`'s. `binaryType` is the page's: `"arraybuffer"` by default, or
`"blob"`, when a binary message's `data` is a `Blob` (§17) of its bytes with
no type; another value is ignored with Chromium's warning (`The provided
value 'x' is not a valid enum value of type BinaryType.`). `send(data)`
sends a `Blob`, `ArrayBuffer`, typed array or `DataView` as binary and
anything else as text, and throws `InvalidStateError` unless the channel is
open. A Blob's bytes are sent at once, so messages go in the order they were
sent; Chromium reads a sent Blob first and may send text given after it
before it. `bufferedAmount` counts what `send` was given this turn at once
(its bytes, a text's UTF-8), as W3C WebRTC §6.2 says; from the next task it
is the `DataChannel`'s own count, which Ljós's driver updates as it sends, so
when it drains is Ljós's. Once the channel is closed it keeps the count it
had, what was never sent.
`close()` closes it. Events: `open` (`opened()`), `message` (a
`MessageEvent` whose `data` is the text or the bytes), `bufferedamountlow`,
`error` (an `RTCErrorEvent` whose `error` is an `RTCError` with
`errorDetail` `"data-channel-failure"`), `closing` and `close`, each also as
an `on…` property.

**RTCSessionDescription, RTCIceCandidate.** Constructors taking an init,
with `toJSON()`. A candidate's `foundation`, `component`, `priority`,
`address`, `protocol`, `port`, `type`, `tcpType`, `relatedAddress` and
`relatedPort` are parsed from its `candidate` line (RFC 8839 §5.1), null
where the line has none; `new RTCIceCandidate({})` throws `TypeError`, as
both `sdpMid` and `sdpMLineIndex` are null.

**Media.** `Ljos.WebRtc`'s `MediaTrack`, `RtpTransceiver`, `RtpSender`
and `RtpReceiver` carry a connection's media; `RTCRtpTransceiver`,
`RTCRtpSender`, `RTCRtpReceiver` and `RTCTrackEvent` are runtime globals.
`tests/corpus/83-peerconnection-pc1` is the WebRTC samples' call between
two connections in one page; `crates/eldur_js/tests/qml_runtime.rs`
checks the members below against what Chromium logged for the same
script, line for line.

| W3C member | `Ljos.WebRtc` |
|---|---|
| `addTrack(track, ...streams)` | `addTrack(mediaTrack, streamIds)`; the argument and closed-connection errors are Chromium's, and a track already sent is an `InvalidAccessError` |
| `addTransceiver(trackOrKind, {direction, streams})` | `addTransceiver(mediaTrack or kind, {direction, streams: ids})`; an invalid direction or kind is Chromium's `TypeError` |
| `getTransceivers()`, `getSenders()`, `getReceivers()` | the methods of the same names; the same Ljós object is always the same wrapper, so `===` holds between calls and with an event's members; after `close()` they keep what they listed |
| `createOffer({offerToReceiveAudio, offerToReceiveVideo})` | done here, as Chromium does: `false` or 0 turns a `sendrecv` transceiver of that kind `sendonly` and a `recvonly` one `inactive`; `true` or 1 adds a `recvonly` transceiver when none receives that kind; more than 1 rejects with `InvalidAccessError` |
| `ontrack`, `track` | `track(receiver, track, transceiver, streams)`: an `RTCTrackEvent` whose `streams` are this connection's `MediaStream`s of those ids, one per id for the connection's life, holding the received tracks |
| `RTCRtpTransceiver` `mid`, `direction`, `currentDirection`, `sender`, `receiver`, `stop()` | the properties and `stop()`; a closed connection's transceivers read `stopped` and a null `mid`. Setting `direction` checks as Chromium does: an invalid value is ignored with its warning, `stopped` is a `TypeError`, a stopping transceiver or closed connection an `InvalidStateError` |
| `RTCRtpSender.track`, `RTCRtpReceiver.track` | the page's track, or the received `MediaStreamTrack` made for the receiver's `MediaTrack` (its `id` is Ljós's `trackId`, its `label` `remote video`/`remote audio`) |
| `RTCRtpSender.getCapabilities(kind)`, `RTCRtpReceiver.getCapabilities(kind)` | Ljós's codecs: `audio/opus` 48000 Hz, 2 channels, and `video/H264` 90000 Hz, with their `sdpFmtpLine`s; another kind is null |

A received track is `muted` until media comes, and fires `unmute` and
`mute` as Ljós's `muted` changes; it ends (`readyState` `ended`, an `ended`
event) when its transceiver is stopped or the connection is closed. A
page's track is sent as a `MediaTrack`, made the first time it is added,
whose `trackId` becomes the track's `id`. A camera's video track sends the
camera (`MediaTrack.camera`), and its `enabled` follows the track's. Any
other track, a microphone's among them, is sent as a `MediaTrack` with no
media, which the other end receives as a track that stays muted, and says
once `eldur: Ljos.WebRtc cannot send a microphone yet: …` (or, for another
video track, `eldur: Ljos.WebRtc sends only a camera's video: …`). A
disabled camera track sends nothing, where Chromium sends black frames.

Not supported yet: `removeTrack`, `RTCRtpTransceiver.setCodecPreferences`,
`RTCRtpSender.setStreams` and `getParameters` throw `NotSupportedError`;
`replaceTrack`, `setParameters` and every `getStats()` reject with it
(`NotSupportedError` "RTCPeerConnection.removeTrack is not supported by
Ljos.WebRtc yet", and so on). A sender's and receiver's `transport`,
`rtcpTransport` and `dtmf` are null, and a receiver's contributing and
synchronization sources are empty. Received audio is not played: a media
element given a stream with received audio says once `eldur: Ljos.WebRtc
does not play a received audio track yet: …`. A stopped transceiver's
sender and receiver leave `getSenders()` and `getReceivers()` at once,
where Chromium keeps them until the next negotiation. A received stream
fires no `addtrack` or `removetrack`, and a video track it gets after it
was set as an element's `srcObject` is not shown until `srcObject` is set
again. Ljós has no `AudioInput`, so a `getUserMedia` that asks for audio
rejects with `NotReadableError` there (§15): pc1 asks for both, so in Ljós
it gets no stream; a page that asks for video alone gets the camera.
Two differences are Ljós's own (hal-c2/ljos-ui#1047): a transceiver added
by kind arrives with a stream of Ljós's making, where Chromium gives the
page's stream ids, or none; and the answering connection turns
`connecting` while it applies the offer, where Chromium waits until both
descriptions are applied.
`iceServers` are handed to
Ljós, which gathers host candidates only, so STUN and TURN servers are not
used and two peers connect only on a network they share. Certificates
(`generateCertificate`, `certificates`), `restartIce()`, `peerIdentity`,
DTMF and `RTCDataChannel` transfer are absent.

## 17. Files and object URLs

`Blob`, `File`, `FileReader`, `ProgressEvent` and `URL` are runtime globals,
bare and as `window.` members; `URL` is the engine's own with the object URL
methods added. What they do was compared with Chromium 158 (Playwright's) by
`crates/eldur_js/tests/qml_runtime.rs` and `crates/eldur_convert/tests/object_urls_e2e.rs`, each case's expected lines captured
from Chromium running the same script.

**Blob.** `new Blob(parts, {type, endings})` takes strings (as UTF-8, a lone
surrogate as U+FFFD; `endings: "native"` makes their line breaks `\n`),
`ArrayBuffer`s, typed arrays, `DataView`s and Blobs, copying their bytes as
they are then. `type` is lower-cased, and empty if it has a character outside
U+0020–U+007E. `size`; `slice(start, end, contentType)` with negative
positions from the end, rounded as WebIDL's `[Clamp] long long` rounds;
`text()` (UTF-8, a byte order mark sniffed as Chromium does), `arrayBuffer()`
and `bytes()` settle in a task. A bad `parts` or `endings` throws Chromium's
`TypeError`. `stream()` is absent: the runtime has no `ReadableStream`.

**File.** `new File(bits, name, {type, lastModified, endings})`, a Blob with
`name`, `lastModified` (now, by default) and an empty `webkitRelativePath`.

**FileReader.** `readAsArrayBuffer`, `readAsText(blob, encoding)`,
`readAsDataURL` (`data:<type or application/octet-stream>;base64,…`),
`readAsBinaryString` and `abort()`; `readyState` (`EMPTY`, `LOADING`,
`DONE`), `result` and `error`. As in Chromium, `loadstart` is fired in a task,
then `progress`, `load` and `loadend` in a task each, queued after what
`loadstart`'s listeners queued; each is a `ProgressEvent` with
`lengthComputable`, `loaded` and `total`. An `on…` handler runs in its place
among the listeners, where it was first set. A read while one is in progress
throws `InvalidStateError`; `abort()` during a read fires `abort` and
`loadend` at once and ends the read's tasks; a read begun in a `load`
listener ends the `loadend` of the one before. `readAsText` decodes UTF-8,
UTF-16LE/BE and windows-1252 by any of their labels (Encoding §4.2), a byte
order mark winning over the label; another label reads as UTF-8 and says so
once.

**Object URLs.** `URL.createObjectURL(blob)` is
`blob:<location.origin>/<uuid>` (`blob:null/…` for a page from a file), kept
until `URL.revokeObjectURL` or until the page that made it goes. Another
page reaches it while that page is alive, covered or not; once it has gone
the URL names nothing and its bytes are let go, as the page's root is destroyed, whether or not the page left up runs anything after. Where it can be used:

| Use | In Eldur |
|---|---|
| `fetch(url)` | the Blob's bytes, status 200, `content-type` its type and `content-length` its size, in a task; a revoked URL rejects with `TypeError: Failed to fetch` |
| `<img src>`, `img.src` | QML's Image knows no `blob:` scheme, so it is shown from a `data:` URL of the Blob's bytes, while `src` and `getAttribute("src")` keep the object URL. A write of a literal URL that is no object URL is still the `source` of an `Image` target. A page's `<img>` is an Image inside the item that keeps its CSS size, and a script's `src`, whatever URL it is, reaches that Image through the runtime. A rounded, scaled-down or placed `<img>` is drawn by an `EldurBackgroundLayer` instead, which the converter marks `eldurDrawsImage` on a page with scripts: a script's `src` replaces that layer's `source`, not drawn over it. An `<img>` converted with no `src` (a file preview's) is a box with nothing to draw with: its first `src` gives it an Image filling it, drawn with the `<img>`'s `object-fit`, which the converter names as the Image's fill mode in `property string eldurImageFit` when it is not `fill` (`PreserveAspectFit`, `PreserveAspectCrop` or `Pad`), or as `ScaleDown`, which has no fill mode: the runtime binds the Image's `fillMode` to `PreserveAspectFit` while the source overflows the box and `Pad` otherwise, the smaller of `contain` and `none` (CSS Images 3 §5.5), so a 20×10 source is drawn 20×10 in a 100×100 box and 10×5 in a 10×9 one. A box nothing sized takes the image's natural size. A box sized on one axis takes the other from the image's ratio. A script sizes an auto axis with an inline `width` or `height`, or with the attribute (`img.width`, `setAttribute("width", …)`, parsed as HTML's dimension values: `" 12.5px"` is 12.5, `"junk"` no size, 0 a size), which is a presentational hint: an inline `auto`, `initial`, `unset` or `revert` overrides it, and `revert-layer` goes back to it, as in Chromium; a value is read without its `!important`. An inline `inherit` takes the length the parent's `style` declares (120×60 for a 20×10 image in a `<div style="width:120px">`, as in Chromium), and is `auto` when the parent declares none; without a run-time cascade a width a stylesheet gives the parent is not known, and is taken as none (Known gap). The axes are picked again whenever the inline size or the attribute changes: an inline size cleared gives its axis back to the attribute under it, or else to the image, as does a removed attribute (`style.width = "30px"` then `""`: 30×20, then 3×2). A percentage attribute is taken as no size, not as a share of the containing block (Known gap). Until then it is 0×0 on an axis CSS leaves auto, as in Chromium, not the line's width. On a page with scripts the converter names the auto axes in `property string eldurAutoAxes` (`"width"`, `"height"`, `"width height"` or `""`), which a relative CSS width (written 0 wide, its width bound to the container) needs; in a box without it, such as a created `<img>`, an implicit size of 0 marks an axis auto. Its padding and border stay around the image, which fills the content box inside them: the converter names them in `property var eldurImageInsets` (`[top, right, bottom, left]`, written only when one is not 0), and the auto axes take the image's size plus them (`padding:5px` and a 3×2 image: 13×12, as in Chromium). Text a script writes into an `<img>` (`textContent`, `innerText`) goes through the runtime, which keeps it for reads and draws none of it; its `childNodes` do not hold it as Chromium's do (Known gap) |
| `<a href>` followed | nothing can open it: says once `cannot open a blob: URL`, rather than handing it to the desktop; `download` is kept as an attribute only. The runtime follows a link a script made on Enter, in a page whose scripts hear input; a press follows only what the converter emitted for the markup's own `href`, and a script's `click()` follows no link |
| `<video src>`, `<audio src>` | QtMultimedia has no source for one: says so once, and the player reports its error |

**File inputs.** `<input type=file>` is a `Button`, drawn as its
`::file-selector-button`, beside the names chosen, that opens a `FileDialog`
(QtQuick.Dialogs): `multiple` makes it `OpenFiles`, and `accept`'s extensions
are its name filters, with every file offered besides. A MIME type in `accept`
(`image/*`) cannot be a filter, so the converter says so and the dialog offers
every file for it. A press, or a script's `click()`, that no listener prevents
opens the dialog: on a page with scripts the runtime dispatches the click
first and opens the dialog only when no listener cancelled it, the input's or
one further up; on a page without scripts nothing can cancel it, and the
press opens the dialog itself. The files chosen are read whole, through Qt's
`XMLHttpRequest`, into `File`s whose `type` comes from their extension and
`lastModified` from a `FolderListModel`, to the millisecond. Then, as in
Chromium, `files` is a `FileList` of them, `value` is `C:\fakepath\` and the
first name, and `input` (composed) and `change` follow. A form reset that
its `reset` listeners do not prevent empties `files`, the `FileList` a
script kept included, and the names shown, without an event. That is
`form.reset()`, a reset button on a page that dispatches the reset to
listeners, or a reset button's generated handler calling
`Eldur.resetFiles(<input id>)`, which the converter writes on a page with
scripts. A page without scripts has no `FileList` to keep, and its handler
writes `eldurChosen = []`. `value = ""`
clears them, and any other value throws `InvalidStateError`. A choice still
being read when the input is cleared, by either, is dropped: it neither
restores files nor fires `input` and `change`. A `required` input with
files chosen is valid, and `new FormData(form)` holds the chosen `File`s
under the input's name, or one empty `File` (no name, type
`application/octet-stream`) when none is chosen, as Chromium has it. Qt reads a local file only when
`QML_XHR_ALLOW_FILE_READ=1` is set: without it the page is told once how to
allow it, and `mise run dev` sets it. The input's `eldurChoose(urls)`, which
the dialog's `onAccepted` calls, is the hook a headless test chooses files
with. Not yet: the `cancel` event, types from shared-mime-info, and
reading a file in parts.

**FormData.** `append` and `set` keep a Blob as a `File`, named `"blob"`, the
File's own name or the name given; other values are strings. A `FormData`
body is not encoded as `multipart/form-data` by `fetch`.

Not supported: `Response`, `Request` and `Headers` constructors (a `fetch`
response is a plain object), `Blob.stream()`, a link's
download of an object URL, media from an object URL, and encodings other than
UTF-8, UTF-16 and windows-1252.
