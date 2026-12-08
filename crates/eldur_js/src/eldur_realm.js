.pragma library
.import "eldur_runtime.js" as Host

// The page realm (docs/spec/script-worker.md): what page.js names as `Eldur`.

// ---------------------------------------------------------------------------
// The membrane (docs/spec/script-worker.md, The membrane). Page code holds the
// realm's objects only. A host object the page reaches is a shell here: an
// object with the realm's prototype for its interface, holding the host's
// object as its handle (`_H`), and whatever the page sets on it. What the
// shell and its prototypes do not have is the host's, found by name through
// one Proxy at the end of every chain (`_FWD`). One shell per host object, so
// `===` holds: the host keeps it on the object (`Host.PORT_SHELL`), the
// map from handle to shell; the shell's `_H` is the map back.
//
// What crosses to the host is the host's again (a shell's handle), a copy
// (data), or a handle of the realm's own (a function, an observer), which
// the host can only hand back.
// ---------------------------------------------------------------------------

var _H = Symbol("eldur.handle");
// A realm object's handle at the host, and back.
var _REF = Symbol("eldur.ref");
var _REF_OF = Symbol("eldur.refOf");
// A static list's interface.
var _LIST = Symbol("eldur.list");
// A window's (a frame's view's) shell: its methods, one per name.
var _VIEW = Symbol("eldur.view");
// A node's record in the realm's mirror of the tree (docs/spec/script-worker.md,
// Stage 2): every node the realm made and the host has not yet, and a node of
// the host's whose children the realm has changed since the last flush.
var _M = Symbol("eldur.mirror");
// What `this` is in a function called bare.
var _GLOBAL = (function() { return this; })();
var _SHELL = Host.PORT_SHELL;
var _HOME = Host.PORT_HOME;
var _objectProto = Object.prototype;
var _hasOwn = Object.prototype.hasOwnProperty;
// Called as Object.prototype's: a realm prototype's own `isPrototypeOf` is
// the host's, through the Proxy at the end of its chain (`_askProxy`).
var _isProtoOf = Object.prototype.isPrototypeOf;

// Shells of host objects that take no new property.
var _sealedShells = new Map();

// Every call and read the realm makes of the host for the page, counted
// (`Eldur._crossings`). Each but the reads the mirror's writes cannot change
// (`_quietGetter`, `_quietMethod`) first tells the host what the realm has
// put in its nodes and not yet told it (`_mirrorFlush`): the host answers,
// and does, as if each of the page's calls had gone to it.
var _crossings = 0;
// What the host answered to the reads that change nothing (`_quietGetter`,
// `getElementById`), by name and handle, kept while the host can have changed
// nothing since: the realm keeps the parts of the host's tree it reads, and
// reads them again only once the host may have moved them. That is after any
// other call to the host (`_cross`) or one that runs the host's own work
// (`_hostRuns`), when the host calls the realm and when that returns
// (`_receive`), and at the end of the turn, as the host's own memory of its
// parents and children (`_parentSeenFresh`). Acid3's test 26 reads the same
// six nodes of the page thousands of times in one turn. A worker's realm
// keeps them the same way, by the numbers it names the host's nodes by.
var _hostMoved = 0;
var _seenAt = -1;
var _seen = null;
var _seenLater = false;

function _seenOf(key) {
    if (_seenAt !== _hostMoved) {
        _seenAt = _hostMoved;
        _seen = Object.create(null);
        if (!_seenLater) {
            _seenLater = true;
            Qt.callLater(_seenForget);
        }
    }
    var known = _seen[key];
    if (known === undefined) {
        known = _seen[key] = new Map();
    }
    return known;
}

function _seenForget() {
    _seenLater = false;
    ++_hostMoved;
}

// A call to the host that runs its own work, which may move its nodes.
function _hostRuns(f, self, args) {
    ++_hostMoved;
    try {
        return f.apply(self, args);
    } finally {
        ++_hostMoved;
    }
}

// The parents the realm holds nodes in, null when none (see `_mirrorHold`).
var _dirty = null;
// While a MutationObserver observes, each write goes to the host when made:
// its records are the host's, in the order of the writes.
var _moObserving = false;

function _cross() {
    ++_crossings;
    ++_hostMoved;
    if (_dirty !== null) {
        _mirrorFlush();
    }
}

function _keep(v, s) {
    var home = v[_HOME] || v;
    var kept = false;
    try {
        kept = Reflect.set(home, _SHELL, s);
    } catch (err) {
        kept = false;
    }
    if (!kept) {
        _sealedShells.set(v, s);
    }
    return s;
}

function _shell(v, proto) {
    // Not `{ __proto__: proto }`: Qt's V4 makes that an own property named
    // `__proto__`. A literal then setPrototypeOf costs QuickJS 0.02 µs more
    // than the literal and less than Object.create with defineProperty
    // (docs/spec/script-worker.md, A crossing's cost); a plain `s[_H] = v`
    // would reach the forwarding Proxy at the end of the chain.
    return _keep(v, Object.setPrototypeOf({ [_H]: v }, proto));
}

// A host value as the page holds it.
function toRealm(v) {
    if (v === null || (typeof v !== "object" && typeof v !== "function")) {
        return v;
    }
    var s = v[_SHELL];
    if (s !== undefined && s[_H] === v) {
        return s;
    }
    return _toRealmSlow(v, null);
}

var _kindProtos = Object.create(null);

function _toRealmSlow(v, memo) {
    // A node only the realm has: reading its handle would hand it to the host.
    var mr = v[_M];
    if (mr !== undefined && mr !== null && mr.h === null) {
        return v;
    }
    // Already the page's: a generated function Main.qml calls converts its
    // event, which the realm may hand it as its own.
    if (v[_H] !== undefined) {
        return v;
    }
    var o = v[_REF_OF];
    if (o !== undefined) {
        return o;
    }
    if (_sealedShells.size > 0 && _sealedShells.has(v)) {
        return _sealedShells.get(v);
    }
    // A host function needs no description: the realm's names for the
    // host's (`_fwd`) are made as it loads, before a host that is only the
    // port could describe anything.
    if (typeof v === "function") {
        return _callable(v);
    }
    var kind = Host.portDescribe(v);
    var proto = _kindProtos[kind];
    if (proto !== undefined) {
        return _shell(v, proto);
    }
    switch (kind) {
    case "function":
        return _callable(v);
    case "array":
        return _copyList(v, memo, null);
    case "list:NodeList":
        return _copyList(v, memo, "NodeList");
    case "list:HTMLCollection":
        return _copyList(v, memo, "HTMLCollection");
    case "item":
        var w = Host.wrap(v);
        return w === v ? v : toRealm(w);
    case "error":
        return v;
    case "promise":
        return _portPromise(v);
    case "shell":
        return _shell(v, _FWD);
    case "view":
        var vs = _shell(v, EventTarget.prototype);
        Object.defineProperty(vs, _VIEW, { value: Object.create(null) });
        return vs;
    case "copy":
        return _copyToRealm(v, memo);
    }
    if (kind.indexOf("node:") === 0) {
        var iface = _IFACES[kind.slice(5)];
        proto = iface ? iface.prototype : _FWD;
        _kindProtos[kind] = proto;
        return _shell(v, proto);
    }
    if (kind.indexOf("open:") === 0) {
        return _openShell(v, _IFACES[kind.slice(5)]);
    }
    return v;
}

function _memoOf(memo) {
    return memo || new Map();
}

// A host array, as the realm's; a static NodeList or HTMLCollection is one
// still, with its `item` (and `namedItem`) and its interface.
function _copyList(v, memo, iface) {
    memo = _memoOf(memo);
    if (memo.has(v)) {
        return memo.get(v);
    }
    var out = new Array(v.length);
    memo.set(v, out);
    for (var i = 0; i < v.length; ++i) {
        // A hole stays one, as structured clone keeps it.
        if (i in v) {
            out[i] = _toRealmIn(v[i], memo);
        }
    }
    if (iface) {
        var hidden = function(name, value) {
            Object.defineProperty(out, name, { value: value, writable: true, configurable: true });
        };
        hidden(_LIST, iface);
        hidden("item", _listItem);
        if (iface === "HTMLCollection") {
            hidden("forEach", undefined);
            hidden("namedItem", function(name) { return toRealm(v.namedItem(String(name))); });
            // A form's elements by id and name (`form.elements.csrf`).
            Object.getOwnPropertyNames(v).forEach(function(name) {
                var d = Object.getOwnPropertyDescriptor(v, name);
                if (!(name in out) && "value" in d && typeof d.value !== "function") {
                    hidden(name, _toRealmIn(d.value, memo));
                }
            });
        }
    }
    // A frozen array (an event's `streams`) is one still.
    if (Object.isFrozen(v)) {
        Object.freeze(out);
    }
    return out;
}

function _listItem(idx) {
    var n = Number(idx);
    return isNaN(n) || n < 0 || n >= this.length ? null : this[n] || null;
}

function _toRealmIn(v, memo) {
    if (v === null || (typeof v !== "object" && typeof v !== "function")) {
        return v;
    }
    var s = v[_SHELL];
    if (s !== undefined && s[_H] === v) {
        return s;
    }
    return _toRealmSlow(v, memo);
}

// Data: copied, as a worker's message is.
function _copyToRealm(v, memo) {
    memo = _memoOf(memo);
    if (memo.has(v)) {
        return memo.get(v);
    }
    var out;
    if (v instanceof Date) {
        out = new Date(v.getTime());
    } else if (v instanceof RegExp) {
        out = new RegExp(v.source, v.flags);
    } else if (ArrayBuffer.isView(v)) {
        out = _copyView(v, memo);
    } else if (v instanceof ArrayBuffer) {
        out = _copyBuffer(v, memo);
    } else if (v instanceof Map) {
        out = new Map();
        memo.set(v, out);
        v.forEach(function(value, key) { out.set(_toRealmIn(key, memo), _toRealmIn(value, memo)); });
        return out;
    } else if (v instanceof Set) {
        out = new Set();
        memo.set(v, out);
        v.forEach(function(value) { out.add(_toRealmIn(value, memo)); });
        return out;
    } else {
        out = {};
        memo.set(v, out);
        var keys = Object.keys(v);
        for (var i = 0; i < keys.length; ++i) {
            out[keys[i]] = _toRealmIn(v[keys[i]], memo);
        }
        return out;
    }
    memo.set(v, out);
    return out;
}

// A buffer and a view as structured clone copies them: a view keeps its
// type, offset and length over a copy of its whole buffer, and the views of
// one buffer share one copy, through `memo`.
function _copyBuffer(b, memo) {
    var out = memo.get(b);
    if (out === undefined) {
        out = b.slice(0);
        memo.set(b, out);
    }
    return out;
}

function _copyView(v, memo) {
    var buffer = _copyBuffer(v.buffer, memo);
    return v instanceof DataView
        ? new DataView(buffer, v.byteOffset, v.byteLength)
        : new v.constructor(buffer, v.byteOffset, v.length);
}

// A page value as the host is handed it.
function toHost(v) {
    if (v === null || (typeof v !== "object" && typeof v !== "function")) {
        return v;
    }
    var h = v[_H];
    if (h !== undefined) {
        return h;
    }
    return _toHostSlow(v, null);
}

function _toHostIn(v, memo) {
    if (v === null || (typeof v !== "object" && typeof v !== "function")) {
        return v;
    }
    var h = v[_H];
    if (h !== undefined) {
        return h;
    }
    return _toHostSlow(v, memo);
}

function _toHostSlow(v, memo) {
    var r = v[_REF];
    if (r !== undefined && r[_REF_OF] === v) {
        return r;
    }
    if (typeof v === "function") {
        return _fnToHost(v);
    }
    if (v instanceof Error) {
        return v;
    }
    memo = _memoOf(memo);
    if (memo.has(v)) {
        return memo.get(v);
    }
    var out;
    if (Array.isArray(v)) {
        out = new Array(v.length);
        memo.set(v, out);
        for (var i = 0; i < v.length; ++i) {
            if (i in v) {
                out[i] = _toHostIn(v[i], memo);
            }
        }
        return out;
    }
    if (Host.portIsItem(v)) {
        return v;
    }
    var proto = Object.getPrototypeOf(v);
    if (proto === _objectProto || proto === null) {
        out = {};
        memo.set(v, out);
        var keys = Object.keys(v);
        for (var k = 0; k < keys.length; ++k) {
            out[keys[k]] = _toHostIn(v[keys[k]], memo);
        }
        return out;
    }
    if (v instanceof Date || v instanceof RegExp || v instanceof Map || v instanceof Set || ArrayBuffer.isView(v)
        || v instanceof ArrayBuffer) {
        return v;
    }
    return _ref(v);
}

// What a realm object (an observer, a promise, a page's class instance) is
// at the host: a token, which comes back as the object.
// What the host holds of the realm's `v` that it hands back as it was: a
// host object's own handle, else a token for the page's (a promise, its
// reason).
function _handleOf(v) {
    if (v === null || (typeof v !== "object" && typeof v !== "function")) {
        return v;
    }
    var h;
    var r;
    try {
        h = v[_H];
        r = h === undefined ? v[_REF] : undefined;
    } catch (err) {
        // A proxy whose traps throw (a revoked one's all do) is page code
        // throwing where a thrown value or a rejection's is handed on: it
        // crosses as itself, by a token of its own.
        return _ref(v);
    }
    if (h !== undefined) {
        return h;
    }
    if (r !== undefined && r[_REF_OF] === v) {
        return r;
    }
    return _ref(v);
}

function _ref(v) {
    var token = {};
    Object.defineProperty(token, _REF_OF, { value: v });
    try {
        Object.defineProperty(v, _REF, { value: token, configurable: true });
    } catch (err) {
        // One that takes no property gets a token each time it crosses.
    }
    return token;
}

// A function never crosses (WorkerScript's rule, kept in one thread too):
// the host calls no page function, and a page function handed to the host
// is a DataCloneError, as `postMessage` gives (docs/spec/script-worker.md,
// The membrane).
function _fnToHost(fn) {
    throw new DOMException("Failed to execute 'postMessage': " + _fnText(fn) + " could not be cloned.", "DataCloneError");
}

function _fnText(fn) {
    var text = String(fn);
    return text.length > 60 ? text.slice(0, 57) + "..." : text;
}

// An argument or a value set: one with its own conversion (`toString`,
// `valueOf`, `Symbol.toPrimitive`) is converted here, where it is page code.
function _argToHost(v) {
    if (v === null || typeof v !== "object") {
        return typeof v === "function" ? toHost(v) : v;
    }
    var h = v[_H];
    if (h !== undefined) {
        return h;
    }
    // A QML item (a page's `id`) is the host's own: V4 gives it an own
    // `toString`, which is not the page's conversion.
    if (Host.portIsItem(v)) {
        return v;
    }
    if (typeof v[Symbol.toPrimitive] === "function" && v[Symbol.toPrimitive] !== Date.prototype[Symbol.toPrimitive]) {
        return v[Symbol.toPrimitive]("default");
    }
    if (_hasOwn.call(v, "toString") && typeof v.toString === "function") {
        return String(v);
    }
    if (_hasOwn.call(v, "valueOf") && typeof v.valueOf === "function") {
        return v.valueOf();
    }
    return _toHostSlow(v, null);
}

function _argsToHost(args) {
    var out = [];
    for (var i = 0; i < args.length; ++i) {
        out.push(_argToHost(args[i]));
    }
    return out;
}

// What the host threw, for the page: an error as it is (one engine; a worker
// copies it, the spec's transport list).
function _thrown(err) {
    return err instanceof Error ? err : toRealm(err);
}

// A window's operation called bare is that window's (WebIDL): a frame's
// view's methods are its own, one per name, as a browser's frame's are.
function _viewMethod(view, name, f) {
    if (f !== _methods[name]) {
        return f;
    }
    var cache = view[_VIEW];
    var m = cache[name];
    if (m === undefined) {
        m = cache[name] = function() {
            var self = this === null || this === undefined || this === _GLOBAL ? view : this;
            return f.apply(self, arguments);
        };
    }
    return m;
}

// The host's methods, one function per name: `a.getAttribute ===
// b.getAttribute`, and one called on anything not the host's is an illegal
// invocation, as in a browser.
var _methods = Object.create(null);

