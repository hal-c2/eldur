# Page scripts in a worker (ljos)

Status: stage 1 in progress. Built: the page realm module, the
rewriter's realm mode, the port, the realm's own promises, microtask, timer
and animation-frame queues and helpers, its listener lists and event
dispatch, traversal filters, the observers, fetch's completions, custom
elements, and handler attributes by name (§ Stage 1: what is built). Not
built yet: the membrane's handles and copies, and the move into the realm
of the few algorithms left that call page code (§ Host→page call sites
lists each, with what it becomes and whether it moved).

## Why

ljos stops any script dispatch on the UI thread after 100 ms (release; 8x
that in a debug build). That limit is deliberate: the UI must never block.
Eldur's own work (restyle, layout, the end-of-turn settle) is sliced to fit
it. The page's own scripts cannot be:

- A framework's start-up, or a long loop, runs as long as it runs. A script
  that is cut off is lost: an interrupt cannot be caught.
- Making page code resumable on the UI thread (yielding at loop back-edges)
  is incomplete. Code cannot yield across a native frame: a callback of
  `forEach`, `sort` or a NodeFilter, an accessor, or one long built-in call.

So in ljos the page's scripts run in a `WorkerScript` worker, which has no
deadline (`ljos_worker::WorkerLimits::deadline` is `None`). The UI thread
only applies what they do and answers what they read.

## What ljos's worker gives (measured)

