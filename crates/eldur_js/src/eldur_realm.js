.pragma library
.import "eldur_runtime.js" as Host

// The page realm (docs/spec/script-worker.md): what page.js names as `Eldur`.

// What page.js names is found by name: the converter keeps in the runtime
// what page.js names (`Eldur.<name>`) and what the realm itself calls
// (`Host.<name>`), and a name page.js does not use may be gone.
function _host(name) {
    return Host[name];
}

var AbortController = _host("AbortController");
var alert = _host("alert");
var atob = _host("atob");
var blur = _host("blur");
var btoa = _host("btoa");
var classList = _host("classList");
var confirm = _host("confirm");
var connected = _host("connected");
var CustomEvent = _host("CustomEvent");
var dataset = _host("dataset");
var declareWindowNames = _host("declareWindowNames");
var dispatchEvent = _host("dispatchEvent");
var document = _host("document");
var DOMException = _host("DOMException");
var event = _host("event");
var Event = _host("Event");
var EventTarget = _host("EventTarget");
var fire = _host("fire");
var fireSubmit = _host("fireSubmit");
var focus = _host("focus");
var FocusEvent = _host("FocusEvent");
var FormData = _host("FormData");
var frameDocument = _host("frameDocument");
var getAttribute = _host("getAttribute");
var getBoundingClientRect = _host("getBoundingClientRect");
var getClassName = _host("getClassName");
var getComputedStyle = _host("getComputedStyle");
var getInnerHTML = _host("getInnerHTML");
var getInnerText = _host("getInnerText");
var getStyle = _host("getStyle");
var getText = _host("getText");
var getTitle = _host("getTitle");
var hasAttribute = _host("hasAttribute");
var hiddenAttribute = _host("hiddenAttribute");
var history = _host("history");
var inlineNode = _host("inlineNode");
var InputEvent = _host("InputEvent");
var KeyboardEvent = _host("KeyboardEvent");
var localStorage = _host("localStorage");
var location = _host("location");
var matchMedia = _host("matchMedia");
var MouseEvent = _host("MouseEvent");
var navigateFrames = _host("navigateFrames");
var navigator = _host("navigator");
var Node = _host("Node");
var NodeFilter = _host("NodeFilter");
var Option = _host("Option");
var performance = _host("performance");
var PointerEvent = _host("PointerEvent");
var prompt = _host("prompt");
var Range = _host("Range");
var removeAttribute = _host("removeAttribute");
var scroll = _host("scroll");
var scrollBy = _host("scrollBy");
var scrollTo = _host("scrollTo");
var sessionStorage = _host("sessionStorage");
var setAttribute = _host("setAttribute");
var setClassName = _host("setClassName");
var setInnerHTML = _host("setInnerHTML");
var setStyle = _host("setStyle");
var setText = _host("setText");
var setTitle = _host("setTitle");
var staticCollection = _host("staticCollection");
var staticNodeList = _host("staticNodeList");
var SVGLength = _host("SVGLength");
var toggleAttribute = _host("toggleAttribute");
var unsupported = _host("unsupported");
var URLSearchParams = _host("URLSearchParams");
var WheelEvent = _host("WheelEvent");
var window = _host("window");
var wrap = _host("wrap");

// What tests read of the host through the page (`Eldur._itemsVisited`):
// counters and probes, read where they are each time.
var _TEST_HOOKS = ["_elementsMatched", "_elementsStyled", "_gMarginTool", "_gReplaced",
    "_gSettleNext", "_gSettleSome", "_in", "_inFocusChanged", "_inInlineHolder", "_inLater",
    "_itemMeta", "_itemsClimbed", "_itemsMade", "_itemsSwept", "_itemsVisited", "_itemsWalked",
    "_kidsListed", "_linesDrawn", "_pageSettles", "_parentsWorkedOut", "_recordsLooked",
    "_settleSlices", "_settleSliceSet", "_unwrap", "_vGen", "_wrapsLooked"];

// Called as `Eldur.init(root)`, so `this` is the namespace page.js imports.
function init(rootItem) {
    var ns = this;
    if (ns && !Object.prototype.hasOwnProperty.call(ns, "_itemsVisited")) {
        _TEST_HOOKS.forEach(function(name) {
            Object.defineProperty(ns, name, {
                configurable: true,
                get: function() { return Host[name]; },
                set: function(v) { Host[name] = v; }
            });
        });
    }
    return Host.init(rootItem);
}

// ---------------------------------------------------------------------------
// Microtasks and promises: the page's own, run at the host's checkpoints.
// ---------------------------------------------------------------------------

// A page tells when its promises run: after each listener a browser runs them,
// while the engine's own wait for the event loop, past all of a press's events.
// Nothing reaches the engine's queue from a script, so promises are made here.
var _micro = { queue: [], draining: false, cause: null };

// A job keeps the cause of the code that queued it, so a promise begun inside
// an observer's callback is still that callback's work when it runs, and the
// page it is for: a covered page's job runs in that page's document.
function _microEnqueue(job, page) {
    _micro.queue.push({ run: job, cause: _micro.cause, page: page === undefined ? Host.portPage() : page });
    Qt.callLater(_microDrain);
}

function _microDrain() {
    if (_micro.draining) {
        return;
    }
    _micro.draining = true;
    while (_micro.queue.length > 0) {
        var job = _micro.queue.shift();
        var run = job.run;
        _micro.cause = job.cause;
        try {
            // Called bare, as a browser calls a microtask, with no `this`.
            _inPage(job.page, run);
        } catch (err) {
            console.error(err && err.stack ? err.stack : err);
        }
    }
    _micro.cause = null;
    _micro.draining = false;
    _rejCheckpoint();
}

// HTML's "notify about rejected promises": a promise rejected with no handler
// is remembered, and at the end of the microtask checkpoint those still
// unhandled are told of, in a task of their own, as an `unhandledrejection`
// event at their page's window (`Host._rejFire`) and, unless a listener
// prevents it, a console report. One handled after it was told of gets a
// `rejectionhandled`.
var _rej = { soon: [] };

function _rejTrack(p) {
    _rej.soon.push(p);
    // A rejection outside any of the runtime's tasks (a QML signal's handler)
    // still reaches a checkpoint.
    Qt.callLater(_microDrain);
}

function _rejCheckpoint() {
    if (_rej.soon.length === 0) {
        return;
    }
    var batch = _rej.soon;
    _rej.soon = [];
    _rejQueueTask(function() { batch.forEach(_rejNotify); });
}

// A task after those already queued, as Chromium's, so a timer set before the
// rejection runs before the page hears of it. Its id is no number a page can
// pass to `clearTimeout`.
function _rejQueueTask(run) {
    _timerInsert({
        id: _rej, ms: 0, due: Date.now(), seq: _timerSeq++,
        repeat: false, callback: run, args: [], page: 0
    });
    _wakeForTimers();
}

function _rejNotify(p) {
    if (p._handled) {
        return;
    }
    // Dropped with its page when that has gone.
    _inPage(p._page, function() {
        if (Host._rejFire("unhandledrejection", p, true)) {
            Host._reportUncaught("Uncaught (in promise)", p._value);
        }
        // A listener may have handled it: then there is nothing to take back.
        if (!p._handled) {
            p._rejTold = true;
        }
    });
}

function _rejHandled(p) {
    if (!p._rejTold) {
        return;
    }
    p._rejTold = false;
    _rejQueueTask(function() {
        _inPage(p._page, function() { Host._rejFire("rejectionhandled", p, false); });
    });
}