// The operations that take a set number of arguments (WebIDL, optional ones
// counted), called with them named: an `arguments` object is a crossing's
// dearest part in QuickJS (docs/spec/script-worker.md, The membrane, for the
// measurements). The host's own of these name theirs too, so one given
// fewer sees `undefined`, as it did. Any other takes what it is given.
var _ARITY = {
    hasChildNodes: 0, hasAttributes: 0, normalize: 0, createDocumentFragment: 0,
    appendChild: 1, removeChild: 1, cloneNode: 1, contains: 1, isEqualNode: 1, isSameNode: 1,
    compareDocumentPosition: 1, createTextNode: 1, createComment: 1, getElementById: 1,
    getElementsByTagName: 1, getElementsByClassName: 1, getElementsByName: 1, getAttribute: 1,
    hasAttribute: 1, removeAttribute: 1, getAttributeNode: 1, querySelector: 1, querySelectorAll: 1,
    matches: 1, closest: 1, substringData: 2, appendData: 1, splitText: 1,
    insertBefore: 2, replaceChild: 2, setAttribute: 2, createElement: 2, createElementNS: 2,
    getAttributeNS: 2, hasAttributeNS: 2, removeAttributeNS: 2, toggleAttribute: 2, insertData: 2,
    deleteData: 2, setAttributeNS: 3, replaceData: 3
};

// A name as the engine keeps a property's: a string made at run time (by
// `split`) is hashed to find its key at each `h[name]`, a key's own is not.
function _key(name) {
    return Object.keys({ [name]: 0 })[0];
}

// `this`'s handle for a host method: a window's operation called bare is the
// window's (WebIDL); anything else not a shell is an illegal invocation.
function _methodThis(self, name) {
    if ((self === null || self === undefined || self === _GLOBAL) && typeof Host.window[name] === "function") {
        return Host.window;
    }
    throw new TypeError("Illegal invocation");
}

// What the host threw from `h[name](...)`: its error, or the page's
// TypeError for a name the host has that is no method.
function _callThrew(err, h, name) {
    if (typeof h[name] !== "function") {
        return new TypeError(String(name) + " is not a function");
    }
    return _thrown(err);
}

// A host method's result as the page holds it: a shell found on the host
// object, else made (`_toRealmSlow`).
function _result(r) {
    if (r === null || r === undefined || (typeof r !== "object" && typeof r !== "function")) {
        return r;
    }
    var s = r[_SHELL];
    return s !== undefined && s[_H] === r ? s : _toRealmSlow(r, null);
}

function _method(name) {
    var m = _methods[name];
    if (m) {
        return m;
    }
    var key = _key(name);
    switch (_ARITY[key]) {
    case 0:
        m = function() {
            _cross();
            var h = this === null || this === undefined ? undefined : this[_H];
            if (h === undefined) {
                h = _methodThis(this, key);
            }
            var r;
            try {
                r = h[key]();
            } catch (err) {
                throw _callThrew(err, h, key);
            }
            return _result(r);
        };
        break;
    case 1:
        m = function(a) {
            _cross();
            var h = this === null || this === undefined ? undefined : this[_H];
            if (h === undefined) {
                h = _methodThis(this, key);
            }
            var x = a;
            if (a !== undefined && a !== null) {
                x = a[_H];
                if (x === undefined) {
                    x = typeof a === "object" || typeof a === "function" ? _argToHost(a) : a;
                }
            }
            var r;
            try {
                r = h[key](x);
            } catch (err) {
                throw _callThrew(err, h, key);
            }
            return _result(r);
        };
        break;
    case 2:
        m = function(a, b) {
            _cross();
            var h = this === null || this === undefined ? undefined : this[_H];
            if (h === undefined) {
                h = _methodThis(this, key);
            }
            var x = a;
            if (a !== undefined && a !== null) {
                x = a[_H];
                if (x === undefined) {
                    x = typeof a === "object" || typeof a === "function" ? _argToHost(a) : a;
                }
            }
            var y = b;
            if (b !== undefined && b !== null) {
                y = b[_H];
                if (y === undefined) {
                    y = typeof b === "object" || typeof b === "function" ? _argToHost(b) : b;
                }
            }
            var r;
            try {
                r = h[key](x, y);
            } catch (err) {
                throw _callThrew(err, h, key);
            }
            return _result(r);
        };
        break;
    case 3:
        m = function(a, b, c) {
            _cross();
            var h = this === null || this === undefined ? undefined : this[_H];
            if (h === undefined) {
                h = _methodThis(this, key);
            }
            var r;
            try {
                r = h[key](_argToHost(a), _argToHost(b), _argToHost(c));
            } catch (err) {
                throw _callThrew(err, h, key);
            }
            return _result(r);
        };
        break;
    default:
        m = function() {
            _cross();
            var h = this === null || this === undefined ? undefined : this[_H];
            if (h === undefined) {
                h = _methodThis(this, key);
            }
            var r;
            try {
                r = h[key].apply(h, _argsToHost(arguments));
            } catch (err) {
                throw _callThrew(err, h, key);
            }
            return _result(r);
        };
    }
    _methods[name] = m;
    return m;
}

// A host function the page calls bare or constructs (`Eldur.setText`,
// `new Range()`): its constants, and `instanceof` as the host's.
var _CALLABLE_SKIP = { prototype: true, length: true, name: true, arguments: true, caller: true };

function _callable(f) {
    var c = function() {
        _cross();
        var r;
        try {
            if (new.target) {
                r = Reflect.construct(f, _argsToHost(arguments));
            } else {
                var self = this === null || this === undefined ? undefined : this[_H];
                switch (arguments.length) {
                case 0:
                    r = f.call(self);
                    break;
                case 1:
                    r = f.call(self, _argToHost(arguments[0]));
                    break;
                case 2:
                    r = f.call(self, _argToHost(arguments[0]), _argToHost(arguments[1]));
                    break;
                case 3:
                    r = f.call(self, _argToHost(arguments[0]), _argToHost(arguments[1]), _argToHost(arguments[2]));
                    break;
                default:
                    r = f.apply(self, _argsToHost(arguments));
                }
            }
        } catch (err) {
            throw _thrown(err);
        }
        if (r === null || (typeof r !== "object" && typeof r !== "function")) {
            return r;
        }
        var s = r[_SHELL];
        return s !== undefined && s[_H] === r ? s : toRealm(r);
    };
    Object.defineProperty(c, _H, { value: f });
    Object.getOwnPropertyNames(f).forEach(function(name) {
        if (_CALLABLE_SKIP[name] !== true) {
            var d = Object.getOwnPropertyDescriptor(f, name);
            if (d && !d.get && !d.set) {
                Object.defineProperty(c, name, { value: toRealm(d.value), writable: true, configurable: true });
            }
        }
    });
    Object.defineProperty(c, Symbol.hasInstance, {
        value: function(v) {
            var h = v !== null && (typeof v === "object" || typeof v === "function") && v[_H] !== undefined ? v[_H] : v;
            return h instanceof f;
        }
    });
    return _keep(f, c);
}

// Which names are the host's, for `in` and for a method read off a
// prototype (`Element.prototype.getAttribute`).
var _names = null;

function _hostNames() {
    return _names || (_names = Host.portNames());
}

function _isUpper(name) {
    var c = name.charCodeAt(0);
    return c >= 65 && c <= 90;
}

// A host property's value as the page reads it.
function _read(h, name, v) {
    if (typeof v === "function") {
        if (v === _objectProto[name]) {
            return v;
        }
        var o = v[_REF_OF];
        if (o !== undefined) {
            return o;
        }
        return _isUpper(String(name)) ? toRealm(v) : _method(name);
    }
    if (v === null || typeof v !== "object") {
        return v;
    }
    // No DOM name starts with "_": such a member is the host's own (a
    // node's `_item`, a test's hook), handed as it is, as page.js in static
    // mode names QML items itself.
    if (String(name).charCodeAt(0) === 95) {
        return v;
    }
    return toRealm(v);
}

// The end of every shell's chain: what the realm does not have is the
// host's. A Proxy as the last prototype, not accessors per name: a read of
// the realm's own is not slowed, the host's names need no list, and one
// Proxy serves every interface (docs/spec/script-worker.md, The membrane, for
// the measurements).
var _FWD_TARGET = Object.create(Object.prototype);
var _FWD_HANDLER = {
    get: function(t, name, recv) {
        if (typeof name === "symbol") {
            // The membrane's own symbols are never the host's to answer: a
            // shell that has none of them has none, and asking the host for
            // one would cross for every read of a shell.
            if (name === _H || name === _SHELL || name === _REF || name === _REF_OF || name === _LIST) {
                return undefined;
            }
            // A host object's class is its own (`[object Blob]`).
            if (name === Symbol.toStringTag) {
                var th = recv[_H];
                if (th !== undefined && typeof th[name] === "string") {
                    return th[name];
                }
            }
            return Reflect.get(t, name, recv);
        }
        // A name the host does not have, read of a node only the realm has
        // (a page's own property, not set): asking the host would hand it
        // the node for nothing.
        var mr = recv[_M];
        if (mr !== undefined && mr !== null && mr.h === null && _hostNames()[name] === undefined) {
            return Reflect.get(t, name, recv);
        }
        _cross();
        var h = recv[_H];
        if (h === undefined) {
            var own = Reflect.get(t, name, recv);
            if (own !== undefined) {
                return own;
            }
            return _hostNames()[name] === "m" ? _method(name) : undefined;
        }
        var v = h[name];
        if (v === undefined && !(name in h)) {
            return Reflect.get(t, name, recv);
        }
        if (typeof v === "function") {
            // An operation of an interface this node lacks, or one a page
            // deleted from its prototype: a browser's node has no such member.
            var op = _opNames[name];
            if (op !== undefined && _isProtoOf.call(_NodeProto, recv)
                && (op === true || !_isProtoOf.call(_ElementProto, recv))) {
                return Reflect.get(t, name, recv);
            }
            var m = _methods[name];
            if (m === undefined || v === _objectProto[name] || _isUpper(name)) {
                m = _read(h, name, v);
            }
            return _hasOwn.call(recv, _VIEW) ? _viewMethod(recv, name, m) : m;
        }
        if (v === null || typeof v !== "object" || name.charCodeAt(0) === 95) {
            return v;
        }
        var s = v[_SHELL];
        return s !== undefined && s[_H] === v ? s : toRealm(v);
    },
    set: function(t, name, value, recv) {
        var mr = recv[_M];
        var h = mr !== undefined && mr !== null && mr.h === null && typeof name === "string"
            && _hostNames()[name] === undefined ? undefined : recv[_H];
        if (h !== undefined) {
            _cross();
        }
        // A method put on a node is the node's, as on a browser's, where
        // the interface's is on its prototype.
        if (h !== undefined && typeof name === "string" && name in h && _hostNames()[name] !== "m") {
            h[name] = _setterValue(h, name, value);
            return true;
        }
        Object.defineProperty(recv, name, { value: value, writable: true, enumerable: true, configurable: true });
        return true;
    },
    has: function(t, name) {
        return name in t || (typeof name === "string" && _hostNames()[name] !== undefined);
    }
};

// V4 answers a static read (`o.name`, not `o[k]`) of a name
// Function.prototype has, on an object whose chain reaches a Proxy, from
// Function.prototype, without asking the Proxy: an input's `name` is "", a
// select's `length` 0, `params.toString` Function's. Accessors before the
// Proxy ask it, for each name Function.prototype or Object.prototype has.
var _V4_PROXY_SKIPS = (function() {
    var names = Object.create(null);
    [Function.prototype, Object.prototype].forEach(function(p) {
        Object.getOwnPropertyNames(p).forEach(function(name) {
            if (name !== "__proto__") {
                names[name] = true;
            }
        });
    });
    return Object.keys(names);
})();

function _askProxy(obj, handler, target) {
    _V4_PROXY_SKIPS.forEach(function(name) {
        Object.defineProperty(obj, name, {
            get: function() { return handler.get(target, name, this); },
            set: function(v) { handler.set(target, name, v, this); },
            configurable: true
        });
    });
}

var _FWD = Object.create(new Proxy(_FWD_TARGET, _FWD_HANDLER));
_askProxy(_FWD, _FWD_HANDLER, _FWD_TARGET);
// Before the Proxy: a node with no record finds none without asking it, and
// one given a record (`_mirrorDirty`) gets an own property.
Object.defineProperty(_FWD, _M, { value: undefined, writable: true });

// A host Proxy (a live list, a style, a dataset): every name is read from it
// when read, the realm's prototype after.
function _openShell(h, iface) {
    var target = Object.create(iface ? iface.prototype : Object.prototype);
    var p = new Proxy(target, {
        get: function(t, name, recv) {
            if (name === _H) {
                return h;
            }
            if (typeof name === "symbol") {
                return Reflect.get(t, name, recv);
            }
            _cross();
            var v = h[name];
            if (v === undefined && !(name in t)) {
                return undefined;
            }
            if (v === undefined || (typeof v === "function" && name in t)) {
                return Reflect.get(t, name, recv);
            }
            return _read(h, name, v);
        },
        set: function(t, name, value) {
            if (typeof name === "symbol") {
                t[name] = value;
            } else {
                _cross();
                h[name] = _setterValue(h, name, value);
            }
            return true;
        },
        has: function(t, name) {
            if (typeof name === "symbol") {
                return name in t;
            }
            _cross();
            return name in h || name in t;
        },
        deleteProperty: function(t, name) {
            if (typeof name === "symbol") {
                return delete t[name];
            }
            _cross();
            return delete h[name];
        },
        ownKeys: function() {
            _cross();
            return Reflect.ownKeys(h).filter(function(k) { return typeof k === "string"; });
        },
        getOwnPropertyDescriptor: function(t, name) {
            if (typeof name === "symbol") {
                return Reflect.getOwnPropertyDescriptor(t, name);
            }
            _cross();
            var d = Reflect.getOwnPropertyDescriptor(h, name);
            if (!d) {
                return undefined;
            }
            return { value: _read(h, name, h[name]), writable: true, enumerable: d.enumerable, configurable: true };
        }
    });
    return _keep(h, p);
}

// A promise the host settles: the realm's own, settled when the host says
// (`settle`); one settled already is settled now.
var _portPromises = {};

function _portPromise(v) {
    var made = {};
    var p = new Promise(function(resolve, reject) {
        made.resolve = resolve;
        made.reject = reject;
    });
    if (v.quiet) {
        p.catch(function() {});
    }
    if (v.state === "pending") {
        _portPromises[v.id] = made;
    } else if (v.state === "fulfilled") {
        made.resolve(toRealm(v.value));
    } else {
        made.reject(toRealm(v.value));
    }
    Object.defineProperty(p, _H, { value: v });
    return _keep(v, p);
}

function _settle(id, ok, value) {
    var made = _portPromises[id];
    if (!made) {
        return;
    }
    delete _portPromises[id];
    if (ok) {
        made.resolve(value);
    } else {
        made.reject(value);
    }
}

// ---------------------------------------------------------------------------
// The interfaces: the page's prototypes for the host's objects, which the
// page can add to, ending in `_FWD`.
// ---------------------------------------------------------------------------

var _IFACES = Object.create(null);

function _illegal() {
    throw new TypeError("Illegal constructor");
}

function _iface(name, parent, ctor) {
    var f = ctor || function() { _illegal(); };
    if (f.name !== name) {
        Object.defineProperty(f, "name", { value: name, configurable: true });
    }
    f.prototype = Object.create(parent ? parent.prototype : _FWD);
    Object.defineProperty(f.prototype, "constructor", { value: f, writable: true, configurable: true });
    _IFACES[name] = f;
    return f;
}

function _constants(target, from) {
    // The host's constants may be own non-enumerable (a function's), and a
    // function's `length` is a number that is not one.
    Object.getOwnPropertyNames(from).forEach(function(name) {
        if (name !== "length" && /^[A-Z][A-Z_]*$/.test(name) && typeof from[name] === "number") {
            Object.defineProperty(target, name, { value: from[name], enumerable: true });
        }
    });
    return target;
}