Measured with ljos at `df5e1f66f` (the #990 stack: #1011, #1012, #1020),
release build, headless, using a probe of one QML file and one worker module:

| Probe | Result |
|---|---|
| A message to the worker and its answer back | 0.04 ms per round trip (200 in sequence) |
| One answer carrying 20 000 small records | 18 ms from send to receipt |
| 2 000 answers of 10 records each | 36 ms for all of them |
| The worker spins for 2 s | the UI's 16 ms Timer ticked 124 times; longest gap 16 ms |

The worker has promise jobs but no timers, and an `.mjs` source can import
other modules.

## The split

**The page realm** runs in the worker. It holds:

- the page's rewritten code, and `window` and `document`, whose nodes are
  handles to the host's nodes;
- every algorithm that calls page code, because the host can never call into
  the worker and wait:
  - event dispatch: listener lists, the path, `handleEvent`, `on*` handlers;
  - NodeIterator and TreeWalker filters;
  - MutationObserver delivery;
  - the timer, animation-frame and microtask queues.

**The document host** runs on the UI thread. It is the runtime as it is now:

- QML items, the cascade, layout, painting, form controls, focus and
  scrolling;
- it carries out DOM operations named by handle, and answers reads;
- it reports native events (input, load, a finished animation) to the realm,
  and carries out default actions when the realm's dispatch says to.

**The transport** sits between the two:

- **In one thread** (qml6, qmltestrunner, Qt): the realm calls the host
  directly. This is the transport for Qt, where `WorkerScript` cannot wait for
  an answer. It is also how every existing test exercises the split.
- **In a worker** (ljos): writes whose result the script does not use are
  batched into messages; a read is a request the worker waits on. The host
  applies a batch in slices, like the settle. A request is answered only
  after every write sent before it.

The rewriter turns static resolution off (`docs/spec/dom-api.md` §1): page
code never names a QML item, and every DOM access goes through the realm.
This is the only mode: the in-thread transport runs the same page.js the
worker will.

## Stage 1: what is built

**The realm module.** `eldur_realm.js` is what page.js imports as `Eldur`.
It imports the runtime as `Host` and forwards each name page.js uses to it,
by string (`_host("document")`): the converter shakes the runtime against
the names page.js and the realm write, and a forward by string keeps a name
page.js does not use from holding the runtime's code. The test hooks
(`Eldur._itemsVisited` and the other counters) are accessors that read the
host each time.

**The rewriter's realm mode.** On a page with scripts:

- Every query is live (`Analysis::send_all_queries_to_runtime`): a literal
  `getElementById('p')` is `Eldur.document.getElementById('p')`, never `p`.
- Every listener hears through the runtime's dispatch
  (`Analysis::dispatch_by_path`): Main.qml wires no `onClicked` to a page
  function for an `addEventListener`.
- `this` in a handler attribute (`onclick="this.textContent = 2"`) is the node
  the dispatch calls the handler with (`DomResolver::names_items` is false),
  not the element's item.
- What elements carry for the runtime still follows what scripts do with
  them. A lookup by id needs only the element's `objectName`; a selector is
  matched by the runtime over every element, which then needs its tag and
  classes (`runtime_dom`); a script that walks the tree or moves an element
  needs every out-of-flow box's slot. A page whose script only looks
  elements up by id pays for nothing more.

The runtime gained what pages in this mode reach that the converter used to
answer: CSS Syntax declaration parsing for a `style` attribute it reads
(`_parseDecls`, as eldur_css's `declarations`), focus by `tabindex` through
its input layer (installed at init when an element has one, and when a
script sets one), and the Tab/Backtab focus reason, which a button's
`:focus-visible` (`visualFocus`) follows.

### The port

The realm and the host talk through one narrow interface, so that stage 2
swaps only what carries it:

- **Messages, host to realm.** `_portPost(message)` hands the realm a plain
  object with a `kind`. In one thread the realm handles it before
  `_portPost` returns; in a worker it will handle it when it comes. Only an
  `event` and an `upgrade` have an answer (below). Built: `microtasks`
  (a checkpoint: the realm drains its queue), `timer` (a turn of the event
  loop: the realm runs the first timer due), `frame` (with its
  `timestamp`: the realm runs the frame callbacks queued before it),
  `event` and `nodeEvent` (a dispatch, below), `forget` (a listener record
  the host lets go of: the realm detaches its listeners' abort signals),
  `mutations` (records the host queued for observers) and `mutationsTaken`
  (records a failed operation takes back), `observed` (resize or
  intersection entries for one observer), `response` (a request's status,
  headers as text and body, or that it failed), `removing` (a node about to
  leave a document an iterator walks), `upgrade` (run a custom element's
  constructor; the answer is whether it made the element), `reaction` (a
  custom element's lifecycle callback), `handlerAttributes` (Main.qml's
  handler attributes: the number of the table page.js handed and each
  function's name), `attribute` (an `on…` attribute a script set: its
  text) and `reset` (a new page: the last
  page's jobs, timers, frame callbacks, observer records, requests and
  custom element definitions are dropped).
- **Answers.** An `event` and an `upgrade` have an answer, `_portPost`'s
  return value in one thread (§ Events).
- **Calls, realm to host.** Everything else page code does is a call on
  `Host` that returns its answer: the forwarded names now, requests in a
  worker later.
- **Pages by number.** One engine holds every page shown, a covered page
  under the one on top, and one realm serves them all in one thread. The
  realm names a page by the number `Host.portPage()` gives (0: no page in
  particular), never by its root item, which a realm in a worker cannot
  hold. A job keeps the number of the page that queued it, and runs between
  `Host.portEnter(page)` and `Host.portLeave()`, the two halves of the
  host's `_asPage`, so a covered page's job runs in its own document and a
  gone page's job not at all.
- **Connecting.** The realm module, at load, calls
  `Host.portConnect(receive, intrinsics)`: its message handler, and what
  the host's own page code still needs of it (below).

**Microtasks and promises are the realm's.** `Promise` (with `finally`,
`allSettled`, `any`), the microtask queue, `queueMicrotask` and the async
function driver (`asyncRun`) are the realm's own, moved whole, with the
order browsers give (`Promise.then` jobs, `queueMicrotask` and `await`
interleave in queue order; checked against Chromium). The host keeps its
checkpoints, the places a browser performs one (after each listener, timer,
frame callback), and each is now a `microtasks` message (`_microCheckpoint`).

Decided: the host still makes the promises of the host objects page code
holds (the clipboard's, an animation's `ready`/`finished`) with the
realm's `Promise`, handed at connect. A second `Promise` in the host would
make `instanceof Promise` false across the two and run its jobs out of
order with the page's. They go with the membrane, when those objects are
realm shells. MutationObserver delivery, fetch and `whenDefined` no longer
need it: they moved (§ Observers, fetch and custom elements), and with
them the queue and cause calls the realm handed (`enqueue`, `cause`,
`setCause`). `window.Promise`, `window.queueMicrotask` and `window.structuredClone`
are set from the same hand-over, so `window.Promise === Promise`.

**The host-free helpers are the realm's.** `sort`, `objectRest`,
`structuredClone`, `consoleTable`, `queueListener`/`fireListeners`,
`setOnload` (with `getOnload`, `deleteOnload`, `onloadRef`),
`importModule`/`importEager`/`dynamicImport` and `reportError` moved whole.
What they still need of the host they call by name: `queueListener` reads
listener options and makes its event with the host's `event`, `reportError`
reports through the host's `_ceReport` (the window's `error` event, which
is dispatch), and `importModule` waits on the host's `setTimeout`. Each of
those goes when its row moves.

**Timers and frame callbacks are the realm's queues.** `setTimeout`,
`setInterval`, their clears, `requestAnimationFrame` and
`cancelAnimationFrame` keep their queues in the realm; the host keeps the
clock. The realm says when it next needs waking: `Host.timerWake(due)` (the
first due time, a `Date.now()`, or -1 for none), `Host.timerTurn()` (another
timer is due now: a turn of its own) and `Host.frameWanted(wanted)`. The
host's one QML Timer and its FrameAnimation then post `timer` and `frame`.
The frame keeps its order: the frame's scroll events, then the `frame`
message, then the observers' step. Decided: the host keeps the clock, not
the realm, because ljos's worker has no timers yet (§ What ljos needs to
add, 2) and a Qt `Timer` needs an item to live under; when the worker has
timers, the realm can keep its own and the two calls go. A timer keeps the
number of the page that set it; one whose page has gone (`Host.portLive`)
is not run and an interval of it is not put back. The host's own task that
runs page code, a frame's scripts (`_frameLoad`), is queued with the page's
timers through the realm's `setTimeout` (handed at connect), so it keeps its
place among them as before.