var Promise = (function() {
    var PENDING = 0, FULFILLED = 1, REJECTED = 2;
    // The runtime's own `then`, set once the prototype has it.
    var ownThen = null;

    function settle(p, state, value) {
        if (p._state !== PENDING) {
            return;
        }
        p._state = state;
        p._value = value;
        if (state === REJECTED && !p._handled) {
            _rejTrack(p);
        }
        var waiting = p._waiting;
        p._waiting = [];
        waiting.forEach(function(w) { schedule(p, w); });
    }

    // Whether taking on `value` runs no script: it has no `then` a getter
    // gives, and none to call but this runtime's own on its own promise. Looked
    // up by descriptor, so no getter runs to find out. A proxy's trap that
    // throws while it is looked up is a script's, so the value is too, and
    // the other reactions still get queued.
    function takesNoScript(value) {
        if (!value || typeof value !== "object" && typeof value !== "function") {
            return true;
        }
        try {
            for (var at = value; at; at = Object.getPrototypeOf(at)) {
                var d = Object.getOwnPropertyDescriptor(at, "then");
                if (d) {
                    return !("get" in d) && !("set" in d)
                        && (typeof d.value !== "function" || d.value === ownThen && value instanceof Promise);
                }
            }
        } catch (err) {
            return false;
        }
        return true;
    }

    function schedule(p, w) {
        // A reaction is for the page that asked for it, whoever settles the
        // promise. One with no handler that passes on what runs no script, a
        // reason or a value with no `then` of a script's, settles the promise
        // `then` made, which a page still up may hold, so it runs even when the
        // page that asked has gone. Taking on a value whose `then` is a
        // script's runs it, so that stays the page's.
        var passes = typeof (p._state === FULFILLED ? w.onFulfilled : w.onRejected) !== "function"
            && (p._state === REJECTED || takesNoScript(p._value));
        _microEnqueue(function() {
            var handler = p._state === FULFILLED ? w.onFulfilled : w.onRejected;
            if (typeof handler !== "function") {
                (p._state === FULFILLED ? w.resolve : w.reject)(p._value);
                return;
            }
            var result;
            try {
                result = handler(p._value);
            } catch (err) {
                w.reject(err);
                return;
            }
            w.resolve(result);
        }, passes ? null : w.page);
    }

    // A reaction on `p` handles it (ECMA-262 PerformPromiseThen); one told of
    // as unhandled is taken back.
    function handle(p) {
        if (!p._handled) {
            p._handled = true;
            if (p._state === REJECTED) {
                _rejHandled(p);
            }
        }
    }

    function resolver(p) {
        var called = false;
        function reject(reason) {
            if (!called) {
                called = true;
                settle(p, REJECTED, reason);
            }
        }
        function resolve(value) {
            if (called) {
                return;
            }
            called = true;
            if (value === p) {
                settle(p, REJECTED, new TypeError("Chaining cycle detected for promise"));
                return;
            }
            if (value && (typeof value === "object" || typeof value === "function")) {
                var then;
                try {
                    then = value.then;
                } catch (err) {
                    settle(p, REJECTED, err);
                    return;
                }
                if (typeof then === "function") {
                    // Taking on one of these promises' outcome through the
                    // runtime's own `then` runs no script once `then` is read:
                    // the promise it settles may be held by a page still up.
                    var own = value instanceof Promise && then === ownThen;
                    _microEnqueue(function() {
                        var inner = resolver(p);
                        if (own) {
                            // Its rejection goes on to `p`, which is told of
                            // instead, as one chain reports once.
                            handle(value);
                            var w = { onFulfilled: inner.resolve, onRejected: inner.reject,
                                resolve: function() {}, reject: function() {}, page: null };
                            if (value._state === PENDING) {
                                value._waiting.push(w);
                            } else {
                                schedule(value, w);
                            }
                            return;
                        }
                        try {
                            then.call(value, inner.resolve, inner.reject);
                        } catch (err) {
                            inner.reject(err);
                        }
                    }, own ? null : undefined);
                    return;
                }
            }
            settle(p, FULFILLED, value);
        }
        return { resolve: resolve, reject: reject };
    }

    function Promise(executor) {
        if (typeof executor !== "function") {
            throw new TypeError("Promise resolver " + executor + " is not a function");
        }
        this._state = PENDING;
        this._value = undefined;
        this._waiting = [];
        this._handled = false;
        // The page whose window hears of it if it is rejected and unhandled.
        this._page = Host.portPage();
        var r = resolver(this);
        try {
            executor(r.resolve, r.reject);
        } catch (err) {
            r.reject(err);
        }
    }

    Promise.prototype.then = function(onFulfilled, onRejected) {
        var self = this;
        handle(self);
        return new Promise(function(resolve, reject) {
            var w = { onFulfilled: onFulfilled, onRejected: onRejected, resolve: resolve, reject: reject, page: Host.portPage() };
            if (self._state === PENDING) {
                self._waiting.push(w);
            } else {
                schedule(self, w);
            }
        });
    };
    // What a script puts on the prototype later is a script's `then`.
    ownThen = Promise.prototype.then;
    Promise.prototype["catch"] = function(onRejected) {
        return this.then(undefined, onRejected);
    };
    Promise.prototype["finally"] = function(run) {
        if (typeof run !== "function") {
            return this.then(run, run);
        }
        return this.then(function(value) {
            return Promise.resolve(run()).then(function() { return value; });
        }, function(reason) {
            return Promise.resolve(run()).then(function() { throw reason; });
        });
    };
    Object.defineProperty(Promise.prototype, Symbol.toStringTag, { value: "Promise" });

    Promise.resolve = function(value) {
        return value instanceof Promise ? value : new Promise(function(resolve) { resolve(value); });
    };
    Promise.reject = function(reason) {
        return new Promise(function(_resolve, reject) { reject(reason); });
    };
    Promise.all = function(iterable) {
        var items = Array.from(iterable);
        return new Promise(function(resolve, reject) {
            var left = items.length;
            var out = new Array(left);
            if (left === 0) {
                resolve(out);
            }
            items.forEach(function(item, i) {
                Promise.resolve(item).then(function(value) {
                    out[i] = value;
                    if (--left === 0) {
                        resolve(out);
                    }
                }, reject);
            });
        });
    };
    Promise.race = function(iterable) {
        var items = Array.from(iterable);
        return new Promise(function(resolve, reject) {
            items.forEach(function(item) { Promise.resolve(item).then(resolve, reject); });
        });
    };
    Promise.withResolvers = function() {
        var out = {};
        out.promise = new Promise(function(resolve, reject) {
            out.resolve = resolve;
            out.reject = reject;
        });
        return out;
    };
    return Promise;
})();

(function installPromisePolyfills() {
if (typeof Promise !== "undefined") {
    if (!Promise.prototype.finally) {
        Object.defineProperty(Promise.prototype, "finally", {
            configurable: true,
            writable: true,
            value: function(onFinally) {
                var P = this.constructor || Promise;
                return this.then(
                    function(value) {
                        return P.resolve(typeof onFinally === "function" ? onFinally() : undefined)
                            .then(function() { return value; });
                    },
                    function(reason) {
                        return P.resolve(typeof onFinally === "function" ? onFinally() : undefined)
                            .then(function() { throw reason; });
                    }
                );
            }
        });
    }

    if (!Promise.allSettled) {
        // Settles a tick after its last input, as a browser's does (not
        // through `all`, a tick later), so what waits on it runs in order
        // with what waits on another combinator.
        Promise.allSettled = function(iterable) {
            var items = Array.from(iterable);
            return new Promise(function(resolve) {
                var left = items.length;
                var out = new Array(left);
                if (left === 0) {
                    resolve(out);
                }
                items.forEach(function(item, i) {
                    function done(result) {
                        out[i] = result;
                        if (--left === 0) {
                            resolve(out);
                        }
                    }
                    Promise.resolve(item).then(
                        function(value) { done({ status: "fulfilled", value: value }); },
                        function(reason) { done({ status: "rejected", reason: reason }); }
                    );
                });
            });
        };
    }

    if (!Promise.any) {
        Promise.any = function(iterable) {
            var items = Array.from(iterable);
            return new Promise(function(resolve, reject) {
                if (items.length === 0) {
                    reject(new Error("All promises were rejected"));
                    return;
                }
                var errors = new Array(items.length);
                var remaining = items.length;
                items.forEach(function(p, index) {
                    Promise.resolve(p).then(resolve, function(err) {
                        errors[index] = err;
                        remaining -= 1;
                        if (remaining === 0) {
                            var agg = new Error("All promises were rejected");
                            agg.errors = errors;
                            reject(agg);
                        }
                    });
                });
            });
        };
    }
}
})();

// ---------------------------------------------------------------------------
// What lowered page code calls that needs nothing of the host's but its
// forwarded names.
// ---------------------------------------------------------------------------

// Drives a generator function lowered from an ES2017 `async` function.
function asyncRun(thisArg, genFn) {
    return new Promise(function(resolve, reject) {
        var gen = genFn.call(thisArg);
        function step(nextMethod, arg) {
            var result;
            try {
                result = nextMethod.call(gen, arg);
            } catch (err) {
                reject(err);
                return;
            }
            if (result.done) {
                resolve(result.value);
            } else {
                Promise.resolve(result.value).then(
                    function(val) { step(gen.next, val); },
                    function(err) { step(gen["throw"], err); }
                );
            }
        }
        step(gen.next, undefined);
    });
}

// `import(specifier)` of a module the converter did not inline. QML's JS engine
// has no module loader and rejects the whole file at `import(`, so the call is
// lowered to this: it rejects as a browser's does when the module is missing,
// and the rest of the page keeps running.
function dynamicImport(specifier) {
    var spec;
    try {
        spec = String(specifier);
    } catch (err) {
        return Promise.reject(err);
    }
    if (!/^(\.{0,2}\/|[a-zA-Z][a-zA-Z0-9+.-]*:)/.test(spec)) {
        return Promise.reject(new TypeError("Failed to resolve module specifier \"" + spec
            + "\". Relative references must start with either \"/\", \"./\", or \"../\"."));
    }
    return Promise.reject(new TypeError("Failed to fetch dynamically imported module: " + spec));
}

// `import()` of a module the page inlines but has not run: `namespace` runs it
// on its first call and returns its namespace, or throws what it threw. It runs
// in a task of its own, after the importing code and its microtasks, as a
// browser loads a module; one already run resolves to its namespace.
function importModule(namespace) {
    if (namespace.value) {
        return Promise.resolve(namespace.value);
    }
    return new Promise(function(resolve, reject) {
        setTimeout(function() {
            try {
                resolve(namespace());
            } catch (err) {
                reject(err);
            }
        }, 0);
    });
}

// `import()` of a module that runs at load. `run` runs it once and records on
// itself whether it ran (1) or what it threw (2); it is null for a module with
// no code to run. A module of a cycle that ran while the rest of its cycle
// still runs (4) is not done: the cycle shares one result. One that has run
// resolves to its namespace; otherwise the promise settles once every script of
// the page has run, as a browser's settles after the module's own script and
// its cycle: `namespace` runs a module nothing has run yet and throws what one
// threw.
function importEager(run, namespace) {
    if (run === null || run.state === 1) {
        return Promise.resolve(namespace());
    }
    return Promise.resolve().then(function() {
        return namespace();
    });
}