// `new EventTarget()`: the host's event target, which dispatches, with the
// realm's prototype, which listens.
var EventTarget = _iface("EventTarget", null, function EventTarget() {
    if (!new.target) {
        throw new TypeError("Failed to construct 'EventTarget': Please use the 'new' operator, this DOM object constructor cannot be called as a function.");
    }
    var s = toRealm(Host.EventTarget());
    Object.setPrototypeOf(s, new.target.prototype);
    return s;
});
var Node = _iface("Node", EventTarget);
// A node only the realm has gets its handle when something needs the host's
// node: the host makes it then (`_mirrorHandle`). A shell's own `_H` comes
// first, so a node the host has never reaches this.
Object.defineProperty(Node.prototype, _H, {
    get: function() {
        var m = this[_M];
        return m === undefined || m === null ? undefined : _mirrorHandle(m);
    },
    configurable: true
});
// DOM §4.4's, the realm's own: a host that is only the port has none to copy.
var _NODE_CONSTANTS = {
    ELEMENT_NODE: 1, ATTRIBUTE_NODE: 2, TEXT_NODE: 3, CDATA_SECTION_NODE: 4, ENTITY_REFERENCE_NODE: 5,
    ENTITY_NODE: 6, PROCESSING_INSTRUCTION_NODE: 7, COMMENT_NODE: 8, DOCUMENT_NODE: 9,
    DOCUMENT_TYPE_NODE: 10, DOCUMENT_FRAGMENT_NODE: 11, NOTATION_NODE: 12,
    DOCUMENT_POSITION_DISCONNECTED: 1, DOCUMENT_POSITION_PRECEDING: 2, DOCUMENT_POSITION_FOLLOWING: 4,
    DOCUMENT_POSITION_CONTAINS: 8, DOCUMENT_POSITION_CONTAINED_BY: 16,
    DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC: 32
};
_constants(Node, _NODE_CONSTANTS);
_constants(Node.prototype, _NODE_CONSTANTS);
var Element = _iface("Element", Node);
var CharacterData = _iface("CharacterData", Node);
var Text = _iface("Text", CharacterData);
var CDATASection = _iface("CDATASection", Text);
var Comment = _iface("Comment", CharacterData);
var ProcessingInstruction = _iface("ProcessingInstruction", CharacterData);
var Document = _iface("Document", Node);
var DocumentFragment = _iface("DocumentFragment", Node);
var DocumentType = _iface("DocumentType", Node);
var Attr = _iface("Attr", Node);
var Window = _iface("Window", EventTarget);
var Event = _iface("Event", null, function Event(type, options) {
    return _event(Host.Event, new.target, arguments, Event);
});

// HTMLElement is the custom elements' constructor (below); its prototype is
// set here, before any node is made.
_IFACES.HTMLElement = HTMLElement;
HTMLElement.prototype = Object.create(Element.prototype);
Object.defineProperty(HTMLElement.prototype, "constructor", { value: HTMLElement, writable: true, configurable: true });

// The lists: a static list is the realm's array, with what it is (`_LIST`);
// a live one is the host's, found through its shell.
function _listIface(name) {
    var f = _iface(name, null);
    f.prototype = Object.create(Object.prototype);
    Object.defineProperty(f.prototype, "constructor", { value: f, writable: true, configurable: true });
    Object.defineProperty(f, Symbol.hasInstance, {
        value: function(v) {
            return Boolean(v) && typeof v === "object" && (v[_LIST] === name || f.prototype.isPrototypeOf(v));
        }
    });
    var proto = f.prototype;
    proto.item = _listItem;
    proto[Symbol.iterator] = function() {
        var list = this;
        var i = 0;
        return { next: function() { return i < list.length ? { value: list[i++], done: false } : { value: undefined, done: true }; } };
    };
    return f;
}
var NodeList = _listIface("NodeList");
NodeList.prototype.forEach = function(fn, self) {
    for (var i = 0; i < this.length; ++i) {
        fn.call(self, this[i], i, this);
    }
};
var HTMLCollection = _listIface("HTMLCollection");

// The window's own names, before the host's: the host's window, then the
// page's top-level declarations (`declareWindowNames`), then its named
// elements (the host window's own lookup).
var _windowDecls = Object.create(null);

function declareWindowNames(accessors) {
    _windowDecls = Object.create(null);
    for (var name in accessors) {
        _windowDecls[name] = accessors[name];
    }
}

var _ET_OWN = { addEventListener: true, removeEventListener: true, dispatchEvent: true };

var _WINDOW_TARGET = Object.create(EventTarget.prototype);
var _WINDOW_HANDLER = {
    get: function(t, name, recv) {
        var h = typeof name === "string" && _ET_OWN[name] !== true ? recv[_H] : undefined;
        if (h === undefined) {
            return Reflect.get(t, name, recv);
        }
        _cross();
        if (name in _windowDecls && !Host.windowOwns(name)) {
            return _windowDecls[name]();
        }
        var v = h[name];
        if (v === undefined) {
            return Reflect.get(t, name, recv);
        }
        return _read(h, name, v);
    },
    set: function(t, name, value, recv) {
        var h = recv[_H];
        if (h !== undefined && typeof name === "string") {
            _cross();
            if (name in _windowDecls && !Host.windowOwns(name)) {
                _windowDecls[name](value);
                return true;
            }
            if (Host.windowOwns(name)) {
                h[name] = _setterValue(h, name, value);
                return true;
            }
        }
        Object.defineProperty(recv, name, { value: value, writable: true, enumerable: true, configurable: true });
        return true;
    },
    has: function(t, name) {
        return name in t || (typeof name === "string" && (Host.windowOwns(name) || name in _windowDecls));
    }
};
Window.prototype = Object.create(new Proxy(_WINDOW_TARGET, _WINDOW_HANDLER));
_askProxy(Window.prototype, _WINDOW_HANDLER, _WINDOW_TARGET);
Object.defineProperty(Window.prototype, "constructor", { value: Window, writable: true, configurable: true });
// V4's `instanceof` walks each object's stored prototype, and a Proxy's is
// not its target's: past the window's Proxy it never reaches
// EventTarget.prototype. `isPrototypeOf` walks the Proxy's, as the spec
// does, so EventTarget (and a page's subclass of it) asks it instead.
Object.defineProperty(EventTarget, Symbol.hasInstance, {
    value: function(v) {
        return typeof this === "function" && Object.prototype.isPrototypeOf.call(this.prototype, v);
    },
    configurable: true
});

// An animation (`el.animate()`, `getAnimations()`): the host's, which plays;
// its handlers and listeners are the page's functions, kept here. The host
// says when it finishes or is cancelled (`animation`).
var Animation = _iface("Animation", EventTarget);
var _ANIMATION_ON = Symbol("eldur.animationHandlers");

function _animationHandlers(a) {
    var h = a[_ANIMATION_ON];
    if (!h) {
        h = { on: { finish: null, cancel: null, remove: null }, finish: [], cancel: [], remove: [] };
        Object.defineProperty(a, _ANIMATION_ON, { value: h });
    }
    return h;
}

function _animationHeard(a) {
    if (a[_H] !== undefined) {
        Host.animationHeard(a[_H]);
    }
}

["finish", "cancel", "remove"].forEach(function(type) {
    Object.defineProperty(Animation.prototype, "on" + type, {
        get: function() {
            var h = this[_ANIMATION_ON];
            return h ? h.on[type] : null;
        },
        set: function(f) {
            _animationHandlers(this).on[type] = typeof f === "function" ? f : null;
            _animationHeard(this);
        },
        enumerable: true,
        configurable: true
    });
});

Animation.prototype.addEventListener = function(type, listener) {
    var list = _animationHandlers(this)[String(type)];
    if (list && listener && list.indexOf(listener) < 0) {
        list.push(listener);
        _animationHeard(this);
    }
};

Animation.prototype.removeEventListener = function(type, listener) {
    var list = _animationHandlers(this)[String(type)];
    var at = list ? list.indexOf(listener) : -1;
    if (at >= 0) {
        list.splice(at, 1);
    }
};

function _animationFire(a, type) {
    var h = a[_ANIMATION_ON];
    if (!h) {
        return;
    }
    var ev = { type: type, target: a, currentTime: a.currentTime };
    var calls = (h.on[type] ? [h.on[type]] : []).concat(h[type] || []);
    for (var i = 0; i < calls.length; ++i) {
        try {
            if (typeof calls[i] === "function") {
                calls[i].call(a, ev);
            } else if (calls[i] && typeof calls[i].handleEvent === "function") {
                calls[i].handleEvent(ev);
            }
        } catch (err) {
            reportError(err);
        }
    }
}

// `FormData` and `URLSearchParams`: the host's, whose pairs the realm walks,
// so a `forEach` callback is called here and the iterators hand the page its
// own arrays (docs/spec/script-worker.md, The membrane).
function _pairsIface(name) {
    var f = _iface(name, null, function() {
        if (!new.target) {
            throw new TypeError("Failed to construct '" + name + "': Please use the 'new' operator, this DOM object constructor cannot be called as a function.");
        }
        var s;
        try {
            s = toRealm(Reflect.construct(Host[name], _argsToHost(arguments)));
        } catch (err) {
            throw _thrown(err);
        }
        if (new.target !== f) {
            Object.setPrototypeOf(s, new.target.prototype);
        }
        return s;
    });
    var pairs = function(o) {
        var h = o === null || o === undefined ? undefined : o[_H];
        var list = h === undefined ? null : Host.pairsOf(h);
        if (list === null) {
            throw new TypeError("Illegal invocation");
        }
        return toRealm(list);
    };
    var walk = function(pick) {
        return function() {
            return pairs(this).map(pick)[Symbol.iterator]();
        };
    };
    var methods = {
        forEach: function(callback, thisArg) {
            var list = pairs(this);
            if (typeof callback !== "function") {
                throw new TypeError("Failed to execute 'forEach' on '" + name + "': The callback provided as parameter 1 is not a function.");
            }
            for (var i = 0; i < list.length; ++i) {
                callback.call(thisArg, list[i][1], list[i][0], this);
            }
        },
        entries: walk(function(p) { return p; }),
        keys: walk(function(p) { return p[0]; }),
        values: walk(function(p) { return p[1]; })
    };
    Object.keys(methods).forEach(function(m) {
        Object.defineProperty(f.prototype, m, { value: methods[m], writable: true, configurable: true });
    });
    Object.defineProperty(f.prototype, Symbol.iterator, { value: methods.entries, writable: true, configurable: true });
    return f;
}

var FormData = _pairsIface("FormData");
var URLSearchParams = _pairsIface("URLSearchParams");

// The events the page constructs: the host's event, with the realm's
// prototype; a CustomEvent's `detail` stays the page's object.
function _event(make, target, args, iface) {
    if (!target) {
        throw new TypeError("Failed to construct '" + iface.name + "': Please use the 'new' operator, this DOM object constructor cannot be called as a function.");
    }
    if (args.length < 1) {
        throw new TypeError("Failed to construct '" + iface.name + "': 1 argument required, but only 0 present.");
    }
    var options = args[1];
    var s = toRealm(make(String(args[0]), _argToHost(options)));
    Object.setPrototypeOf(s, target.prototype);
    if (iface === CustomEvent) {
        Object.defineProperty(s, "detail", {
            value: options && options.detail !== undefined ? options.detail : null,
            enumerable: true, configurable: true
        });
    }
    return s;
}

function _eventIface(name, make) {
    var f = _iface(name, Event, function() {
        return _event(make, new.target, arguments, f);
    });
    return f;
}
var CustomEvent = _eventIface("CustomEvent", Host.CustomEvent);
var KeyboardEvent = _eventIface("KeyboardEvent", Host.KeyboardEvent);
var MouseEvent = _eventIface("MouseEvent", Host.MouseEvent);
var PointerEvent = _iface("PointerEvent", MouseEvent, function() {
    return _event(Host.PointerEvent, new.target, arguments, PointerEvent);
});
var WheelEvent = _iface("WheelEvent", MouseEvent, function() {
    return _event(Host.WheelEvent, new.target, arguments, WheelEvent);
});
var FocusEvent = _eventIface("FocusEvent", Host.FocusEvent);
var InputEvent = _eventIface("InputEvent", Host.InputEvent);

// The host's operations on the interfaces that have them, as WebIDL puts
// them (DOM, HTML, CSSOM View): a read of one is a prototype's, not the
// Proxy's (docs/spec/script-worker.md, The membrane). Each is the realm's
// one function of its name (`_method`). Only what the host has: a name it
// lacks stays undefined, as a page's feature test expects; a name the realm
// has itself is the realm's.
var _PARENT_OPS = "append prepend replaceChildren querySelector querySelectorAll";
var _CHILD_OPS = "before after replaceWith remove";
var _OPERATIONS = [
    [Node, "getRootNode hasChildNodes normalize cloneNode isEqualNode isSameNode compareDocumentPosition "
        + "contains lookupPrefix lookupNamespaceURI isDefaultNamespace insertBefore appendChild replaceChild "
        + "removeChild"],
    [Element, _PARENT_OPS + " " + _CHILD_OPS + " hasAttributes getAttributeNames getAttribute getAttributeNS "
        + "setAttribute setAttributeNS removeAttribute removeAttributeNS toggleAttribute hasAttribute "
        + "hasAttributeNS getAttributeNode getAttributeNodeNS setAttributeNode setAttributeNodeNS "
        + "removeAttributeNode attachShadow closest matches webkitMatchesSelector getElementsByTagName "
        + "getElementsByTagNameNS getElementsByClassName insertAdjacentElement insertAdjacentText "
        + "insertAdjacentHTML getClientRects getBoundingClientRect scrollIntoView scroll scrollTo scrollBy "
        + "animate getAnimations requestFullscreen"],
    [HTMLElement, "click focus blur attachInternals"],
    [CharacterData, _CHILD_OPS + " substringData appendData insertData deleteData replaceData"],
    [Text, "splitText"],
    [DocumentType, _CHILD_OPS],
    [Document, _PARENT_OPS + " getElementById getElementsByTagName getElementsByTagNameNS "
        + "getElementsByClassName getElementsByName createElement createElementNS createDocumentFragment "
        + "createTextNode createCDATASection createComment createProcessingInstruction importNode adoptNode "
        + "createAttribute createAttributeNS createEvent createRange createNodeIterator createTreeWalker "
        + "elementFromPoint elementsFromPoint getSelection hasFocus open close write writeln execCommand"],
    [DocumentFragment, _PARENT_OPS + " getElementById"],
    [Event, "composedPath stopPropagation stopImmediatePropagation preventDefault initEvent"]
];

var _CHILDREN_ATTRS = "children firstElementChild lastElementChild childElementCount";
var _SIBLING_ATTRS = "previousElementSibling nextElementSibling";
var _ATTRIBUTES = [
    [Node, "nodeType nodeName baseURI isConnected ownerDocument parentNode parentElement childNodes "
        + "firstChild lastChild previousSibling nextSibling nodeValue textContent"],
    [Element, _CHILDREN_ATTRS + " " + _SIBLING_ATTRS + " namespaceURI prefix localName tagName id "
        + "className classList slot attributes shadowRoot innerHTML outerHTML scrollTop scrollLeft "
        + "scrollWidth scrollHeight clientTop clientLeft clientWidth clientHeight"],
    [HTMLElement, "title lang dir hidden accessKey draggable spellcheck innerText outerText offsetParent "
        + "offsetTop offsetLeft offsetWidth offsetHeight style dataset tabIndex contentEditable "
        + "isContentEditable"],
    [CharacterData, _SIBLING_ATTRS + " data length"],
    [Text, "wholeText"],
    [DocumentType, "name publicId systemId"],
    [Document, _CHILDREN_ATTRS + " URL documentURI compatMode characterSet charset inputEncoding "
        + "contentType doctype documentElement body head title dir images embeds plugins links forms "
        + "scripts activeElement readyState defaultView cookie referrer domain lastModified "
        + "implementation styleSheets visibilityState hidden designMode"],
    [DocumentFragment, _CHILDREN_ATTRS],
    [Event, "type target srcElement currentTarget eventPhase cancelBubble bubbles cancelable returnValue "
        + "defaultPrevented composed isTrusted timeStamp"]
];

// One accessor pair per name, as the trap reads and sets it.
var _attributes = Object.create(null);