### Events

**Listener lists and dispatch are the realm's.** `addEventListener`
(`Eldur.listen`, `listenBound`), `removeEventListener` (`unlisten`), the
`on…` handlers (`setOn`, `setOnBound`, and the place a handler keeps among
the listeners), the options (read once each, in the order `capture`, `once`,
`passive`, `signal`), `once`, `passive` and `signal`, and the loop that calls
the listeners with `this` the current target, are the realm's. The realm
keys its lists by the host's record of the node, which
`Host.listenerHome(item, type)` gives with the node (`document` and `window`
have a record per page, as before); with the membrane that record becomes
the node's handle. Until then the realm keeps a node's lists on that record
(`realmEvents`), a name only the realm uses: Qt's `WeakMap` crashes in a
lookup once a key has been collected (two e2e tests crashed in
`QV4::Value::sameValueZero` with the lists in one), and a `Map` would keep
every node that ever had a listener. The listeners of nodes that are never drawn (a document
a script made, `_jDispatch`) are the realm's too, with their `handleEvent`.

The host keeps what is not page code:

- **Making the event.** Its type, target, `isTrusted`, `cancelable`, the
  tap that becomes a click (`_beginTap`), and the path, fixed when the
  dispatch starts (`_eventPath`): the host reads the tree. It posts an
  `event` message with the event, the path's targets and records, which of
  them hear only while their page is still the document (`document`,
  `window`, a page root's `resize` and `scroll`: the realm asks
  `Host.eventHeard` before each of their listeners, as a listener can make
  another page), Chromium's passive default for each (a wheel or touch
  listener on `window`, `document`, the root or `body`), and whether a
  native event is being dispatched (then the realm runs its microtasks after
  each listener, as before).
- **Default actions.** The realm answers whether the event was not
  cancelled. The host then runs the defaults the event carries
  (`_afterDispatch`: a summary's toggle), and the caller that dispatched it
  does its own (`fire` returns false to the QML handler that asked, which
  then neither submits, follows the link nor takes the key).
- **What listens.** The host needs to know which nodes listen for what: to
  connect a node's signals (and again after a restyle gives it another
  item), to keep a press from scrolling what a page listens on, and to know
  whether a wheel waits for its listeners. The realm tells it after each
  change, with `Host.listenersHeard(record, key, counts)` (how many listen,
  and how many of them said `passive` true or false); the host keeps only
  those counts. `Host.listenerAdded` and `Host.listenerConnect` connect a
  node's signals as `listen` did.

