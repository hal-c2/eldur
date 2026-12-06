# Page scripts in a worker (ljos)

Status: stage 1 built: the page realm module, the rewriter's realm mode,
the port, the realm's own promises, microtask, timer and animation-frame
queues and helpers, its listener lists and event dispatch, traversal
filters, the observers, fetch's completions, custom elements, handler
attributes by name and the membrane (§ Stage 1: what is built, § The
membrane). Stage 2 built: the realm's mirror of the tree (§ Stage 2).
Stage 3, the worker transport, waits for ljos (§ What ljos needs to
add).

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

The realm and the host talk through one narrow interface, so that stage 3
swaps what carries it, with the four changes § Stage 3 lists:

- **Messages, host to realm.** `_portPost(message)` hands the realm a plain
  object with a `kind`. In one thread the realm handles it before
  `_portPost` returns; in a worker it will handle it when it comes.
  `_portPost` returns nothing. Built: `microtasks`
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
  text), `task` (a task of the host's own, a frame's load, queued with the
  page's timers: the realm runs it in its turn with `Host.portTask(id)`),
  `settle` (a promise of the host's that page code holds is settled, below),
  `animation` (an animation finished or was cancelled: the realm calls its
  `onfinish`/`oncancel` and listeners), `frameScripts` (a frame's document
  is ready: the realm runs its scripts against it) and `reset` (a new page: the last
  page's jobs, timers, frame callbacks, observer records, requests and
  custom element definitions are dropped).
- **Answers.** What the realm says back about an `event` (whether it was
  cancelled) or an `upgrade` (whether the constructor made the element) it
  says by calling the host, `Host.eventDone` and `Host.ceUpgraded`, as a
  worker's realm will post it. No caller reads `_portPost`'s return value.
  In one thread the call comes before `_portPost` returns; what a caller
  that needs it at once does in a worker is stage 3's (§ Stage 3).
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
  `Host.portConnect(receive)`: its message handler, the one thing of the
  realm's the host holds.

**Microtasks and promises are the realm's.** `Promise` (with `finally`,
`allSettled`, `any`), the microtask queue, `queueMicrotask` and the async
function driver (`asyncRun`) are the realm's own, moved whole, with the
order browsers give (`Promise.then` jobs, `queueMicrotask` and `await`
interleave in queue order; checked against Chromium). The host keeps its
checkpoints, the places a browser performs one (after each listener, timer,
frame callback), and each is now a `microtasks` message (`_microCheckpoint`).

Decided: a promise of a host object page code holds (the clipboard's, an
animation's `ready` and `finished`) is the host's own record
(`_PortPromise`: a number, a state, a value), never a `Promise`. When it
first crosses (kind `promise`) the realm makes its own `Promise` for it,
and settles it when the host posts `settle`, or at once if the record is
settled already. So `instanceof Promise` holds and its jobs keep the page's
order, and the host needs nothing of the realm's. MutationObserver
delivery, fetch and `whenDefined` moved before (§ Observers, fetch and
custom elements). `window.Promise`, `window.queueMicrotask` and
`window.structuredClone` are the realm window's own names, so
`window.Promise === Promise`.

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

Decided: an event's answer is the one thing the host takes back after a
message. Qt asks during its own signal handler whether a key is accepted or
a press is taken, and `dispatchEvent` returns whether the event was
cancelled. The realm answers by calling `Host.eventDone(event)`, which marks
the host's event and runs its defaults; `_dispatchOnPage` reads the event's
`defaultPrevented` after `_portPost`. In one thread that is safe: the realm
has answered by then, as a message is handled before `_portPost` returns.
In a worker it is not, and the host cannot wait (ljos's rule, § What ljos
needs to add): what stage 3 does instead is in § Stage 3.

Built: what page code calls to listen (a node's, the document's and the
window's `addEventListener`, `removeEventListener` and `on…`, `new
EventTarget()`, a node never drawn) is the realm's, on the prototypes of its
shells (§ The membrane). The host hands nothing at connect.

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
  worker (§ What ljos's worker gives). The realm's mirror (§ Stage 2) answers
  repeated lookups without crossing.

The converter's analysis is still used, but only to decide what each element
carries for the runtime, never to answer a lookup.

## The membrane (built)

Page code holds realm objects, never host objects. Values cross the port by
WorkerScript's message rules, in one thread too, so that a page that relies
on sharing fails in qml6 as it will in a worker:

- **Primitives** pass as they are.
- **Plain objects and arrays** are copied: a deep copy with a memo, so a
  cycle is a cycle in the copy (`_toHostSlow`, `_copyToRealm`). The host
  says which of its values are data (`portDescribe` kind `copy`).
- **Host objects** (nodes, `document`, `window`, a frame's view, events,
  collections, a `style`, a `dataset`, `Range`, `Selection`, an animation,
  `FormData`, `URLSearchParams`) cross as handles and are shells in the
  realm. A realm object the host must hand back as it is (an observer, a
  page's class instance given to `wrap`) crosses as a token (`_ref`), which
  comes back as the object.
- **Functions never cross.** A page function that would cross throws
  `DataCloneError` (`_fnToHost`), as `postMessage` does. Test: `data_clone`
  (`dom_api_e2e`): `history.pushState({ f() {} })` throws it before the
  history changes; a cycle in a state survives; the realm's
  `structuredClone` is the same copy and throws it for a function or a node.

**Shells.** A host object the page reaches is a shell: an object whose
prototype is the realm's interface for it (`Element.prototype`, ...), with
the host object as its handle (`_H`). The host tells the realm what each
value is (`Host.portDescribe`: `node:<interface>`, `view`, `list:…`,
`open:<interface>`, `promise`, `copy`, ...). One shell per host object, so
`===` holds: the shell is kept on the host object under `Host.PORT_SHELL`
(the map from handle to shell; a host Proxy names, by `PORT_HOME`, the
object it keeps it on), and the shell's `_H` is the map back. A host object
that takes no new property is kept in a realm `Map` instead.

A get on a shell finds, in order:

1. the shell's own properties: what the page set on it (an expando);
2. the realm's interface prototypes, which the page can change (Acid3
   puts its own methods on `Node.prototype`; its method wins over the
   host's);
3. the host's, through one Proxy at the end of every chain (`_FWD`): a
   value as it is, a host object as its shell, a host method as the
   realm's one function of that name (`_method`: `a.getAttribute ===
   b.getAttribute`; called on anything that is not a shell it throws
   "Illegal invocation"; called bare, a window's operation is the
   window's, as WebIDL has it, and a frame's view has its own, `_viewMethod`).

**Operations and attributes are on the interface prototypes.** The DOM's
operations and attributes that the host has (`Host.portNames`) are put on
the prototype WebIDL puts them on (`_OPERATIONS`, `_ATTRIBUTES`):
`appendChild` on `Node.prototype`, `getAttribute` on `Element.prototype`,
`createElement` on `Document.prototype`, `appendData` on
`CharacterData.prototype`, `nodeType` and `parentNode` as accessors on
`Node.prototype`. A page that replaces one there replaces it for every
node of that interface and only for those, as Acid3 does with
`Node.prototype.insertBefore`; `a.appendChild === Node.prototype.appendChild`
holds; and a read of one never reaches the Proxy, which is the slowest
step. An operation of an interface a node lacks (a text node's
`getAttribute`, an element's `getElementById`), or one a page deleted from
its prototype, is `undefined` on a node, though the host's node object has
it. HTMLElement's are left to the Proxy: an SVG element has `focus` and
`blur` too. So is `close` on an element: the document's `close` is also
HTMLDialogElement's, an interface the realm does not model. Tests:
`operations` (`dom_api_e2e`), `app_dialogdetails` (`apps_e2e`).

A set of a name the host has (not a method) sets the host's, converted
below; any other is an expando on the shell. A live collection, a `style`,
a `dataset` and an element's attribute map are host Proxies already: their
shells are realm Proxies that read every name from the host when it is
read (`_openShell`). A static `NodeList` or `HTMLCollection` is copied into
a realm array with its interface, `item`, `namedItem` and named entries
(`form.elements.name`).

The interfaces are the realm's: `EventTarget`, `Node`, `Element`, the
character data, `Document`, `DocumentFragment`, `DocumentType`, `Attr`,
`Window`, `NodeList`, `HTMLCollection`, the event constructors, `Animation`,
`FormData` and `URLSearchParams`, with the host's constants. The translator
names them as `Eldur.<name>`, so `x instanceof Element` and a page's
`Element.prototype.foo = ...` are the realm's.

**What runs in the realm.** Every host call of a page function in the table
below now runs in the realm:

- `addEventListener`, `removeEventListener` and the `on…` properties of a
  node, the document and the window, on `EventTarget.prototype` and the
  `on…` accessors of `Element`, `Document` and `Window`, keyed by the host's
  record of the node (§ Events). A name a script computes
  (`window["on" + t] = f`) is heard as one it writes out (test:
  `on_computed`).
- An animation's `onfinish`, `oncancel` and listeners: the realm keeps them
  on its `Animation`; the host posts `animation` when it finishes or is
  cancelled, after `Host.animationHeard` told it the realm is listening
  (test: `animation_handlers`). Its `ready` and `finished` are port
  promises (§ The port).
- `FormData` and `URLSearchParams`: the realm's interfaces over the host's
  objects; `forEach` and the iterators walk a copy of the pairs
  (`Host.pairsOf`), so the callback runs here (test: `form_data`). The
  engines' own `Map` and `Set` are used; no stand-in is left in the host.
- A frame's scripts: the host builds the frame's document and posts
  `frameScripts`; the realm runs them against its view (`Host.frameDocument`).
- A page object's conversion. A value set on a host object is converted in
  the realm as the attribute's type says (WebIDL), which the host's current
  value tells (`_setterValue`): text by `String`, a number by `Number`, a
  boolean true. The translator's text setters (`Eldur.setText`,
  `setInnerHTML`, `setClassName`, `setStyle`, `setTitle`) and the attribute
  methods (`getAttribute`, `setAttribute`, `hasAttribute`,
  `removeAttribute`, `toggleAttribute`) take text, converted here
  (`_asText`). Any other argument with its own `toString`, `valueOf` or
  `Symbol.toPrimitive` is converted here (`_argToHost`). Test:
  `setter_values`.

What stays a known gap: an instance of a page's class, handed to a host
method other than those, crosses as a token, and the host's `String` of it
is `[object Object]`, not its prototype's `toString`. Kept, because a token
keeps identity where the host hands the object back; the host methods
that take text from such objects can join the list above as pages need
them.

**Decided: one Proxy at the end of each chain, not accessors per name.**
Measured, 300 000 reads of a host property through a shell (ms):

| | V4 (qml6) | QuickJS (ljos) |
|---|---|---|
| the host object directly | 9 | 19 |
| a shell, Proxy as its last prototype | 55 | 47 |
| a shell, an accessor per name | 26 | 36 |

The accessors are faster per read by 0.1 µs in V4 and 0.04 µs in QuickJS:
nothing against the host's own work behind each forwarded read, and nothing
against a worker's round trip (40 µs). The Proxy wins on the rest: a read of
the realm's own (its prototypes, an expando) never reaches it and is not
slowed; the host's names need no list, which the host's per-element names
(an element's own properties, a form's named controls, a window's named
elements) and the converter's shaking of the runtime would make wrong; and
one Proxy serves every interface. Acid3's whole cost with the membrane is
measured below (§ A crossing's cost).

**Decided: four V4 faults are worked around.**

- V4's `instanceof` walks each object's stored prototype, and a Proxy's
  is not its target's: past the window's Proxy it never reaches
  `EventTarget.prototype`. `EventTarget[Symbol.hasInstance]` asks
  `isPrototypeOf`, which walks it, for `EventTarget` and every subclass.
- V4 answers a static read (`o.name`, not `o[k]`) of a name
  `Function.prototype` has, on an object whose chain reaches a Proxy, from
  `Function.prototype` without asking the Proxy: an input's `name` read
  "", a select's `length` 0. `_FWD` and `Window.prototype` have an accessor
  for each name of `Function.prototype` and `Object.prototype` that asks
  the Proxy (`_askProxy`).
- V4 takes `__proto__` in an object literal for an own property named
  `__proto__`: a shell made as `{ __proto__: proto, [_H]: v }` had no
  interface, and every dom_api page failed in qml6 while Acid3 still
  scored in ljos. A shell is `Object.setPrototypeOf({ [_H]: v }, proto)`
  (§ A crossing's cost).
- V4's `Object.keys` reads every enumerable property's value, so
  `Object.keys(Node.prototype)` called the attributes' getters on the
  prototype, which throw "Illegal invocation". Where `Object.keys` reads
  values (probed when the realm loads), a getter answers `undefined` on an
  interface prototype; a browser's would throw, and still does in QuickJS.

QuickJS has none of these faults; the work-arounds are correct there too.

**A crossing's cost (measured).** Acid3's test 26 runs its loop 2 642 times
in one turn: each pass creates a text node and an element, inserts and
removes them, and reads about ten nodes and attributes. Against ljos's
100 ms turn cap (deliberate: a turn never blocks the UI) the whole loop
must stay well under it. Release ljos, the converted Acid3, load 20 to 40
on 32 cores; µs per pass as the median of 250-pass laps, and the loop's
whole time:

| | µs/pass | loop |
|---|---|---|
| no membrane (`a9145e2a`) | 12–16 | 48–56 ms |
| the membrane, first cut (`f0593af8`) | Acid3 23/100: the loop was cut at the cap | — |
| operations and attributes on the prototypes | 24–28 | 77–87 ms |
| and the fast paths below | 24–28 | 80–84 ms |

Wall time is noisy at that load, so each change was measured by callgrind
on the same loop in a small page (instructions per pass):

| | Ir/pass |
|---|---|
| no membrane | 269 940 |
| operations on the prototypes | 398 646 |
| fixed-arity methods, interned names (`v1`) | 383 273 |
| and the host describing a created node by its record | 379 394 |

Where the 110 000 instructions a pass go, by ablation pages (one thing
each, the rest equal):

- **Each node created** costs about 13 500 instructions of realm work (the
  method's wrapper, the miss on `_SHELL`, `portDescribe`, the shell and
  the link back) and about 5 700 of QuickJS's cycle collector.
- **The shell↔host link is a cycle** (the host keeps the shell under
  `PORT_SHELL`, the shell keeps the host under `_H`), which only the cycle
  collector frees. Without the link (each read makes a new shell, so `===`
  fails) the collector's share drops by 11 500 a pass, but Acid3's loop
  takes 44–56 µs a pass and is cut at the cap: the shells a pass then makes
  cost more than the cycles. Kept: identity needs the link.
- **Each crossing of an existing node** (a read, an argument) costs about
  2 000 instructions; the host's own work behind it (15 000 for an
  attribute read) is unchanged.
- **`arguments` and rest parameters** cost 0.10–0.14 µs per call in
  QuickJS against 0.008 µs for named parameters (strict mode does not
  help); `f.call` 0.06 µs. The host's methods are called with named
  parameters from a table of their arities (`_ARITY`). `_viaMethod` still
  uses `arguments`: a page's own method must see the arguments it was
  given.
- **Names made at run time** are hashed at each `obj[name]`; `_key`
  interns each name once.
- **A shell's making**, extra µs over `new Node()` (0.16 µs): an object
  literal with `__proto__` 0.10 (not V4: above), `Object.setPrototypeOf` of
  a literal 0.12, `Object.create` with `defineProperty` 0.22,
  `Object.create` with a descriptor map 0.31, a class field through
  `Reflect.construct` 0.21. QuickJS's literal `__proto__` and
  `setPrototypeOf` both copy the shared shape (`js_shape_prepare_update`),
  and are still the cheapest.
- **Suspected, not confirmed**: `WeakMap.set` costs 0.02–0.1 µs, not
  3–6 µs; three `typeof` comparisons 0.03–0.06 µs. Neither is behind the
  cost. `===` between strings has no fast path in QuickJS (only int–int),
  and a host `__lz` record is now described by its tag without reading
  `nodeType` through the drawn prototype's accessors (3 800 instructions a
  pass).

What is left of the cost is the membrane's own: a shell and a cycle per
created node, a lookup per crossing. The loop runs at about twice the time
without a membrane, 80–90 ms of the 100 ms cap. A worker would not run
test 26 in one turn at all (every crossing is a round trip). The
structural answer is the realm's mirror (§ Stage 2): a node a script
creates stays the realm's own until the host needs it.

**ljos asks `a.b` whether it is a QML value type.** ljos compiles
`a.b.c = v` to a write through `__ljos_vt(a, "b")`, which takes `a.b` for a
value type (a `point`, a `font`) when its `__ljos_with` is not `undefined`.
A shell answers what its host object answers, and the host's style answered
every name with `getStyle`, `""` for `__ljos_with`: `el.style.color = v`
threw "not a function" in ljos alone. No CSS property's name starts with
`_`, and a browser's style has no such member, so the style now answers
`undefined` for one (test: `setter_values`, `T style none`). Every other
host object a shell opens (a dataset, a live list, an attribute map) already
answered `undefined` for a name it does not have.

**Static mode crosses at page.js's own functions.** The rewriter without
`dispatch_by_path` (the tests of `eldur_js`; the converter never writes it
for a page with scripts) names QML items in page.js, and Main.qml calls
page.js's binding functions with the host's event. So, in one thread only:

- each binding function starts `event = Eldur.toRealm(event);`, and
  `toRealm` hands a shell back as it is;
- the realm's `listen`, `unlisten`, `listenBound`, `setOn` and `setOnBound`
  take a QML item as its node's shell, as `_viaMethod` does;
- the realm's `wrap` is its own: a shell or a QML item goes to the host's,
  and any other value is the page's and stays as it is (a page object with
  methods, `Eldur.wrap(obj).matches(q)`, would otherwise cross and throw
  `DataCloneError`);
- a host member whose name starts with `_` (a node's `_item`, a test's
  hook) is read as it is: no DOM name starts with `_`.

None of this exists in a worker, where page.js names no item.

The realm's `Node` constants (`ELEMENT_NODE`, `DOCUMENT_POSITION_…`) are its
own, and its `on…` accessors are made from the host's table of event types
(`_ON_EVENT_TYPES`): a host that is only the port has none.

The realm's intrinsics (`Object`, `Array`, `Promise`, `Error`) are its own.
The helpers that call page functions (`sort`, `objectRest`, `asyncRun`,
`structuredClone`, `consoleTable`, `queueListener`/`fireListeners`,
`setOnload`, `importModule`/`importEager`, `queueMicrotask`) are the
realm's, as they need no host (§ The port).

## Host→page call sites

Every place the runtime called page code, and where it runs at the end of
stage 1. Every row is in the realm: no page function crosses to the host,
and one that would throws `DataCloneError` (§ The membrane). "Becomes" was
the design.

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
| `_aFire` | animation and transition events, `onfinish` | **realm** (built): events by dispatch; an animation's `onfinish`/`oncancel` and listeners on the realm's `Animation`, which the host's `animation` message fires | an "event" to the realm |
| `_inFlushLaterCovered` | listeners queued while another page covered this one | **realm** (built with dispatch): the queued tasks are the host's, and make events whose listeners run in the realm | realm task queue |
| `_frameLoad` (eldur_dom.js) | a frame's scripts | **realm** (built): the scripts are page.js's functions, kept in the realm by the frame's URL; the host posts `frameScripts` with the frame's document and view, and they run in the one realm against that view | a realm per frame document. Decided: one realm serves every frame for now, as it serves every page; a frame's own globals are stage 3's, with the worker per document |
| `sort` | `Array.prototype.sort` comparators | **realm** (built) | realm helper |
| `objectRest` | getters of the source object | **realm** (built) | realm helper |
| `structuredClone` | getters of the value | **realm** (built): a structured copy with a memo, `DataCloneError` for a function or a node | realm helper |
| `consoleTable` | getters of the data | **realm** (built) | realm helper |
| `importModule`, `importEager`, `dynamicImport` | module bodies | **realm** (built) | realm helper |
| `FormData.forEach`, `URLSearchParams.forEach`, the `Map`/`Set` stand-in `forEach` | callbacks | **realm** (built): the realm's `FormData` and `URLSearchParams` walk a copy of the pairs (`Host.pairsOf`); `Map` and `Set` are the engines' own | realm: the values are copied, so the iteration runs in the realm |
| `reportError` | an error's `toString` / `stack` getter | **realm** (built); the report itself is the host's `_ceReport` until dispatch moves | realm |
| `matchMedia` `addListener` | (none: a no-op) | — | realm listener, fed "change" by the host |
| Arguments the host turns into strings (`String(v)` in setters) | a page object's `toString`/`valueOf` | **realm** (built): a set by the attribute's type, the text setters and attribute methods by `String`, other arguments by their own conversion (§ The membrane) | the realm converts before the value crosses (primitives only cross) |

## Stage 2: the realm's mirror (built)

The mirror comes before the worker transport: it runs in one thread, in
qml6 and ljos, and stage 3 sends the same batches as messages once ljos has
the request (§ What ljos needs to add). Its reason is the cost the membrane added
(§ The membrane, A crossing's cost): Acid3's test 26 loop went from 48–56 ms
to 80–84 ms, and under load it reaches ljos's 100 ms dispatch cap, where
Acid3 drops from 96 to 23. The cap stays as it is (a turn never blocks the
UI). What the loop spent was crossings: every node it made was a host node
with a shell and a cycle, and every read of one was a crossing.

### What the realm owns

**A node a script makes is the realm's** until something needs it at the
host. `document.createElement` of the drawn document, `createTextNode` and
`createComment` make a realm node: an object with the interface's prototype
(`HTMLElement`, `Text`, `Comment`, as a host node's shell has) and a record
(`_M`) holding what DOM says a node is: its type, its name, its attributes
in order (an element's), its data (a text node's or a comment's), its
parent and its children, and the number the realm made it with. There is no
host node, so no host-side cycle.

The realm makes one only where nothing but the tree can tell it from a host
node, so a native node never behaves differently:

- the drawn document, with no `options` argument, at a name that is valid
  (InvalidCharacterError otherwise, from the host as before);
- an element of a tag whose host element has no behaviour of its own before
  it is drawn: the phrasing and flow tags (`a`, `span`, `div`, `p`, `li`,
  `h1`…`h6`, and so on, `_MIRROR_TAGS`). Not a custom element name (a
  hyphen), nor an element that loads, runs, or has state of its own (`img`,
  `script`, `iframe`, `input`, `select`, `option`, `table` and its parts,
  `template`, `style`, `link`): those are the host's, as before;
- attributes set with `setAttribute` whose name is a plain lower-case name
  that compiles nothing (`_MIRROR_ATTR`: not `on…`, not `style`).

What a name makes, a tag or none, an attribute's name or none, is worked
out once per name (`_mirrorTagOf`, `_mirrorAttrOf`).

**What a realm node answers itself:** `nodeType`, `nodeName`, `tagName`,
`localName`, `id`, `className`, `parentNode`, `parentElement`,
`firstChild`, `lastChild`, `previousSibling`, `nextSibling`,
`hasChildNodes`, `ownerDocument`, `isConnected`, `textContent` (and
`Eldur.getText`, `Eldur.setText`), `data`, `nodeValue`, `length`,
`getAttribute`, `hasAttribute`, `setAttribute`, `removeAttribute`,
`appendChild`, `insertBefore`, `removeChild`, `remove`. `namespaceURI` is
not among them: the host's nodes have none (§ Stage 2's gaps).

**Text an element is given by `textContent` stays its own** (the record's
`x`) until one of its children is read, as the host keeps it: it then
becomes a Text node, which no one could have seen before. An element placed
with its text is made by the host with that text, which costs what the
script's own `textContent` cost; a Text node made for it would be one more
item.

**Anything else materializes it.** Reading the node's handle (`_H`) is
what every other path does before it crosses (a method, an attribute, a
property set, an argument, `instanceof` of a host interface), so the handle
is an accessor on `Node.prototype` that makes the host node then
(`_mirrorHandle`): the held nodes are flushed (below), the node's whole
realm tree is made at the host with its state, and the node keeps the host
node as its own `_H`, and the host node the node as its shell. From then on
it is a host node with a shell. A case the realm does not answer (an
argument that is not a node, a reference child that is not a child, a node
that is an ancestor) is one of these: the host answers it, with its error,
so errors are the host's, the same as before.

**A realm tree holds realm nodes only.** Moving a host node into a realm
node is the host's operation, and the realm node is materialized first. So
a realm node is the ancestor of no host node: removing one moves no
NodeIterator whose pointers are both the host's (`_travRemoving` skips
those iterators, and asks the host nothing for the others).

### Held parents: where the realm puts its nodes among the host's

The plan was to mirror each host node's parent and children per epoch. What
was built is narrower and cheaper: the realm keeps only its own nodes, in
the host's parents they went into, and none of the host's children.

A realm node put into a host element that `Host.portMirrorable` allows (a
drawn element of the page on top whose children are nodes in order, where an
insertion runs no script, loads nothing and changes nothing but the
drawing) is **held**: the parent's record gets a run of realm nodes before
each host child the page inserted before (its anchor, whose record keeps
the run, `b`, and the parent, `bp`), and one after all of them (`k`). The
parent goes on `_dirty`. A parent held again after each flush lists nothing
of the host's, so holding costs the same each pass.

The host's nodes do not move while a parent is held, since any other call
to the host flushes first. A neighbour read (`previousSibling`,
`nextSibling`, `firstChild`, `lastChild`; `_HELD`) is the host's answer,
except where a run stands between: `first.nextSibling` is the run's first
node when the run is before `first`'s next sibling.

Elsewhere the write goes straight to the host (`_mirrorPlace`): the node's
subtree is made and placed in one `portApply` call. That covers a parent
the host does not allow, a comment, a node of another page, and every
write while a MutationObserver observes (**write-through**): its records
are the host's, in the order of the writes, as before. Custom element
reactions stay the host's: no element the realm makes is a custom element
(no hyphenated name, no `options`), so no reaction is held back.

### What the realm keeps of the host's answers

The **seen-cache** (`_seenOf`) keeps, by name and handle, what the host
answered to the reads no held write can change (`_quietGetter`: a node's
type, names, `id`, `className`, data, `length`, `isConnected`, its parent
and neighbours, `firstChild`, `lastChild`) and to `getElementById`. The
quiet methods (`hasChildNodes`, `getAttribute`, `hasAttribute`) do not
flush but ask the host each time. An answer is valid until the host may
have moved a node (`_hostMoved` moves on):

- any other crossing (`_cross`), which also flushes first;
- a call that runs the host's own work (`_hostRuns`: `init`, timers,
  events, custom elements, frames, message ports);
- a page switch (`_inPage`);
- each time the host calls into the realm, and when that returns
  (`_receive`);
- a flush that sends anything (`_mirrorApply`);
- the end of the turn (one `Qt.callLater` per cache).

That is the host's own rule for its parent and children caches
(`_parentSeenFresh`), so the two agree on when a read can be stale. A
lookup by id that a held node could answer (`_mirrorHeldId`) flushes and
asks the host. A write of the page's to a host node is a crossing, so it
moves `_hostMoved` on too; a change the host makes by itself (input,
contenteditable, the parser, a lazy record drawn) happens in a host turn,
which reaches page code only through `_receive` or the end of the turn.

**Seeding is lazy.** Nothing is read at init: a page that never walks its
tree reads nothing, and an answer read when needed is exact by
construction (the host's own getters, which already answer lazy records,
inline nodes and pending insertions). An init-time mirror of the whole
tree would cost every page the walk, and would still have to be made stale
by the same list of host-side changes.

### Writes: a log flushed to the host

A write the realm can carry out itself changes its records and logs nothing
else: there is no list of operations. The **flush** (`_mirrorFlush`) sends,
for each held parent, each run with the host child it is before (or none),
grouped by page, in one `Host.portApply` call per page. The host makes each
node with the document's own `createElement`, `createTextNode`,
`createComment`, `setAttribute` and `setText`, puts it in its parent, and
then puts its children in it, top-down. A span put into an element off the
page is classified inline for good, so a subtree built bottom-up and then
placed would draw its spans inline where the page's CSS makes them blocks.
The host answers with the nodes in the order the descriptions name them,
and the realm binds each (`_H` and the shell link).

- **Only what is in a held parent at the flush is sent.** A node made,
  inserted and removed again before the flush (test 26's case) never
  reaches the host. A node is sent with its subtree's state at the flush,
  not with its history.
- **Flush points:** before every crossing but the quiet reads (`_cross`);
  before materializing a node; at the start and end of `_receive` (each
  event, timer, frame, microtask checkpoint, observer's records); at the end
  of `_microDrain`; when the runtime's test counters are read; and at the
  end of the turn (`Qt.callLater`, queued when the first parent is held),
  which is before the host draws again.
- **Observers, reactions and events stay the realm's** and see the same
  records as before: nothing is held while an observer observes, and
  dispatch, reached through `_receive` or a crossing, flushes first.

**Transport.** In one thread the flush is a direct call to
`Host.portApply`. In a worker the same batch is a message: the
descriptions are plain data, and each names its node by the number the
realm made it with, which the host keeps as its handle for it.

### Identity, errors and numbers

A realm node is the page's node for its whole life: when it is
materialized, the host node takes it as its shell, so `===` holds before and
after. Errors are the host's: any case the realm does not carry out itself
is handed to the host.

A realm node's number is not a precomputed handle (§ No precomputed
handles). That rule is about the converter: no number computed from the
source page names an element, since what a lookup finds depends on the tree
when it runs. These numbers are made at run time, by the realm, when a
script makes a node, and only name that node to the host in a batch: the
answer to a lookup is still the tree's, asked when the lookup runs.

### What QuickJS charges

Instruction counts of single operations in ljos's QuickJS (cachegrind,
calibrated by repeating each in a page), which decided the shape of the hot
paths:

- A realm-level `var` (`.pragma library`, a closure variable in ljos) is
  cheap; a page-code global costs about 450 instructions a read, and
  storing a node in one about 7 000 (the window's set trap).
- A read of a computed string name (`_seen[key]`, `_methods[name]`) costs
  600–800, as the name is looked up by its characters: the hot getters
  keep their table in their closure while `_hostMoved` has not moved.
- `f.call(...)` costs about 400 more than a plain call; a list built for
  `apply` more again, so `_viaMethod` calls with up to two arguments
  without one.
- A miss of `this[_M]` that walks to `_FWD` costs about 525; an own read
  about 300.
- `Object.create(proto)` and a property set made nodes slower than
  `Object.setPrototypeOf({ [_M]: rec }, proto)`, by about 176 000
  instructions a pass of test 26, which then reached the cap: the node
  stays `setPrototypeOf`'s.

### Measured

Test 26's loop in the converted Acid3, release ljos, after each slice: the
loop's time and µs per pass in 250-pass laps, three runs each, with the load
average (on a 32-thread machine shared with other builds, so the times
vary with load); and instructions a pass by cachegrind (the same calls,
2 000 passes in tasks of 10, less the same page without them).

| after | loop (ms), three runs | µs/pass, laps but the GC's | load | instructions/pass |
|---|---|---|---|---|
| before (`afbfc295`) | 81, 82, cut off | 24–28 | 22, 22, 109 | 384 k |
| realm nodes (`01d40769`) | cut off ×3 | – | 20, 22, 71 | 552 k |
| held parents (`27b241a7`) | 98, 96, cut off | 28–32 | 24, 22, 55 | 475 k |
| iterators ask nothing (`349f0da2`) | 99, cut off ×2 | 28–36 | 25, 22, 45 | 373 k |
| kept answers (`b0f4781a`) | 72, 95, 84 | 20–28 | 26, 23, 33 | 327 k |
| iterators skipped (`843fa81f`) | 72, 67, 75 | 16–24 | 27, 22, 31 | 318 k |
| names once (`f0e8b47d`) | 65, 58, 63 | 16–20 | 27, 40, 26 | 297 k |
| tables kept (`ab51379c`) | 67, 83, 64 | 12–20 | 24, 92, 22 | 287 k |

"Cut off" is ljos's 100 ms cap stopping the loop, which costs Acid3 its
score. The first slices were slower than before: a realm node costs the
realm more to make and place than a host node did, and they only pay once
the reads around it stop crossing (`b0f4781a`). Acid3 with the last
slice: 96/100 in each of seven runs, at load 16–20 (§ Stage 2's gaps).

The second lap is QuickJS's garbage collector: a pass leaves cycles a
reference count cannot free (a node and its record, a parent and its
children), and the collection that falls in the loop costs 17–30 ms. It
moves to another lap, not away, when the page allocates before the loop;
Acid3 itself says it wants one there. The rest of the loop, 2 643 passes,
is now 12–20 µs a pass, 35–50 ms: the goal of 48 ms for the whole loop is
met by the passes, not with the collection.

The instruction counts run 10 passes a task, so a host read the realm
then keeps for the turn is paid 200 times in 2 000 passes, where Acid3's
loop pays it once: they compare the slices, not the loop.

### Stage 2's gaps

- `namespaceURI` is not answered by the host's nodes, so a realm node
  does not answer it either.
- A realm node converted to a string is `[object Object]`: the realm's
  interface prototypes have no `Symbol.toStringTag`.
- A held parent is a drawn element of the page on top; any other parent is
  told each write as it is made.
- The loop is 58–83 ms at load 22–92 against a goal of 48 ms, since the
  garbage collection in it is 17–30 ms. Under heavier load (above about
  100 on this machine) it can still reach the 100 ms cap. Each pass leaves
  a cycle (a link and its text, each node and its record), so a
  collection falls in the loop whatever a pass allocates, and QuickJS's
  collection costs by the live heap, not the garbage.

## Stage 3: what is left

Stage 3 is not only a change of transport. In one thread the realm handles
a message before `_portPost` returns, and four places rely on that: a host
call that has to know at once what the page's code did. ljos's worker
cannot give that, as its owner never calls into the worker and never waits
for it (§ What ljos needs to add). Each needs a change in behaviour:

1. **An event's answer, where Qt needs it at once.** `_dispatchOnPage`
   reads the event's `defaultPrevented` after posting `event`, for a QML
   handler that must say then whether a key is accepted or a press taken,
   and `fire` returns it to the handler that submits a form or follows a
   link. In a worker the answer comes later, as `Host.eventDone`: the
   defaults it carries (a submit, a link, a summary's toggle) move to
   `eventDone`, which already runs `_afterDispatch`, and a key or a press
   is accepted by what the realm last said about it (`listenersHeard`
   counts which nodes have a listener that is not passive), not by this
   event's answer.
2. **A script's `dispatchEvent`.** The page calls the host's
   `dispatchEvent`, which posts `event` (or `nodeEvent`) and returns whether
   it was cancelled: a call from the host into the realm inside a request
   of the realm's. In a worker the realm dispatches it itself: it asks the
   host for the path and its records (one request), runs the listeners,
   and tells the host `eventDone` for the defaults.
3. **Custom element reactions during an operation.** The host posts
   `upgrade` and `reaction` while it carries out the operation that caused
   them (`createElement` of a defined name, an append that upgrades) and
   reads `ceUpgraded` before it returns. In a worker the host returns the
   element's reaction queue with the operation's answer and the realm runs
   it before page code goes on, as the [CEReactions] steps say; the
   constructor of `createElement` runs in the realm, which has the
   registry, once the host has made the element.
4. **Main.qml's start.** Main.qml calls `Page.__eldur_init(root)`, and
   page.js imports the realm: in a worker, Main.qml starts the worker with
   page.js and posts `init` with the page's number; `Eldur.init` takes the
   number, never the root item.

What the worker transport must do, besides carrying messages and requests:

- **Handles as numbers.** The host gives each host object it sends a
  number and keeps the table from number to object; the realm keeps its
  shells in a `Map` from number to shell (now kept on the host object,
  `PORT_SHELL`, and in `_sealedShells`), and a shell's `_H` is the number.
  A realm token (`_ref`) is a number in the realm's table the same way. The
  host's table is dropped with its page (`reset`); a shell the page lets go
  of is not yet released earlier.
- **Messages sent while answering.** A message the host posts while it
  answers a request (`attribute`, `removing`, `mutationsTaken`, a reaction)
  travels with the answer, and the realm handles it before the call
  returns to page code: the point where one thread handles it now.
- **Errors as copies.** What the host throws crosses as its name, message
  and, for a `DOMException`, its code, and the realm throws its own
  (`_thrown` hands it on as it is now).
- **The host's live objects.** A read of a live list, a `style` or a
  `dataset` (`_openShell`) and a set by attribute type (`_setterValue`
  reads the host's current value for its type) are a request each; the
  host should hand the attribute types once, per interface, so a set is
  one request.
- **The host's functions the page calls** (`_callable`: `Range`,
  `Eldur.setText`, forwarded by name) and the host functions the realm
  calls (`Host.portDescribe`, `portIsItem`, `pairsOf`, `windowOwns`,
  `listenerAdded`, `listenersHeard`, `animationHeard`, `eventHeard`, …)
  become requests by name.
- **The table of `on…` event types**, which the realm reads from the host
  as it loads (`Host._ON_EVENT_TYPES`), is sent when the worker connects,
  before page.js runs.
- **Values the realm passes as they are in one thread** (`Date`, `RegExp`,
  `Map`, `Set`, typed arrays, host items) are copied by the message rules.

Stage 1's own rules carry over unchanged: what is data is copied, and no
function crosses, so a page's behaviour across the port does not change.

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

1. **Split behind the in-thread transport** (built). No change in
   behaviour; every corpus page and e2e test passes in qml6 and ljos. Event
   dispatch, filters, the queues and the membrane are the realm's.
2. **The realm's mirror** (built; § Stage 2). The realm owns the nodes a
   script makes, and keeps the host's answers while the host cannot have
   changed them; what it writes is flushed to the host in batches. In one
   thread, in qml6 and ljos.
3. **The worker transport,** used when ljos provides item 1 (§ Stage 3).
   The flush's batch is then a message. The e2e tests and Acid1–3 run with
   page scripts in the worker in ljos.