function _attribute(name) {
    var d = _attributes[name];
    if (d !== undefined) {
        return d;
    }
    name = _key(name);
    d = {
        get: function() {
            _cross();
            var h = this === null || this === undefined ? undefined : this[_H];
            if (h === undefined) {
                if (_keysReadValues && _hasOwn.call(this, "constructor")) {
                    return undefined;
                }
                throw new TypeError("Illegal invocation");
            }
            return _hostGet(h, name);
        },
        set: function(value) {
            _cross();
            var h = _illegalThis(this);
            if (name in h) {
                h[name] = _setterValue(h, name, value);
            } else {
                Object.defineProperty(this, name, { value: value, writable: true, enumerable: true, configurable: true });
            }
        },
        enumerable: true,
        configurable: true
    };
    _attributes[name] = d;
    return d;
}

function _hostGet(h, name) {
    var v = h[name];
    if (v === null || typeof v !== "object") {
        return typeof v === "function" ? _read(h, name, v) : v;
    }
    var s = v[_SHELL];
    return s !== undefined && s[_H] === v ? s : toRealm(v);
}

// The host's attribute, read without telling it what the mirror holds: for
// a name whose value no write the mirror holds back can change.
function _quietGetter(name) {
    var loud = _attribute(name).get;
    name = _key(name);
    // The name's table, kept while the host has not moved: QuickJS looks a
    // computed name up by its characters each time (`_seenOf`).
    var at = -1;
    var known = null;
    return function() {
        var h = this === null || this === undefined ? undefined : this[_H];
        if (h === undefined) {
            return loud.call(this);
        }
        if (at !== _hostMoved) {
            known = _seenOf(name);
            at = _hostMoved;
        }
        var v = known.get(h);
        if (v === undefined && !known.has(h)) {
            ++_crossings;
            v = _hostGet(h, name);
            known.set(h, v);
        }
        return v;
    };
}

// The same of an operation (`raw`, as `_method` makes it).
function _quietMethod(name, raw) {
    var key = _key(name);
    return function() {
        var h = this === null || this === undefined ? undefined : this[_H];
        if (h === undefined) {
            return raw.apply(this, arguments);
        }
        ++_crossings;
        var r;
        try {
            r = h[key].apply(h, _argsToHost(arguments));
        } catch (err) {
            throw _callThrew(err, h, key);
        }
        return _result(r);
    };
}

function _realmHas(proto, name) {
    for (var o = proto; o !== null && o !== _FWD; o = Object.getPrototypeOf(o)) {
        if (_hasOwn.call(o, name)) {
            return true;
        }
    }
    return false;
}

// V4's Object.keys reads each enumerable property's value, and so calls an
// attribute's getter on the prototype itself (`Object.keys(Node.prototype)`),
// which a browser's would answer with a TypeError.
var _keysReadValues = (function() {
    var read = false;
    var probe = {};
    Object.defineProperty(probe, "x", { get: function() { read = true; }, enumerable: true });
    Object.keys(probe);
    return read;
})();

var _NodeProto = Node.prototype;
var _ElementProto = Element.prototype;

// The operations put on a prototype, except HTMLElement's, which an SVG
// element also has (HTMLOrSVGElement) and finds through the trap. A name
// that an element interface the realm does not model also has is hidden
// from other nodes only: HTMLDialogElement's close, which the host's
// element has.
var _opNames = Object.create(null);
var _ELEMENT_KIND_OPS = { close: true };

function _installOperations() {
    // A host that is only the port names nothing to put there.
    if (typeof Host.portNames !== "function") {
        return;
    }
    var host = Host.portNames();
    _OPERATIONS.forEach(function(entry) {
        var proto = entry[0].prototype;
        entry[1].split(" ").forEach(function(name) {
            if (host[name] === "m" && !_realmHas(proto, name)) {
                Object.defineProperty(proto, name, { value: _method(name), writable: true, enumerable: true, configurable: true });
                if (entry[0] !== HTMLElement) {
                    _opNames[name] = _ELEMENT_KIND_OPS[name] === true ? "other" : true;
                }
            }
        });
    });
    _ATTRIBUTES.forEach(function(entry) {
        var proto = entry[0].prototype;
        entry[1].split(" ").forEach(function(name) {
            if (host[name] === true && !_realmHas(proto, name)) {
                Object.defineProperty(proto, name, _attribute(name));
            }
        });
    });
}


// ---------------------------------------------------------------------------
// The realm's mirror of the tree (docs/spec/script-worker.md, Stage 2). A node
// the page makes of the plain tags below is the realm's alone (`_M`, its
// record: its type, name, attributes, text, parent and children) until
// something needs the host's node: what the page reads of it and does to it
// among such nodes is answered here, without crossing. Anything else is the
// host's operation, called with the host's node, which the host makes then,
// with the subtree it is in (`_mirrorHandle`); from then on the node is the
// host's like any other, and its record says so (`h`).
// ---------------------------------------------------------------------------

// The tags a mirrored element can have: what the host draws as a box or a
// run of text, whose children are nodes in order and nothing else, and whose
// making and moving run no script and load nothing.
var _MIRROR_TAGS = (function() {
    var set = Object.create(null);
    ("div p section article main header footer nav aside blockquote li h1 h2 h3 h4 h5 h6 address figure "
        + "figcaption dd dt center span a b i em strong small code cite abbr q s u mark kbd samp var sub sup "
        + "bdi bdo dfn time data").split(" ").forEach(function(tag) {
        set[tag] = true;
    });
    return set;
})();
// Attributes a mirrored element keeps as written: none compiles a handler
// or parses a style, which the host does when it sets one.
var _MIRROR_ATTR = /^(?!on)(?!style$)[a-z][a-z0-9_-]*$/;
var _MIRROR_NAME = /^[A-Za-z][A-Za-z0-9]*$/;

// What `createElement` and `setAttribute` make of a name, worked out once a
// name: the tag a mirrored element of that name has, "" for none; the
// attribute's name as a mirrored element keeps it, "" for one the host sets.
var _mirrorTagOf = Object.create(null);
var _mirrorAttrOf = Object.create(null);

// The number a record is made with: what the host would know a node the
// realm made by in a worker, where it cannot hold the realm's objects.
var _mirrorCount = 0;
// The page a node is made for, 0 for none. The drawn document is an HTML
// one: its `createElement` lowercases, as the realm's does.
// Kept as the host's answers are (`_seenOf`): the host's page changes only
// while it runs, and a loop that makes nodes asks for each.
var _pageAt = -1;
var _page = 0;

function _mirrorPage() {
    if (_pageAt !== _hostMoved) {
        _page = Host.portPage();
        _pageAt = _hostMoved;
    }
    return _page;
}

function _mirrorMake(type, name, data, proto, page) {
    var rec = {
        o: null, h: null, n: ++_mirrorCount, t: type, nm: name, pg: page, p: null,
        k: type === 1 ? [] : null, a: type === 1 ? [] : null, d: data, x: null, r: null, b: null, bp: null, y: null
    };
    var node = Object.setPrototypeOf({ [_M]: rec }, proto);
    rec.o = node;
    return node;
}

// `v`'s record when only the realm has it, else null.
function _mr(v) {
    if (v === null || typeof v !== "object") {
        return null;
    }
    var m = v[_M];
    return m !== undefined && m !== null && m.h === null ? m : null;
}

function _isNode(v) {
    return v !== null && typeof v === "object" && _isProtoOf.call(_NodeProto, v);
}

// The ASCII lowercase HTML gives an attribute's name on an HTML element: a
// letter outside ASCII keeps its case (U+212A KELVIN SIGN is not a `k`).
function _asciiLower(s) {
    return /[^\x00-\x7F]/.test(s) ? s.replace(/[A-Z]+/g, function(x) { return x.toLowerCase(); }) : s.toLowerCase();
}

function _domError(op, message, name) {
    return new DOMException("Failed to execute '" + op + "' on 'Node': " + message, name);
}

// The host's node for `m`'s, made now with the realm-only subtree it is in,
// each node of which is then the host's too.
function _mirrorHandle(m) {
    if (m.h !== null) {
        return m.h;
    }
    var root = m;
    while (root.p !== null) {
        var up = root.p[_M];
        // In a parent of the host's: the flush makes it, with what it is in.
        if (up.h !== null) {
            _mirrorFlush();
            return m.h === null ? undefined : m.h;
        }
        root = up;
    }
    var recs = [];
    var made = _mirrorApply(root.pg, [{ parent: null, before: null, node: _mirrorDesc(root, recs) }]);
    // A page that has gone makes nothing: its nodes stay the realm's.
    if (!made) {
        return undefined;
    }
    _mirrorBind(recs, made);
    return m.h;
}

function _mirrorApply(page, ops) {
    ++_hostMoved;
    return _mirrorPage() === page ? Host.portApply(ops) : _inPage(page, Host.portApply, Host, [ops]);
}

// `nm`'s subtree put in the host's `parent`, before its child `before` or
// last, by one call that makes the nodes and places them, as a flush does:
// the host makes what it would have made had the page's calls gone to it
// one by one, without the steps between.
function _mirrorPlace(parent, nm, before) {
    _mirrorFlush();
    var recs = [];
    var desc = _mirrorDesc(nm, recs);
    var made;
    try {
        made = _mirrorApply(nm.pg, [{ parent: parent[_H], before: before === null ? null : before[_H], node: desc }]);
    } catch (err) {
        // What the host refused leaves the node where it was.
        throw _thrown(err);
    }
    if (nm.p !== null) {
        _mirrorDetach(nm);
    }
    _mirrorBind(recs, made);
}

// Whether a realm-only `nm` goes into the host's `parent` by `_mirrorPlace`.
// A comment stays out, as it stays out of the mirror's own parents.
function _mirrorPlaces(parent, nm) {
    return parent[_H] !== undefined && nm.t !== 8 && nm.pg === _mirrorPage();
}

// Parents of the host's that the realm holds nodes in while the page writes
// to them, null when none: a node the page made goes in and out of one
// without the host, which the next flush tells. The realm keeps only its own
// nodes there, each in a run before one of the host's children (its anchor)
// or after them all, and lists none of the host's: a parent held again after
// each flush would list its children each time. The host's nodes do not move
// while a parent is held, as any other operation on one flushes first, so a
// read of them is the host's but where a run stands.
//
// A held parent's record has its last run (`k`) and the anchors of the
// others (`y`); an anchor's record its run (`b`) and its parent (`bp`); a
// node in a run its anchor (`r`, null for the last). `_dirty` is declared
// with `_crossings`, as the realm crosses while it loads.

// The record the realm keeps of a host node `s` while it holds nodes in it,
// or before it: none of its own fields but these.
function _mirrorHostRec(s) {
    var m = s[_M];
    if (m === undefined || m === null) {
        m = { o: s, h: s[_H], n: 0, t: 0, nm: null, pg: 0, p: null, k: null, a: null, d: null, x: null, r: null, b: null, bp: null, y: null };
        Object.defineProperty(s, _M, { value: m, writable: true, configurable: true });
    }
    return m;
}

// `parent`'s record, held, or null when the host is told each write as made:
// under an observer, or for a parent whose insertion is more than a drawing
// (`Host.portMirrorable`).
function _mirrorHold(parent) {
    var m = parent[_M];
    if (m !== undefined && m !== null && m.k !== null) {
        return m;
    }
    if (_moObserving || !Object.isExtensible(parent)) {
        return null;
    }
    ++_crossings;
    if (!Host.portMirrorable(parent[_H])) {
        return null;
    }
    m = _mirrorHostRec(parent);
    m.k = [];
    m.y = [];
    if (_dirty === null) {
        _dirty = [];
        // The end of whatever runs now, when nothing else flushes first
        // (page.js run straight from QML): before the host draws again.
        Qt.callLater(_mirrorFlush);
    }
    _dirty.push(m);
    return m;
}

// The run before `anchor`, a child of the host's in the held `pm`, or null
// when it is none of `pm`'s.
function _mirrorRunAt(pm, anchor) {
    var am = anchor[_M];
    if (am !== undefined && am !== null && am.bp === pm.o) {
        return am.b;
    }
    if (_quietParent.call(anchor) !== pm.o) {
        return null;
    }
    am = _mirrorHostRec(anchor);
    am.b = [];
    am.bp = pm.o;
    pm.y.push(anchor);
    return am.b;
}

// The list `nm` is in among its parent's children: all of them in a parent
// only the realm has, its run in one of the host's.
function _mirrorRun(nm) {
    var pm = nm.p[_M];
    return pm.h === null || nm.r === null ? pm.k : nm.r[_M].b;
}

// What the realm holds back, told to the host in one call per page: each
// node the page made that is in a held parent now, before its anchor, with
// what it holds. A node that went in and out again is in none, and the host
// never has it.
function _mirrorFlush() {
    var dirty = _dirty;
    if (dirty === null) {
        return;
    }
    _dirty = null;
    var pages = [];
    var add = function(pm, before, run) {
        for (var n = 0; n < run.length; ++n) {
            var r = run[n][_M];
            r.p = null;
            r.r = null;
            var group = null;
            for (var g = 0; g < pages.length; ++g) {
                if (pages[g].page === r.pg) {
                    group = pages[g];
                }
            }
            if (group === null) {
                group = { page: r.pg, ops: [], recs: [] };
                pages.push(group);
            }
            group.ops.push({ parent: pm.h, before: before, node: _mirrorDesc(r, group.recs) });
        }
    };
    for (var i = 0; i < dirty.length; ++i) {
        var pm = dirty[i];
        for (var j = 0; j < pm.y.length; ++j) {
            var am = pm.y[j][_M];
            add(pm, am.h, am.b);
            am.b = null;
            am.bp = null;
        }
        add(pm, null, pm.k);
        pm.k = null;
        pm.y = null;
    }
    for (var q = 0; q < pages.length; ++q) {
        var made = _mirrorApply(pages[q].page, pages[q].ops);
        // A page that has gone makes nothing: its nodes stay the realm's.
        if (made) {
            _mirrorBind(pages[q].recs, made);
        }
    }
}

// Whether a node the realm holds back has `id`: a lookup by id then needs
// the host told first.
function _mirrorHeldId(id) {
    for (var i = 0; i < _dirty.length; ++i) {
        var pm = _dirty[i];
        if (_mirrorRunHasId(pm.k, id)) {
            return true;
        }
        for (var j = 0; j < pm.y.length; ++j) {
            if (_mirrorRunHasId(pm.y[j][_M].b, id)) {
                return true;
            }
        }
    }
    return false;
}

function _mirrorRunHasId(run, id) {
    for (var n = 0; n < run.length; ++n) {
        if (_mirrorHasId(run[n][_M], id)) {
            return true;
        }
    }
    return false;
}

function _mirrorHasId(m, id) {
    if (m.t !== 1) {
        return false;
    }
    if (_mirrorAttr(m, "id") === id) {
        return true;
    }
    for (var i = 0; i < m.k.length; ++i) {
        if (_mirrorHasId(m.k[i][_M], id)) {
            return true;
        }
    }
    return false;
}

// What the host makes a node from: the realm's record as data, which a
// worker posts as it is.
function _mirrorDesc(m, recs) {
    recs.push(m);
    var kids = null;
    if (m.k !== null && m.k.length !== 0) {
        kids = [];
        for (var i = 0; i < m.k.length; ++i) {
            kids.push(_mirrorDesc(m.k[i][_M], recs));
        }
    }
    return { n: m.n, t: m.t, name: m.nm, attrs: m.a, data: m.d, text: m.x, kids: kids };
}

// The host's nodes, in the order of the records: each record's node is now
// the shell of the host's, as `toRealm` finds it.
function _mirrorBind(recs, made) {
    for (var i = 0; i < recs.length; ++i) {
        var r = recs[i];
        var h = made[i];
        Object.defineProperty(r.o, _H, { value: h });
        _keep(h, r.o);
        r.h = h;
        r.k = null;
        r.a = null;
        r.p = null;
        r.x = null;
    }
}

function _mirrorText(m) {
    if (m.t !== 1) {
        return m.d;
    }
    if (m.x !== null) {
        return m.x;
    }
    var out = "";
    for (var i = 0; i < m.k.length; ++i) {
        var c = m.k[i][_M];
        if (c.t === 3) {
            out += c.d;
        } else if (c.t === 1) {
            out += _mirrorText(c);
        }
    }
    return out;
}