Decided: an event's answer is the one thing the host takes back from a
message. Qt asks during its own signal handler whether a key is accepted or
a press is taken, and `dispatchEvent` returns whether the event was
cancelled, so in one thread the answer is `_portPost`'s return value. In a
worker the host cannot wait for it: there the default actions move to when
the answer comes, and a key is accepted or not by what the page said for the
previous one. That is stage 2's to build.

Decided: the host's own objects that page code calls (a node wrapper's
`addEventListener` and `on…` property, an `EventTarget`, a never-drawn
node) still reach the realm through what it hands at connect (`events`). They go with the
membrane, when page code holds realm objects whose methods are the realm's.

Decided: no host function is a listener. A `<details>` summary's toggle was
one, on the summary, and a host function cannot go to a worker. It is now
the summary's activation behaviour (HTML §4.11.1), as Chromium runs it: the
host finds the click's activation target in the path before it posts the
event (`_detailsActivate`) and queues the toggle in `_afterDispatch`. A
listener under the summary that stops the click's propagation no longer
stops the toggle (Chromium toggles; only `preventDefault` keeps it), and the
summary is focused before the page's listeners run, not at its own place in
the path. A summary hears its click as a listener's node does
(`_hasListeners`), so its signal stays connected. Test:
`a_summary_toggles_by_its_activation_behaviour_not_a_listener`
(`details_flow_e2e`). A host without a realm (a test that loads only the
runtime) then needs none: everything that reaches `events` is page code.

A test checks that the realm needs nothing else: it runs page code against
a host that is only the port (`qml6_realm_helpers_run_against_a_host_that_is_only_the_port`,
and `qml6_realm_timers_and_frames_run_when_the_host_wakes_them` with the
clock's calls added, and `qml6_realm_dispatches_events_the_host_makes` with
the event calls).

### Traversal, observers, fetch and custom elements

**NodeIterator and TreeWalker are the realm's** (DOM §6), as their filters
are page code: the walk, the filter's call (`this` undefined for a
function, as Chromium gives; the object for `acceptNode`), the "already
running" `InvalidStateError` and an iterator's reference and pointer. The
walk reads the tree through the node objects page code holds
(`firstChild`, `nextSibling`, `parentNode`). The one thing the realm needs
from the host is to hear when a node is about to leave a document an
iterator walks (DOM's pre-removing steps): `Host.traversalWatch(doc)`
marks the document, and the host's removal posts `removing`. Decided: the
realm keeps a document's iterators on the document (`_realmIterators`),
not in a `WeakMap`, for the reason listeners are kept on their record.
Test: `traversal_filters` (`dom_api_e2e`).

**Observers are the realm's objects.** `MutationObserver`,
`ResizeObserver` and `IntersectionObserver` are realm constructors: the
object, its pending records and the callback call (`this` and the second
argument the observer). For MutationObserver the host keeps the
registrations, as it reads the tree and makes the records; it posts
`mutations` and the realm queues the one notify microtask, with the
mutation's cause and the 1000-round guard. `observe` checks its target
(`Host.mutationTarget`) before it reads its options, as WebIDL converts
arguments in order. For resize and intersection the host keeps a machine
per observer (`resizeObserverMake`, `intersectionObserverMake`) that holds
the targets and measures each frame, and posts `observed` with the
entries. Decided: the measuring machines stay in the host, as only the
host can measure; the realm object forwards `observe`, `unobserve`,
`disconnect` and `takeRecords` to its machine. Decided: the host delivers
an intersection observer's queue by the machine's own `takeRecords`, not
the page's, so a page that replaces `takeRecords` on its observer does not
change what its callback gets. Test: `observer_objects` (`observers_e2e`).

**fetch is the realm's.** The realm turns the request's URL, method and
headers into strings, keeps the promise, and asks
`Host.fetchStart(id, method, url, headers, body)`; the host's request posts
`response`, with the headers as `getAllResponseHeaders` text, which the
realm parses (`headers.get` joins repeated names with ", "), and the body
as its bytes and its UTF-8 text, so `text()`, `json()`, `arrayBuffer()`,
`bytes()` and `blob()` settle at once. A Blob body stays a Blob (the host
sends its bytes and, with no `Content-Type` asked for, its type); a `blob:`
URL is answered by the host from its Blob store, in a task. `blob()` makes
the host's Blob (`Host._blobMake`), as Blobs are still the host's. A
request of a page that has gone settles nothing.

**Custom elements are the realm's.** The registry (`define`, `get`,
`getName`, `whenDefined`, `upgrade`), `HTMLElement` and the constructors
are the realm's: `define` checks the definition, reads
`observedAttributes` and makes them strings, and tells the host only the
name and those strings (`Host.ceDefine`); `new X()` asks the host for the
element (`Host.ceMake`). The host keeps what needs the tree: it finds the
elements to upgrade (at `define`, as the parser and `createElement` make
them, `customElements.upgrade` through `Host.ceUpgradeTree`) and keeps
each element's reaction queue in the order DOM's [CEReactions] give, then
posts `upgrade` (the constructor runs in the realm; the answer says
whether it made the element) and `reaction` (a lifecycle callback). Tests:
`qml6_realm_runs_custom_element_constructors_and_reactions` (a host that
is only the port) and `registry` (`custom_elements_e2e`).