// What a script threw at its top level: reported as a browser reports it, and
// the page goes on.
function reportError(err) {
    Host._ceReport(err);
}

// `window.onload = value` where it runs. As a browser's event handler
// attribute, a handler takes its place among the `load` listeners when it is
// set, keeps that place while it is replaced, and loses it when set to anything
// that is not an object, which then reads as `null`; an object that is not a
// function is kept and never called. One set again is a new listener: it is
// heard after the listeners added in between, and not at all if `load` is
// being dispatched when it is set. `call` is the page's function that calls
// the handler kept in `call.handler`; the value assigned is returned, as an
// assignment's value.
function setOnload(listeners, call, value) {
    if (call.deleted) {
        call.plain = value;
        return value;
    }
    var handler = value !== null && (typeof value === "object" || typeof value === "function");
    call.handler = handler ? value : null;
    var entry = call.entry || null;
    var at = entry ? listeners.indexOf(entry) : -1;
    if (handler && at < 0) {
        entry = function() {
            return call();
        };
        call.entry = entry;
        listeners.push(entry);
    } else if (!handler && at >= 0) {
        listeners.splice(at, 1);
        call.entry = null;
    }
    return value;
}

// `window.onload` read where it runs: the handler `setOnload` kept, or `null`.
function getOnload(call) {
    return call.deleted ? call.plain : call.handler || null;
}

// `delete window.onload`, which in a browser deletes the window's own
// accessor: the handler set before stays a `load` listener, a read gives
// `undefined`, and what is assigned after is a plain value, never called.
function deleteOnload(call) {
    call.deleted = true;
    call.plain = undefined;
    return true;
}

// `window.onload` as a place a pattern, a `for` head or `++` assigns to.
function onloadRef(listeners, call) {
    return {
        get value() {
            return getOnload(call);
        },
        set value(value) {
            setOnload(listeners, call, value);
        }
    };
}

// A top-level `DOMContentLoaded` or `load` listener, added where the
// `addEventListener` call runs. The callback is the value it had there, as a
// browser takes it: a function is called on `target`, an object has its
// `handleEvent` called, and `null` adds nothing. The options are read first,
// for any callback. As in a browser, a callback already added with the same
// target and capture is not added again, one whose `signal` has aborted is
// not added and one whose `signal` aborts later is taken out, and a `load`
// listener on `document` is never called, since `load` is dispatched at
// `window` alone.
function queueListener(listeners, target, type, callback, options) {
    var said = _listenerOptions(options);
    if (callback === null || callback === undefined) {
        return;
    }
    var capture = said.capture;
    for (var i = 0; i < listeners.length; ++i) {
        var added = listeners[i];
        if (added.target === target && added.callback === callback && added.capture === capture) {
            return;
        }
    }
    if (said.signal && said.signal.aborted) {
        return;
    }
    if (type === "load" && target !== window) {
        return;
    }
    var call = function() {
        var e = event(type, target, null);
        if (typeof callback === "function") {
            callback.call(target, e);
        } else {
            callback.handleEvent(e);
        }
    };
    call.target = target;
    call.callback = callback;
    call.capture = capture;
    // `DOMContentLoaded` goes from `window` down to `document` and back up:
    // window's capture listeners, then document's (capture first, as at a
    // target), then window's others. `load` is heard at `window` alone, in the
    // order added.
    call.phase = type === "load" ? 0 : target === window ? (capture ? 0 : 3) : (capture ? 1 : 2);
    listeners.push(call);
    if (said.signal) {
        said.signal.addEventListener("abort", function() {
            var at = listeners.indexOf(call);
            if (at >= 0) {
                listeners.splice(at, 1);
            }
        });
    }
}

// The page's `DOMContentLoaded` or `load` listeners, by phase and then in the
// order they were added. As a browser dispatches, the listeners are the ones
// added when the event fires, one taken out before its turn (its `signal`
// aborted, or `window.onload = null`) is skipped, and one that throws is
// reported and the next is still called.
function fireListeners(listeners) {
    var order = [];
    for (var i = 0; i < listeners.length; ++i) {
        order.push({ call: listeners[i], at: i });
    }
    order.sort(function(a, b) {
        return ((a.call.phase || 0) - (b.call.phase || 0)) || (a.at - b.at);
    });
    for (var k = 0; k < order.length; ++k) {
        if (listeners.indexOf(order[k].call) < 0) {
            continue;
        }
        try {
            order[k].call();
        } catch (err) {
            reportError(err);
        }
    }
}

// Helper for lowered object rest destructuring: `const { a, ...rest } = src`.
function objectRest(source, excludedKeys) {
    var target = {};
    if (source === null || source === undefined) {
        return target;
    }
    var obj = Object(source);
    var keys = Object.keys(obj);
    for (var i = 0; i < keys.length; ++i) {
        var key = keys[i];
        if (excludedKeys.indexOf(key) === -1) {
            target[key] = obj[key];
        }
    }
    return target;
}

function queueMicrotask(callback) {
    _microEnqueue(callback);
}

function structuredClone(value) {
    if (value === undefined) {
        return undefined;
    }
    return JSON.parse(JSON.stringify(value));
}

function consoleTable(data) {
    console.log(JSON.stringify(data));
}

// `sort` as the language has it, stable and undefined last, which a page's table
// sorted on one column and then another depends on.
function sort(list, compare) {
    var typed = ArrayBuffer.isView(list) && !(list instanceof DataView);
    if (!Array.isArray(list) && !typed) {
        return list.sort(compare);
    }
    if (compare !== undefined && typeof compare !== "function") {
        throw new TypeError("The comparison function must be either a function or undefined");
    }
    if (typed) {
        // V4's typed arrays have no `sort`; the default order is numeric here.
        var values = _mergeSort(Array.from(list), compare || _numericOrder);
        for (var t = 0; t < values.length; ++t) {
            list[t] = values[t];
        }
        return list;
    }
    var order = compare || function(a, b) {
        var x = String(a), y = String(b);
        return x < y ? -1 : x > y ? 1 : 0;
    };
    var kept = [];
    var missing = 0;
    for (var i = 0; i < list.length; ++i) {
        if (list[i] === undefined) {
            missing++;
        } else {
            kept.push(list[i]);
        }
    }
    var merged = _mergeSort(kept, order);
    for (var j = 0; j < merged.length; ++j) {
        list[j] = merged[j];
    }
    for (var u = merged.length; u < merged.length + missing; ++u) {
        list[u] = undefined;
    }
    return list;
}

// %TypedArray%.prototype.sort's default: NaN last, -0 before +0.
function _numericOrder(a, b) {
    if (a !== a) {
        return b !== b ? 0 : 1;
    }
    if (b !== b) {
        return -1;
    }
    if (a === 0 && b === 0) {
        return 1 / a === 1 / b ? 0 : 1 / a < 1 / b ? -1 : 1;
    }
    return a - b;
}

function _mergeSort(items, order) {
    if (items.length < 2) {
        return items;
    }
    var mid = items.length >> 1;
    var left = _mergeSort(items.slice(0, mid), order);
    var right = _mergeSort(items.slice(mid), order);
    var out = [];
    var l = 0, r = 0;
    while (l < left.length && r < right.length) {
        out.push(order(left[l], right[r]) <= 0 ? left[l++] : right[r++]);
    }
    return out.concat(left.slice(l), right.slice(r));
}

// ---------------------------------------------------------------------------
// Timers and animation frames: the page's queues. The host keeps the clock:
// the realm says when it next needs waking (`Host.timerWake`,
// `Host.frameWanted`), and the host wakes it with "timer" and "frame".
// ---------------------------------------------------------------------------

var _nextTimerId = 1;
var _timers = [];
var _timerSeq = 0;

// The host's QML Timer fires on the animation clock's tick, and those due on
// one tick in the order they were made, whatever they were set for; so one
// wake-up, and a queue that knows when each is due.
function _wakeForTimers() {
    Host.timerWake(_timers.length > 0 ? _timers[0].due : -1);
}

// "timer": one callback a turn of the event loop, with what it queued run
// before the next.
function _timerRunOne() {
    _microDrain();
    var t = _timers[0];
    if (!t || t.due > Date.now()) {
        _wakeForTimers();
        return;
    }
    _timers.shift();
    // A gone page's timer has nothing to run for: an interval put back would
    // wake the engine on its beat for as long as another page is up.
    var gone = !Host.portLive(t.page);
    if (t.repeat && !gone) {
        // Late intervals keep their beat against other timers, without a burst to catch up.
        t.due = Math.max(t.due + t.ms, Date.now());
        t.seq = _timerSeq++;
        _timerInsert(t);
    }
    try {
        if (!gone) {
            _inPage(t.page, t.callback, null, t.args);
        }
    } finally {
        _microDrain();
        if (_timers.length > 0 && _timers[0].due <= Date.now()) {
            Host.timerTurn();
        } else {
            _wakeForTimers();
        }
    }
}

function _timerInsert(t) {
    var at = _timers.length;
    while (at > 0 && (_timers[at - 1].due > t.due
        || (_timers[at - 1].due === t.due && _timers[at - 1].seq > t.seq))) {
        --at;
    }
    _timers.splice(at, 0, t);
}

function _scheduleTimer(callback, delay, repeat, extraArgs) {
    if (typeof callback !== "function") {
        return 0;
    }
    var id = _nextTimerId++;
    var ms = Math.max(0, Number(delay) || 0);
    _timerInsert({
        id: id, ms: ms, due: Date.now() + ms, seq: _timerSeq++,
        repeat: Boolean(repeat), callback: callback, args: extraArgs, page: Host.portPage()
    });
    _wakeForTimers();
    return id;
}