function _mirrorAttrAt(m, name) {
    for (var i = 0; i < m.a.length; ++i) {
        if (m.a[i][0] === name) {
            return i;
        }
    }
    return -1;
}

function _mirrorAttr(m, name) {
    var at = _mirrorAttrAt(m, name);
    return at === -1 ? null : m.a[at][1];
}

function _mirrorSetAttr(m, name, value) {
    var at = _mirrorAttrAt(m, name);
    if (at === -1) {
        m.a.push([name, value]);
    } else {
        m.a[at][1] = value;
    }
}

// A DOMString a setter takes, or undefined for one the host converts (an
// object's conversion is page code the host's setter runs, a symbol throws).
function _mirrorString(v, nullAs) {
    if (v === null) {
        return nullAs;
    }
    var type = typeof v;
    return type === "object" || type === "function" || type === "symbol" ? undefined : String(v);
}

// Whether `nm`'s node is `pm`'s or one of its ancestors.
function _mirrorHolds(nm, pm) {
    for (var x = pm; x !== null; x = x.p === null ? null : x.p[_M]) {
        if (x === nm) {
            return true;
        }
        if (x.h !== null) {
            return false;
        }
    }
    return false;
}

function _mirrorDetach(nm) {
    var node = nm.o;
    // DOM's "NodeIterator pre-removing steps", while the node is in place.
    var iterators = document[_ITERATORS];
    if (iterators !== undefined && iterators.length !== 0) {
        _travRemoving(document, node);
    }
    var k = _mirrorRun(nm);
    k.splice(k.indexOf(node), 1);
    nm.p = null;
    nm.r = null;
}

// `before` is null, a child of `pm`'s the realm has, or, in a held parent of
// the host's, one of the host's that `_mirrorRunAt` found.
function _mirrorInsert(pm, nm, before) {
    if (nm.p !== null) {
        _mirrorDetach(nm);
    }
    var bm = before === null ? null : _mr(before);
    var k;
    if (pm.h === null) {
        k = _mirrorKids(pm);
    } else if (before === null) {
        k = pm.k;
    } else if (bm !== null) {
        nm.r = bm.r;
        k = _mirrorRun(bm);
    } else {
        nm.r = before;
        k = before[_M].b;
    }
    if (bm === null) {
        k.push(nm.o);
    } else {
        k.splice(k.indexOf(before), 0, nm.o);
    }
    nm.p = pm.o;
}

function _mirrorRemoveKids(pm) {
    pm.x = null;
    while (pm.k.length !== 0) {
        _mirrorDetach(pm.k[pm.k.length - 1][_M]);
    }
}

function _mirrorSetText(m, text) {
    if (m.t !== 1) {
        m.d = text;
        return;
    }
    _mirrorRemoveKids(m);
    m.x = text === "" ? null : text;
}

// An element's children. Text `textContent` gave it is its own (`x`) until a
// child is asked for, as the host keeps it: then it is a Text node, which no
// one could have seen before. An element still holding its text is made by
// the host with that text, where a Text node put in is one more item.
function _mirrorKids(m) {
    if (m.x !== null) {
        var t = _mirrorMake(3, "#text", m.x, Text.prototype, m.pg);
        m.x = null;
        t[_M].p = m.o;
        m.k.push(t);
    }
    return m.k;
}

// The host's operations and attributes as the realm answers them for a node
// it has a record of; any other is the host's (`raw`).
var _rawMethods = Object.create(null);

function _mirrorMethod(name, make) {
    var raw = _method(name);
    _rawMethods[name] = raw;
    _methods[name] = make(raw);
}

// How an attribute of the host's node is read while the realm holds writes
// back: told first (`_LOUD`), or not, as no write held back changes it
// (`_QUIET`); or, for a neighbour (`_HELD`), the host's where no run the
// realm holds stands in the way (`get` is then also given the host's node and
// its quiet read).
var _LOUD = 0, _QUIET = 1, _HELD = 2;

function _mirrorAttribute(name, get, set, mode) {
    var d = _attribute(name);
    var rawGet = mode === undefined || mode === _LOUD ? d.get : _quietGetter(name);
    var rawSet = d.set;
    d.get = function() {
        var m = this === null || this === undefined ? undefined : this[_M];
        if (m === undefined || m === null) {
            return mode === _HELD && _dirty !== null ? get(null, this, rawGet) : rawGet.call(this);
        }
        if (m.h === null) {
            return get(m, this, rawGet);
        }
        return mode === _HELD && _dirty !== null ? get(null, this, rawGet) : rawGet.call(this);
    };
    if (set) {
        d.set = function(value) {
            var m = this === null || this === undefined ? undefined : this[_M];
            if (m === undefined || m === null || m.h !== null || !set(m, value)) {
                rawSet.call(this, value);
            }
        };
    }
}

_mirrorMethod("createElement", function(raw) {
    return function createElement(name, options) {
        if (this === document && typeof name === "string" && options === undefined) {
            var local = _mirrorTagOf[name];
            if (local === undefined) {
                local = _mirrorTagOf[name] = _MIRROR_NAME.test(name) && _MIRROR_TAGS[name.toLowerCase()] === true
                    ? name.toLowerCase() : "";
            }
            var page = local !== "" ? _mirrorPage() : 0;
            if (page !== 0) {
                return _mirrorMake(1, local, null, HTMLElement.prototype, page);
            }
        }
        return raw.apply(this, arguments);
    };
});

_mirrorMethod("createTextNode", function(raw) {
    return function createTextNode(data) {
        var page = this === document && typeof data === "string" ? _mirrorPage() : 0;
        return page !== 0 ? _mirrorMake(3, "#text", data, Text.prototype, page) : raw.apply(this, arguments);
    };
});

_mirrorMethod("createComment", function(raw) {
    return function createComment(data) {
        var page = this === document && typeof data === "string" ? _mirrorPage() : 0;
        return page !== 0 ? _mirrorMake(8, "#comment", data, Comment.prototype, page) : raw.apply(this, arguments);
    };
});

_mirrorMethod("appendChild", function(raw) {
    return function appendChild(node) {
        var pm = _mr(this);
        if (pm !== null && _isNode(node)) {
            if (pm.t !== 1) {
                throw _domError("appendChild", "This node type does not support this method.", "HierarchyRequestError");
            }
            var nm = _mr(node);
            if (nm !== null) {
                if (_mirrorHolds(nm, pm)) {
                    throw _domError("appendChild", "The new child element contains the parent.", "HierarchyRequestError");
                }
                // A drawn element keeps no comment: one stays out of the
                // mirror, so the host's node is the same whenever made.
                if (nm.t !== 8) {
                    _mirrorInsert(pm, nm, null);
                    return node;
                }
            }
        } else if (pm === null && _isNode(this) && _isNode(node)) {
            var mine = _mr(node);
            if (mine !== null && _mirrorPlaces(this, mine)) {
                var held = _mirrorHold(this);
                if (held !== null) {
                    _mirrorInsert(held, mine, null);
                } else {
                    _mirrorPlace(this, mine, null);
                }
                return node;
            }
        }
        return raw.apply(this, arguments);
    };
});

_mirrorMethod("insertBefore", function(raw) {
    return function insertBefore(node, child) {
        var pm = _mr(this);
        if (pm !== null && _isNode(node) && (child === null || _isNode(child))) {
            if (pm.t !== 1) {
                throw _domError("insertBefore", "This node type does not support this method.", "HierarchyRequestError");
            }
            var nm = _mr(node);
            if (nm !== null) {
                if (_mirrorHolds(nm, pm)) {
                    throw _domError("insertBefore", "The new child element contains the parent.", "HierarchyRequestError");
                }
                // A node of the host's is no child of one the host has not got.
                var cm = child === null ? null : _mr(child);
                if (child !== null && (cm === null || cm.p !== this)) {
                    throw _domError("insertBefore", "The node before which the new node is to be inserted is not a child of this node.", "NotFoundError");
                }
                if (nm.t !== 8) {
                    if (child === node) {
                        child = node.nextSibling;
                    }
                    _mirrorInsert(pm, nm, child);
                    return node;
                }
            }
        } else if (pm === null && _isNode(this) && _isNode(node) && (child === null || _isNode(child))) {
            var mine = _mr(node);
            var cr = child === null ? null : _mr(child);
            if (mine !== null && cr !== null && cr.p !== this) {
                throw _domError("insertBefore", "The node before which the new node is to be inserted is not a child of this node.", "NotFoundError");
            }
            if (mine !== null && _mirrorPlaces(this, mine)) {
                var held = _mirrorHold(this);
                if (held !== null && child === node) {
                    child = node.nextSibling;
                }
                // The host's own child: a run before it, if it is this one's.
                if (held !== null && child !== null && _mr(child) === null && _mirrorRunAt(held, child) === null) {
                    held = null;
                }
                if (held !== null) {
                    _mirrorInsert(held, mine, child);
                    return node;
                }
                if (child === null || child.parentNode === this) {
                    _mirrorPlace(this, mine, child);
                    return node;
                }
            }
        }
        return raw.apply(this, arguments);
    };
});

_mirrorMethod("removeChild", function(raw) {
    return function removeChild(child) {
        var cm = _mr(child);
        var pm = _mr(this);
        if (cm !== null && cm.p === this) {
            _mirrorDetach(cm);
            return child;
        }
        // A node only the realm has is no child of the host's, and the
        // host's is no child of one only the realm has.
        if ((cm !== null && _isNode(this)) || (pm !== null && _isNode(child))) {
            throw _domError("removeChild", "The node to be removed is not a child of this node.", "NotFoundError");
        }
        return raw.apply(this, arguments);
    };
});

_mirrorMethod("remove", function(raw) {
    return function remove() {
        var m = _mr(this);
        if (m === null) {
            return raw.apply(this, arguments);
        }
        if (m.p !== null) {
            _mirrorDetach(m);
        }
        return undefined;
    };
});

_mirrorMethod("hasChildNodes", function(raw) {
    var quiet = _quietMethod("hasChildNodes", raw);
    return function hasChildNodes() {
        var m = this === null || this === undefined ? undefined : this[_M];
        if (m === undefined || m === null || (m.h !== null && m.k === null)) {
            return quiet.apply(this, arguments);
        }
        if (m.h !== null) {
            return m.k.length !== 0 || quiet.apply(this, arguments);
        }
        return m.x !== null || m.k.length !== 0;
    };
});

// A host node's attribute is read without a flush: the realm holds back no
// write of one.
_mirrorMethod("getAttribute", function(raw) {
    var quiet = _quietMethod("getAttribute", raw);
    return function getAttribute(name) {
        if (typeof name !== "string") {
            return raw.apply(this, arguments);
        }
        var m = _mr(this);
        return m !== null && m.t === 1 ? _mirrorAttr(m, _asciiLower(name)) : quiet.apply(this, arguments);
    };
});

_mirrorMethod("hasAttribute", function(raw) {
    var quiet = _quietMethod("hasAttribute", raw);
    return function hasAttribute(name) {
        if (typeof name !== "string") {
            return raw.apply(this, arguments);
        }
        var m = _mr(this);
        return m !== null && m.t === 1 ? _mirrorAttrAt(m, _asciiLower(name)) !== -1 : quiet.apply(this, arguments);
    };
});

// What the realm holds back can change what an id finds only when one of its
// nodes has that id.
_mirrorMethod("getElementById", function(raw) {
    var quiet = _quietMethod("getElementById", raw);
    var at = -1;
    var known = null;
    return function getElementById(id) {
        var h = this === null || this === undefined ? undefined : this[_H];
        if (h === undefined || typeof id !== "string" || (_dirty !== null && _mirrorHeldId(id))) {
            return raw.apply(this, arguments);
        }
        if (at !== _hostMoved) {
            known = _seenOf("getElementById");
            at = _hostMoved;
        }
        var ids = known.get(h);
        if (ids === undefined) {
            ids = new Map();
            known.set(h, ids);
        }
        var v = ids.get(id);
        if (v === undefined) {
            v = quiet.call(this, id);
            ids.set(id, v);
        }
        return v;
    };
});

_mirrorMethod("removeAttribute", function(raw) {
    return function removeAttribute(name) {
        var m = _mr(this);
        if (m === null || m.t !== 1 || typeof name !== "string") {
            return raw.apply(this, arguments);
        }
        var at = _mirrorAttrAt(m, _asciiLower(name));
        if (at !== -1) {
            m.a.splice(at, 1);
        }
        return undefined;
    };
});

_mirrorMethod("setAttribute", function(raw) {
    return function setAttribute(name, value) {
        var m = _mr(this);
        if (m !== null && m.t === 1 && typeof name === "string" && arguments.length >= 2) {
            var local = _mirrorAttrOf[name];
            if (local === undefined) {
                local = _asciiLower(name);
                local = _mirrorAttrOf[name] = _MIRROR_ATTR.test(local) ? local : "";
            }
            var text = local !== "" ? _mirrorString(value, "null") : undefined;
            if (text !== undefined) {
                _mirrorSetAttr(m, local, text);
                return undefined;
            }
        }
        return raw.apply(this, arguments);
    };
});

_mirrorAttribute("nodeType", function(m) { return m.t; }, null, _QUIET);
_mirrorAttribute("nodeName", function(m) {
    return m.t === 1 ? m.nm.toUpperCase() : m.nm;
}, null, _QUIET);
_mirrorAttribute("ownerDocument", function() { return document; }, null, _QUIET);
// The host's neighbours of a node, read without a flush; the realm's runs
// stand among them while it holds a parent.
var _quietParent = _quietGetter("parentNode");
var _quietNext = _quietGetter("nextSibling");
var _quietPrev = _quietGetter("previousSibling");
var _quietFirst = _quietGetter("firstChild");
var _quietLast = _quietGetter("lastChild");

// The first of the realm's nodes the host has `h` (a host node, or null for
// its parent's end) after, else `h`.
function _mirrorOrRunStart(h, parent) {
    if (h === null) {
        var pm = parent === null ? undefined : parent[_M];
        return pm !== undefined && pm !== null && pm.k !== null && pm.k.length !== 0 ? pm.k[0] : null;
    }
    var am = h[_M];
    return am !== undefined && am !== null && am.b !== null && am.b.length !== 0 ? am.b[0] : h;
}