### Handler attributes by name

Main.qml no longer hands the realm a function. page.js hands the realm a
table of its handler attributes' functions as it loads
(`var __eldur_handlers = Eldur.handlerTable({…})`) and gets back a number;
Main.qml's root `Component.onCompleted`, after `Eldur.init`, passes that
number and each attribute's item, type, function name and whether QML
delivers the event itself (`Eldur.handlerAttributes`, one `handlerAttributes`
message). The realm sets each as `setOn` or `setOnBound` did.

Decided: the table is handed at load and looked up when Main.qml sets the
attributes, not when an event first reaches a handler. Main.qml used to set
`Page.fn`, a hoisted function, before any script ran; the table exists by
then too, so a page sees the same handler at the same place among the
listeners, and a name page.js lacks is an error at once, not a click that
does nothing.

Decided: tables are found by number, and each is used once. A frame's page
can be made while its parent is, so another page.js can hand its table
between a page's own and its Main.qml's `handlerAttributes`; the last table
handed would then be the frame's. A used table is dropped, so the realm
keeps no page's functions after its creation. `reset` does not clear the
tables: the host's init, which posts it, runs between the two.

Decided: an `on…` attribute a script sets (`el.setAttribute("onclick",
"…")`) is named by its text too. page.js compiles each such text it can
see beforehand (`Eldur.handlerSource`, scripts/frames.rs), into the realm's
table now, not the host's; the host posts `attribute` with the text, and
the realm sets the function if it has one.

The converter's static wiring (QML handlers that call `Page.fn`) is used
only when `dispatch_by_path` is off, which no page with a script or a
handler attribute is, so it never names a page function. Tests:
`a_handler_attribute_crosses_by_name_not_as_a_function` (`realm`, Main.qml
names no page function) and `qml6_realm_sets_handler_attributes_by_name`
(`qml_runtime`: tables by number, used once, and attribute text).

### No precomputed handles

No element maps to a handle the converter computed. The realm asks the host
for every element, by query or by walking from one it holds.

- A lookup's answer depends on the tree when it runs. Scripts move, remove
  and rename elements, and the parser adds them as it goes. Static
  resolution answered a lookup only where a flow-insensitive analysis proved
  that no script could change it (`live_queries`). Every such proof the
  analysis gets wrong is a page that silently uses the wrong element. Asking
  the host is right by construction.
- A precomputed handle would make the converter's numbering of elements a
  second contract between page.js and the runtime. Both sides would have to
  agree on it before the host has built the tree.