function setTimeout(callback, delay) {
    var extra = Array.prototype.slice.call(arguments, 2);
    return _scheduleTimer(callback, delay, false, extra);
}

function setInterval(callback, delay) {
    var extra = Array.prototype.slice.call(arguments, 2);
    return _scheduleTimer(callback, delay, true, extra);
}

function clearTimeout(id) {
    for (var i = 0; i < _timers.length; ++i) {
        if (_timers[i].id === id) {
            _timers.splice(i, 1);
            return;
        }
    }
}

function clearInterval(id) {
    clearTimeout(id);
}

var _nextRafId = 1;
var _rafQueue = [];

function requestAnimationFrame(callback) {
    if (typeof callback !== "function") {
        return 0;
    }
    var id = _nextRafId++;
    _rafQueue.push({ id: id, cb: callback, page: Host.portPage() });
    Host.frameWanted(true);
    return id;
}

function cancelAnimationFrame(id) {
    for (var i = 0; i < _rafQueue.length; ++i) {
        if (_rafQueue[i].id === id) {
            _rafQueue.splice(i, 1);
            break;
        }
    }
    if (_rafQueue.length === 0) {
        Host.frameWanted(false);
    }
}

// "frame": the callbacks queued before it, each followed by its microtasks.
// One they queue waits for the next frame.
function _frameRun(timestamp) {
    var batch = _rafQueue.slice();
    _rafQueue.length = 0;
    for (var i = 0; i < batch.length; ++i) {
        _inPage(batch[i].page, batch[i].cb, null, [timestamp]);
        _microDrain();
    }
}

// ---------------------------------------------------------------------------
// Event listeners and dispatch (DOM §2.6–2.10): the lists are the realm's,
// keyed by the host's record of the node (`Host.listenerHome`). The host makes
// the event and its path, and does what a dispatch not cancelled does; the
// realm calls the listeners. The host is told how many listen for each type,
// which it needs to connect a node's signals and to know whether a wheel waits.
// ---------------------------------------------------------------------------

// Kept on the host's record itself, under a name only the realm uses: not a
// WeakMap, as Qt's crashes in a lookup once a key has been collected, nor a
// Map, which would keep every node that ever had a listener. With the
// membrane they are the node's realm object's (§ The membrane).
function _evLists(store) {
    return store.realmEvents || null;
}

function _evRecord(store) {
    var rec = store.realmEvents;
    if (!rec) {
        rec = { listeners: {}, once: {}, passive: {}, aborts: {}, onHandlers: {}, onSlots: {} };
        store.realmEvents = rec;
    }
    return rec;
}

// What listens for `key` (a type, or "capture:" and a type) at `store`, for the
// host: how many, and how many said `passive` true or false.
function _evReport(store, key, rec) {
    var list = rec.listeners[key] || [];
    var said = rec.passive[key];
    var counts = { n: list.length, quiet: 0, active: 0 };
    if (said) {
        said.forEach(function(value) {
            if (value) {
                ++counts.quiet;
            } else {
                ++counts.active;
            }
        });
    }
    Host.listenersHeard(store, key, counts);
}

function _isCapture(options) {
    return options === true || Boolean(options && typeof options === "object" && options.capture);
}

// One option of `addEventListener`, read once.
// Qt 6.11: a named read (`options.signal`) at a site that has only seen a data
// property calls a getter found there twice; a computed read calls it once.
function _listenerOption(options, name) {
    return options[name];
}

// `addEventListener`'s options as a browser reads them: each once, in the
// order `capture`, `once`, `passive`, `signal`, before anything else, a null
// callback included, since a getter among them may run the page's code. A
// value that is not an object is the capture flag.
function _listenerOptions(options) {
    var said = { capture: false, once: false, passive: undefined, signal: undefined };
    if (options === null || options === undefined) {
        return said;
    }
    if (typeof options !== "object" && typeof options !== "function") {
        said.capture = Boolean(options);
        return said;
    }
    said.capture = Boolean(_listenerOption(options, "capture"));
    said.once = Boolean(_listenerOption(options, "once"));
    var passive = _listenerOption(options, "passive");
    said.passive = passive === undefined ? undefined : Boolean(passive);
    var signal = _listenerOption(options, "signal");
    if (signal !== undefined
        && (signal === null || typeof signal !== "object" || typeof signal.addEventListener !== "function")) {
        throw new TypeError("Failed to execute 'addEventListener' on 'EventTarget': "
            + "Failed to read the 'signal' property from 'AddEventListenerOptions': "
            + "Failed to convert value to 'AbortSignal'.");
    }
    said.signal = signal;
    return said;
}

// `home` is what `Host.listenerHome` gave: the node (or `document`, `window`)
// and the host's record of it.
function _addListener(home, eventType, handler, options) {
    var said = _listenerOptions(options);
    if (!home.raw || typeof handler !== "function") {
        return false;
    }
    var type = String(eventType);
    var key = said.capture ? "capture:" + type : type;
    if (said.signal && said.signal.aborted) {
        return false;
    }
    var store = home.store;
    var m = _evRecord(store);
    if (!m.listeners[key]) {
        m.listeners[key] = [];
    }
    if (m.listeners[key].indexOf(handler) === -1) {
        m.listeners[key].push(handler);
        if (said.once) {
            if (!m.once[key]) {
                m.once[key] = [];
            }
            if (m.once[key].indexOf(handler) === -1) {
                m.once[key].push(handler);
            }
        }
        if (said.passive !== undefined) {
            m.passive[key] = m.passive[key] || new Map();
            m.passive[key].set(handler, said.passive);
        }
        if (said.signal) {
            // From the set it went into: the page may no longer be the document.
            // The abort drops this registration only, not one made after it.
            var reg = { signal: said.signal, onAbort: null };
            reg.onAbort = function() {
                if (m.aborts[key] && m.aborts[key].get(handler) === reg) {
                    _dropListener(store, key, handler);
                }
            };
            m.aborts[key] = m.aborts[key] || new Map();
            m.aborts[key].set(handler, reg);
            said.signal.addEventListener("abort", reg.onAbort);
        }
        _evReport(store, key, m);
    }
    Host.listenerAdded(home.raw, type);
    return true;
}

function _detachAbort(reg) {
    if (typeof reg.signal.removeEventListener === "function") {
        reg.signal.removeEventListener("abort", reg.onAbort);
    }
}

function _dropListener(store, key, handler) {
    var m = _evLists(store);
    if (!m) {
        return;
    }
    var reg = m.aborts[key] ? m.aborts[key].get(handler) : null;
    if (reg) {
        m.aborts[key].delete(handler);
        _detachAbort(reg);
    }
    // What it said goes with it: the same function added again says its own.
    if (m.passive[key]) {
        m.passive[key].delete(handler);
    }
    var list = m.listeners[key];
    if (!list) {
        return;
    }
    var idx = list.indexOf(handler);
    if (idx !== -1) {
        list.splice(idx, 1);
    }
    var onceList = m.once[key];
    if (onceList) {
        var onceIdx = onceList.indexOf(handler);
        if (onceIdx !== -1) {
            onceList.splice(onceIdx, 1);
        }
    }
    _evReport(store, key, m);
}

// A record the host lets go (a gone page's `document` and `window`): a signal
// the page keeps would keep its whole set alive.
function _forgetListeners(store) {
    var m = _evLists(store);
    if (!m) {
        return;
    }
    Object.keys(m.aborts).forEach(function(key) {
        m.aborts[key].forEach(_detachAbort);
    });
    m.aborts = {};
}

function listen(item, eventType, handler, options) {
    if (item && !Host.isEventHome(item) && typeof item.addEventListener === "function") {
        return item.addEventListener(eventType, handler, options);
    }
    var home = Host.listenerHome(item, eventType);
    // An event no signal delivers (a custom one, say) can still be dispatched.
    if (_addListener(home, eventType, handler, options)) {
        Host.listenerConnect(home.raw, String(eventType));
    }
    return undefined;
}

// For events QML handlers already deliver (keys, a form's submit): the
// generated handler calls `dispatchEvent`, there is nothing to connect.
function listenBound(item, eventType, handler, options) {
    _addListener(Host.listenerHome(item, eventType), eventType, handler, options);
}

function unlisten(item, eventType, handler, options) {
    if (item && !Host.isEventHome(item) && typeof item.removeEventListener === "function") {
        return item.removeEventListener(eventType, handler);
    }
    if (!item || typeof handler !== "function") {
        return undefined;
    }
    var home = Host.listenerHome(item, eventType);
    _dropListener(home.store, _isCapture(options) ? "capture:" + eventType : String(eventType), handler);
    return undefined;
}

function setOn(item, eventType, handler) {
    if (!item) {
        return handler;
    }
    var home = Host.listenerHome(item, eventType);
    var type = String(eventType);
    _setOnSlot(home, type, handler);
    if (typeof handler === "function" && !Host.listenerConnect(home.raw, type)) {
        console.warn("eldur: dynamic on" + type + " handler cannot bind to a QML signal");
    }
    return handler;
}

// An attribute's handler, for an event QML handlers deliver.
function setOnBound(item, eventType, handler) {
    _setOnSlot(Host.listenerHome(item, eventType), String(eventType), handler);
}