_mirrorAttribute("parentNode", function(m) { return m.p; }, null, _QUIET);
_mirrorAttribute("parentElement", function(m) { return m.p; }, null, _QUIET);
_mirrorAttribute("firstChild", function(m, node) {
    if (m === null) {
        var f = _quietFirst.call(node);
        return _mirrorOrRunStart(f, f === null ? node : null);
    }
    var k = _mirrorKids(m);
    return k.length !== 0 ? k[0] : null;
}, null, _HELD);
_mirrorAttribute("lastChild", function(m, node) {
    if (m === null) {
        var pm = node[_M];
        return pm !== undefined && pm !== null && pm.k !== null && pm.k.length !== 0
            ? pm.k[pm.k.length - 1] : _quietLast.call(node);
    }
    var k = _mirrorKids(m);
    return k.length !== 0 ? k[k.length - 1] : null;
}, null, _HELD);
_mirrorAttribute("previousSibling", function(m, node) {
    if (m === null) {
        var am = node[_M];
        return am !== undefined && am !== null && am.b !== null && am.b.length !== 0
            ? am.b[am.b.length - 1] : _quietPrev.call(node);
    }
    if (m.p === null) {
        return null;
    }
    var k = _mirrorRun(m);
    var at = k.indexOf(node);
    if (at > 0) {
        return k[at - 1];
    }
    // First in its run: after the host's child before its anchor.
    if (m.p[_M].h === null) {
        return null;
    }
    return m.r === null ? _quietLast.call(m.p) : _quietPrev.call(m.r);
}, null, _HELD);
_mirrorAttribute("nextSibling", function(m, node) {
    if (m === null) {
        var n = _quietNext.call(node);
        return _mirrorOrRunStart(n, n === null ? _quietParent.call(node) : null);
    }
    if (m.p === null) {
        return null;
    }
    var k = _mirrorRun(m);
    var at = k.indexOf(node);
    return at + 1 < k.length ? k[at + 1] : m.r;
}, null, _HELD);
_mirrorAttribute("isConnected", function(m) {
    var root = m;
    while (root.p !== null) {
        var pm = root.p[_M];
        if (pm.h !== null) {
            return root.p.isConnected;
        }
        root = pm;
    }
    return false;
}, null, _QUIET);
_mirrorAttribute("textContent", function(m) { return _mirrorText(m); }, function(m, value) {
    var text = value === undefined ? "" : _mirrorString(value, "");
    if (text === undefined) {
        return false;
    }
    _mirrorSetText(m, text);
    return true;
});
_mirrorAttribute("nodeValue", function(m) { return m.t === 1 ? null : m.d; }, function(m, value) {
    var text = value === undefined ? "" : _mirrorString(value, "");
    if (text === undefined) {
        return false;
    }
    if (m.t !== 1) {
        m.d = text;
    }
    return true;
}, _QUIET);
_mirrorAttribute("tagName", function(m, node) {
    return m.t === 1 ? m.nm.toUpperCase() : _attributeRaw("tagName", node);
}, null, _QUIET);
_mirrorAttribute("localName", function(m, node) {
    return m.t === 1 ? m.nm : _attributeRaw("localName", node);
}, null, _QUIET);
_mirrorAttribute("id", function(m, node) {
    return m.t === 1 ? _mirrorAttr(m, "id") || "" : _attributeRaw("id", node);
}, function(m, value) {
    var text = _mirrorString(value, "null");
    if (m.t !== 1 || text === undefined) {
        return false;
    }
    _mirrorSetAttr(m, "id", text);
    return true;
}, _QUIET);
_mirrorAttribute("className", function(m, node) {
    return m.t === 1 ? _mirrorAttr(m, "class") || "" : _attributeRaw("className", node);
}, function(m, value) {
    var text = _mirrorString(value, "null");
    if (m.t !== 1 || text === undefined) {
        return false;
    }
    _mirrorSetAttr(m, "class", text);
    return true;
}, _QUIET);
_mirrorAttribute("data", function(m, node) {
    return m.t !== 1 ? m.d : _attributeRaw("data", node);
}, function(m, value) {
    var text = _mirrorString(value, "");
    if (m.t === 1 || text === undefined) {
        return false;
    }
    m.d = text;
    return true;
}, _QUIET);
_mirrorAttribute("length", function(m, node) {
    return m.t !== 1 ? m.d.length : _attributeRaw("length", node);
}, null, _QUIET);

// The document's own elements, which no node the realm holds back can be.
["body", "documentElement", "head"].forEach(function(name) {
    _attribute(name).get = _quietGetter(name);
});

// An attribute of an interface the node is not, read as the host's: one read
// off another interface's prototype.
var _rawAttributes = Object.create(null);

function _attributeRaw(name, node) {
    return _rawAttributes[name].call(node);
}

["tagName", "localName", "id", "className", "data", "length"].forEach(function(name) {
    // The host's, read with the node's handle, which a node only the realm
    // has is given first.
    _rawAttributes[name] = function() {
        var h = _illegalThis(this);
        var v = h[name];
        return v === null || typeof v !== "object" ? v : toRealm(v);
    };
});

// The lowered `el.textContent` and `el.textContent = v`.
function getText(o) {
    var m = _mr(o);
    return m !== null ? _mirrorText(m) : _hostGetText.apply(undefined, arguments);
}

function setText(o, value) {
    var m = _mr(o);
    if (m !== null && arguments.length === 2) {
        var text = value === undefined ? "" : _mirrorString(value, "");
        if (text !== undefined) {
            _mirrorSetText(m, text);
            return undefined;
        }
    }
    return _hostSetText.apply(undefined, arguments);
}

// What page.js names is found by name: the converter keeps in the runtime
// what page.js names (`Eldur.<name>`) and what the realm itself calls
// (`Host.<name>`), and a name page.js does not use may be gone. Each is the
// page's view of it.
function _fwd(name) {
    return toRealm(Host[name]);
}

// What the translator writes for `x.getAttribute(n)` (`Eldur.getAttribute(x,
// n)`): the method `x` has, so one the page put on a prototype or on `x`
// is the one called; the host's own straight to the host.
function _hostCall(raw, args) {
    _cross();
    var r;
    try {
        r = raw.apply(undefined, args);
    } catch (err) {
        throw _thrown(err);
    }
    return toRealm(r);
}

function _viaMethod(name, strings) {
    var host = _fwd(name);
    // A host that is only the port, or a runtime shaken of the name, has
    // none: the call fails when made, not when the realm loads.
    var raw = host === undefined ? undefined : host[_H];
    return function(o) {
        if (o !== null && typeof o === "object") {
            // A node only the realm has is answered by its own method, the
            // realm's, which hands the host nothing it does not need.
            var mr = o[_M];
            var mine = mr !== undefined && mr !== null && mr.h === null;
            var s = mine || o[_H] !== undefined || !Host.portIsItem(o) ? o : toRealm(o);
            var f = s[name];
            if (typeof f === "function" && (mine || f !== _methods[name])) {
                // Without a list made for the common counts: a loop's page
                // code calls these thousands of times a turn.
                switch (arguments.length) {
                case 1:
                    return f.call(s);
                case 2:
                    return f.call(s, arguments[1]);
                case 3:
                    return f.call(s, arguments[1], arguments[2]);
                }
                var rest = [];
                for (var j = 1; j < arguments.length; ++j) {
                    rest.push(arguments[j]);
                }
                return f.apply(s, rest);
            }
        }
        var n = arguments.length;
        if (n <= 3) {
            _cross();
            var a0 = n > 0 ? _argToHost(o) : undefined;
            var a1 = n > 1 ? _argToHost(strings >= 1 ? _asText(arguments[1]) : arguments[1]) : undefined;
            var a2 = n > 2 ? _argToHost(strings >= 2 ? _asText(arguments[2]) : arguments[2]) : undefined;
            var r;
            try {
                r = n === 3 ? raw(a0, a1, a2) : n === 2 ? raw(a0, a1) : n === 1 ? raw(a0) : raw();
            } catch (err) {
                throw _thrown(err);
            }
            return r === null || (typeof r !== "object" && typeof r !== "function") ? r : toRealm(r);
        }
        var args = [];
        for (var i = 0; i < n; ++i) {
            args.push(_argToHost(strings !== undefined && i >= 1 && i <= strings ? _asText(arguments[i]) : arguments[i]));
        }
        return _hostCall(raw, args);
    };
}

// The page's object or function where the host takes text: its text, made
// here, where its `toString` is page code (WebIDL's DOMString conversion).
// A host object's shell crosses as its handle; the host converts that.
function _asText(v) {
    if (v === null || (typeof v !== "object" && typeof v !== "function") || v[_H] !== undefined) {
        return v;
    }
    return String(v);
}

// The lowered setters (`el.textContent = v` is `Eldur.setText(el, v)`): the
// value, last, is text.
function _settingText(name) {
    var host = _fwd(name);
    var raw = host === undefined ? undefined : host[_H];
    return function() {
        var args = [];
        var last = arguments.length - 1;
        for (var i = 0; i <= last; ++i) {
            args.push(_argToHost(i === last ? _asText(arguments[i]) : arguments[i]));
        }
        return _hostCall(raw, args);
    };
}

// A value set on a host object (`el.title = v`, `el[name] = v`): converted
// here as the attribute's type, which the host's current value tells, says
// (WebIDL): text, a number, or true. Anything else crosses as it is.
function _setterValue(h, name, value) {
    if (value === null || (typeof value !== "object" && typeof value !== "function")) {
        return value;
    }
    var vh = value[_H];
    if (vh !== undefined) {
        return vh;
    }
    switch (typeof h[name]) {
    case "string":
        return String(value);
    case "number":
        return Number(value);
    case "boolean":
        return true;
    }
    return _argToHost(value);
}

var alert = _fwd("alert");
var atob = _fwd("atob");
var blur = _fwd("blur");
var btoa = _fwd("btoa");
var classList = _fwd("classList");
var confirm = _fwd("confirm");
var connected = _fwd("connected");
var dataset = _fwd("dataset");
var dispatchEvent = _viaMethod("dispatchEvent");
var document = _fwd("document");
var DOMException = _fwd("DOMException");
var event = _fwd("event");
var fire = _fwd("fire");
var fireSubmit = _fwd("fireSubmit");
var focus = _fwd("focus");
// A frame document's scripts are the page's functions: they stay here, and
// the host, which loads the document, names them by its URL (`frameScripts`).
var _frameScripts = Object.create(null);

function frameDocument(url, spec) {
    var shown = {};
    for (var k in spec) {
        shown[k] = spec[k];
    }
    if (spec.scripts && spec.scripts.length) {
        _frameScripts[url] = spec.scripts;
        shown.scripts = String(url);
    } else {
        delete shown.scripts;
    }
    _hostRuns(Host.frameDocument, Host, [url, toHost(shown)]);
}

function _runFrameScripts(key, view, doc) {
    (_frameScripts[key] || []).forEach(function(run) {
        try {
            run.call(view, view, doc, view);
        } catch (e) {
            console.warn("eldur: a script of a frame's document threw: " + e);
        }
    });
}
var getAttribute = _viaMethod("getAttribute", 1);
var getBoundingClientRect = _fwd("getBoundingClientRect");
var getClassName = _fwd("getClassName");
var getComputedStyle = _fwd("getComputedStyle");
var getInnerHTML = _fwd("getInnerHTML");
var getInnerText = _fwd("getInnerText");
var getStyle = _fwd("getStyle");
var _hostGetText = _fwd("getText");
var getTitle = _fwd("getTitle");
var hasAttribute = _viaMethod("hasAttribute", 1);
var hiddenAttribute = _fwd("hiddenAttribute");
var history = _fwd("history");
var inlineNode = _fwd("inlineNode");
var localStorage = _fwd("localStorage");
var location = _fwd("location");
var matchMedia = _fwd("matchMedia");
var navigateFrames = _fwd("navigateFrames");
var navigator = _fwd("navigator");
var NodeFilter = _fwd("NodeFilter");
var Option = _fwd("Option");
var performance = _fwd("performance");
var prompt = _fwd("prompt");
var Range = _fwd("Range");
var removeAttribute = _viaMethod("removeAttribute", 1);
var scroll = _fwd("scroll");
var scrollBy = _fwd("scrollBy");
var scrollTo = _fwd("scrollTo");
var sessionStorage = _fwd("sessionStorage");
var setAttribute = _viaMethod("setAttribute", 2);
var setClassName = _settingText("setClassName");
var setInnerHTML = _settingText("setInnerHTML");
var setStyle = _settingText("setStyle");
var _hostSetText = _settingText("setText");
var setTitle = _settingText("setTitle");
var staticCollection = _fwd("staticCollection");
var staticNodeList = _fwd("staticNodeList");
var SVGLength = _fwd("SVGLength");
var toggleAttribute = _viaMethod("toggleAttribute", 1);
var unsupported = _fwd("unsupported");
var window = _fwd("window");
var _hostWrap = _fwd("wrap");
var _hostWindow = Host.window;
var _hostDocument = Host.document;

// What the translator writes for a receiver it cannot tell (`Eldur.wrap(obj)
// .matches(q)`): a node's shell, or a QML item's node, from the host; any
// other value is the page's own and stays here, as the host gives back a
// value that is no item.
function wrap(v) {
    if (!v) {
        return null;
    }
    if (typeof v !== "object") {
        return v;
    }
    var mr = v[_M];
    if (mr !== undefined && mr !== null && mr.h === null) {
        return v;
    }
    var h = v[_H];
    if (h === undefined) {
        return Host.portIsItem(v) ? _hostWrap(v) : v;
    }
    return h === _hostWindow || h === _hostDocument ? _hostWrap(v) : v;
}

// What tests read of the host through the page (`Eldur._itemsVisited`):
// counters and probes, read where they are each time, as the host has them:
// a test's probe takes the host's own objects.
var _TEST_HOOKS = ["_elementsMatched", "_elementsStyled", "_gMarginTool", "_gReplaced",
    "_gSettleNext", "_gSettleSome", "_in", "_inFocusChanged", "_inInlineHolder", "_inLater",
    "_itemMeta", "_itemsClimbed", "_itemsMade", "_itemsSwept", "_itemsVisited", "_itemsWalked",
    "_kidsListed", "_linesDrawn", "_pageSettles", "_parentsWorkedOut", "_recordsLooked",
    "_settleSlices", "_settleSliceSet", "_unwrap", "_vGen", "_vStyle", "_wrapsLooked",
    "_root", "_mediaState", "_gAttrUnseen", "_portTasksHeld"];

function _hook(f) {
    return function() {
        return f.apply(undefined, _argsToHost(arguments));
    };
}