- What a handle would save is one request: 0.04 ms per round trip in ljos's
  worker (§ What ljos's worker gives). The realm's mirror (stage 3) answers
  repeated lookups without crossing.

The converter's analysis is still used, but only to decide what each element
carries for the runtime, never to answer a lookup.

## The membrane (designed, not built)

Page code holds realm objects, never host objects. Values cross the port by
WorkerScript's message rules, also in one thread, so that stage 2 only swaps
the transport:

- **Primitives** pass as they are.
- **Plain objects and arrays** are copied: a deep copy with a memo for
  cycles. They are copied in one thread too, so that a page that relies on
  sharing fails in qml6 the same way it will fail in ljos.
- **Host objects** (nodes, `document`, `window`, collections,
  `CSSStyleDeclaration`, `Range`, `Selection`, events, observers' records)
  become handles. The same handle always gives the same realm object, through
  a map in each direction, so `===` holds. The host registers in a set the
  proxies it gives out that look like plain objects (a `style`, a
  `dataset`, a collection), so the membrane hands them on as handles and
  does not copy them.
- **Functions never cross.** A function that would cross throws
  `DataCloneError`. This rule cannot be enforced until every row below runs
  page code in the realm.

Where functions still cross, in one thread: page code calls the host's own
objects (a node wrapper's `addEventListener` and `on…` properties, an
`EventTarget`, an animation's `onfinish`/`oncancel`, `FormData` and
`URLSearchParams` `forEach`) with its functions, and those reach the realm
through what it hands at connect (`events`) or run in the host. Each goes
when page code holds realm shells, whose methods are the realm's. Main.qml
hands none: its handler attributes cross by name (§ Handler attributes by
name).

A realm object is a shell that forwards to its host object by handle. A
property the page sets on it (an expando) stays on the shell. A get looks
first at the shell's own properties, then at the realm prototype chain, and
only then forwards. So a page that changes `Node.prototype` (Acid3 does)
sees its own method win over the host's. The realm's intrinsics (`Object`,
`Array`, `Promise`, `Error`) are the realm's own. The helpers that call page
functions (`sort`, `objectRest`, `asyncRun`, `structuredClone`,
`consoleTable`, `queueListener`/`fireListeners`, `setOnload`,
`importModule`/`importEager`, `queueMicrotask`) moved into the realm whole,
since they need no host (§ The port).

## Host→page call sites

Every place the runtime calls page code, as of stage 1. "Becomes" is the
design; "Now" says where it runs today. Until a row is moved, its function
still crosses from the realm to the host and is called there.

| Call site (runtime function) | What it calls | Now | Becomes |
|---|---|---|---|
| `_microDrain` | queued microtasks (`queueMicrotask`, promise reactions) | **realm** (built); the host's checkpoints post `microtasks` | realm's microtask queue, drained at the end of each realm task |
| `Promise` (`schedule`, `takesNoScript`, thenable `then.call`) | `then` handlers, a thenable's `then` | **realm** (built) | realm `Promise`, the realm's own intrinsic |
| `asyncRun` | an async function's generator (`next`/`throw`) | **realm** (built) | realm helper |
| `_timerRunOne` | `setTimeout`/`setInterval` callbacks | **realm** (built), woken by `timer` | realm timer queue. The host's Timer wakes it ("timer" event), or ljos's worker timers once they exist |
| `_ensureRafAnim` (frame) | `requestAnimationFrame` callbacks | **realm** (built), woken by `frame` | realm queue. The host sends "frame" with the timestamp, after the frame's scroll events |
| `_dispatchDynamic` → `_dispatchOnPage`, `fire`, `fireSubmit` | listeners for native events (input, focus, load, scroll, resize, and the rest) | **realm** (built): the host makes the event and its path and posts `event`; the realm answers whether it was cancelled | the host sends the realm an "event" (type, target handle, native data). The realm builds the path and calls listeners. It answers with the default actions not prevented, which the host carries out |
| `_addListener` dispatch (`fn.call(target, ev)`, `handleEvent`) | `addEventListener` listeners, script `dispatchEvent` | **realm** (built), keyed by the host's record of the node | realm listener lists and dispatch, keyed by node handle |
| `_setOnSlot` | `on*` properties and handler attributes | **realm** (built); Main.qml sets handler attributes by name (`handlerAttributes`), and the host names an `on…` attribute a script sets by its text (`attribute`) | realm. Main.qml registers a handler attribute by its function's name, and the realm looks the name up in page.js's table when the event first reaches it; no function crosses |
| `queueListener` / `fireListeners` / `setOnload` | `DOMContentLoaded` and `load` listeners, `window.onload` | **realm** (built) | realm helpers (they need no host) |
| `_jInvoke` (eldur_dom.js) | listeners on nodes with no item (created, not yet drawn) | **realm** (built): `nodeEvent` | realm dispatch, as above |
| `_jFilterNode` (eldur_dom.js) | `NodeIterator`/`TreeWalker` filters (function or `acceptNode`) | **realm** (built): realm traversal; the host posts `removing` | realm traversal over host reads (`firstChild`, `nextSibling`, ...), so the filter runs in the realm |
| `_moNotify` | `MutationObserver` callbacks | **realm** (built): the host posts `mutations` | the host queues records. The realm's observer receives them as copies with node handles and calls back at its microtask checkpoint |
| `_obsStep`, `_ioDeliver` | `ResizeObserver`, `IntersectionObserver` callbacks | **realm** (built): the host measures and posts `observed` | the host measures each frame and sends entries; the realm calls back |
| `_ceCall` / `_ceInvoke` | custom element reactions (`connectedCallback`, `disconnectedCallback`, `attributeChangedCallback`, constructors) | **realm** (built): the host keeps the queues and posts `upgrade` and `reaction` as each operation returns | the host sends a reaction queue with each answer that caused it; the realm runs it before returning to page code |
| `fetch` (`done`, network failure) | promise resolution with the response | **realm** (built): the host posts `response` | the host sends a "response"; the realm settles its promise |
| `_aFire` | animation and transition events, `onfinish` | events: **realm** (dispatch); an animation's `onfinish`/`oncancel`: host, as the animation is a host object holding the page's function until the membrane | an "event" to the realm |
| `_inFlushLaterCovered` | listeners queued while another page covered this one | **realm** (built with dispatch): the queued tasks are the host's, and make events whose listeners run in the realm | realm task queue |
| `_frameLoad` (eldur_dom.js) | a frame's scripts | host | a realm per frame document |
| `sort` | `Array.prototype.sort` comparators | **realm** (built) | realm helper |
| `objectRest` | getters of the source object | **realm** (built) | realm helper |
| `structuredClone` | `toJSON` | **realm** (built) | realm helper |
| `consoleTable` | getters of the data | **realm** (built) | realm helper |
| `importModule`, `importEager`, `dynamicImport` | module bodies | **realm** (built) | realm helper |
| `FormData.forEach`, `URLSearchParams.forEach`, the `Map`/`Set` stand-in `forEach` | callbacks | host | realm: the values are copied, so the iteration runs in the realm |
| `reportError` | an error's `toString` / `stack` getter | **realm** (built); the report itself is the host's `_ceReport` until dispatch moves | realm |
| `matchMedia` `addListener` | (none: a no-op) | — | realm listener, fed "change" by the host |
| Arguments the host turns into strings (`String(v)` in setters) | a page object's `toString`/`valueOf` | host | the realm converts before the value crosses (primitives only cross) |

## What ljos needs to add

1. **A request from a worker that waits for its owner's answer.**
   - The worker's call blocks only the worker. The owner answers in an
     ordinary dispatch, under the usual limit, and never calls back into the
     worker.
   - A request is delivered after every message the worker sent before it.
   - The answer is copied by the message rules. If the owner is gone, the
     call throws.
   - Requests are frequent: Acid3 makes thousands of layout and tree reads.
     Each should cost close to the 0.04 ms round trip, and should be served
     between frames, not after the next one.
2. **Timers in a worker** (`setTimeout`, `setInterval` and their clears), with
   the worker sleeping while idle. Without them the host's Timer has to wake
   the realm by message.

The API's shape is ljos's to choose. Eldur detects it at run time: without
it, scripts run in one thread, as they do now.

## Stages

1. **Split behind the in-thread transport.** No change in behaviour; every
   corpus page and e2e test passes in qml6 and ljos. Event dispatch, filters
   and the queues move into the realm.
2. **The worker transport,** used when ljos provides item 1. The e2e tests
   and Acid1–3 run with page scripts in the worker in ljos.
3. **Speed.** The realm keeps a mirror of the tree and its attributes, so a
   read that needs only the tree does not cross to the host. Apart from the
   parser, only the realm changes the tree's structure, so it can keep the
   mirror exact.