// The handler attributes' functions of each page being made, by the number
// `handlerTable` gave its page.js. Page.js hands its table as it loads, and
// Main.qml sets the attributes at the end of the same creation by name
// (`handlerAttributes`), so no function crosses from the host. A frame's
// page made in between has a number of its own. Not cleared by `reset`: the
// host's init, which resets, runs between the two.
var _handlerTables = {};
var _handlerTableCount = 0;

function handlerTable(table) {
    _handlerTableCount += 1;
    _handlerTables[_handlerTableCount] = table;
    return _handlerTableCount;
}

// The host's `handlerAttributes`: each `{item, type, name, bound}` is set
// before any script runs with the function its page.js named, as `setOn`, or
// as `setOnBound` when `bound` (an event QML delivers itself: a key, a
// form's submit). The table is used once.
function _handlerAttributes(number, attributes) {
    var table = _handlerTables[number];
    delete _handlerTables[number];
    for (var i = 0; i < attributes.length; i++) {
        var a = attributes[i];
        var fn = table && Object.prototype.hasOwnProperty.call(table, a.name) ? table[a.name] : null;
        if (typeof fn !== "function") {
            console.error("eldur: page.js names no handler " + a.name);
        } else if (a.bound) {
            setOnBound(a.item, a.type, fn);
        } else {
            setOn(a.item, a.type, fn);
        }
    }
}

// A handler a script sets as an `on…` attribute's text, compiled beforehand
// since nothing compiles source at run time; the host names it by its text
// when the attribute is set (`attribute`).
var _handlerSources = Object.create(null);

function handlerSource(source, fn) {
    _handlerSources[source] = fn;
}

function _attributeHandler(item, type, source) {
    var fn = _handlerSources[source];
    if (typeof fn === "function") {
        setOn(item, type, fn);
    }
}

// Among the listeners where it was first set; a new function keeps the place.
// Setting null gives the place up (measured in Chromium).
function _setOnSlot(home, type, handler) {
    var m = _evRecord(home.store);
    var isFn = typeof handler === "function";
    m.onHandlers[type] = isFn ? handler : null;
    if (isFn && !m.onSlots[type]) {
        m.onSlots[type] = function(domEv) {
            if (m.onHandlers[type].call(this, domEv) === false) {
                domEv.preventDefault();
            }
        };
        _addListener(home, type, m.onSlots[type], undefined);
    } else if (!isFn && m.onSlots[type]) {
        _dropListener(home.store, type, m.onSlots[type]);
        m.onSlots[type] = null;
    }
}

// What an element's `on…` property reads.
function _onHandler(store, type) {
    var m = _evLists(store);
    var handler = m ? m.onHandlers[type] : null;
    return typeof handler === "function" ? handler : null;
}

// A browser's one event, which the host made: `path` is its targets from the
// target up, fixed when it started, `stores` the host's records of them. A
// target the host marked in `paged` hears only while the host says so (its
// page may have stopped being the document). Capture listeners from the root
// down, then the rest from the target up. Answers whether the event is still
// to have its default action.
function _dispatch(message) {
    var domEv = message.event;
    var path = message.path;
    var type = String(domEv.type);
    var down;
    var up;
    for (down = path.length - 1; down > 0 && !domEv._propagationStopped; --down) {
        _runListeners(message, down, "capture:" + type, 1);
    }
    if (!domEv._propagationStopped) {
        _runListeners(message, 0, "capture:" + type, 2);
    }
    if (!domEv._propagationStopped) {
        _runListeners(message, 0, type, 2);
    }
    for (up = 1; up < path.length && domEv.bubbles && !domEv._propagationStopped; ++up) {
        _runListeners(message, up, type, 3);
    }
    domEv.currentTarget = null;
    domEv.eventPhase = 0;
    domEv._path = [];
    return !domEv.defaultPrevented;
}

function _runListeners(message, at, key, phase) {
    var domEv = message.event;
    var target = message.path[at];
    var paged = message.paged[at];
    var heard = function() {
        return Host.eventHeard(message.gen, target, paged);
    };
    if (paged && !heard()) {
        return;
    }
    var store = message.stores[at];
    var m = _evLists(store);
    var list = m ? m.listeners[key] : null;
    if (!list || list.length === 0) {
        return;
    }
    domEv.currentTarget = target;
    domEv.eventPhase = phase;
    var onceList = m.once[key];
    var copy = list.slice();
    for (var i = 0; i < copy.length; ++i) {
        var fn = copy[i];
        if (paged && !heard()) {
            break;
        }
        // One removed by a listener before it runs does not run.
        if (list.indexOf(fn) === -1) {
            continue;
        }
        // Its own registration's, before a once listener's goes.
        var said = m.passive[key];
        var passive = said && said.has(fn) ? said.get(fn) : message.passiveByDefault[at];
        // A once listener that ran is removed as any other, its signal's record too.
        if (onceList && onceList.indexOf(fn) !== -1) {
            _dropListener(store, key, fn);
        }
        domEv._passive = passive;
        fn.call(target, domEv);
        // With no script under it, a listener's end is where promises run.
        if (message.native) {
            _microDrain();
        }
        domEv._passive = false;
        if (domEv._immediateStopped) {
            break;
        }
    }
}

// Events at nodes that are never drawn (a document a script made): their
// listeners are kept by the node, each with its capture flag.
// On the node, as `_evRecord` keeps them on the record.
function _nodeLists(node) {
    return node._realmListeners || null;
}

function _nodeListen(node, type, fn, options) {
    if (typeof fn !== "function" && !(fn && typeof fn.handleEvent === "function")) {
        return;
    }
    var capture = typeof options === "boolean" ? options : Boolean(options && options.capture);
    var once = Boolean(options && typeof options === "object" && options.once);
    var list = node._realmListeners || (node._realmListeners = []);
    for (var i = 0; i < list.length; ++i) {
        if (list[i].type === String(type) && list[i].fn === fn && list[i].capture === capture) {
            return;
        }
    }
    list.push({ type: String(type), fn: fn, capture: capture, once: once, removed: false });
}

function _nodeUnlisten(node, type, fn, options) {
    var capture = typeof options === "boolean" ? options : Boolean(options && options.capture);
    var list = _nodeLists(node) || [];
    for (var i = 0; i < list.length; ++i) {
        var l = list[i];
        if (l.type === String(type) && l.fn === fn && l.capture === capture) {
            l.removed = true;
            list.splice(i, 1);
            return;
        }
    }
}

// The host has set the target and the path (DOM §2.9 "dispatch").
function _nodeDispatch(message) {
    var ev = message.event;
    var path = message.path;
    var target = path[0];
    for (var i = path.length - 1; i >= 1 && !ev._propagationStopped; --i) {
        ev.eventPhase = 1;
        _nodeInvoke(path[i], ev, true);
    }
    if (!ev._propagationStopped) {
        ev.eventPhase = 2;
        _nodeInvoke(target, ev, null);
    }
    if (ev.bubbles) {
        for (var j = 1; j < path.length && !ev._propagationStopped; ++j) {
            ev.eventPhase = 3;
            _nodeInvoke(path[j], ev, false);
        }
    }
    return !ev.defaultPrevented;
}

// The listeners of `node` for the phase: capture ones (`capture` true),
// bubble ones (false), or all at the target (null).
function _nodeInvoke(node, ev, capture) {
    ev.currentTarget = node;
    var list = _nodeLists(node);
    if (!list) {
        return;
    }
    var snapshot = list.slice();
    for (var i = 0; i < snapshot.length; ++i) {
        var l = snapshot[i];
        if (l.removed || l.type !== ev.type || (capture !== null && l.capture !== capture)) {
            continue;
        }
        if (l.once) {
            _nodeUnlisten(node, l.type, l.fn, l.capture);
        }
        try {
            if (typeof l.fn === "function") {
                l.fn.call(node, ev);
            } else {
                l.fn.handleEvent(ev);
            }
        } catch (e) {
            console.warn("eldur: uncaught exception in a listener: " + (e && e.message ? e.message : e));
        }
        if (ev._immediateStopped) {
            return;
        }
    }
}

// ---------------------------------------------------------------------------
// Mutation observers (DOM 4.3). The host keeps who observes what (it reads the
// tree) and makes the records; the observer, its records, the one microtask
// that notifies every observer, and the callbacks are the realm's.
// ---------------------------------------------------------------------------

var _MO_ROUNDS = 1000;
var _mo = _moFresh();

function _moFresh() {
    return { pending: [], queued: false, nextId: 0, cause: null, chained: false, rounds: 0, stopped: false };
}

function MutationObserver(callback) {
    if (typeof callback !== "function") {
        throw new TypeError("Failed to construct 'MutationObserver': parameter 1 is not of type 'Function'.");
    }
    var self = this instanceof MutationObserver ? this : Object.create(MutationObserver.prototype);
    self._cb = callback;
    self._page = Host.portPage();
    self._id = ++_mo.nextId;
    self._records = [];
    return self;
}