// Called as `Eldur.init(root)`, so `this` is the namespace page.js imports.
function init(rootItem) {
    var ns = this;
    if (ns && !Object.prototype.hasOwnProperty.call(ns, "_itemsVisited")) {
        _TEST_HOOKS.forEach(function(name) {
            Object.defineProperty(ns, name, {
                configurable: true,
                get: function() {
                    // What the host counts includes what the realm holds back.
                    _mirrorFlush();
                    var v = Host[name];
                    return typeof v === "function" ? _hook(v) : v;
                },
                set: function(v) { Host[name] = v; }
            });
        });
    }
    _hostRuns(Host.init, Host, [rootItem]);
    _names = null;
    // A drawn node's names are the host's once the page is up.
    _installOperations();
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
    // A checkpoint ends what the page ran: the host draws what it did.
    _mirrorFlush();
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
        if (Host._rejFire("unhandledrejection", _handleOf(p), _handleOf(p._value), true)) {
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
        _inPage(p._page, function() { Host._rejFire("rejectionhandled", _handleOf(p), _handleOf(p._value), false); });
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

// The structured clone the port does, in the page: cycles kept, a function
// or a node is a DataCloneError (HTML, structured serialization).
function structuredClone(value) {
    return _cloneIn(value, new Map());
}

function _cloneIn(v, memo) {
    if (typeof v === "function") {
        throw new DOMException("Failed to execute 'structuredClone' on 'Window': " + _fnText(v) + " could not be cloned.", "DataCloneError");
    }
    if (v === null || typeof v !== "object") {
        return v;
    }
    if (memo.has(v)) {
        return memo.get(v);
    }
    if (v[_H] !== undefined) {
        throw new DOMException("Failed to execute 'structuredClone' on 'Window': " + Object.prototype.toString.call(v) + " could not be cloned.", "DataCloneError");
    }
    var out;
    if (v instanceof Date) {
        out = new Date(v.getTime());
    } else if (v instanceof RegExp) {
        out = new RegExp(v.source, v.flags);
    } else if (v instanceof Map) {
        out = new Map();
        memo.set(v, out);
        v.forEach(function(val, key) { out.set(_cloneIn(key, memo), _cloneIn(val, memo)); });
        return out;
    } else if (v instanceof Set) {
        out = new Set();
        memo.set(v, out);
        v.forEach(function(val) { out.add(_cloneIn(val, memo)); });
        return out;
    } else if (ArrayBuffer.isView(v)) {
        out = _copyView(v, memo);
    } else if (v instanceof ArrayBuffer) {
        out = _copyBuffer(v, memo);
    } else if (v instanceof Error) {
        out = new (v.constructor === Error || !(v.constructor && v.constructor.prototype instanceof Error) ? Error : v.constructor)(v.message);
    } else if (Array.isArray(v)) {
        out = new Array(v.length);
        memo.set(v, out);
        for (var i = 0; i < v.length; ++i) {
            if (i in v) {
                out[i] = _cloneIn(v[i], memo);
            }
        }
        return out;
    } else {
        out = {};
        memo.set(v, out);
        var keys = Object.keys(v);
        for (var k = 0; k < keys.length; ++k) {
            out[keys[k]] = _cloneIn(v[keys[k]], memo);
        }
        return out;
    }
    memo.set(v, out);
    return out;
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
    if (gone && t.drop) {
        t.drop();
    }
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
            _hostRuns(Host.timerTurn, Host, []);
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

// `drop`, when given, is called instead of the callback should its page have
// gone by the time it is due.
function _scheduleTimer(callback, delay, repeat, extraArgs, page, drop) {
    if (typeof callback !== "function") {
        return 0;
    }
    var id = _nextTimerId++;
    var ms = Math.max(0, Number(delay) || 0);
    var t = {
        id: id, ms: ms, due: Date.now() + ms, seq: _timerSeq++,
        repeat: Boolean(repeat), callback: callback, args: extraArgs,
        page: page === undefined ? Host.portPage() : page
    };
    if (drop) {
        t.drop = drop;
    }
    _timerInsert(t);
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
// kept on the shell of the host's home of the node (`Host.listenerHome`). The
// host makes the event and its path, and does what a dispatch not cancelled
// does (`Host.eventDone`); the realm calls the listeners. The host is told
// how many listen for each type, which it needs to connect a node's signals
// and to know whether a wheel waits.
// ---------------------------------------------------------------------------

var _EV = Symbol("eldur.events");
var _NODE_EV = Symbol("eldur.nodeEvents");

// On the home's shell, which lives as long as the host's record of the node:
// not a WeakMap, as Qt's crashes in a lookup once a key has been collected,
// nor a Map, which would keep every node that ever had a listener.
function _evLists(home) {
    return home[_EV] || null;
}

function _evRecord(home) {
    var rec = home[_EV];
    if (!rec) {
        rec = { listeners: {}, once: {}, passive: {}, aborts: {}, onHandlers: {}, onSlots: {} };
        Object.defineProperty(home, _EV, { value: rec });
    }
    return rec;
}

// What listens for `key` (a type, or "capture:" and a type) at `home`, for the
// host: how many, and how many said `passive` true or false.
function _evReport(home, key, rec) {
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
    Host.listenersHeard(home[_H], key, counts);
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

// `home` is the shell of what `Host.listenerHome` gave: the node (or
// `document`, `window`) and the host's record of it.
function _addListener(home, eventType, handler, options) {
    var said = _listenerOptions(options);
    var hostHome = home[_H];
    if (!hostHome.raw || typeof handler !== "function") {
        return false;
    }
    var type = String(eventType);
    var key = said.capture ? "capture:" + type : type;
    if (said.signal && said.signal.aborted) {
        return false;
    }
    var m = _evRecord(home);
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
                    _dropListener(home, key, handler);
                }
            };
            m.aborts[key] = m.aborts[key] || new Map();
            m.aborts[key].set(handler, reg);
            said.signal.addEventListener("abort", reg.onAbort);
        }
        _evReport(home, key, m);
    }
    Host.listenerAdded(hostHome, type);
    return true;
}

function _detachAbort(reg) {
    if (typeof reg.signal.removeEventListener === "function") {
        reg.signal.removeEventListener("abort", reg.onAbort);
    }
}

function _dropListener(home, key, handler) {
    var m = _evLists(home);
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
    _evReport(home, key, m);
}

// A record the host lets go (a gone page's `document` and `window`): a signal
// the page keeps would keep its whole set alive.
function _forgetListeners(home) {
    var m = _evLists(home);
    if (!m) {
        return;
    }
    Object.keys(m.aborts).forEach(function(key) {
        m.aborts[key].forEach(_detachAbort);
    });
    m.aborts = {};
}

// The home of `target`'s listeners for `type`, a shell; null for a node that
// is never drawn, whose listeners are kept by the node (`_nodeListen`).
function _homeOf(target, type) {
    var home = Host.listenerHome(target[_H], String(type));
    return home === null ? null : toRealm(home);
}

function _illegalThis(self) {
    var h = self === null || self === undefined ? undefined : self[_H];
    if (h === undefined) {
        throw new TypeError("Illegal invocation");
    }
    return h;
}

// EventTarget's methods (DOM §2.7), for every node, `document`, `window`
// and `new EventTarget()`.
EventTarget.prototype.addEventListener = function addEventListener(eventType, handler, options) {
    _illegalThis(this);
    var home = _homeOf(this, eventType);
    if (home === null) {
        _nodeListen(this, eventType, handler, options);
    } else if (_addListener(home, eventType, handler, options)) {
        // An event no signal delivers (a custom one, say) can still be dispatched.
        Host.listenerConnect(home[_H], String(eventType));
    }
};

EventTarget.prototype.removeEventListener = function removeEventListener(eventType, handler, options) {
    _illegalThis(this);
    var home = _homeOf(this, eventType);
    if (home === null) {
        _nodeUnlisten(this, eventType, handler, options);
    } else if (typeof handler === "function") {
        _dropListener(home, _isCapture(options) ? "capture:" + eventType : String(eventType), handler);
    }
};

EventTarget.prototype.dispatchEvent = _method("dispatchEvent");

// Page.js in static mode names a QML item where a node is meant
// (`Eldur.listen(boxItem, …)`): the page's is its node's shell.
function _itemNode(item) {
    return item && item[_H] === undefined && Host.portIsItem(item) ? toRealm(item) : item;
}

function listen(item, eventType, handler, options) {
    item = _itemNode(item);
    if (item && typeof item.addEventListener === "function") {
        return item.addEventListener(eventType, handler, options);
    }
    return undefined;
}

// For events QML handlers already deliver (keys, a form's submit): the
// generated handler calls `dispatchEvent`, there is nothing to connect.
function listenBound(item, eventType, handler, options) {
    item = _itemNode(item);
    var home = item ? _homeOf(item, eventType) : null;
    if (home !== null) {
        _addListener(home, eventType, handler, options);
    }
}

function unlisten(item, eventType, handler, options) {
    item = _itemNode(item);
    if (item && typeof item.removeEventListener === "function") {
        return item.removeEventListener(eventType, handler, options);
    }
    return undefined;
}

// A node never drawn keeps what its `on…` was set to, and calls nothing.
var _ON_KEPT = Symbol("eldur.onKept");

function setOn(item, eventType, handler) {
    item = _itemNode(item);
    if (!item) {
        return handler;
    }
    var type = String(eventType);
    var home = _homeOf(item, type);
    if (home === null) {
        if (!item[_ON_KEPT]) {
            Object.defineProperty(item, _ON_KEPT, { value: {} });
        }
        item[_ON_KEPT][type] = handler;
        return handler;
    }
    _setOnSlot(home, type, handler);
    if (typeof handler === "function" && !Host.listenerConnect(home[_H], type)) {
        console.warn("eldur: dynamic on" + type + " handler cannot bind to a QML signal");
    }
    return handler;
}

// An attribute's handler, for an event QML handlers deliver.
function setOnBound(item, eventType, handler) {
    item = _itemNode(item);
    var home = _homeOf(item, eventType);
    if (home !== null) {
        _setOnSlot(home, String(eventType), handler);
    }
}

// An element's, a document's and a window's `on…` (HTML's
// GlobalEventHandlers): what a script or its attribute set, or null. The
// realm's, so a name a script computes (`window["on" + t] = f`) is heard as
// one it writes out, which the translator makes `Eldur.setOn`.
// The types are the host's table (a worker's host sends it when it connects;
// docs/spec/script-worker.md, Stage 3); a host that is only the port has none.
(Host._ON_EVENT_TYPES || []).forEach(function(type) {
    [Element.prototype, Document.prototype, Window.prototype].forEach(function(proto) { _onAccessor(proto, type); });
});

function _onAccessor(proto, type) {
    Object.defineProperty(proto, "on" + type, {
        get: function() {
            _illegalThis(this);
            var home = _homeOf(this, type);
            if (home === null) {
                var kept = this[_ON_KEPT];
                return kept && kept[type] !== undefined ? kept[type] : null;
            }
            return _onHandler(home, type);
        },
        set: function(handler) {
            _illegalThis(this);
            setOn(this, type, handler);
        },
        configurable: true
    });
}

// An interface whose objects are the host's (a file reader, a stream, a
// connection, a media element): constructed by the host, with `on<type>`
// handlers of the realm's for each of `onTypes`. The host's constructor is
// found by name, as `_fwd` finds one: a page that names none has none.
var _HOST_IFACE_SKIP = { constructor: true, addEventListener: true, removeEventListener: true, dispatchEvent: true };

function _hostAttr(key, d) {
    var attr = { enumerable: true, configurable: true };
    attr.get = function() {
        var h = this[_H];
        if (h === undefined) {
            _illegal();
        }
        return _read(h, key, h[key]);
    };
    if (d.set) {
        attr.set = function(value) {
            var h = this[_H];
            if (h === undefined) {
                _illegal();
            }
            h[key] = _setterValue(h, key, value);
        };
    }
    return attr;
}

function _hostIface(name, parent, onTypes) {
    var hf = Host[name];
    var f = _iface(name, parent, function() {
        if (typeof hf !== "function") {
            _illegal();
        }
        var args = _argsToHost(arguments);
        var r;
        try {
            r = new.target ? Reflect.construct(hf, args) : hf.apply(undefined, args);
        } catch (err) {
            throw _thrown(err);
        }
        var s = toRealm(r);
        if (new.target && s !== null && typeof s === "object" && Object.getPrototypeOf(s) !== new.target.prototype) {
            Object.setPrototypeOf(s, new.target.prototype);
        }
        return s;
    });
    (onTypes || []).forEach(function(type) { _onAccessor(f.prototype, type); });
    if (typeof hf === "function") {
        Object.defineProperty(f, _H, { value: hf });
        Object.defineProperty(f, "length", { value: hf.length, configurable: true });
        _keep(hf, f);
        // Its operations, on its prototype as WebIDL puts them, so the page
        // finds them there (`typeof RTCRtpSender.prototype.replaceTrack`).
        if (hf.prototype) {
            Object.getOwnPropertyNames(hf.prototype).forEach(function(key) {
                var d = Object.getOwnPropertyDescriptor(hf.prototype, key);
                if (_HOST_IFACE_SKIP[key] === true || key.charAt(0) === "_" || !d
                    || Object.prototype.hasOwnProperty.call(f.prototype, key)) {
                    return;
                }
                if (typeof d.value === "function") {
                    Object.defineProperty(f.prototype, key, {
                        value: _method(key), writable: true, enumerable: true, configurable: true
                    });
                } else if ((d.get || d.set) && !/^[A-Z][A-Z_]*$/.test(key)) {
                    // Its attributes too (`"srcObject" in video`), each the
                    // host's: the shell's, not the Proxy's, so `in` finds it.
                    Object.defineProperty(f.prototype, key, _hostAttr(key, d));
                }
            });
        }
        Object.getOwnPropertyNames(hf).forEach(function(key) {
            if (_CALLABLE_SKIP[key] !== true && !Object.prototype.hasOwnProperty.call(f, key)) {
                var d = Object.getOwnPropertyDescriptor(hf, key);
                if (d && !d.get && !d.set) {
                    Object.defineProperty(f, key, { value: toRealm(d.value), writable: true, configurable: true });
                }
            }
        });
        if (hf.prototype) {
            _constants(f.prototype, hf.prototype);
        }
    }
    return f;
}

var _TARGET_ON_TYPES = Host._TARGET_ON_TYPES || {};
var FileReader = _hostIface("FileReader", EventTarget, _TARGET_ON_TYPES.FileReader);
var MediaStreamTrack = _hostIface("MediaStreamTrack", EventTarget, _TARGET_ON_TYPES.MediaStreamTrack);
var MediaStream = _hostIface("MediaStream", EventTarget, _TARGET_ON_TYPES.MediaStream);
var MediaDevices = _hostIface("MediaDevices", EventTarget, _TARGET_ON_TYPES.MediaDevices);
var RTCSctpTransport = _hostIface("RTCSctpTransport", EventTarget, _TARGET_ON_TYPES.RTCSctpTransport);
var RTCDataChannel = _hostIface("RTCDataChannel", EventTarget, _TARGET_ON_TYPES.RTCDataChannel);
var RTCPeerConnection = _hostIface("RTCPeerConnection", EventTarget, _TARGET_ON_TYPES.RTCPeerConnection);
var HTMLMediaElement = _hostIface("HTMLMediaElement", HTMLElement, []);
var HTMLVideoElement = _hostIface("HTMLVideoElement", HTMLMediaElement, []);
var HTMLAudioElement = _hostIface("HTMLAudioElement", HTMLMediaElement, []);

// The window's events the host fires with no signal (a promise's rejection).
(Host._WINDOW_ON_EVENT_TYPES || []).forEach(function(type) { _onAccessor(Window.prototype, type); });

// The legacy callback forms of a connection's operations (WebRTC §4.4.4):
// the callbacks are the page's, so the realm's, and the host's promise
// settles them; the operation then resolves to undefined.
function _rtcLegacy(name, args, ok, fail) {
    var promise = _method(name).apply(this, args);
    if (typeof ok !== "function") {
        return promise;
    }
    return promise.then(function(v) { ok(v); }, function(err) {
        if (typeof fail === "function") {
            fail(err);
        }
    });
}
Object.defineProperties(RTCPeerConnection.prototype, {
    createOffer: {
        writable: true, configurable: true, enumerable: true,
        value: function createOffer(a, b, c) {
            var legacy = typeof a === "function";
            return _rtcLegacy.call(this, "createOffer", legacy ? [c] : Array.prototype.slice.call(arguments, 0, 1), legacy ? a : null, b);
        }
    },
    createAnswer: {
        writable: true, configurable: true, enumerable: true,
        value: function createAnswer(a, b) {
            var legacy = typeof a === "function";
            return _rtcLegacy.call(this, "createAnswer", legacy ? [] : Array.prototype.slice.call(arguments, 0, 1), legacy ? a : null, b);
        }
    },
    setLocalDescription: {
        writable: true, configurable: true, enumerable: true,
        value: function setLocalDescription(desc, ok, fail) {
            return _rtcLegacy.call(this, "setLocalDescription", Array.prototype.slice.call(arguments, 0, 1), ok, fail);
        }
    },
    setRemoteDescription: {
        writable: true, configurable: true, enumerable: true,
        value: function setRemoteDescription(desc, ok, fail) {
            return _rtcLegacy.call(this, "setRemoteDescription", Array.prototype.slice.call(arguments, 0, 1), ok, fail);
        }
    },
    addIceCandidate: {
        writable: true, configurable: true, enumerable: true,
        value: function addIceCandidate(cand, ok, fail) {
            return _rtcLegacy.call(this, "addIceCandidate", Array.prototype.slice.call(arguments, 0, 1), ok, fail);
        }
    }
});

// The host's others the page names: interfaces of the realm's whose objects
// are the host's (`__eldurIface`), and an error, which crosses as it is.
var Blob = _hostIface("Blob", null, []);
var File = _hostIface("File", Blob, []);
var ProgressEvent = _hostIface("ProgressEvent", Event, []);
var PromiseRejectionEvent = _hostIface("PromiseRejectionEvent", Event, []);
var MediaDeviceInfo = _hostIface("MediaDeviceInfo", null, []);
var RTCSessionDescription = _hostIface("RTCSessionDescription", null, []);
var RTCIceCandidate = _hostIface("RTCIceCandidate", null, []);
var RTCPeerConnectionIceEvent = _hostIface("RTCPeerConnectionIceEvent", Event, []);
var RTCDataChannelEvent = _hostIface("RTCDataChannelEvent", Event, []);
var RTCRtpSender = _hostIface("RTCRtpSender", null, []);
var RTCRtpReceiver = _hostIface("RTCRtpReceiver", null, []);
var RTCRtpTransceiver = _hostIface("RTCRtpTransceiver", null, []);
var RTCTrackEvent = _hostIface("RTCTrackEvent", Event, []);
var RTCErrorEvent = _hostIface("RTCErrorEvent", Event, []);
var RTCError = _fwd("RTCError");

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
            setOnBound(toRealm(a.item), a.type, fn);
        } else {
            setOn(toRealm(a.item), a.type, fn);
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
    var m = _evRecord(home);
    var isFn = typeof handler === "function";
    m.onHandlers[type] = isFn ? handler : null;
    if (isFn && !m.onSlots[type]) {
        m.onSlots[type] = function(domEv) {
            // HTML §8.1.8.1: the window's `onerror` takes a reported
            // exception's parts, and `true` cancels it. Such an event is
            // fired at the window alone, so no other target hears it.
            if (type === "error" && _reportedError(domEv)) {
                if (m.onHandlers[type].call(this, domEv.message, domEv.filename, domEv.lineno, domEv.colno,
                    domEv.error) === true) {
                    domEv.preventDefault();
                }
                return;
            }
            if (m.onHandlers[type].call(this, domEv) === false) {
                domEv.preventDefault();
            }
        };
        _addListener(home, type, m.onSlots[type], undefined);
    } else if (!isFn && m.onSlots[type]) {
        _dropListener(home, type, m.onSlots[type]);
        m.onSlots[type] = null;
    }
}

