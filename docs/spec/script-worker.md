# Page scripts in a worker (ljos)

Status: stage 1 in progress. Built: the page realm module and the
rewriter's realm mode (§ Stage 1: what is built). Not built yet: the
membrane, and the move into the realm of the algorithms that call page code
(§ Host→page call sites lists each, with what it becomes).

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

A realm object is a shell that forwards to its host object by handle. A
property the page sets on it (an expando) stays on the shell. A get looks
first at the shell's own properties, then at the realm prototype chain, and
only then forwards. So a page that changes `Node.prototype` (Acid3 does)
sees its own method win over the host's. The realm's intrinsics (`Object`,
`Array`, `Promise`, `Error`) are the realm's own. The helpers that call page
functions (`sort`, `objectRest`, `asyncRun`, `structuredClone`,
`consoleTable`, `queueListener`/`fireListeners`, `setOnload`,
`importModule`/`importEager`, `queueMicrotask`) move into the realm whole,
since they need no host.

## Host→page call sites

Every place the runtime calls page code, as of stage 1. "Becomes" is the
design. Until a row is moved, its function still crosses from the realm to
the host and is called there.

| Call site (runtime function) | What it calls | Now | Becomes |
|---|---|---|---|
| `_microDrain` | queued microtasks (`queueMicrotask`, promise reactions) | host | realm's microtask queue, drained at the end of each realm task |
| `Promise` (`schedule`, `takesNoScript`, thenable `then.call`) | `then` handlers, a thenable's `then` | host | realm `Promise`, the realm's own intrinsic |
| `asyncRun` | an async function's generator (`next`/`throw`) | host | realm helper |
| `_timerRunOne` | `setTimeout`/`setInterval` callbacks | host | realm timer queue. The host's Timer wakes it ("timer" event), or ljos's worker timers once they exist |
| `_ensureRafAnim` (frame) | `requestAnimationFrame` callbacks | host | realm queue. The host sends "frame" with the timestamp, after the frame's scroll events |
| `_dispatchDynamic` → `_dispatchOnPage`, `fire`, `fireSubmit` | listeners for native events (input, focus, load, scroll, resize, and the rest) | host | the host sends the realm an "event" (type, target handle, native data). The realm builds the path and calls listeners. It answers with the default actions not prevented, which the host carries out |
| `_addListener` dispatch (`fn.call(target, ev)`, `handleEvent`) | `addEventListener` listeners, script `dispatchEvent` | host | realm listener lists and dispatch, keyed by node handle |
| `_setOnSlot` | `on*` properties and handler attributes | host | realm. Main.qml registers a handler attribute by its function's name, and the realm looks the name up in page.js's table when the event first reaches it; no function crosses |
| `queueListener` / `fireListeners` / `setOnload` | `DOMContentLoaded` and `load` listeners, `window.onload` | host | realm helpers (they need no host) |
| `_jInvoke` (eldur_dom.js) | listeners on nodes with no item (created, not yet drawn) | host | realm dispatch, as above |
| `_jFilterNode` (eldur_dom.js) | `NodeIterator`/`TreeWalker` filters (function or `acceptNode`) | host | realm traversal over host reads (`firstChild`, `nextSibling`, ...), so the filter runs in the realm |
| `_moNotify` | `MutationObserver` callbacks | host | the host queues records. The realm's observer receives them as copies with node handles and calls back at its microtask checkpoint |
| `_obsStep`, `_ioDeliver` | `ResizeObserver`, `IntersectionObserver` callbacks | host | the host measures each frame and sends entries; the realm calls back |
| `_ceCall` / `_ceInvoke` | custom element reactions (`connectedCallback`, `disconnectedCallback`, `attributeChangedCallback`, constructors) | host | the host sends a reaction queue with each answer that caused it; the realm runs it before returning to page code |
| `fetch` (`done`, network failure) | promise resolution with the response | host | the host sends a "response"; the realm settles its promise |
| `_aFire` | animation and transition events, `onfinish` | host | an "event" to the realm |
| `_inFlushLaterCovered` | listeners queued while another page covered this one | host | realm task queue |
| `_frameLoad` (eldur_dom.js) | a frame's scripts | host | a realm per frame document |
| `sort` | `Array.prototype.sort` comparators | host helper | realm helper |
| `objectRest` | getters of the source object | host helper | realm helper |
| `structuredClone` | `toJSON` | host helper | realm helper |
| `consoleTable` | getters of the data | host helper | realm helper |
| `importModule`, `importEager`, `dynamicImport` | module bodies | host helper | realm helper |
| `FormData.forEach`, `URLSearchParams.forEach`, the `Map`/`Set` stand-in `forEach` | callbacks | host | realm: the values are copied, so the iteration runs in the realm |
| `reportError` | an error's `toString` / `stack` getter | host | realm |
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