MutationObserver.prototype.observe = function(target, options) {
    Host.mutationTarget(target);
    var o = options || {};
    var opts = {
        childList: Boolean(o.childList),
        attributes: o.attributes !== undefined ? Boolean(o.attributes) : o.attributeOldValue !== undefined || o.attributeFilter !== undefined,
        characterData: o.characterData !== undefined ? Boolean(o.characterData) : o.characterDataOldValue !== undefined,
        subtree: Boolean(o.subtree),
        attributeOldValue: Boolean(o.attributeOldValue),
        characterDataOldValue: Boolean(o.characterDataOldValue),
        attributeFilter: o.attributeFilter !== undefined ? Array.prototype.map.call(o.attributeFilter, String) : null
    };
    var fail = "Failed to execute 'observe' on 'MutationObserver': ";
    if (!opts.childList && !opts.attributes && !opts.characterData) {
        throw new TypeError(fail + "The options object must set at least one of 'attributes', 'characterData', or 'childList' to true.");
    }
    if (opts.attributeOldValue && !opts.attributes) {
        throw new TypeError(fail + "The options object may only set 'attributeOldValue' to true when 'attributes' is true or not present.");
    }
    if (opts.attributeFilter && !opts.attributes) {
        throw new TypeError(fail + "The options object may only set 'attributeFilter' when 'attributes' is true or not present.");
    }
    if (opts.characterDataOldValue && !opts.characterData) {
        throw new TypeError(fail + "The options object may only set 'characterDataOldValue' to true when 'characterData' is true or not present.");
    }
    Host.mutationObserve(this, target, opts);
};

MutationObserver.prototype.disconnect = function() {
    Host.mutationDisconnect(this);
    this._records = [];
};

MutationObserver.prototype.takeRecords = function() {
    var out = this._records;
    this._records = [];
    return out;
};

// `mutations`: records the host made, each with its observer.
function _moRecords(queued) {
    for (var k = 0; k < queued.length; ++k) {
        var obs = queued[k][0];
        obs._records.push(queued[k][1]);
        if (_mo.pending.indexOf(obs) < 0) {
            _mo.pending.push(obs);
        }
    }
    // Whether this notification holds a record the last one's callbacks made,
    // directly or through promises they began. A chain an older callback
    // began is not: it goes on outside the loop the guard is for. Any one
    // such record counts, whoever queued the notification first.
    var chained = _mo.cause !== null && _micro.cause === _mo.cause;
    if (!_mo.queued) {
        _mo.queued = true;
        _mo.chained = chained;
        // Every page's observers are in it: the page that mutated first may go
        // before it runs, and each callback is bound to its own page in it.
        _microEnqueue(_moNotify, 0);
    } else if (chained) {
        _mo.chained = true;
    }
}

// `mutationsTaken`: an operation that threw moved nothing.
function _moTakeBack(queued) {
    queued.forEach(function(q) {
        var at = q[0]._records.indexOf(q[1]);
        if (at >= 0) {
            q[0]._records.splice(at, 1);
        }
    });
}

function _moNotify() {
    _mo.queued = false;
    var list = _mo.pending.sort(function(a, b) { return a._id - b._id; });
    _mo.pending = [];
    // A callback whose own change is always a new record is a loop a browser
    // runs until the tab is killed, awaiting or not. Only notifications the
    // previous one's callbacks made count, so other code making records, however many times,
    // never trips it; past a thousand in a row, the records go.
    if (!_mo.chained) {
        _mo.rounds = 0;
        _mo.stopped = false;
    }
    _mo.chained = false;
    if (++_mo.rounds > _MO_ROUNDS) {
        if (!_mo.stopped) {
            _mo.stopped = true;
            console.error("eldur: MutationObserver callbacks made new records for " + _MO_ROUNDS
                + " notifications in a row; their records are dropped");
        }
        list.forEach(function(obs) { obs._records = []; });
        return;
    }
    var cause = _micro.cause;
    // Each notification's callbacks, and every job they queue, run under a
    // cause of its own.
    _mo.cause = {};
    _micro.cause = _mo.cause;
    try {
        for (var i = 0; i < list.length; ++i) {
            var records = list[i].takeRecords();
            if (records.length === 0) {
                continue;
            }
            try {
                _inPage(list[i]._page, list[i]._cb, list[i], [records, list[i]]);
            } catch (err) {
                console.error(err && err.stack ? err.stack : err);
            }
        }
    } finally {
        _micro.cause = cause;
    }
}

// ---------------------------------------------------------------------------
// Resize and intersection observers. The host measures (it lays out) and keeps
// what each target last was, in a machine of its own; the observer and its
// callback are the realm's, which the host posts what it found (`observed`).
// ---------------------------------------------------------------------------

function ResizeObserver(callback) {
    if (typeof callback !== "function") {
        throw new TypeError("Failed to construct 'ResizeObserver': parameter 1 is not of type 'Function'.");
    }
    var self = this instanceof ResizeObserver ? this : Object.create(ResizeObserver.prototype);
    self._cb = callback;
    self._page = Host.portPage();
    self._m = Host.resizeObserverMake(self);
    return self;
}

ResizeObserver.prototype.observe = function(target, options) {
    this._m.observe(target, options);
};

ResizeObserver.prototype.unobserve = function(target) {
    this._m.unobserve(target);
};

ResizeObserver.prototype.disconnect = function() {
    this._m.disconnect();
};

function IntersectionObserver(callback, options) {
    if (typeof callback !== "function") {
        throw new TypeError("Failed to construct 'IntersectionObserver': parameter 1 is not of type 'Function'.");
    }
    var self = this instanceof IntersectionObserver ? this : Object.create(IntersectionObserver.prototype);
    self._cb = callback;
    self._page = Host.portPage();
    var m = self._m = Host.intersectionObserverMake(self, options);
    Object.defineProperty(self, "root", { value: m.root, enumerable: true });
    Object.defineProperty(self, "rootMargin", { value: m.rootMargin, enumerable: true });
    Object.defineProperty(self, "thresholds", { value: Object.freeze(m.thresholds.slice()), enumerable: true });
    return self;
}

IntersectionObserver.prototype.observe = function(target) {
    this._m.observe(target);
};

IntersectionObserver.prototype.unobserve = function(target) {
    this._m.unobserve(target);
};

IntersectionObserver.prototype.disconnect = function() {
    this._m.disconnect();
};

IntersectionObserver.prototype.takeRecords = function() {
    return this._m.takeRecords();
};

// `observed`: what a resize or intersection observer's machine found.
function _observed(observer, entries) {
    try {
        _inPage(observer._page, observer._cb, observer, [entries, observer]);
    } catch (err) {
        console.error(err && err.stack ? err.stack : err);
    }
}

// ---------------------------------------------------------------------------
// fetch: the promise and the response are the realm's; the host makes the
// request and posts what came back (`response`).
// ---------------------------------------------------------------------------

var _fetches = {};
var _fetchNext = 1;

function fetch(input, initOpts) {
    var url = String(input);
    var opts = initOpts || {};
    var method = opts.method ? String(opts.method).toUpperCase() : "GET";
    var headers = [];
    if (opts.headers && typeof opts.headers === "object") {
        Object.keys(opts.headers).forEach(function(h) {
            headers.push([h, String(opts.headers[h])]);
        });
    }
    var body = opts.body !== undefined && opts.body !== null ? opts.body : null;
    return new Promise(function(resolve, reject) {
        var id = _fetchNext++;
        _fetches[id] = { resolve: resolve, reject: reject, url: url, page: Host.portPage() };
        Host.fetchStart(id, method, url, headers, body);
    });
}

// XMLHttpRequest's `getResponseHeader` over the headers' text: a name's
// values, in order, joined by ", ".
function _fetchHeader(text, name) {
    var want = String(name).toLowerCase();
    var found = [];
    text.split(/\r?\n/).forEach(function(line) {
        var at = line.indexOf(":");
        if (at > 0 && line.slice(0, at).trim().toLowerCase() === want) {
            found.push(line.slice(at + 1).trim());
        }
    });
    return found.length > 0 ? found.join(", ") : null;
}

function _fetchResponse(message) {
    var f = _fetches[message.id];
    if (!f) {
        return;
    }
    delete _fetches[message.id];
    // Settled in the page that asked, so what it runs next is in its document.
    _inPage(f.page, function() {
        if (message.failed) {
            f.reject(new TypeError(message.reason || "Network request failed for " + f.url));
            return;
        }
        var bodyText = message.body;
        var bytes = message.bytes;
        var ok = message.status >= 200 && message.status < 300;
        function header(name) {
            return _fetchHeader(message.headers, name);
        }
        // What reads the body settles at once: the bytes are here already.
        f.resolve({
            ok: ok,
            status: message.status,
            statusText: message.statusText || (ok ? "OK" : ""),
            url: f.url,
            headers: {
                get: function(name) { return header(name); }
            },
            text: function() {
                return Promise.resolve(bodyText);
            },
            json: function() {
                return new Promise(function(res) { res(JSON.parse(bodyText)); });
            },
            blob: function() {
                var type = header("content-type");
                return Promise.resolve(Host._blobMake(bytes, type === null ? "" : type));
            },
            arrayBuffer: function() {
                return Promise.resolve(new Uint8Array(bytes).buffer);
            },
            bytes: function() {
                return Promise.resolve(new Uint8Array(bytes));
            }
        });
    });
}

// ---------------------------------------------------------------------------
// Traversal (DOM 6): NodeIterator and TreeWalker. Their filters are page
// code, so the walkers are the realm's; they read the tree through the nodes'
// own DOM properties (docs/spec/script-worker.md, Host→page call sites).
// ---------------------------------------------------------------------------

function _travRoot(root) {
    if (!root || typeof root !== "object" || root.nodeType === undefined) {
        throw new TypeError("parameter 1 is not of type 'Node'");
    }
    return root;
}