// An `error` event the host fired to report an exception (`_reportException`).
function _reportedError(domEv) {
    var ev = domEv && domEv[_H] !== undefined ? domEv[_H] : domEv;
    return Boolean(ev) && ev._reported === true;
}

// What an element's `on…` property reads.
function _onHandler(home, type) {
    var m = _evLists(home);
    var handler = m ? m.onHandlers[type] : null;
    return typeof handler === "function" ? handler : null;
}

// A browser's one event, which the host made: `path` is its targets from the
// target up, fixed when it started, `homes` the homes of their listeners. A
// target the host marked in `paged` hears only while the host says so (its
// page may have stopped being the document). Capture listeners from the root
// down, then the rest from the target up. The host is told when it is done,
// for its default action. The event's own state is the host's (`ev`); the
// listeners are handed the page's (`domEv`).
function _dispatch(message) {
    var ev = message.event;
    var domEv = toRealm(ev);
    var path = message.path;
    var type = String(ev.type);
    var down;
    var up;
    for (down = path.length - 1; down > 0 && !ev._propagationStopped; --down) {
        _runListeners(message, ev, domEv, down, "capture:" + type, 1);
    }
    if (!ev._propagationStopped) {
        _runListeners(message, ev, domEv, 0, "capture:" + type, 2);
    }
    if (!ev._propagationStopped) {
        _runListeners(message, ev, domEv, 0, type, 2);
    }
    for (up = 1; up < path.length && ev.bubbles && !ev._propagationStopped; ++up) {
        _runListeners(message, ev, domEv, up, type, 3);
    }
    ev.currentTarget = null;
    ev.eventPhase = 0;
    ev._path = [];
    _hostRuns(Host.eventDone, Host, [ev]);
}

function _runListeners(message, ev, domEv, at, key, phase) {
    var target = message.path[at];
    var paged = message.paged[at];
    var heard = function() {
        return Host.eventHeard(message.gen, target, paged);
    };
    if (paged && !heard()) {
        return;
    }
    var home = toRealm(message.homes[at]);
    var m = _evLists(home);
    var list = m ? m.listeners[key] : null;
    if (!list || list.length === 0) {
        return;
    }
    ev.currentTarget = target;
    ev.eventPhase = phase;
    var self = toRealm(target);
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
            _dropListener(home, key, fn);
        }
        ev._passive = passive;
        // DOM §2.10 inner invoke: a listener's exception is reported and the
        // dispatch goes on, to the next listener and to the event's default
        // (a file input's chooser), and `dispatchEvent` still returns.
        var threw = false;
        var thrown;
        // The page the listener runs in: one that makes another page with
        // `init` and then throws has its exception heard by its own window,
        // not by the page that is the document now.
        var page = Host.portPage();
        try {
            fn.call(self, domEv);
        } catch (err) {
            threw = true;
            thrown = err;
        }
        // With no script under it, a listener's end is where promises run.
        if (message.native) {
            _microDrain();
        }
        if (threw) {
            _reportListenerError(page, thrown);
        }
        ev._passive = false;
        if (ev._immediateStopped) {
            break;
        }
    }
}

// A host that is only the port has no window to fire `error` at: the
// console has the exception alone. The host is handed the thrown value's
// handle, which the `error` event's `error` gives back as the value itself
// (a raw array or object would come back a copy), and the value to format
// the message from.
function _reportListenerError(page, err) {
    if (typeof Host.portReport === "function") {
        _hostRuns(Host.portReport, Host, [page, _handleOf(err), err]);
    } else {
        console.error("Uncaught " + String(err));
    }
}

// Events at nodes that are never drawn (a document a script made): their
// listeners are kept by the node's shell, each with its capture flag.
function _nodeLists(node) {
    return node[_NODE_EV] || null;
}

function _nodeListen(node, type, fn, options) {
    if (typeof fn !== "function" && !(fn && typeof fn.handleEvent === "function")) {
        return;
    }
    var capture = typeof options === "boolean" ? options : Boolean(options && options.capture);
    var once = Boolean(options && typeof options === "object" && options.once);
    var list = node[_NODE_EV];
    if (!list) {
        list = [];
        Object.defineProperty(node, _NODE_EV, { value: list });
    }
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
    var domEv = toRealm(ev);
    var path = message.path;
    var target = path[0];
    for (var i = path.length - 1; i >= 1 && !ev._propagationStopped; --i) {
        ev.eventPhase = 1;
        _nodeInvoke(path[i], ev, domEv, true);
    }
    if (!ev._propagationStopped) {
        ev.eventPhase = 2;
        _nodeInvoke(target, ev, domEv, null);
    }
    if (ev.bubbles) {
        for (var j = 1; j < path.length && !ev._propagationStopped; ++j) {
            ev.eventPhase = 3;
            _nodeInvoke(path[j], ev, domEv, false);
        }
    }
}

// The listeners of `node` for the phase: capture ones (`capture` true),
// bubble ones (false), or all at the target (null).
function _nodeInvoke(node, ev, domEv, capture) {
    ev.currentTarget = node;
    var self = toRealm(node);
    var list = _nodeLists(self);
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
            _nodeUnlisten(self, l.type, l.fn, l.capture);
        }
        try {
            if (typeof l.fn === "function") {
                l.fn.call(self, domEv);
            } else {
                l.fn.handleEvent(domEv);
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
    // Records are the host's, made as it is told each write.
    _moObserving = true;
    _cross();
    Host.mutationTarget(toHost(target));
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
    Host.mutationObserve(toHost(this), toHost(target), opts);
};

MutationObserver.prototype.disconnect = function() {
    Host.mutationDisconnect(toHost(this));
    this._records = [];
};

MutationObserver.prototype.takeRecords = function() {
    var out = this._records;
    this._records = [];
    return out;
};

// `mutations`: records the host made, each with its observer and its
// number, by which the host takes it back (`mutationsTaken`).
var _moById = {};

function _moRecords(queued) {
    for (var k = 0; k < queued.length; ++k) {
        var obs = toRealm(queued[k][0]);
        var record = toRealm(queued[k][1]);
        _moById[queued[k][2]] = record;
        obs._records.push(record);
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
        var obs = toRealm(q[0]);
        var record = _moById[q[2]];
        delete _moById[q[2]];
        var at = record ? obs._records.indexOf(record) : -1;
        if (at >= 0) {
            obs._records.splice(at, 1);
        }
    });
}

function _moNotify() {
    _mo.queued = false;
    _moById = {};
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
    self._m = Host.resizeObserverMake(toHost(self));
    return self;
}

ResizeObserver.prototype.observe = function(target, options) {
    this._m.observe(toHost(target), toHost(options));
};

ResizeObserver.prototype.unobserve = function(target) {
    this._m.unobserve(toHost(target));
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
    var m = self._m = Host.intersectionObserverMake(toHost(self), toHost(options));
    Object.defineProperty(self, "root", { value: toRealm(m.root), enumerable: true });
    Object.defineProperty(self, "rootMargin", { value: m.rootMargin, enumerable: true });
    Object.defineProperty(self, "thresholds", { value: Object.freeze(m.thresholds.slice()), enumerable: true });
    return self;
}

IntersectionObserver.prototype.observe = function(target) {
    this._m.observe(toHost(target));
};

IntersectionObserver.prototype.unobserve = function(target) {
    this._m.unobserve(toHost(target));
};

IntersectionObserver.prototype.disconnect = function() {
    this._m.disconnect();
};

IntersectionObserver.prototype.takeRecords = function() {
    return toRealm(this._m.takeRecords());
};

// `observed`: what a resize or intersection observer's machine found.
function _observed(observer, entries) {
    observer = toRealm(observer);
    entries = toRealm(entries);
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
        Host.fetchStart(id, method, url, headers, toHost(body));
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
                return Promise.resolve(toRealm(Host._blobMake(bytes, type === null ? "" : type)));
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
    // A node only the realm has holds no node the host has (one put into it
    // makes the host build it first), so the host need not be asked: a page
    // that keeps an iterator would otherwise climb the page from its
    // reference on each removal of such a node.
    if (_mr(a) !== null && _mr(b) === null) {
        return false;
    }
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
    if (doc && Host.traversalWatch(toHost(doc))) {
        _travIterators(doc).push(this);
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
// On the document's shell, as the listener lists are on their homes'.
var _ITERATORS = Symbol("eldur.iterators");

function _travIterators(doc) {
    var list = doc[_ITERATORS];
    if (!list) {
        list = [];
        Object.defineProperty(doc, _ITERATORS, { value: list });
    }
    return list;
}

function _travRemoving(doc, node) {
    var list = doc[_ITERATORS];
    // A node only the realm has holds none the host has, so an iterator whose
    // pointers are both the host's is not moved by its removal: a loop that
    // puts such a node in and out would otherwise run the steps for each
    // iterator the page ever made.
    var mine = _mr(node) !== null;
    for (var i = 0; list && i < list.length; ++i) {
        var it = list[i];
        if (mine && _mr(it.referenceNode) === null && (!it._candidate || _mr(it._candidate.node) === null)) {
            continue;
        }
        _travPreRemove(it, node);
    }
}

function createNodeIterator(root, whatToShow, filter) {
    return new _TravIterator(root, whatToShow, filter);
}

function createTreeWalker(root, whatToShow, filter) {
    return new _TravWalker(root, whatToShow, filter);
}

Document.prototype.createNodeIterator = function createNodeIterator(root, whatToShow, filter) {
    return new _TravIterator(root, whatToShow, filter);
};

Document.prototype.createTreeWalker = function createTreeWalker(root, whatToShow, filter) {
    return new _TravWalker(root, whatToShow, filter);
};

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
        w = toRealm(_hostRuns(Host.ceMake, Host, [name]));
    }
    // The element's shell: the class's members come before HTMLElement's and
    // the host's, as in a browser.
    Object.setPrototypeOf(w, target.prototype);
    return w;
}

// The host's `upgrade`: runs the constructor of `name` for `element`, and
// tells the host whether it made that element (`ceUpgraded`). One that
// throws is reported.
function _ceUpgrade(element, name) {
    var made = _ceConstruct(element, name);
    _hostRuns(Host.ceUpgraded, Host, [toHost(element), made]);
}

function _ceConstruct(element, name) {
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
        _hostRuns(Host.ceUpgradeTree, Host, [toHost(root)]);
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
    ++_hostMoved;
    if (!Host.portEnter(page)) {
        return undefined;
    }
    try {
        return fn.apply(self, args);
    } finally {
        ++_hostMoved;
        Host.portLeave();
    }
}

// A message from the host: in one thread this runs before `post` returns, in
// a worker when it comes. Nothing is answered: what the realm has to say back
// it says by calling the host (`eventDone`, `ceUpgraded`), which in a worker
// is a message of its own. Each kind converts only what it hands the page.
function _receive(message) {
    // The host is about to run the page or answer it: it has what the page did,
    // and may have moved its nodes since the realm last read them.
    ++_hostMoved;
    _mirrorFlush();
    try {
        _receiveKind(message);
    } finally {
        _mirrorFlush();
        ++_hostMoved;
    }
}

function _receiveKind(message) {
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
    case "task":
        _hostTask(message.id, message.ms, message.page);
        break;
    case "job":
        _microEnqueue(function() { Host.portTask(message.id); });
        break;
    case "settle":
        _settle(message.id, message.ok, toRealm(message.value));
        break;
    case "event":
        _dispatch(message);
        break;
    case "nodeEvent":
        _nodeDispatch(message);
        break;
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
        _ceUpgrade(toRealm(message.element), message.name);
        break;
    case "reaction":
        _ceReaction(toRealm(message.element), message.method, toRealm(message.args));
        break;
    case "handlerAttributes":
        _handlerAttributes(message.table, message.attributes);
        break;
    case "attribute":
        _attributeHandler(toRealm(message.item), message.type, message.source);
        break;
    case "removing":
        _travRemoving(toRealm(message.doc), toRealm(message.node));
        break;
    case "forget":
        _forgetListeners(toRealm(message.home));
        break;
    case "animation":
        _animationFire(toRealm(message.animation), message.type);
        break;
    case "frameScripts":
        _runFrameScripts(message.key, toRealm(message.view), toRealm(message.doc));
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
        _moById = {};
        _fetches = {};
        _ce = _ceFresh();
        break;
    default:
        console.error("eldur: the realm has no message " + message.kind);
    }
}

// A task of the host's (`task`): queued with the page's timers, so it runs
// in their order, as a browser's task does.
// `page`, when the host names one, is the page whose task it is, which need
// not be the page on top.
function _hostTask(id, ms, page) {
    // Its drop is set as it is queued: many queued in one turn are each
    // appended, with no walk of the queue.
    _scheduleTimer(function() {
        _hostRuns(Host.portTask, Host, [id]);
    }, ms || 0, false, [], page, function() { Host.portTaskDrop(id); });
}

Host.portConnect(_receive);

// ---------------------------------------------------------------------------
// AbortController (DOM §3.1): its signal calls the page's functions.
// ---------------------------------------------------------------------------

function AbortController() {
    if (!new.target) {
        throw new TypeError("Failed to construct 'AbortController': Please use the 'new' operator, this DOM object constructor cannot be called as a function.");
    }
    var heard = [];
    this.signal = {
        aborted: false,
        reason: undefined,
        addEventListener: function(type, run) {
            if (type === "abort") {
                heard.push(run);
            }
        },
        removeEventListener: function(type, run) {
            heard = heard.filter(function(h) { return h !== run; });
        }
    };
    var signal = this.signal;
    this.abort = function(reason) {
        if (signal.aborted) {
            return;
        }
        signal.aborted = true;
        signal.reason = reason === undefined ? "AbortError" : reason;
        var runs = heard;
        heard = [];
        runs.forEach(function(run) { run({ type: "abort", target: signal }); });
    };
}

// ---------------------------------------------------------------------------
// The window's own: what the realm has, before the host's names.
// ---------------------------------------------------------------------------

(function() {
    var own = {
        AbortController: AbortController,
        Attr: _IFACES.Attr,
        CDATASection: _IFACES.CDATASection,
        CharacterData: CharacterData,
        Comment: _IFACES.Comment,
        CustomEvent: CustomEvent,
        customElements: customElements,
        Document: Document,
        DocumentFragment: _IFACES.DocumentFragment,
        DocumentType: _IFACES.DocumentType,
        DOMException: DOMException,
        Element: Element,
        Event: Event,
        EventTarget: EventTarget,
        fetch: fetch,
        FocusEvent: FocusEvent,
        HTMLCollection: HTMLCollection,
        HTMLElement: HTMLElement,
        InputEvent: InputEvent,
        IntersectionObserver: IntersectionObserver,
        KeyboardEvent: KeyboardEvent,
        MouseEvent: MouseEvent,
        MutationObserver: MutationObserver,
        Node: Node,
        NodeList: NodeList,
        PointerEvent: PointerEvent,
        ProcessingInstruction: _IFACES.ProcessingInstruction,
        Promise: Promise,
        queueMicrotask: queueMicrotask,
        ResizeObserver: ResizeObserver,
        structuredClone: structuredClone,
        setTimeout: setTimeout,
        clearTimeout: clearTimeout,
        setInterval: setInterval,
        clearInterval: clearInterval,
        requestAnimationFrame: requestAnimationFrame,
        cancelAnimationFrame: cancelAnimationFrame,
        Text: _IFACES.Text,
        WheelEvent: WheelEvent,
        Window: Window
    };
    // A host that is only the port has no window.
    if (window === undefined) {
        return;
    }
    Object.keys(own).forEach(function(name) {
        Object.defineProperty(window, name, { value: own[name], writable: true, configurable: true });
    });
})();

_installOperations();
