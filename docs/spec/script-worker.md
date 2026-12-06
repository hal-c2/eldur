# Page scripts in a worker (ljos)

Status: design. Nothing here is built yet.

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

In worker mode the rewriter turns static resolution off
(`docs/spec/dom-api.md` §1): page code then never names a QML item, and
every DOM access goes through the realm.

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