function _travIsInclusiveAncestor(a, b) {
    for (var n = b; n; n = n.parentNode) {
        if (n === a) {
            return true;
        }
    }
    return false;
}

function _travFollowing(node, root) {
    if (node.firstChild) {
        return node.firstChild;
    }
    for (var n = node; n && n !== root; n = n.parentNode) {
        if (n.nextSibling) {
            return n.nextSibling;
        }
    }
    return null;
}

function _travPreceding(node, root) {
    if (node === root) {
        return null;
    }
    var prev = node.previousSibling;
    if (prev) {
        while (prev.lastChild) {
            prev = prev.lastChild;
        }
        return prev;
    }
    return node.parentNode;
}

// DOM's "filter": FILTER_ACCEPT, _REJECT or _SKIP for `node`.
function _travFilter(walker, node) {
    if (walker._active) {
        throw new DOMException("the filter is already running", "InvalidStateError");
    }
    var bit = 1 << (node.nodeType - 1);
    if ((walker.whatToShow & bit) === 0) {
        return 3;
    }
    var filter = walker.filter;
    if (filter === null || filter === undefined) {
        return 1;
    }
    walker._active = true;
    var result;
    try {
        result = typeof filter === "function" ? filter.call(undefined, node) : filter.acceptNode(node);
    } finally {
        walker._active = false;
    }
    return Number(result);
}

function _TravIterator(root, whatToShow, filter) {
    this.root = _travRoot(root);
    this.referenceNode = this.root;
    this.pointerBeforeReferenceNode = true;
    this.whatToShow = whatToShow === undefined ? 0xFFFFFFFF : (Number(whatToShow) >>> 0);
    this.filter = filter === undefined ? null : filter;
    this._active = false;
    // The host tells the realm before it removes a node of the document
    // (`removing`), for the pre-removing steps. The list is on the document,
    // as the listener lists are on their records (§ Events): it lives as long
    // as the iterators can be reached through it.
    var doc = root.nodeType === 9 ? root : root.ownerDocument;
    if (doc && Host.traversalWatch(doc)) {
        (doc._realmIterators || (doc._realmIterators = [])).push(this);
    }
}

// The node being filtered is a pointer like the reference, which a filter
// that removes it moves as well (as Blink and WebKit have it; DOM's
// traverse keeps it in a local, which a removal would strand outside the
// tree).
_TravIterator.prototype._traverse = function(forward) {
    var c = this._candidate = { node: this.referenceNode, before: this.pointerBeforeReferenceNode };
    try {
        for (;;) {
            if (forward) {
                if (!c.before) {
                    var next = _travFollowing(c.node, this.root);
                    if (!next) {
                        return null;
                    }
                    c.node = next;
                } else {
                    c.before = false;
                }
            } else if (c.before) {
                var prev = _travPreceding(c.node, this.root);
                if (!prev) {
                    return null;
                }
                c.node = prev;
            } else {
                c.before = true;
            }
            var node = c.node;
            if (_travFilter(this, node) === 1) {
                this.referenceNode = c.node;
                this.pointerBeforeReferenceNode = c.before;
                return node;
            }
        }
    } finally {
        this._candidate = null;
    }
};

_TravIterator.prototype.nextNode = function() {
    return this._traverse(true);
};

_TravIterator.prototype.previousNode = function() {
    return this._traverse(false);
};

_TravIterator.prototype.detach = function() {};

// DOM's "NodeIterator pre-removing steps", for the reference and for the
// node being filtered.
function _travPreRemove(it, removed) {
    var ref = { node: it.referenceNode, before: it.pointerBeforeReferenceNode };
    _travMovePointer(it.root, ref, removed);
    it.referenceNode = ref.node;
    it.pointerBeforeReferenceNode = ref.before;
    if (it._candidate) {
        _travMovePointer(it.root, it._candidate, removed);
    }
}

function _travMovePointer(root, ptr, removed) {
    if (!_travIsInclusiveAncestor(removed, ptr.node) || removed === root) {
        return;
    }
    if (ptr.before) {
        var next = null;
        for (var n = removed; n && n !== root; n = n.parentNode) {
            if (n.nextSibling) {
                next = n.nextSibling;
                break;
            }
        }
        if (next && _travIsInclusiveAncestor(root, next)) {
            ptr.node = next;
            return;
        }
        ptr.before = false;
    }
    var prev = removed.previousSibling;
    if (!prev) {
        ptr.node = removed.parentNode;
        return;
    }
    while (prev.lastChild) {
        prev = prev.lastChild;
    }
    ptr.node = prev;
}

function _TravWalker(root, whatToShow, filter) {
    this.root = _travRoot(root);
    this._current = this.root;
    this.whatToShow = whatToShow === undefined ? 0xFFFFFFFF : (Number(whatToShow) >>> 0);
    this.filter = filter === undefined ? null : filter;
    this._active = false;
}

Object.defineProperty(_TravWalker.prototype, "currentNode", {
    get: function() { return this._current; },
    set: function(node) {
        if (!node || typeof node !== "object" || node.nodeType === undefined) {
            throw new TypeError("the value is not of type 'Node'");
        }
        this._current = node;
    },
    configurable: true
});

_TravWalker.prototype.parentNode = function() {
    var node = this._current;
    while (node && node !== this.root) {
        node = node.parentNode;
        if (node && _travFilter(this, node) === 1) {
            this._current = node;
            return node;
        }
    }
    return null;
};

// DOM's "traverse children": `first` picks firstChild/nextSibling.
_TravWalker.prototype._children = function(first) {
    var node = first ? this._current.firstChild : this._current.lastChild;
    while (node) {
        var result = _travFilter(this, node);
        if (result === 1) {
            this._current = node;
            return node;
        }
        if (result === 3) {
            var child = first ? node.firstChild : node.lastChild;
            if (child) {
                node = child;
                continue;
            }
        }
        while (node) {
            var sibling = first ? node.nextSibling : node.previousSibling;
            if (sibling) {
                node = sibling;
                break;
            }
            var parent = node.parentNode;
            if (!parent || parent === this.root || parent === this._current) {
                return null;
            }
            node = parent;
        }
    }
    return null;
};

_TravWalker.prototype.firstChild = function() {
    return this._children(true);
};

_TravWalker.prototype.lastChild = function() {
    return this._children(false);
};

// DOM's "traverse siblings": `next` picks nextSibling/firstChild.
_TravWalker.prototype._siblings = function(next) {
    var node = this._current;
    if (node === this.root) {
        return null;
    }
    for (;;) {
        var sibling = next ? node.nextSibling : node.previousSibling;
        while (sibling) {
            node = sibling;
            var result = _travFilter(this, node);
            if (result === 1) {
                this._current = node;
                return node;
            }
            sibling = next ? node.firstChild : node.lastChild;
            if (result === 2 || !sibling) {
                sibling = next ? node.nextSibling : node.previousSibling;
            }
        }
        node = node.parentNode;
        if (!node || node === this.root) {
            return null;
        }
        if (_travFilter(this, node) === 1) {
            return null;
        }
    }
};

_TravWalker.prototype.nextSibling = function() {
    return this._siblings(true);
};

_TravWalker.prototype.previousSibling = function() {
    return this._siblings(false);
};

_TravWalker.prototype.previousNode = function() {
    var node = this._current;
    while (node !== this.root) {
        var sibling = node.previousSibling;
        while (sibling) {
            node = sibling;
            var result = _travFilter(this, node);
            while (result !== 2 && node.lastChild) {
                node = node.lastChild;
                result = _travFilter(this, node);
            }
            if (result === 1) {
                this._current = node;
                return node;
            }
            sibling = node.previousSibling;
        }
        if (node === this.root || !node.parentNode) {
            return null;
        }
        node = node.parentNode;
        if (_travFilter(this, node) === 1) {
            this._current = node;
            return node;
        }
    }
    return null;
};

_TravWalker.prototype.nextNode = function() {
    var node = this._current;
    var result = 1;
    for (;;) {
        while (result !== 2 && node.firstChild) {
            node = node.firstChild;
            result = _travFilter(this, node);
            if (result === 1) {
                this._current = node;
                return node;
            }
        }
        var sibling = null;
        var temp = node;
        while (temp) {
            if (temp === this.root) {
                return null;
            }
            sibling = temp.nextSibling;
            if (sibling) {
                node = sibling;
                break;
            }
            temp = temp.parentNode;
        }
        if (!temp) {
            return null;
        }
        result = _travFilter(this, node);
        if (result === 1) {
            this._current = node;
            return node;
        }
    }
};

// DOM's "NodeIterator pre-removing steps" for every iterator of `doc`.
function _travRemoving(doc, node) {
    var list = doc._realmIterators;
    for (var i = 0; list && i < list.length; ++i) {
        _travPreRemove(list[i], node);
    }
}

function createNodeIterator(root, whatToShow, filter) {
    return new _TravIterator(root, whatToShow, filter);
}

function createTreeWalker(root, whatToShow, filter) {
    return new _TravWalker(root, whatToShow, filter);
}

// ---------------------------------------------------------------------------
// Custom elements (HTML §4.13): the registry's constructors, their runs and
// the lifecycle callbacks are page code, so they are the realm's
// (docs/spec/script-worker.md, Host→page call sites). The host knows each
// definition by its name and observed attributes, finds the elements to
// upgrade, keeps the reaction queues in the order DOM gives, and posts
// `upgrade` and `reaction`.
// ---------------------------------------------------------------------------

function _ceFresh() {
    // `ctors`: each defined name's constructor. `upgrading`: the element the
    // next `HTMLElement` constructor call becomes.
    return { ctors: {}, waiting: {}, upgrading: null };
}
var _ce = _ceFresh();

var _CE_RESERVED = {
    "annotation-xml": true, "color-profile": true, "font-face": true, "font-face-src": true,
    "font-face-uri": true, "font-face-format": true, "font-face-name": true, "missing-glyph": true
};

function _ceError(name, message) {
    var err = new Error(message);
    err.name = name;
    return err;
}

function _ceValidName(name) {
    return /^[a-z](?:[-.0-9_a-z]|[^\x00-\x7f])*-(?:[-.0-9_a-z]|[^\x00-\x7f])*$/.test(name)
        && !_CE_RESERVED[name];
}

function _ceNameOf(ctor) {
    for (var name in _ce.ctors) {
        if (_ce.ctors[name] === ctor) {
            return name;
        }
    }
    return null;
}

function HTMLElement() {
    var target = new.target;
    if (!target) {
        throw new TypeError("Failed to construct 'HTMLElement': Please use the 'new' operator, this DOM object constructor cannot be called as a function.");
    }
    var w = _ce.upgrading;
    _ce.upgrading = null;
    if (!w) {
        var name = _ceNameOf(target);
        if (name === null) {
            throw new TypeError("Illegal constructor");
        }
        w = Host.ceMake(name);
    }
    Object.setPrototypeOf(w, target.prototype);
    // The class's members win over the element's, as they would over
    // HTMLElement.prototype's in a browser: the element holds its DOM
    // properties itself, so the ones the class declares go.
    for (var proto = target.prototype; proto && proto !== HTMLElement.prototype; proto = Object.getPrototypeOf(proto)) {
        var names = Object.getOwnPropertyNames(proto);
        for (var i = 0; i < names.length; ++i) {
            if (names[i] !== "constructor" && Object.prototype.hasOwnProperty.call(w, names[i])) {
                delete w[names[i]];
            }
        }
    }
    return w;
}

// Every element is an HTMLElement to `instanceof`, not only custom ones.
Object.defineProperty(HTMLElement, Symbol.hasInstance, {
    value: function(obj) {
        return !!(obj && typeof obj === "object" && obj.__eldurWrapper && obj.nodeType === 1);
    }
});

// The host's `upgrade`: runs the constructor of `name` for `element`, and
// answers whether it made that element. One that throws is reported.
function _ceUpgrade(element, name) {
    var ctor = _ce.ctors[name];
    _ce.upgrading = element;
    try {
        var made = new ctor();
        if (made !== element) {
            throw new TypeError("Failed to construct '" + name + "': the constructor did not return the element");
        }
        return true;
    } catch (err) {
        Host._ceReport(err);
        return false;
    } finally {
        _ce.upgrading = null;
    }
}

// The host's `reaction`: a lifecycle callback, if the element has one.
function _ceReaction(element, method, args) {
    if (typeof element[method] !== "function") {
        return;
    }
    try {
        element[method].apply(element, args);
    } catch (err) {
        Host._ceReport(err);
    }
}

var customElements = {
    define: function(name, ctor, options) {
        name = String(name);
        if (typeof ctor !== "function") {
            throw new TypeError("Failed to execute 'define' on 'CustomElementRegistry': The provided value is not of type 'CustomElementConstructor'.");
        }
        if (!_ceValidName(name)) {
            throw _ceError("SyntaxError", "Failed to execute 'define' on 'CustomElementRegistry': \"" + name + "\" is not a valid custom element name");
        }
        if (Object.prototype.hasOwnProperty.call(_ce.ctors, name)) {
            throw _ceError("NotSupportedError", "Failed to execute 'define' on 'CustomElementRegistry': the name \"" + name + "\" has already been used with this registry");
        }
        if (_ceNameOf(ctor) !== null) {
            throw _ceError("NotSupportedError", "Failed to execute 'define' on 'CustomElementRegistry': this constructor has already been used with this registry");
        }
        if (options && options.extends !== undefined) {
            Host.unsupported("customElements.define() with { extends } (customized built-in elements)");
            return;
        }
        // Read and made strings here: only the names cross.
        var observed = ctor.observedAttributes;
        observed = observed ? Array.prototype.slice.call(observed).map(function(a) { return String(a).toLowerCase(); }) : [];
        _ce.ctors[name] = ctor;
        Host.ceDefine(name, observed);
        var waiting = _ce.waiting[name];
        if (waiting) {
            delete _ce.waiting[name];
            waiting.resolve(ctor);
        }
    },
    get: function(name) {
        name = String(name);
        return Object.prototype.hasOwnProperty.call(_ce.ctors, name) ? _ce.ctors[name] : undefined;
    },
    getName: function(ctor) {
        return _ceNameOf(ctor);
    },
    whenDefined: function(name) {
        name = String(name);
        if (!_ceValidName(name)) {
            return Promise.reject(_ceError("SyntaxError", "Failed to execute 'whenDefined' on 'CustomElementRegistry': \"" + name + "\" is not a valid custom element name"));
        }
        if (Object.prototype.hasOwnProperty.call(_ce.ctors, name)) {
            return Promise.resolve(_ce.ctors[name]);
        }
        if (!_ce.waiting[name]) {
            var entry = {};
            entry.promise = new Promise(function(resolve) { entry.resolve = resolve; });
            _ce.waiting[name] = entry;
        }
        return _ce.waiting[name].promise;
    },
    upgrade: function(root) {
        Host.ceUpgradeTree(root);
    }
};

// ---------------------------------------------------------------------------
// The port: what the host says to the realm, and what the realm hands it.
// ---------------------------------------------------------------------------

// Runs `fn` in page `page` (a number `Host.portPage()` gave; 0 for no page in
// particular), as a covered page's own code runs in its own document. A page
// that has gone runs nothing.
function _inPage(page, fn, self, args) {
    if (!page) {
        return fn.apply(self, args);
    }
    if (!Host.portEnter(page)) {
        return undefined;
    }
    try {
        return fn.apply(self, args);
    } finally {
        Host.portLeave();
    }
}

// A message from the host: in one thread this runs before `post` returns, in
// a worker it runs when it comes. Only an event (whether its default action
// is still to be done) and an upgrade (whether the constructor made the
// element) have an answer, which in a worker comes back as a message of its
// own.
function _receive(message) {
    switch (message.kind) {
    case "microtasks":
        // A checkpoint: the host has run a callback and the page's jobs run now.
        _microDrain();
        break;
    case "timer":
        _timerRunOne();
        break;
    case "frame":
        _frameRun(message.timestamp);
        break;
    case "event":
        return _dispatch(message);
    case "nodeEvent":
        return _nodeDispatch(message);
    case "mutations":
        _moRecords(message.queued);
        break;
    case "mutationsTaken":
        _moTakeBack(message.queued);
        break;
    case "observed":
        _observed(message.observer, message.entries);
        break;
    case "response":
        _fetchResponse(message);
        break;
    case "upgrade":
        return _ceUpgrade(message.element, message.name);
    case "reaction":
        _ceReaction(message.element, message.method, message.args);
        break;
    case "handlerAttributes":
        _handlerAttributes(message.table, message.attributes);
        break;
    case "attribute":
        _attributeHandler(message.item, message.type, message.source);
        break;
    case "removing":
        _travRemoving(message.doc, message.node);
        break;
    case "forget":
        _forgetListeners(message.store);
        break;
    case "reset":
        // A job, timer or frame callback the last page queued would run in
        // the next one's document.
        _micro.queue = [];
        _micro.cause = null;
        _rej.soon = [];
        _timers = [];
        _rafQueue = [];
        _mo = _moFresh();
        _fetches = {};
        _ce = _ceFresh();
        break;
    default:
        console.error("eldur: the realm has no message " + message.kind);
    }
    return undefined;
}

// The host still runs some page code itself (custom element reactions,
// animations, a frame's scripts; docs/spec/script-worker.md, Host→page call
// sites): until
// those move here it makes the page's promises, queues its jobs and its tasks
// with what the realm hands it.
Host.portConnect(_receive, {
    Promise: Promise,
    setTimeout: setTimeout,
    enqueue: _microEnqueue,
    // What the host's own objects (a node wrapper's `addEventListener` and
    // `on…`, an `EventTarget`, a never-drawn node) still call.
    events: {
        listen: listen,
        listenBound: listenBound,
        unlisten: unlisten,
        setOn: setOn,
        setOnBound: setOnBound,
        addListener: _addListener,
        onHandler: _onHandler,
        nodeListen: _nodeListen,
        nodeUnlisten: _nodeUnlisten
    },
    traversal: {
        createNodeIterator: createNodeIterator,
        createTreeWalker: createTreeWalker
    },
    window: {
        HTMLElement: HTMLElement,
        customElements: customElements,
        fetch: fetch,
        MutationObserver: MutationObserver,
        ResizeObserver: ResizeObserver,
        IntersectionObserver: IntersectionObserver,
        Promise: Promise,
        queueMicrotask: queueMicrotask,
        structuredClone: structuredClone,
        setTimeout: setTimeout,
        clearTimeout: clearTimeout,
        setInterval: setInterval,
        clearInterval: clearInterval,
        requestAnimationFrame: requestAnimationFrame,
        cancelAnimationFrame: cancelAnimationFrame
    }
});
