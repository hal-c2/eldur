// ---------------------------------------------------------------------------
// Documents that are never drawn (docs/spec/dom-api.md): what
// `document.implementation` makes, a frame's document, an element in a
// namespace QML draws nothing for. They are plain JavaScript objects that
// follow DOM's algorithms (https://dom.spec.whatwg.org/), since nothing of
// theirs reaches the scene. Their nodes are `_JNode`s; the drawn document's
// nodes are wrappers of QML items (`wrap`). What reads a tree only through
// a node's DOM properties (ranges, iterators, tree walkers) works on both.
//
// This file is appended to eldur_runtime.js (lib.rs): one library, one scope.
// ---------------------------------------------------------------------------

var _NODE_CONSTANTS = {
    ELEMENT_NODE: 1, ATTRIBUTE_NODE: 2, TEXT_NODE: 3, CDATA_SECTION_NODE: 4, ENTITY_REFERENCE_NODE: 5,
    ENTITY_NODE: 6, PROCESSING_INSTRUCTION_NODE: 7, COMMENT_NODE: 8, DOCUMENT_NODE: 9,
    DOCUMENT_TYPE_NODE: 10, DOCUMENT_FRAGMENT_NODE: 11, NOTATION_NODE: 12,
    DOCUMENT_POSITION_DISCONNECTED: 1, DOCUMENT_POSITION_PRECEDING: 2, DOCUMENT_POSITION_FOLLOWING: 4,
    DOCUMENT_POSITION_CONTAINS: 8, DOCUMENT_POSITION_CONTAINED_BY: 16,
    DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC: 32
};

var _NODE_FILTER_CONSTANTS = {
    FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3,
    SHOW_ALL: 0xFFFFFFFF, SHOW_ELEMENT: 0x1, SHOW_ATTRIBUTE: 0x2, SHOW_TEXT: 0x4,
    SHOW_CDATA_SECTION: 0x8, SHOW_ENTITY_REFERENCE: 0x10, SHOW_ENTITY: 0x20,
    SHOW_PROCESSING_INSTRUCTION: 0x40, SHOW_COMMENT: 0x80, SHOW_DOCUMENT: 0x100,
    SHOW_DOCUMENT_TYPE: 0x200, SHOW_DOCUMENT_FRAGMENT: 0x400, SHOW_NOTATION: 0x800
};

var _RANGE_CONSTANTS = { START_TO_START: 0, START_TO_END: 1, END_TO_END: 2, END_TO_START: 3 };

// Each constant as a read-only property of `target`, as WebIDL's are.
function _withConstants(target, table) {
    Object.keys(table).forEach(function(key) {
        Object.defineProperty(target, key, { value: table[key], enumerable: true });
    });
    return target;
}

var _HTML_NS = "http://www.w3.org/1999/xhtml";
var _XML_NS = "http://www.w3.org/XML/1998/namespace";
var _XMLNS_NS = "http://www.w3.org/2000/xmlns/";
var _SVG_NS = "http://www.w3.org/2000/svg";

// DOMException, its codes and `_domError` are the runtime's.

// `Node`, `NodeFilter`: their constants; nothing constructs them.
function Node() {
    throw new TypeError("Illegal constructor");
}
_withConstants(Node, _NODE_CONSTANTS);

var NodeFilter = _withConstants({}, _NODE_FILTER_CONSTANTS);

// ---------------------------------------------------------------------------
// Names (DOM's "valid element local name", "validate and extract").
// ---------------------------------------------------------------------------

function _jValidElementLocalName(name) {
    if (name.length === 0) {
        return false;
    }
    if (/^[A-Za-z]/.test(name)) {
        return !/[\t\n\f\r \u0000\/>]/.test(name);
    }
    return /^[:_\u0080-￿][A-Za-z0-9\-.:_\u0080-￿]*$/.test(name);
}

function _jValidAttributeLocalName(name) {
    return name.length > 0 && !/[\t\n\f\r \u0000\/=>]/.test(name);
}

function _jValidNamespacePrefix(name) {
    return name.length > 0 && !/[\t\n\f\r \u0000\/>]/.test(name);
}

function _jValidDoctypeName(name) {
    return !/[\t\n\f\r \u0000>]/.test(name);
}

// [namespace, prefix, localName] of `qualifiedName` in `namespace`, or a
// throw. `element` says which local names are valid.
function _jValidateAndExtract(namespace, qualifiedName, element) {
    var ns = namespace === undefined || namespace === null || namespace === "" ? null : String(namespace);
    var qname = String(qualifiedName);
    var prefix = null;
    var local = qname;
    var colon = qname.indexOf(":");
    if (colon !== -1) {
        prefix = qname.slice(0, colon);
        local = qname.slice(colon + 1);
        if (!_jValidNamespacePrefix(prefix)) {
            throw _domError("InvalidCharacterError", "invalid namespace prefix");
        }
    }
    if (!(element ? _jValidElementLocalName(local) : _jValidAttributeLocalName(local))) {
        throw _domError("InvalidCharacterError", "invalid name");
    }
    if (prefix !== null && ns === null) {
        throw _domError("NamespaceError", "a prefix needs a namespace");
    }
    if (prefix === "xml" && ns !== _XML_NS) {
        throw _domError("NamespaceError", "xml prefix outside the XML namespace");
    }
    if ((qname === "xmlns" || prefix === "xmlns") && ns !== _XMLNS_NS) {
        throw _domError("NamespaceError", "xmlns outside the XMLNS namespace");
    }
    if (ns === _XMLNS_NS && qname !== "xmlns" && prefix !== "xmlns") {
        throw _domError("NamespaceError", "XMLNS namespace without xmlns");
    }
    return [ns, prefix, local];
}

// ---------------------------------------------------------------------------
// Nodes.
// ---------------------------------------------------------------------------

function _isJNode(x) {
    return x instanceof _JNode;
}

function _JNode() {}
_withConstants(_JNode.prototype, _NODE_CONSTANTS);

function _jDefine(proto, getters) {
    Object.keys(getters).forEach(function(key) {
        var d = getters[key];
        var desc = typeof d === "function" ? { get: d } : d;
        desc.configurable = true;
        Object.defineProperty(proto, key, desc);
    });
}

function _jInit(node, doc, type) {
    node._doc = doc;
    node._parent = null;
    node._type = type;
    node._listeners = null;
    if (type === 1 || type === 9 || type === 11) {
        node._kids = [];
    }
    return node;
}

function _jCanHaveKids(node) {
    return node._kids !== undefined;
}

function _jIndexIn(node) {
    return node._parent ? node._parent._kids.indexOf(node) : -1;
}

function _jRoot(node) {
    var n = node;
    while (n._parent) {
        n = n._parent;
    }
    return n;
}

function _jIsInclusiveAncestor(a, b) {
    for (var n = b; n; n = n._parent) {
        if (n === a) {
            return true;
        }
    }
    return false;
}

function _jDescendants(node, out) {
    var kids = node._kids || [];
    for (var i = 0; i < kids.length; ++i) {
        out.push(kids[i]);
        _jDescendants(kids[i], out);
    }
    return out;
}

function _jTextOf(node) {
    if (node._type === 3 || node._type === 4) {
        return node._data;
    }
    var s = "";
    var kids = node._kids || [];
    for (var i = 0; i < kids.length; ++i) {
        var t = kids[i]._type;
        if (t === 3 || t === 4) {
            s += kids[i]._data;
        } else if (t === 1 || t === 11) {
            s += _jTextOf(kids[i]);
        }
    }
    return s;
}

function _jChildNodes(node) {
    if (!node._kidList) {
        var kids = node._kids || [];
        node._kidList = _jLiveList(function() { return node._kids || kids; });
    }
    return node._kidList;
}

// A NodeList that follows `items()`: indexes, `length`, `item`, iteration.
function _jLiveList(items) {
    var methods = {
        item: function(i) {
            var list = items();
            var n = Number(i);
            return n >= 0 && n < list.length ? list[n] : null;
        },
        forEach: function(fn, self) {
            items().slice().forEach(fn, self);
        }
    };
    return new Proxy({}, {
        get: function(_t, key) {
            if (key === "length") {
                return items().length;
            }
            if (key === Symbol.iterator) {
                return function() { return items().slice()[Symbol.iterator](); };
            }
            if (Object.prototype.hasOwnProperty.call(methods, key)) {
                return methods[key];
            }
            if (typeof key === "string" && /^(0|[1-9][0-9]*)$/.test(key)) {
                return items()[Number(key)];
            }
            return undefined;
        },
        has: function(_t, key) {
            return key === "length" || Object.prototype.hasOwnProperty.call(methods, key)
                || (typeof key === "string" && /^(0|[1-9][0-9]*)$/.test(key) && Number(key) < items().length);
        },
        ownKeys: function() {
            return items().map(function(_n, i) { return String(i); });
        },
        getOwnPropertyDescriptor: function(_t, key) {
            var list = items();
            if (typeof key === "string" && /^(0|[1-9][0-9]*)$/.test(key) && Number(key) < list.length) {
                return { value: list[Number(key)], writable: false, enumerable: true, configurable: true };
            }
            return undefined;
        }
    });
}

// An HTMLCollection of the elements `items()` lists, by index and by name.
function _jLiveCollection(items) {
    var methods = {
        item: function(i) {
            var list = items();
            var n = Number(i);
            return n >= 0 && n < list.length ? list[n] : null;
        },
        namedItem: function(name) {
            var key = String(name);
            if (key === "") {
                return null;
            }
            var list = items();
            for (var i = 0; i < list.length; ++i) {
                if (list[i].getAttribute("id") === key) {
                    return list[i];
                }
            }
            for (var j = 0; j < list.length; ++j) {
                if (list[j].namespaceURI === _HTML_NS && list[j].getAttribute("name") === key) {
                    return list[j];
                }
            }
            return null;
        }
    };
    return new Proxy({}, {
        get: function(_t, key) {
            if (key === "length") {
                return items().length;
            }
            if (key === Symbol.iterator) {
                return function() { return items().slice()[Symbol.iterator](); };
            }
            if (Object.prototype.hasOwnProperty.call(methods, key)) {
                return methods[key];
            }
            if (typeof key === "string" && /^(0|[1-9][0-9]*)$/.test(key)) {
                return items()[Number(key)];
            }
            if (typeof key === "string") {
                var named = methods.namedItem(key);
                return named === null ? undefined : named;
            }
            return undefined;
        },
        has: function(_t, key) {
            return key === "length" || Object.prototype.hasOwnProperty.call(methods, key)
                || (typeof key === "string" && /^(0|[1-9][0-9]*)$/.test(key) && Number(key) < items().length);
        },
        ownKeys: function() {
            return items().map(function(_n, i) { return String(i); });
        },
        getOwnPropertyDescriptor: function(_t, key) {
            var list = items();
            if (typeof key === "string" && /^(0|[1-9][0-9]*)$/.test(key) && Number(key) < list.length) {
                return { value: list[Number(key)], writable: false, enumerable: true, configurable: true };
            }
            return undefined;
        }
    });
}

_jDefine(_JNode.prototype, {
    nodeType: function() { return this._type; },
    ownerDocument: function() { return this._type === 9 ? null : this._doc; },
    parentNode: function() { return this._parent; },
    parentElement: function() { return this._parent && this._parent._type === 1 ? this._parent : null; },
    childNodes: function() { return _jChildNodes(this); },
    firstChild: function() { return this._kids && this._kids.length ? this._kids[0] : null; },
    lastChild: function() { return this._kids && this._kids.length ? this._kids[this._kids.length - 1] : null; },
    previousSibling: function() {
        var i = _jIndexIn(this);
        return i > 0 ? this._parent._kids[i - 1] : null;
    },
    nextSibling: function() {
        var i = _jIndexIn(this);
        return i >= 0 && i + 1 < this._parent._kids.length ? this._parent._kids[i + 1] : null;
    },
    isConnected: function() { return _jRoot(this)._type === 9; },
    baseURI: function() { return this._doc ? this._doc.URL : "about:blank"; },
    nodeValue: {
        get: function() {
            return this._type === 3 || this._type === 4 || this._type === 7 || this._type === 8 ? this._data
                : this._type === 2 ? this._value : null;
        },
        set: function(v) {
            var s = v === null ? "" : String(v);
            if (this._type === 2) {
                this.value = s;
            } else if (this._type === 3 || this._type === 4 || this._type === 7 || this._type === 8) {
                _jReplaceData(this, 0, this._data.length, s);
            }
        }
    },
    textContent: {
        get: function() {
            if (this._type === 9 || this._type === 10) {
                return null;
            }
            if (this._type === 2) {
                return this._value;
            }
            if (this._kids) {
                return _jTextOf(this);
            }
            return this._data;
        },
        set: function(v) {
            var s = v === null || v === undefined ? "" : String(v);
            if (this._type === 1 || this._type === 11) {
                var text = s === "" ? null : _jMakeText(this._doc, s);
                _jReplaceAll(text, this);
            } else if (this._type === 2) {
                this.value = s;
            } else if (this._type === 3 || this._type === 4 || this._type === 7 || this._type === 8) {
                _jReplaceData(this, 0, this._data.length, s);
            }
        }
    }
});

_JNode.prototype.hasChildNodes = function() {
    return Boolean(this._kids && this._kids.length);
};

_JNode.prototype.getRootNode = function() {
    return _jRoot(this);
};

_JNode.prototype.contains = function(other) {
    return Boolean(other) && _isJNode(other) && _jIsInclusiveAncestor(this, other);
};

_JNode.prototype.appendChild = function(node) {
    return _jPreInsert(_jNodeArg(node), this, null);
};

_JNode.prototype.insertBefore = function(node, child) {
    return _jPreInsert(_jNodeArg(node), this, child === undefined ? null : _jNodeArg(child, true));
};

_JNode.prototype.removeChild = function(child) {
    var c = _jNodeArg(child);
    if (c._parent !== this) {
        throw _domError("NotFoundError", "the node is not a child of this node");
    }
    _jRemove(c);
    return c;
};

_JNode.prototype.replaceChild = function(node, child) {
    return _jReplace(_jNodeArg(child), _jNodeArg(node), this);
};

_JNode.prototype.cloneNode = function(deep) {
    return _jClone(this, this._doc, Boolean(deep));
};

_JNode.prototype.normalize = function() {
    var all = _jDescendants(this, []);
    for (var i = 0; i < all.length; ++i) {
        var node = all[i];
        if (node._type !== 3 || !node._parent) {
            continue;
        }
        var length = node._data.length;
        if (length === 0) {
            _jRemove(node);
            continue;
        }
        var data = "";
        var next = node.nextSibling;
        var run = [];
        while (next && next._type === 3) {
            data += next._data;
            run.push(next);
            next = next.nextSibling;
        }
        if (run.length === 0) {
            continue;
        }
        _jReplaceData(node, length, 0, data);
        var offset = length;
        for (var r = 0; r < run.length; ++r) {
            var sib = run[r];
            _jEachRange(node._doc, function(range) {
                var parent = sib._parent;
                var idx = _jIndexIn(sib);
                if (range._sc === sib) { range._sc = node; range._so += offset; }
                if (range._ec === sib) { range._ec = node; range._eo += offset; }
                if (range._sc === parent && range._so === idx) { range._sc = node; range._so = length; }
                if (range._ec === parent && range._eo === idx) { range._ec = node; range._eo = length; }
            });
            offset += sib._data.length;
            _jRemove(sib);
        }
    }
};

_JNode.prototype.isSameNode = function(other) {
    return this === other;
};

_JNode.prototype.isEqualNode = function(other) {
    return Boolean(other) && _jEqual(this, other);
};

_JNode.prototype.compareDocumentPosition = function(other) {
    return _jComparePosition(this, other);
};

_JNode.prototype.lookupNamespaceURI = function(prefix) {
    return _jLocateNamespace(this, prefix === "" || prefix === undefined ? null : prefix);
};

_JNode.prototype.isDefaultNamespace = function(ns) {
    var n = ns === "" || ns === undefined ? null : ns;
    return _jLocateNamespace(this, null) === n;
};

_JNode.prototype.lookupPrefix = function(ns) {
    if (ns === null || ns === undefined || ns === "") {
        return null;
    }
    var el = this._type === 1 ? this : this._type === 9 ? this.documentElement
        : this._type === 2 ? this._owner : this.parentElement;
    for (; el; el = el.parentElement) {
        if (el._ns === ns && el._prefix !== null) {
            return el._prefix;
        }
        for (var i = 0; i < el._attrs.length; ++i) {
            var a = el._attrs[i];
            if (a._prefix === "xmlns" && a._value === ns) {
                return a._local;
            }
        }
    }
    return null;
};

_JNode.prototype.addEventListener = function(type, fn, options) {
    _jListen(this, type, fn, options);
};

_JNode.prototype.removeEventListener = function(type, fn, options) {
    _jUnlisten(this, type, fn, options);
};

_JNode.prototype.dispatchEvent = function(ev) {
    return _jDispatch(this, ev);
};

function _jNodeArg(node, nullable) {
    if (node === null && nullable) {
        return null;
    }
    if (!_isJNode(node)) {
        throw new TypeError("parameter is not of type 'Node'");
    }
    return node;
}

function _jLocateNamespace(node, prefix) {
    switch (node._type) {
    case 1:
        if (prefix === "xml") {
            return _XML_NS;
        }
        if (prefix === "xmlns") {
            return _XMLNS_NS;
        }
        if (node._ns !== null && node._prefix === prefix) {
            return node._ns;
        }
        for (var i = 0; i < node._attrs.length; ++i) {
            var a = node._attrs[i];
            if (a._ns === _XMLNS_NS && ((a._prefix === "xmlns" && a._local === prefix)
                || (prefix === null && a._prefix === null && a._local === "xmlns"))) {
                return a._value === "" ? null : a._value;
            }
        }
        return node.parentElement ? _jLocateNamespace(node.parentElement, prefix) : null;
    case 9:
        return node.documentElement ? _jLocateNamespace(node.documentElement, prefix) : null;
    case 10:
    case 11:
        return null;
    case 2:
        return node._owner ? _jLocateNamespace(node._owner, prefix) : null;
    default:
        return node.parentElement ? _jLocateNamespace(node.parentElement, prefix) : null;
    }
}

function _jEqual(a, b) {
    if (a.nodeType !== b.nodeType) {
        return false;
    }
    switch (a.nodeType) {
    case 10:
        if (a.name !== b.name || a.publicId !== b.publicId || a.systemId !== b.systemId) {
            return false;
        }
        break;
    case 1:
        if (a.namespaceURI !== b.namespaceURI || a.prefix !== b.prefix || a.localName !== b.localName
            || a.attributes.length !== b.attributes.length) {
            return false;
        }
        for (var i = 0; i < a.attributes.length; ++i) {
            var at = a.attributes[i];
            var match = false;
            for (var j = 0; j < b.attributes.length; ++j) {
                if (_jEqual(at, b.attributes[j])) {
                    match = true;
                }
            }
            if (!match) {
                return false;
            }
        }
        break;
    case 2:
        if (a.namespaceURI !== b.namespaceURI || a.localName !== b.localName || a.value !== b.value) {
            return false;
        }
        break;
    case 7:
        if (a.target !== b.target || a.data !== b.data) {
            return false;
        }
        break;
    case 3:
    case 4:
    case 8:
        if (a.data !== b.data) {
            return false;
        }
        break;
    }
    var ak = a.childNodes;
    var bk = b.childNodes;
    if (ak.length !== bk.length) {
        return false;
    }
    for (var k = 0; k < ak.length; ++k) {
        if (!_jEqual(ak[k], bk[k])) {
            return false;
        }
    }
    return true;
}

// ---------------------------------------------------------------------------
// Tree mutation (DOM 4.2.3).
// ---------------------------------------------------------------------------

function _jEnsurePreInsertionValidity(node, parent, child) {
    var pt = parent._type;
    if (pt !== 9 && pt !== 11 && pt !== 1) {
        throw _domError("HierarchyRequestError", "this node type cannot have children");
    }
    if (_jIsInclusiveAncestor(node, parent)) {
        throw _domError("HierarchyRequestError", "the new child is an ancestor of the parent");
    }
    if (child !== null && child._parent !== parent && !(parent === document && child === document.documentElement)) {
        throw _domError("NotFoundError", "the reference node is not a child of this node");
    }
    var nt = node._type;
    if (nt !== 11 && nt !== 10 && nt !== 1 && nt !== 3 && nt !== 4 && nt !== 7 && nt !== 8) {
        throw _domError("HierarchyRequestError", "this node type cannot be inserted");
    }
    if ((nt === 3 && pt === 9) || (nt === 10 && pt !== 9)) {
        throw _domError("HierarchyRequestError", "this node cannot be inserted here");
    }
    if (pt === 9) {
        _jCheckDocumentChild(parent, node, child, null);
    }
}

// The checks a document's children must pass when `node` goes in before
// `child`, `replaced` (if any) leaving.
function _jCheckDocumentChild(doc, node, child, replaced) {
    var kids = doc._kids.filter(function(k) { return k !== replaced; });
    var hasElement = kids.some(function(k) { return k.nodeType === 1; });
    var hasDoctype = kids.some(function(k) { return k.nodeType === 10; });
    var at = child === null ? kids.length : kids.indexOf(child);
    if (replaced !== null && child === replaced) {
        at = doc._kids.indexOf(replaced);
        kids = doc._kids.slice(0, at).concat(doc._kids.slice(at + 1));
        hasElement = kids.some(function(k) { return k.nodeType === 1; });
        hasDoctype = kids.some(function(k) { return k.nodeType === 10; });
    }
    var doctypeAfter = kids.slice(at).some(function(k) { return k.nodeType === 10; });
    var elementBefore = kids.slice(0, at).some(function(k) { return k.nodeType === 1; });
    var fail = function() { throw _domError("HierarchyRequestError", "a document cannot hold this"); };
    if (node._type === 11) {
        var elements = node._kids.filter(function(k) { return k.nodeType === 1; }).length;
        if (elements > 1 || node._kids.some(function(k) { return k._type === 3; })) {
            fail();
        }
        if (elements === 1 && (hasElement || doctypeAfter)) {
            fail();
        }
    } else if (node._type === 1) {
        if (hasElement || doctypeAfter) {
            fail();
        }
    } else if (node._type === 10) {
        if (hasDoctype || elementBefore || (child === null && hasElement)) {
            fail();
        }
    }
}

function _jPreInsert(node, parent, child) {
    _jEnsurePreInsertionValidity(node, parent, child);
    var ref = child === node ? node.nextSibling : child;
    _jInsert(node, parent, ref);
    return node;
}

function _jInsert(node, parent, child) {
    var nodes = node._type === 11 ? node._kids.slice() : [node];
    var count = nodes.length;
    if (count === 0) {
        return;
    }
    if (node._type === 11) {
        for (var r = nodes.length - 1; r >= 0; --r) {
            _jRemove(nodes[r]);
        }
    }
    if (child !== null) {
        var at = parent._kids.indexOf(child);
        _jEachRange(parent._doc || parent, function(range) {
            if (range._sc === parent && range._so > at) { range._so += count; }
            if (range._ec === parent && range._eo > at) { range._eo += count; }
        });
    }
    for (var i = 0; i < nodes.length; ++i) {
        var n = nodes[i];
        if (n._parent) {
            _jRemove(n);
        }
        _jAdopt(n, parent._type === 9 ? parent : parent._doc);
        var index = child === null ? parent._kids.length : parent._kids.indexOf(child);
        _jSpliceKids(parent, index, 0, n);
        n._parent = parent;
    }
    _jChanged(parent);
}

function _jAdopt(node, doc) {
    if (node._doc === doc) {
        return;
    }
    var all = [node].concat(_jDescendants(node, []));
    all.forEach(function(n) {
        n._doc = doc;
        if (n._attrs) {
            n._attrs.forEach(function(a) { a._doc = doc; });
        }
    });
}

function _jRemove(node) {
    var parent = node._parent;
    var index = parent._kids.indexOf(node);
    var doc = parent._type === 9 ? parent : parent._doc;
    _jEachRange(doc, function(range) {
        if (_jIsInclusiveAncestor(node, range._sc)) { range._sc = parent; range._so = index; }
        if (_jIsInclusiveAncestor(node, range._ec)) { range._ec = parent; range._eo = index; }
        if (range._sc === parent && range._so > index) { range._so -= 1; }
        if (range._ec === parent && range._eo > index) { range._eo -= 1; }
    });
    if (doc && doc._iterators) {
        doc._iterators.forEach(function(it) { _jIteratorPreRemove(it, node); });
    }
    _jSpliceKids(parent, index, 1);
    node._parent = null;
    _jChanged(parent);
}

function _jReplace(child, node, parent) {
    var pt = parent._type;
    if (pt !== 9 && pt !== 11 && pt !== 1) {
        throw _domError("HierarchyRequestError", "this node type cannot have children");
    }
    if (_jIsInclusiveAncestor(node, parent)) {
        throw _domError("HierarchyRequestError", "the new child is an ancestor of the parent");
    }
    if (child._parent !== parent) {
        throw _domError("NotFoundError", "the node to replace is not a child of this node");
    }
    var nt = node._type;
    if (nt !== 11 && nt !== 10 && nt !== 1 && nt !== 3 && nt !== 4 && nt !== 7 && nt !== 8) {
        throw _domError("HierarchyRequestError", "this node type cannot be inserted");
    }
    if ((nt === 3 && pt === 9) || (nt === 10 && pt !== 9)) {
        throw _domError("HierarchyRequestError", "this node cannot be inserted here");
    }
    if (pt === 9) {
        _jCheckDocumentChild(parent, node, child, child);
    }
    var ref = child.nextSibling;
    if (ref === node) {
        ref = node.nextSibling;
    }
    if (child._parent) {
        _jRemove(child);
    }
    _jInsert(node, parent, ref);
    return child;
}

function _jReplaceAll(node, parent) {
    var kids = parent._kids.slice();
    for (var i = kids.length - 1; i >= 0; --i) {
        _jRemove(kids[i]);
    }
    if (node) {
        _jInsert(node, parent, null);
    }
}

// What a style sheet of the tree reads changed.
function _jChanged(node) {
    var doc = node._type === 9 ? node : node._doc;
    if (doc) {
        doc._version = (doc._version || 0) + 1;
    }
}

function _jClone(node, doc, deep) {
    var copy;
    switch (node._type) {
    case 1:
        copy = _jMakeElement(doc, node._local, node._ns, node._prefix);
        node._attrs.forEach(function(a) {
            var c = _jMakeAttr(doc, a._local, a._ns, a._prefix, a._value);
            c._owner = copy;
            copy._attrs.push(c);
        });
        if (node._checkedSet) {
            copy._checked = node._checked;
            copy._checkedSet = true;
        }
        break;
    case 2:
        copy = _jMakeAttr(doc, node._local, node._ns, node._prefix, node._value);
        break;
    case 3:
        copy = _jInit(new _JText(), doc, 3);
        copy._data = node._data;
        break;
    case 4:
        copy = _jInit(new _JCDATASection(), doc, 4);
        copy._data = node._data;
        break;
    case 7:
        copy = _jInit(new _JProcessingInstruction(), doc, 7);
        copy._target = node._target;
        copy._data = node._data;
        break;
    case 8:
        copy = _jInit(new _JComment(), doc, 8);
        copy._data = node._data;
        break;
    case 9:
        copy = _jMakeDocument(node._html, node._contentType);
        copy._url = node._url;
        doc = copy;
        break;
    case 10:
        copy = _jInit(new _JDocumentType(), doc, 10);
        copy._name = node._name;
        copy._publicId = node._publicId;
        copy._systemId = node._systemId;
        break;
    case 11:
        copy = _jInit(new _JDocumentFragment(), doc, 11);
        break;
    }
    if (deep && node._kids) {
        node._kids.forEach(function(k) {
            _jInsert(_jClone(k, doc, true), copy, null);
        });
    }
    return copy;
}

function _jComparePosition(a, b) {
    if (a === b) {
        return 0;
    }
    if (!b || typeof b !== "object" || b.nodeType === undefined) {
        throw new TypeError("parameter is not of type 'Node'");
    }
    var node1 = b;
    var node2 = a;
    var attr1 = null;
    var attr2 = null;
    if (node1.nodeType === 2) {
        attr1 = node1;
        node1 = attr1.ownerElement;
    }
    if (node2.nodeType === 2) {
        attr2 = node2;
        node2 = attr2.ownerElement;
        if (attr1 && node1 && node2 === node1) {
            var attrs = node2.attributes;
            for (var i = 0; i < attrs.length; ++i) {
                if (attrs[i] === attr1) {
                    return 32 + 2;
                }
                if (attrs[i] === attr2) {
                    return 32 + 4;
                }
            }
        }
    }
    var chain1 = _gChain(node1);
    var chain2 = _gChain(node2);
    if (!node1 || !node2 || chain1[0] !== chain2[0]) {
        return 1 + 32 + 2;
    }
    if ((!attr1 && _gHasInChain(chain1, node2)) || (attr1 && node1 === node2)) {
        return 8 + 2;
    }
    if ((!attr2 && _gHasInChain(chain2, node1)) || (attr2 && node1 === node2)) {
        return 16 + 4;
    }
    return _gPrecedes(node1, node2) ? 2 : 4;
}

// ---------------------------------------------------------------------------
// Generic tree reads: through DOM properties, so they work on both kinds of
// node.
// ---------------------------------------------------------------------------

// The node's ancestors and itself, root first.
function _gChain(node) {
    var chain = [];
    for (var n = node; n; n = n.parentNode) {
        chain.unshift(n);
    }
    return chain;
}

function _gHasInChain(chain, node) {
    return chain.indexOf(node) !== -1;
}

function _gIndex(node) {
    var i = 0;
    for (var n = node.previousSibling; n; n = n.previousSibling) {
        i += 1;
    }
    return i;
}

function _gLength(node) {
    var t = node.nodeType;
    if (t === 10) {
        return 0;
    }
    if (t === 3 || t === 4 || t === 7 || t === 8) {
        return node.data.length;
    }
    return node.childNodes.length;
}

function _gChildAt(node, index) {
    var n = node.firstChild;
    for (var i = 0; n && i < index; ++i) {
        n = n.nextSibling;
    }
    return n;
}

function _gRoot(node) {
    var n = node;
    while (n.parentNode) {
        n = n.parentNode;
    }
    return n;
}

function _gIsInclusiveAncestor(a, b) {
    for (var n = b; n; n = n.parentNode) {
        if (n === a) {
            return true;
        }
    }
    return false;
}

// Whether `a` comes before `b` in tree order (same tree).
function _gPrecedes(a, b) {
    var ca = _gChain(a);
    var cb = _gChain(b);
    var i = 0;
    while (i < ca.length && i < cb.length && ca[i] === cb[i]) {
        i += 1;
    }
    if (i === ca.length) {
        return true;
    }
    if (i === cb.length) {
        return false;
    }
    for (var n = ca[i].nextSibling; n; n = n.nextSibling) {
        if (n === cb[i]) {
            return true;
        }
    }
    return false;
}

// The node after `node` in tree order within `root`, or null.
function _gFollowing(node, root) {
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

function _gPreceding(node, root) {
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

// ---------------------------------------------------------------------------
// Node kinds.
// ---------------------------------------------------------------------------

function _JCharacterData() {}
_JCharacterData.prototype = Object.create(_JNode.prototype);
_jDefine(_JCharacterData.prototype, {
    data: {
        get: function() { return this._data; },
        set: function(v) { _jReplaceData(this, 0, this._data.length, v === null ? "" : String(v)); }
    },
    length: function() { return this._data.length; },
    previousElementSibling: function() {
        for (var n = this.previousSibling; n; n = n.previousSibling) {
            if (n._type === 1) {
                return n;
            }
        }
        return null;
    },
    nextElementSibling: function() {
        for (var n = this.nextSibling; n; n = n.nextSibling) {
            if (n._type === 1) {
                return n;
            }
        }
        return null;
    }
});

_JCharacterData.prototype.substringData = function(offset, count) {
    var o = _jUnsigned(offset);
    if (o > this._data.length) {
        throw _domError("IndexSizeError", "offset is past the end");
    }
    return this._data.substr(o, _jUnsigned(count));
};

_JCharacterData.prototype.appendData = function(s) {
    _jReplaceData(this, this._data.length, 0, String(s));
};

_JCharacterData.prototype.insertData = function(offset, s) {
    _jReplaceData(this, _jUnsigned(offset), 0, String(s));
};

_JCharacterData.prototype.deleteData = function(offset, count) {
    _jReplaceData(this, _jUnsigned(offset), _jUnsigned(count), "");
};

_JCharacterData.prototype.replaceData = function(offset, count, s) {
    _jReplaceData(this, _jUnsigned(offset), _jUnsigned(count), String(s));
};

_JCharacterData.prototype.remove = function() {
    if (this._parent) {
        _jRemove(this);
    }
};

function _jUnsigned(v) {
    return Number(v) >>> 0;
}

function _jReplaceData(node, offset, count, data) {
    var length = node._data.length;
    if (offset > length) {
        throw _domError("IndexSizeError", "offset is past the end");
    }
    if (offset + count > length) {
        count = length - offset;
    }
    node._data = node._data.slice(0, offset) + data + node._data.slice(offset + count);
    _jEachRange(node._doc, function(range) {
        if (range._sc === node && range._so > offset && range._so <= offset + count) { range._so = offset; }
        if (range._ec === node && range._eo > offset && range._eo <= offset + count) { range._eo = offset; }
        if (range._sc === node && range._so > offset + count) { range._so += data.length - count; }
        if (range._ec === node && range._eo > offset + count) { range._eo += data.length - count; }
    });
    if (node._type === 3 && node._parent) {
        _jChanged(node._parent);
    }
}

function _JText() {}
_JText.prototype = Object.create(_JCharacterData.prototype);
_jDefine(_JText.prototype, {
    nodeName: function() { return "#text"; },
    wholeText: function() {
        var start = this;
        while (start.previousSibling && start.previousSibling._type === 3) {
            start = start.previousSibling;
        }
        var s = "";
        for (var n = start; n && n._type === 3; n = n.nextSibling) {
            s += n._data;
        }
        return s;
    }
});

_JText.prototype.splitText = function(offset) {
    var o = _jUnsigned(offset);
    var length = this._data.length;
    if (o > length) {
        throw _domError("IndexSizeError", "offset is past the end");
    }
    var count = length - o;
    var newData = this._data.substr(o, count);
    var made = _jInit(this._type === 4 ? new _JCDATASection() : new _JText(), this._doc, this._type);
    made._data = newData;
    var parent = this._parent;
    if (parent) {
        _jInsert(made, parent, this.nextSibling);
        var self = this;
        var idx = _jIndexIn(this);
        _jEachRange(this._doc, function(range) {
            if (range._sc === self && range._so > o) { range._sc = made; range._so -= o; }
            if (range._ec === self && range._eo > o) { range._ec = made; range._eo -= o; }
            if (range._sc === parent && range._so === idx + 1) { range._so += 1; }
            if (range._ec === parent && range._eo === idx + 1) { range._eo += 1; }
        });
    }
    _jReplaceData(this, o, count, "");
    return made;
};

function _JCDATASection() {}
_JCDATASection.prototype = Object.create(_JText.prototype);
_jDefine(_JCDATASection.prototype, {
    nodeName: function() { return "#cdata-section"; }
});

function _JComment() {}
_JComment.prototype = Object.create(_JCharacterData.prototype);
_jDefine(_JComment.prototype, {
    nodeName: function() { return "#comment"; }
});

function _JProcessingInstruction() {}
_JProcessingInstruction.prototype = Object.create(_JCharacterData.prototype);
_jDefine(_JProcessingInstruction.prototype, {
    nodeName: function() { return this._target; },
    target: function() { return this._target; }
});

function _JDocumentType() {}
_JDocumentType.prototype = Object.create(_JNode.prototype);
_jDefine(_JDocumentType.prototype, {
    nodeName: function() { return this._name; },
    name: function() { return this._name; },
    publicId: function() { return this._publicId; },
    systemId: function() { return this._systemId; }
});

_JDocumentType.prototype.remove = _JCharacterData.prototype.remove;

function _JDocumentFragment() {}
_JDocumentFragment.prototype = Object.create(_JNode.prototype);
_jDefine(_JDocumentFragment.prototype, {
    nodeName: function() { return "#document-fragment"; },
    children: function() { return _jElementChildren(this); },
    childElementCount: function() { return this._kids.filter(function(k) { return k._type === 1; }).length; },
    firstElementChild: function() { return _jFirstElement(this._kids); },
    lastElementChild: function() { return _jFirstElement(this._kids.slice().reverse()); }
});

_JDocumentFragment.prototype.getElementById = function(id) {
    return _jFindById(this, String(id));
};

_JDocumentFragment.prototype.querySelector = function(sel) {
    return _jQuery(this, sel, true)[0] || null;
};

_JDocumentFragment.prototype.querySelectorAll = function(sel) {
    return _jStaticList(_jQuery(this, sel, false));
};

function _jFirstElement(list) {
    for (var i = 0; i < list.length; ++i) {
        if (list[i]._type === 1) {
            return list[i];
        }
    }
    return null;
}

function _jElementChildren(node) {
    if (!node._childCollection) {
        node._childCollection = _jLiveCollection(function() {
            return node._kids.filter(function(k) { return k._type === 1; });
        });
    }
    return node._childCollection;
}

function _jStaticList(arr) {
    var list = arr.slice();
    Object.defineProperty(list, "item", {
        value: function(i) { var n = Number(i); return n >= 0 && n < list.length ? list[n] : null; }
    });
    return list;
}

function _jFindById(root, id) {
    if (id === "") {
        return null;
    }
    var all = _jDescendants(root, []);
    for (var i = 0; i < all.length; ++i) {
        if (all[i]._type === 1 && all[i].getAttribute("id") === id) {
            return all[i];
        }
    }
    return null;
}

// ---------------------------------------------------------------------------
// Attributes and elements.
// ---------------------------------------------------------------------------

function _JAttr() {}
_JAttr.prototype = Object.create(_JNode.prototype);
_jDefine(_JAttr.prototype, {
    nodeName: function() { return this.name; },
    name: function() { return this._prefix === null ? this._local : this._prefix + ":" + this._local; },
    localName: function() { return this._local; },
    namespaceURI: function() { return this._ns; },
    prefix: function() { return this._prefix; },
    ownerElement: function() { return this._owner; },
    specified: function() { return true; },
    value: {
        get: function() { return this._value; },
        set: function(v) {
            var s = String(v);
            if (this._owner) {
                _jChangeAttr(this._owner, this, s);
            } else {
                this._value = s;
            }
        }
    }
});

function _jMakeAttr(doc, local, ns, prefix, value) {
    var a = _jInit(new _JAttr(), doc, 2);
    a._local = local;
    a._ns = ns;
    a._prefix = prefix;
    a._value = value;
    a._owner = null;
    return a;
}

function _JElement() {}
_JElement.prototype = Object.create(_JNode.prototype);

function _jIsHtmlElement(el) {
    return el._ns === _HTML_NS && el._doc && el._doc._html;
}

function _jQualifiedName(el) {
    return el._prefix === null ? el._local : el._prefix + ":" + el._local;
}

_jDefine(_JElement.prototype, {
    nodeName: function() { return this.tagName; },
    tagName: function() {
        var q = _jQualifiedName(this);
        return _jIsHtmlElement(this) ? q.toUpperCase() : q;
    },
    localName: function() { return this._local; },
    namespaceURI: function() { return this._ns; },
    prefix: function() { return this._prefix; },
    attributes: function() { return _jAttributeMap(this); },
    id: {
        get: function() { var v = this.getAttribute("id"); return v === null ? "" : v; },
        set: function(v) { this.setAttribute("id", v); }
    },
    className: {
        get: function() { var v = this.getAttribute("class"); return v === null ? "" : v; },
        set: function(v) { this.setAttribute("class", v); }
    },
    classList: function() { return _jClassList(this); },
    children: function() { return _jElementChildren(this); },
    childElementCount: function() { return this._kids.filter(function(k) { return k._type === 1; }).length; },
    firstElementChild: function() { return _jFirstElement(this._kids); },
    lastElementChild: function() { return _jFirstElement(this._kids.slice().reverse()); },
    previousElementSibling: Object.getOwnPropertyDescriptor(_JCharacterData.prototype, "previousElementSibling").get,
    nextElementSibling: Object.getOwnPropertyDescriptor(_JCharacterData.prototype, "nextElementSibling").get,
    title: {
        get: function() { var v = this.getAttribute("title"); return v === null ? "" : v; },
        set: function(v) { this.setAttribute("title", v); }
    },
    lang: {
        get: function() { var v = this.getAttribute("lang"); return v === null ? "" : v; },
        set: function(v) { this.setAttribute("lang", v); }
    },
    dir: {
        get: function() { var v = this.getAttribute("dir"); return v === null ? "" : v; },
        set: function(v) { this.setAttribute("dir", v); }
    },
    style: function() { return _jStyleDecl(this); },
    innerHTML: {
        get: function() { return _jSerializeChildren(this); },
        set: function(v) { _jSetInnerHTML(this, String(v)); }
    },
    outerHTML: function() { return _jSerialize(this); }
});

function _jFindAttr(el, qname) {
    var name = _jIsHtmlElement(el) ? String(qname).toLowerCase() : String(qname);
    for (var i = 0; i < el._attrs.length; ++i) {
        var a = el._attrs[i];
        if ((a._prefix === null ? a._local : a._prefix + ":" + a._local) === name) {
            return a;
        }
    }
    return null;
}

function _jFindAttrNS(el, ns, local) {
    var n = ns === undefined || ns === "" ? null : ns;
    for (var i = 0; i < el._attrs.length; ++i) {
        var a = el._attrs[i];
        if (a._ns === n && a._local === local) {
            return a;
        }
    }
    return null;
}

function _jChangeAttr(el, attr, value) {
    attr._value = value;
    _jAttrChanged(el, attr._local);
}

function _jAttrChanged(el, name) {
    _jChanged(el);
    if (name === "class") {
        el._classes = null;
    }
}

_JElement.prototype.getAttribute = function(name) {
    var a = _jFindAttr(this, name);
    return a ? a._value : null;
};

_JElement.prototype.getAttributeNS = function(ns, local) {
    var a = _jFindAttrNS(this, ns, String(local));
    return a ? a._value : null;
};

_JElement.prototype.hasAttribute = function(name) {
    return _jFindAttr(this, name) !== null;
};

_JElement.prototype.hasAttributeNS = function(ns, local) {
    return _jFindAttrNS(this, ns, String(local)) !== null;
};

_JElement.prototype.hasAttributes = function() {
    return this._attrs.length > 0;
};

_JElement.prototype.getAttributeNames = function() {
    return this._attrs.map(function(a) { return a.name; });
};

_JElement.prototype.setAttribute = function(name, value) {
    var qname = String(name);
    if (!_jValidAttributeLocalName(qname)) {
        throw _domError("InvalidCharacterError", "invalid attribute name");
    }
    if (_jIsHtmlElement(this)) {
        qname = qname.toLowerCase();
    }
    var a = _jFindAttr(this, qname);
    if (a) {
        _jChangeAttr(this, a, String(value));
        return;
    }
    a = _jMakeAttr(this._doc, qname, null, null, String(value));
    a._owner = this;
    this._attrs.push(a);
    _jAttrChanged(this, qname);
};

_JElement.prototype.setAttributeNS = function(ns, qname, value) {
    var parts = _jValidateAndExtract(ns, qname, false);
    var a = _jFindAttrNS(this, parts[0], parts[2]);
    if (a) {
        _jChangeAttr(this, a, String(value));
        return;
    }
    a = _jMakeAttr(this._doc, parts[2], parts[0], parts[1], String(value));
    a._owner = this;
    this._attrs.push(a);
    _jAttrChanged(this, parts[2]);
};

_JElement.prototype.removeAttribute = function(name) {
    var a = _jFindAttr(this, name);
    if (a) {
        this._attrs.splice(this._attrs.indexOf(a), 1);
        a._owner = null;
        _jAttrChanged(this, a._local);
    }
};

_JElement.prototype.removeAttributeNS = function(ns, local) {
    var a = _jFindAttrNS(this, ns, String(local));
    if (a) {
        this._attrs.splice(this._attrs.indexOf(a), 1);
        a._owner = null;
        _jAttrChanged(this, a._local);
    }
};

_JElement.prototype.toggleAttribute = function(name, force) {
    var has = this.hasAttribute(name);
    if (has && force !== true) {
        this.removeAttribute(name);
        return false;
    }
    if (!has && force !== false) {
        this.setAttribute(name, "");
        return true;
    }
    return has;
};

_JElement.prototype.getAttributeNode = function(name) {
    return _jFindAttr(this, name);
};

_JElement.prototype.getAttributeNodeNS = function(ns, local) {
    return _jFindAttrNS(this, ns, String(local));
};

_JElement.prototype.setAttributeNode = function(attr) {
    return _jSetAttrNode(this, attr);
};

_JElement.prototype.setAttributeNodeNS = function(attr) {
    return _jSetAttrNode(this, attr);
};

_JElement.prototype.removeAttributeNode = function(attr) {
    var i = this._attrs.indexOf(attr);
    if (i === -1) {
        throw _domError("NotFoundError", "the attribute is not this element's");
    }
    this._attrs.splice(i, 1);
    attr._owner = null;
    _jAttrChanged(this, attr._local);
    return attr;
};

function _jSetAttrNode(el, attr) {
    if (attr._owner && attr._owner !== el) {
        throw _domError("InUseAttributeError", "the attribute is another element's");
    }
    var old = _jFindAttrNS(el, attr._ns, attr._local);
    if (old === attr) {
        return attr;
    }
    _jAdopt(attr, el._doc);
    if (old) {
        el._attrs[el._attrs.indexOf(old)] = attr;
        old._owner = null;
    } else {
        el._attrs.push(attr);
    }
    attr._owner = el;
    _jAttrChanged(el, attr._local);
    return old;
}

function _jAttributeMap(el) {
    if (el._attrMap) {
        return el._attrMap;
    }
    var methods = {
        item: function(i) { var n = Number(i); return n >= 0 && n < el._attrs.length ? el._attrs[n] : null; },
        getNamedItem: function(name) { return _jFindAttr(el, name); },
        getNamedItemNS: function(ns, local) { return _jFindAttrNS(el, ns, String(local)); },
        setNamedItem: function(attr) { return _jSetAttrNode(el, attr); },
        setNamedItemNS: function(attr) { return _jSetAttrNode(el, attr); },
        removeNamedItem: function(name) {
            var a = _jFindAttr(el, name);
            if (!a) {
                throw _domError("NotFoundError", "no such attribute");
            }
            return el.removeAttributeNode(a);
        },
        removeNamedItemNS: function(ns, local) {
            var a = _jFindAttrNS(el, ns, String(local));
            if (!a) {
                throw _domError("NotFoundError", "no such attribute");
            }
            return el.removeAttributeNode(a);
        }
    };
    el._attrMap = new Proxy({}, {
        get: function(_t, key) {
            if (key === "length") {
                return el._attrs.length;
            }
            if (key === Symbol.iterator) {
                return function() { return el._attrs.slice()[Symbol.iterator](); };
            }
            if (Object.prototype.hasOwnProperty.call(methods, key)) {
                return methods[key];
            }
            if (typeof key === "string" && /^(0|[1-9][0-9]*)$/.test(key)) {
                return el._attrs[Number(key)];
            }
            if (typeof key === "string") {
                return _jFindAttr(el, key) || undefined;
            }
            return undefined;
        }
    });
    return el._attrMap;
}

function _jClassList(el) {
    if (el._classList) {
        return el._classList;
    }
    var tokens = function() {
        var v = el.getAttribute("class");
        return v === null ? [] : v.split(/[\t\n\f\r ]+/).filter(function(t, i, all) {
            return t !== "" && all.indexOf(t) === i;
        });
    };
    var write = function(list) { el.setAttribute("class", list.join(" ")); };
    el._classList = {
        get length() { return tokens().length; },
        get value() { return el.className; },
        item: function(i) { var t = tokens(); return i >= 0 && i < t.length ? t[i] : null; },
        contains: function(t) { return tokens().indexOf(String(t)) !== -1; },
        add: function() {
            var list = tokens();
            for (var i = 0; i < arguments.length; ++i) {
                if (list.indexOf(String(arguments[i])) === -1) {
                    list.push(String(arguments[i]));
                }
            }
            write(list);
        },
        remove: function() {
            var drop = Array.prototype.map.call(arguments, String);
            write(tokens().filter(function(t) { return drop.indexOf(t) === -1; }));
        },
        toggle: function(t, force) {
            var has = this.contains(t);
            if (has && force !== true) {
                this.remove(t);
                return false;
            }
            if (!has && force !== false) {
                this.add(t);
                return true;
            }
            return has;
        },
        toString: function() { return el.className; }
    };
    return el._classList;
}

// A `style` of an element that is never drawn: its `style` attribute, read
// and written as declarations.
function _jStyleDecl(el) {
    if (el._styleDecl) {
        return el._styleDecl;
    }
    var read = function() {
        var v = el.getAttribute("style");
        return v === null ? [] : _jParseDeclarations(v);
    };
    var write = function(decls) {
        el.setAttribute("style", decls.map(function(d) {
            return d[0] + ": " + d[1] + (d[2] ? " !important" : "") + ";";
        }).join(" "));
    };
    var methods = {
        getPropertyValue: function(name) {
            var key = String(name).toLowerCase();
            var found = read().filter(function(d) { return d[0] === key; }).pop();
            return found ? found[1] : "";
        },
        getPropertyPriority: function(name) {
            var key = String(name).toLowerCase();
            var found = read().filter(function(d) { return d[0] === key; }).pop();
            return found && found[2] ? "important" : "";
        },
        setProperty: function(name, value, priority) {
            var key = String(name).toLowerCase();
            var decls = read().filter(function(d) { return d[0] !== key; });
            if (value !== null && String(value) !== "") {
                decls.push([key, String(value), priority === "important"]);
            }
            write(decls);
        },
        removeProperty: function(name) {
            var old = methods.getPropertyValue(name);
            var key = String(name).toLowerCase();
            write(read().filter(function(d) { return d[0] !== key; }));
            return old;
        }
    };
    var cssName = function(prop) {
        if (prop === "cssFloat") {
            return "float";
        }
        return prop.replace(/[A-Z]/g, function(c) { return "-" + c.toLowerCase(); });
    };
    el._styleDecl = new Proxy({}, {
        get: function(_t, key) {
            if (Object.prototype.hasOwnProperty.call(methods, key)) {
                return methods[key];
            }
            if (key === "cssText") {
                var s = el.getAttribute("style");
                return s === null ? "" : s;
            }
            if (key === "length") {
                return read().length;
            }
            if (typeof key === "string") {
                return methods.getPropertyValue(cssName(key));
            }
            return undefined;
        },
        set: function(_t, key, value) {
            if (key === "cssText") {
                el.setAttribute("style", String(value));
            } else if (typeof key === "string") {
                methods.setProperty(cssName(key), value);
            }
            return true;
        }
    });
    return el._styleDecl;
}

// `[name, value, important]` of each declaration of `text`.
function _jParseDeclarations(text) {
    var out = [];
    String(text).split(";").forEach(function(part) {
        var colon = part.indexOf(":");
        if (colon === -1) {
            return;
        }
        var name = part.slice(0, colon).trim().toLowerCase();
        var value = part.slice(colon + 1).trim();
        var important = /!\s*important\s*$/i.test(value);
        if (important) {
            value = value.replace(/!\s*important\s*$/i, "").trim();
        }
        if (name !== "" && value !== "") {
            out.push([name, value, important]);
        }
    });
    return out;
}

_JElement.prototype.getElementsByTagName = function(name) {
    return _jByTagName(this, String(name));
};

_JElement.prototype.getElementsByTagNameNS = function(ns, local) {
    return _jByTagNameNS(this, ns, String(local));
};

_JElement.prototype.getElementsByClassName = function(names) {
    return _jByClassName(this, String(names));
};

_JElement.prototype.querySelector = function(sel) {
    return _jQuery(this, sel, true)[0] || null;
};

_JElement.prototype.querySelectorAll = function(sel) {
    return _jStaticList(_jQuery(this, sel, false));
};

_JElement.prototype.matches = function(sel) {
    return _jMatchesSelector(this, sel);
};

_JElement.prototype.closest = function(sel) {
    for (var el = this; el && el._type === 1; el = el._parent) {
        if (_jMatchesSelector(el, sel)) {
            return el;
        }
    }
    return null;
};

_JElement.prototype.remove = _JCharacterData.prototype.remove;

_JElement.prototype.insertAdjacentElement = function(where, el) {
    var w = String(where).toLowerCase();
    if (w === "beforebegin") {
        return this._parent ? this._parent.insertBefore(el, this) : null;
    }
    if (w === "afterbegin") {
        return this.insertBefore(el, this.firstChild);
    }
    if (w === "beforeend") {
        return this.appendChild(el);
    }
    if (w === "afterend") {
        return this._parent ? this._parent.insertBefore(el, this.nextSibling) : null;
    }
    throw _domError("SyntaxError", "bad position");
};

function _jByTagName(root, name) {
    var all = name === "*";
    var lower = name.toLowerCase();
    return _jLiveCollection(function() {
        return _jDescendants(root, []).filter(function(n) {
            if (n._type !== 1) {
                return false;
            }
            if (all) {
                return true;
            }
            var q = _jQualifiedName(n);
            return _jIsHtmlElement(n) ? q === lower : q === name;
        });
    });
}

function _jByTagNameNS(root, ns, local) {
    var n0 = ns === "" ? null : ns;
    return _jLiveCollection(function() {
        return _jDescendants(root, []).filter(function(n) {
            return n._type === 1 && (n0 === "*" || n._ns === n0) && (local === "*" || n._local === local);
        });
    });
}

function _jByClassName(root, names) {
    var wanted = names.split(/[\t\n\f\r ]+/).filter(function(t) { return t !== ""; });
    return _jLiveCollection(function() {
        if (wanted.length === 0) {
            return [];
        }
        return _jDescendants(root, []).filter(function(n) {
            if (n._type !== 1) {
                return false;
            }
            var own = n.className.split(/[\t\n\f\r ]+/);
            return wanted.every(function(w) { return own.indexOf(w) !== -1; });
        });
    });
}

function _jMakeElement(doc, local, ns, prefix) {
    var el = _jInit(new _JElement(), doc, 1);
    el._local = local;
    el._ns = ns;
    el._prefix = prefix;
    el._attrs = [];
    return el;
}

// ---------------------------------------------------------------------------
// Documents.
// ---------------------------------------------------------------------------

function _JDocument() {}
_JDocument.prototype = Object.create(_JNode.prototype);

function _jMakeDocument(html, contentType) {
    var doc = _jInit(new _JDocument(), null, 9);
    doc._doc = doc;
    doc._html = Boolean(html);
    doc._contentType = contentType || (html ? "text/html" : "application/xml");
    doc._url = "about:blank";
    doc._ranges = [];
    doc._iterators = [];
    doc._version = 0;
    return doc;
}

_jDefine(_JDocument.prototype, {
    nodeName: function() { return "#document"; },
    URL: function() { return this._url; },
    documentURI: function() { return this._url; },
    contentType: function() { return this._contentType; },
    characterSet: function() { return "UTF-8"; },
    charset: function() { return "UTF-8"; },
    inputEncoding: function() { return "UTF-8"; },
    compatMode: function() { return "CSS1Compat"; },
    doctype: function() { return _jFirstOfType(this._kids, 10); },
    documentElement: function() { return _jFirstElement(this._kids); },
    implementation: function() { return _jImplementation(this); },
    defaultView: function() { return this._view || null; },
    children: function() { return _jElementChildren(this); },
    childElementCount: function() { return this._kids.filter(function(k) { return k._type === 1; }).length; },
    firstElementChild: function() { return _jFirstElement(this._kids); },
    lastElementChild: function() { return _jFirstElement(this._kids.slice().reverse()); },
    head: function() {
        var root = this.documentElement;
        return root && root._local === "html" && root._ns === _HTML_NS
            ? _jFirstElement(root._kids.filter(function(k) { return k._local === "head" && k._ns === _HTML_NS; }))
            : null;
    },
    body: function() {
        var root = this.documentElement;
        return root && root._local === "html" && root._ns === _HTML_NS
            ? _jFirstElement(root._kids.filter(function(k) {
                return (k._local === "body" || k._local === "frameset") && k._ns === _HTML_NS;
            }))
            : null;
    },
    title: {
        get: function() {
            var root = this.documentElement;
            var t = null;
            if (root && root._ns === _SVG_NS && root._local === "svg") {
                t = _jFirstElement(root._kids.filter(function(k) { return k._local === "title" && k._ns === _SVG_NS; }));
            } else if (root) {
                var all = _jDescendants(root, []);
                for (var i = 0; i < all.length && !t; ++i) {
                    if (all[i]._type === 1 && all[i]._local === "title" && all[i]._ns === _HTML_NS) {
                        t = all[i];
                    }
                }
            }
            return t ? _jTextOf(t).replace(/[\t\n\f\r ]+/g, " ").replace(/^ | $/g, "") : "";
        },
        set: function(v) {
            var root = this.documentElement;
            if (!root || root._ns !== _HTML_NS) {
                return;
            }
            var all = _jDescendants(root, []);
            var t = null;
            for (var i = 0; i < all.length && !t; ++i) {
                if (all[i]._type === 1 && all[i]._local === "title" && all[i]._ns === _HTML_NS) {
                    t = all[i];
                }
            }
            if (!t) {
                var head = this.head;
                if (!head) {
                    return;
                }
                t = this.createElement("title");
                head.appendChild(t);
            }
            t.textContent = v;
        }
    },
    forms: function() { return _jByLocal(this, "form"); },
    images: function() { return _jByLocal(this, "img"); },
    styleSheets: function() {
        var doc = this;
        return doc._styleSheets || (doc._styleSheets = _jLiveList(function() { return _jSheets(doc); }));
    },
    links: function() {
        var doc = this;
        return _jLiveCollection(function() {
            return _jDescendants(doc, []).filter(function(n) {
                return n._type === 1 && n._ns === _HTML_NS && (n._local === "a" || n._local === "area")
                    && n.hasAttribute("href");
            });
        });
    },
    anchors: function() {
        var doc = this;
        return _jLiveCollection(function() {
            return _jDescendants(doc, []).filter(function(n) {
                return n._type === 1 && n._ns === _HTML_NS && n._local === "a" && n.hasAttribute("name");
            });
        });
    }
});

function _jByLocal(doc, local) {
    return _jLiveCollection(function() {
        return _jDescendants(doc, []).filter(function(n) {
            return n._type === 1 && n._ns === _HTML_NS && n._local === local;
        });
    });
}

function _jFirstOfType(list, type) {
    for (var i = 0; i < list.length; ++i) {
        if (list[i]._type === type) {
            return list[i];
        }
    }
    return null;
}

_JDocument.prototype.createElement = function(name) {
    var local = String(name);
    if (!_jValidElementLocalName(local)) {
        throw _domError("InvalidCharacterError", "'" + local + "' is not a valid element name");
    }
    if (this._html) {
        local = local.toLowerCase();
    }
    var ns = this._html || this._contentType === "application/xhtml+xml" ? _HTML_NS : null;
    return _jMakeElement(this, local, ns, null);
};

_JDocument.prototype.createElementNS = function(ns, qname) {
    var parts = _jValidateAndExtract(ns, qname, true);
    return _jMakeElement(this, parts[2], parts[0], parts[1]);
};

_JDocument.prototype.createTextNode = function(data) {
    return _jMakeText(this, String(data));
};

function _jMakeText(doc, data) {
    var t = _jInit(new _JText(), doc, 3);
    t._data = data;
    return t;
}

_JDocument.prototype.createCDATASection = function(data) {
    if (this._html) {
        throw _domError("NotSupportedError", "HTML documents have no CDATA sections");
    }
    var s = String(data);
    if (s.indexOf("]]>") !== -1) {
        throw _domError("InvalidCharacterError", "']]>' cannot be in a CDATA section");
    }
    var t = _jInit(new _JCDATASection(), this, 4);
    t._data = s;
    return t;
};

_JDocument.prototype.createComment = function(data) {
    var c = _jInit(new _JComment(), this, 8);
    c._data = String(data);
    return c;
};

_JDocument.prototype.createProcessingInstruction = function(target, data) {
    var t = String(target);
    var d = String(data);
    if (!/^[A-Za-z_:À-￿][A-Za-z0-9_:.\-·À-￿]*$/.test(t)) {
        throw _domError("InvalidCharacterError", "invalid processing instruction target");
    }
    if (d.indexOf("?>") !== -1) {
        throw _domError("InvalidCharacterError", "'?>' cannot be in a processing instruction");
    }
    var p = _jInit(new _JProcessingInstruction(), this, 7);
    p._target = t;
    p._data = d;
    return p;
};

_JDocument.prototype.createDocumentFragment = function() {
    return _jInit(new _JDocumentFragment(), this, 11);
};

_JDocument.prototype.createAttribute = function(name) {
    var local = String(name);
    if (!_jValidAttributeLocalName(local)) {
        throw _domError("InvalidCharacterError", "invalid attribute name");
    }
    return _jMakeAttr(this, this._html ? local.toLowerCase() : local, null, null, "");
};

_JDocument.prototype.createAttributeNS = function(ns, qname) {
    var parts = _jValidateAndExtract(ns, qname, false);
    return _jMakeAttr(this, parts[2], parts[0], parts[1], "");
};

_JDocument.prototype.getElementById = function(id) {
    return _jFindById(this, String(id));
};

_JDocument.prototype.getElementsByTagName = _JElement.prototype.getElementsByTagName;
_JDocument.prototype.getElementsByTagNameNS = _JElement.prototype.getElementsByTagNameNS;
_JDocument.prototype.getElementsByClassName = _JElement.prototype.getElementsByClassName;
_JDocument.prototype.querySelector = _JElement.prototype.querySelector;
_JDocument.prototype.querySelectorAll = _JElement.prototype.querySelectorAll;

_JDocument.prototype.getElementsByName = function(name) {
    var doc = this;
    var key = String(name);
    return _jStaticList(_jDescendants(doc, []).filter(function(n) {
        return n._type === 1 && n.getAttribute("name") === key;
    }));
};

_JDocument.prototype.importNode = function(node, deep) {
    if (node.nodeType === 9) {
        throw _domError("NotSupportedError", "a document cannot be imported");
    }
    if (!_isJNode(node)) {
        return _jImportForeign(this, node, Boolean(deep));
    }
    return _jClone(node, this, Boolean(deep));
};

_JDocument.prototype.adoptNode = function(node) {
    if (node.nodeType === 9) {
        throw _domError("NotSupportedError", "a document cannot be adopted");
    }
    if (node._parent) {
        _jRemove(node);
    }
    _jAdopt(node, this);
    return node;
};

_JDocument.prototype.createNodeIterator = function(root, whatToShow, filter) {
    return new _JNodeIterator(root, whatToShow, filter);
};

_JDocument.prototype.createTreeWalker = function(root, whatToShow, filter) {
    return new _JTreeWalker(root, whatToShow, filter);
};

_JDocument.prototype.createRange = function() {
    return _jNewRange(this);
};

_JDocument.prototype.createEvent = function(kind) {
    return createEvent(kind);
};

_JDocument.prototype.hasFocus = function() {
    return false;
};

_JDocument.prototype.open = function() {
    _jReplaceAll(null, this);
    this._writing = "";
    return this;
};

_JDocument.prototype.write = function() {
    if (this._writing === undefined) {
        this.open();
    }
    this._writing += Array.prototype.join.call(arguments, "");
};

_JDocument.prototype.writeln = function() {
    this.write(Array.prototype.join.call(arguments, "") + "\n");
};

_JDocument.prototype.close = function() {
    if (this._writing === undefined) {
        return;
    }
    var src = this._writing;
    this._writing = undefined;
    _jParseHtmlDocument(this, src);
};

// A copy in `doc` of a node of the drawn document, through its DOM properties.
function _jImportForeign(doc, node, deep) {
    var copy;
    switch (node.nodeType) {
    case 1:
        copy = doc.createElementNS(node.namespaceURI || _HTML_NS, node.localName || String(node.tagName).toLowerCase());
        var attrs = node.attributes || [];
        for (var i = 0; i < attrs.length; ++i) {
            copy.setAttribute(attrs[i].name, attrs[i].value);
        }
        break;
    case 3:
        copy = doc.createTextNode(node.data);
        break;
    case 8:
        copy = doc.createComment(node.data);
        break;
    case 11:
        copy = doc.createDocumentFragment();
        break;
    default:
        throw _domError("NotSupportedError", "cannot import this node");
    }
    if (deep) {
        for (var k = node.firstChild; k; k = k.nextSibling) {
            copy.appendChild(_jImportForeign(doc, k, true));
        }
    }
    return copy;
}

function _jImplementation(doc) {
    if (doc._impl) {
        return doc._impl;
    }
    doc._impl = {
        hasFeature: function() { return true; },
        createDocumentType: function(name, publicId, systemId) {
            var n = String(name);
            if (!_jValidDoctypeName(n)) {
                throw _domError("InvalidCharacterError", "invalid doctype name");
            }
            var dt = _jInit(new _JDocumentType(), doc, 10);
            dt._name = n;
            dt._publicId = String(publicId);
            dt._systemId = String(systemId);
            return dt;
        },
        createDocument: function(ns, qname, doctype) {
            var n = ns === undefined || ns === null || ns === "" ? null : String(ns);
            var made = _jMakeDocument(false, n === _HTML_NS ? "application/xhtml+xml"
                : n === _SVG_NS ? "image/svg+xml" : "application/xml");
            var element = null;
            if (qname !== null && qname !== undefined && String(qname) !== "") {
                element = made.createElementNS(n, qname);
            }
            if (doctype) {
                made.appendChild(doctype);
            }
            if (element) {
                made.appendChild(element);
            }
            return made;
        },
        createHTMLDocument: function(title) {
            var made = _jMakeDocument(true, "text/html");
            var dt = this.createDocumentType("html", "", "");
            made.appendChild(made.adoptNode(dt));
            var html = made.createElement("html");
            made.appendChild(html);
            var head = made.createElement("head");
            html.appendChild(head);
            if (title !== undefined) {
                var t = made.createElement("title");
                t.appendChild(made.createTextNode(String(title)));
                head.appendChild(t);
            }
            html.appendChild(made.createElement("body"));
            return made;
        }
    };
    return doc._impl;
}

// ---------------------------------------------------------------------------
// Events on nodes that are never drawn (DOM 2.9, "dispatch").
// ---------------------------------------------------------------------------

function _jListen(node, type, fn, options) {
    if (typeof fn !== "function" && !(fn && typeof fn.handleEvent === "function")) {
        return;
    }
    var capture = typeof options === "boolean" ? options : Boolean(options && options.capture);
    var once = Boolean(options && typeof options === "object" && options.once);
    var list = node._listeners || (node._listeners = []);
    for (var i = 0; i < list.length; ++i) {
        if (list[i].type === String(type) && list[i].fn === fn && list[i].capture === capture) {
            return;
        }
    }
    list.push({ type: String(type), fn: fn, capture: capture, once: once, removed: false });
}

function _jUnlisten(node, type, fn, options) {
    var capture = typeof options === "boolean" ? options : Boolean(options && options.capture);
    var list = node._listeners || [];
    for (var i = 0; i < list.length; ++i) {
        var l = list[i];
        if (l.type === String(type) && l.fn === fn && l.capture === capture) {
            l.removed = true;
            list.splice(i, 1);
            return;
        }
    }
}

function _jParentForEvents(node, ev) {
    if (node._type === 9) {
        return ev.type === "load" ? null : node._view || null;
    }
    return node._parent;
}

function _jDispatch(target, ev) {
    if (!ev || ev._dispatching) {
        throw _domError("InvalidStateError", "the event is already being dispatched");
    }
    if (ev._initialized === false) {
        throw _domError("InvalidStateError", "the event is not initialized");
    }
    ev._dispatching = true;
    ev.target = target;
    ev.srcElement = target;
    var path = [];
    for (var n = target; n; n = _jParentForEvents(n, ev)) {
        path.push(n);
    }
    ev._path = path.slice();
    for (var i = path.length - 1; i >= 1 && !ev._propagationStopped; --i) {
        ev.eventPhase = 1;
        _jInvoke(path[i], ev, true);
    }
    if (!ev._propagationStopped) {
        ev.eventPhase = 2;
        _jInvoke(target, ev, null);
    }
    if (ev.bubbles) {
        for (var j = 1; j < path.length && !ev._propagationStopped; ++j) {
            ev.eventPhase = 3;
            _jInvoke(path[j], ev, false);
        }
    }
    ev.eventPhase = 0;
    ev.currentTarget = null;
    ev._dispatching = false;
    ev._propagationStopped = false;
    ev._immediateStopped = false;
    return !ev.defaultPrevented;
}

// The listeners of `node` for the phase: capture ones (`capture` true),
// bubble ones (false), or all at the target (null).
function _jInvoke(node, ev, capture) {
    ev.currentTarget = node;
    var list = node._listeners;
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
            _jUnlisten(node, l.type, l.fn, l.capture);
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
// The drawn document: what of the above it shares.
// ---------------------------------------------------------------------------

// What every wrapper inherits: the constants a node carries, its document.
var _DRAWN_NODE_PROTO = _withConstants({}, _NODE_CONSTANTS);
Object.defineProperty(_DRAWN_NODE_PROTO, "ownerDocument", {
    get: function() { return document; },
    configurable: true
});

// The page's `<!DOCTYPE>`. The converter keeps no doctype, and a page in no
// quirks mode has `html`'s.
var _drawnDoctype = _jInit(new _JDocumentType(), document, 10);
_drawnDoctype._name = "html";
_drawnDoctype._publicId = "";
_drawnDoctype._systemId = "";

// The drawn document's children, the root element standing as
// `_DRAWN_ROOT`: what a script puts beside it (comments, processing
// instructions, the doctype) moves here, the element stays where QML has it.
var _DRAWN_ROOT = {};
var _drawnDocumentList = [_drawnDoctype, _DRAWN_ROOT];

function _drawnDocumentChildren() {
    var root = document.documentElement;
    var kids = [];
    _drawnDocumentList.forEach(function(k) {
        if (k !== _DRAWN_ROOT) {
            kids.push(k);
        } else if (root) {
            kids.push(root);
        }
    });
    return kids;
}

// Puts `node` at `index` of `parent`'s children, or takes `remove` out there.
function _jSpliceKids(parent, index, remove, node) {
    var list = parent === document ? _drawnDocumentList : parent._kids;
    if (node === undefined) {
        list.splice(index, remove);
    } else {
        list.splice(index, remove, node);
    }
}

_drawnDoctype._parent = document;
_withConstants(document, _NODE_CONSTANTS);
(function() {
    var getters = {
        nodeType: function() { return 9; },
        _type: function() { return 9; },
        nodeName: function() { return "#document"; },
        nodeValue: function() { return null; },
        textContent: function() { return null; },
        ownerDocument: function() { return null; },
        parentNode: function() { return null; },
        parentElement: function() { return null; },
        previousSibling: function() { return null; },
        nextSibling: function() { return null; },
        doctype: function() { return _drawnDoctype._parent === document ? _drawnDoctype : null; },
        _kids: function() { return _drawnDocumentChildren(); },
        childNodes: function() {
            if (!document._kidList) {
                document._kidList = _jLiveList(_drawnDocumentChildren);
            }
            return document._kidList;
        },
        firstChild: function() { return _drawnDocumentChildren()[0] || null; },
        lastChild: function() { var k = _drawnDocumentChildren(); return k[k.length - 1] || null; },
        implementation: function() { return _jImplementation(document); },
        defaultView: function() { return window; },
        characterSet: function() { return "UTF-8"; },
        charset: function() { return "UTF-8"; },
        inputEncoding: function() { return "UTF-8"; },
        contentType: function() { return "text/html"; },
        compatMode: function() { return "CSS1Compat"; },
        isConnected: function() { return true; },
        forms: function() { return _drawnCollection("forms", "form"); },
        images: function() { return _drawnCollection("images", "img"); },
        // The page's own sheets, which the convert drew from: a script reads
        // and edits their rules, but the scene keeps the style it was given.
        styleSheets: function() {
            if (!document._styleSheets) {
                document._styleSheets = _jLiveList(function() {
                    return _elementsUnder(null, function(n) {
                        return _nodeTag(n) === "style" && _jIsStyleSheetOwner(wrap(n));
                    }, false).map(_drawnSheetOf);
                });
            }
            return document._styleSheets;
        },
        scripts: function() { return _drawnCollection("scripts", "script"); },
        embeds: function() { return _drawnCollection("embeds", "embed"); },
        plugins: function() { return _drawnCollection("embeds", "embed"); },
        links: function() {
            return _drawnCollection("links", function(n) {
                var tag = _nodeTag(n);
                return (tag === "a" || tag === "area") && getAttribute(n, "href") !== null;
            });
        },
        anchors: function() {
            return _drawnCollection("anchors", function(n) {
                return _nodeTag(n) === "a" && getAttribute(n, "name") !== null;
            });
        }
    };
    // HTML's document collections: live, and the same object each time.
    function _drawnCollection(key, what) {
        var cache = document._collections || (document._collections = {});
        if (!cache[key]) {
            var test = typeof what === "function" ? what : function(n) { return _nodeTag(n) === what; };
            cache[key] = _liveCollection(function() { return _elementsUnder(null, test, false); });
        }
        return cache[key];
    }
    Object.keys(getters).forEach(function(key) {
        Object.defineProperty(document, key, { get: getters[key], configurable: true });
    });
})();
document._html = true;
document._ranges = [];
document._iterators = [];
document.hasChildNodes = function() { return true; };

// What a script puts beside the root element. The drawn root stays: a drawn
// node is an element or a text, which a document holding an element refuses.
function _drawnDocumentArg(node, nullable, reference) {
    if (reference && node && node === document.documentElement) {
        return node;
    }
    if (node !== null && typeof node === "object" && !_isJNode(node) && (node.nodeType === 1 || node.nodeType === 3)) {
        throw _domError("HierarchyRequestError", "a document cannot hold this");
    }
    return _jNodeArg(node, nullable);
}
document.appendChild = function(node) {
    return _jPreInsert(_drawnDocumentArg(node), document, null);
};
document.insertBefore = function(node, child) {
    return _jPreInsert(_drawnDocumentArg(node), document, child === undefined ? null : _drawnDocumentArg(child, true, true));
};
document.removeChild = function(child) {
    var c = _drawnDocumentArg(child);
    if (c._parent !== document) {
        throw _domError("NotFoundError", "the node is not a child of this node");
    }
    _jRemove(c);
    return c;
};
document.replaceChild = function(node, child) {
    return _jReplace(_drawnDocumentArg(child), _drawnDocumentArg(node), document);
};

// The drawn document's `createElement` refuses what DOM's does.
(function() {
    var draw = document.createElement;
    document.createElement = function(name) {
        var local = String(name);
        // A tag a record stands for is a valid name, and a loop makes one a pass.
        if (_LZ_TAG_SET[local] === true && _root) {
            return _lzMake(local, "");
        }
        if (!_jValidElementLocalName(local)) {
            throw _domError("InvalidCharacterError", "'" + local + "' is not a valid element name");
        }
        return draw.call(document, local);
    };
})();

// An HTML element is drawn; one in another namespace, or an HTML one whose
// name keeps capitals no HTML element has, is a node QML draws nothing for.
document.createElementNS = function(ns, qname) {
    var parts = _jValidateAndExtract(ns, qname, true);
    if (parts[0] === _HTML_NS && parts[1] === null && parts[2] === parts[2].toLowerCase()) {
        return document.createElement(parts[2]);
    }
    return _jMakeElement(document, parts[2], parts[0], parts[1]);
};

document.createComment = function(data) {
    var c = _jInit(new _JComment(), document, 8);
    c._data = String(data);
    return c;
};

document.createProcessingInstruction = _JDocument.prototype.createProcessingInstruction;
document.createAttribute = _JDocument.prototype.createAttribute;
document.createAttributeNS = _JDocument.prototype.createAttributeNS;

document.createCDATASection = function() {
    throw _domError("NotSupportedError", "HTML documents have no CDATA sections");
};

document.createNodeIterator = _JDocument.prototype.createNodeIterator;
document.createTreeWalker = _JDocument.prototype.createTreeWalker;
document.createRange = _JDocument.prototype.createRange;
document.createEvent = function(kind) {
    return createEvent(kind);
};

document.compareDocumentPosition = function(other) {
    return _jComparePosition(document, other);
};

document.contains = function(other) {
    return Boolean(other) && _gIsInclusiveAncestor(document, other);
};

// What a wrapper's `appendChild`, `insertBefore` and `replaceChild` refuse
// before they move anything (DOM's "ensure pre-insertion validity", for what
// the drawn tree can be asked).
function _drawnPreInsert(parentRaw, node) {
    if (node === null || node === undefined || typeof node !== "object" || node.nodeType === undefined) {
        throw new TypeError("parameter 1 is not of type 'Node'");
    }
    if (node.nodeType === 9 || node.nodeType === 2) {
        throw _domError("HierarchyRequestError", "this node type cannot be inserted");
    }
    if (node.nodeType === 10) {
        throw _domError("HierarchyRequestError", "a doctype can only be a document's child");
    }
    var raw = _unwrap(node);
    for (var at = parentRaw; at; at = _logicalParent(at)) {
        if (at === raw) {
            throw _domError("HierarchyRequestError", "the new child is an ancestor of the parent");
        }
    }
}

window.DOMException = DOMException;
window.Node = Node;
window.NodeFilter = NodeFilter;

// ---------------------------------------------------------------------------
// Traversal (DOM 6): NodeIterator and TreeWalker, over any node's DOM
// properties.
// ---------------------------------------------------------------------------

function _jTraversalRoot(root) {
    if (!root || typeof root !== "object" || root.nodeType === undefined) {
        throw new TypeError("parameter 1 is not of type 'Node'");
    }
    return root;
}

// DOM's "filter": FILTER_ACCEPT, _REJECT or _SKIP for `node`.
function _jFilterNode(walker, node) {
    if (walker._active) {
        throw _domError("InvalidStateError", "the filter is already running");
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
        result = typeof filter === "function" ? filter.call(null, node) : filter.acceptNode(node);
    } finally {
        walker._active = false;
    }
    return Number(result);
}

function _JNodeIterator(root, whatToShow, filter) {
    this.root = _jTraversalRoot(root);
    this.referenceNode = this.root;
    this.pointerBeforeReferenceNode = true;
    this.whatToShow = whatToShow === undefined ? 0xFFFFFFFF : (Number(whatToShow) >>> 0);
    this.filter = filter === undefined ? null : filter;
    this._active = false;
    var doc = root.nodeType === 9 ? root : root.ownerDocument;
    if (doc && doc._iterators) {
        doc._iterators.push(this);
    }
}

// The node being filtered is a pointer like the reference, which a filter
// that removes it moves as well (as Blink and WebKit have it; DOM's
// traverse keeps it in a local, which a removal would strand outside the
// tree).
_JNodeIterator.prototype._traverse = function(forward) {
    var c = this._candidate = { node: this.referenceNode, before: this.pointerBeforeReferenceNode };
    try {
        for (;;) {
            if (forward) {
                if (!c.before) {
                    var next = _gFollowing(c.node, this.root);
                    if (!next) {
                        return null;
                    }
                    c.node = next;
                } else {
                    c.before = false;
                }
            } else if (c.before) {
                var prev = _gPreceding(c.node, this.root);
                if (!prev) {
                    return null;
                }
                c.node = prev;
            } else {
                c.before = true;
            }
            var node = c.node;
            if (_jFilterNode(this, node) === 1) {
                this.referenceNode = c.node;
                this.pointerBeforeReferenceNode = c.before;
                return node;
            }
        }
    } finally {
        this._candidate = null;
    }
};

_JNodeIterator.prototype.nextNode = function() {
    return this._traverse(true);
};

_JNodeIterator.prototype.previousNode = function() {
    return this._traverse(false);
};

_JNodeIterator.prototype.detach = function() {};

// DOM's "NodeIterator pre-removing steps", for the reference and for the
// node being filtered.
function _jIteratorPreRemove(it, removed) {
    var ref = { node: it.referenceNode, before: it.pointerBeforeReferenceNode };
    _jMovePointer(it.root, ref, removed);
    it.referenceNode = ref.node;
    it.pointerBeforeReferenceNode = ref.before;
    if (it._candidate) {
        _jMovePointer(it.root, it._candidate, removed);
    }
}

function _jMovePointer(root, ptr, removed) {
    if (!_gIsInclusiveAncestor(removed, ptr.node) || removed === root) {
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
        if (next && _gIsInclusiveAncestor(root, next)) {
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

function _JTreeWalker(root, whatToShow, filter) {
    this.root = _jTraversalRoot(root);
    this._current = this.root;
    this.whatToShow = whatToShow === undefined ? 0xFFFFFFFF : (Number(whatToShow) >>> 0);
    this.filter = filter === undefined ? null : filter;
    this._active = false;
}

Object.defineProperty(_JTreeWalker.prototype, "currentNode", {
    get: function() { return this._current; },
    set: function(node) {
        if (!node || typeof node !== "object" || node.nodeType === undefined) {
            throw new TypeError("the value is not of type 'Node'");
        }
        this._current = node;
    },
    configurable: true
});

_JTreeWalker.prototype.parentNode = function() {
    var node = this._current;
    while (node && node !== this.root) {
        node = node.parentNode;
        if (node && _jFilterNode(this, node) === 1) {
            this._current = node;
            return node;
        }
    }
    return null;
};

// DOM's "traverse children": `first` picks firstChild/nextSibling.
_JTreeWalker.prototype._children = function(first) {
    var node = first ? this._current.firstChild : this._current.lastChild;
    while (node) {
        var result = _jFilterNode(this, node);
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

_JTreeWalker.prototype.firstChild = function() {
    return this._children(true);
};

_JTreeWalker.prototype.lastChild = function() {
    return this._children(false);
};

// DOM's "traverse siblings": `next` picks nextSibling/firstChild.
_JTreeWalker.prototype._siblings = function(next) {
    var node = this._current;
    if (node === this.root) {
        return null;
    }
    for (;;) {
        var sibling = next ? node.nextSibling : node.previousSibling;
        while (sibling) {
            node = sibling;
            var result = _jFilterNode(this, node);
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
        if (_jFilterNode(this, node) === 1) {
            return null;
        }
    }
};

_JTreeWalker.prototype.nextSibling = function() {
    return this._siblings(true);
};

_JTreeWalker.prototype.previousSibling = function() {
    return this._siblings(false);
};

_JTreeWalker.prototype.previousNode = function() {
    var node = this._current;
    while (node !== this.root) {
        var sibling = node.previousSibling;
        while (sibling) {
            node = sibling;
            var result = _jFilterNode(this, node);
            while (result !== 2 && node.lastChild) {
                node = node.lastChild;
                result = _jFilterNode(this, node);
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
        if (_jFilterNode(this, node) === 1) {
            this._current = node;
            return node;
        }
    }
    return null;
};

_JTreeWalker.prototype.nextNode = function() {
    var node = this._current;
    var result = 1;
    for (;;) {
        while (result !== 2 && node.firstChild) {
            node = node.firstChild;
            result = _jFilterNode(this, node);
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
        result = _jFilterNode(this, node);
        if (result === 1) {
            this._current = node;
            return node;
        }
    }
};

// ---------------------------------------------------------------------------
// Ranges (DOM 5). A range of a document of this file follows its mutations
// (the "live range" steps in the algorithms above); one of the drawn
// document holds still.
// ---------------------------------------------------------------------------

function _jEachRange(doc, fn) {
    if (doc && doc._ranges) {
        doc._ranges.forEach(fn);
    }
}

function _jIsCharacterData(node) {
    var t = node.nodeType;
    return t === 3 || t === 4 || t === 7 || t === 8;
}

// -1, 0 or 1: where boundary point (a, ao) is relative to (b, bo).
function _jComparePoints(a, ao, b, bo) {
    if (a === b) {
        return ao === bo ? 0 : (ao < bo ? -1 : 1);
    }
    if (_gPrecedes(b, a)) {
        return -_jComparePoints(b, bo, a, ao);
    }
    if (_gIsInclusiveAncestor(a, b)) {
        var child = b;
        while (child.parentNode !== a) {
            child = child.parentNode;
        }
        if (_gIndex(child) < ao) {
            return 1;
        }
    }
    return -1;
}

function Range() {
    return _jNewRange(document);
}

function _jNewRange(doc) {
    var r = Object.create(Range.prototype);
    r._sc = doc;
    r._so = 0;
    r._ec = doc;
    r._eo = 0;
    if (doc._ranges) {
        doc._ranges.push(r);
    }
    return r;
}

Range.prototype = _withConstants({}, _RANGE_CONSTANTS);
_withConstants(Range, _RANGE_CONSTANTS);
Object.defineProperty(Range.prototype, "constructor", { value: Range, writable: true, configurable: true });

_jDefine(Range.prototype, {
    startContainer: function() { return this._sc; },
    startOffset: function() { return this._so; },
    endContainer: function() { return this._ec; },
    endOffset: function() { return this._eo; },
    collapsed: function() { return this._sc === this._ec && this._so === this._eo; },
    commonAncestorContainer: function() {
        var c = this._sc;
        while (!_gIsInclusiveAncestor(c, this._ec)) {
            c = c.parentNode;
        }
        return c;
    }
});

function _jRangeNode(node) {
    if (!node || typeof node !== "object" || node.nodeType === undefined) {
        throw new TypeError("parameter 1 is not of type 'Node'");
    }
    return node;
}

// DOM's "set the start or end".
function _jSetBoundary(range, node, offset, start) {
    _jRangeNode(node);
    if (node.nodeType === 10) {
        throw _domError("InvalidNodeTypeError", "a doctype cannot hold a boundary point");
    }
    var o = Number(offset) >>> 0;
    if (o > _gLength(node)) {
        throw _domError("IndexSizeError", "the offset is past the node's length");
    }
    var sameRoot = _gRoot(node) === _gRoot(range._sc);
    if (start) {
        if (!sameRoot || _jComparePoints(node, o, range._ec, range._eo) > 0) {
            range._ec = node;
            range._eo = o;
        }
        range._sc = node;
        range._so = o;
    } else {
        if (!sameRoot || _jComparePoints(node, o, range._sc, range._so) < 0) {
            range._sc = node;
            range._so = o;
        }
        range._ec = node;
        range._eo = o;
    }
}

function _jParentOf(node) {
    var parent = _jRangeNode(node).parentNode;
    if (!parent) {
        throw _domError("InvalidNodeTypeError", "the node has no parent");
    }
    return parent;
}

Range.prototype.setStart = function(node, offset) {
    _jSetBoundary(this, node, offset, true);
};

Range.prototype.setEnd = function(node, offset) {
    _jSetBoundary(this, node, offset, false);
};

Range.prototype.setStartBefore = function(node) {
    var parent = _jParentOf(node);
    _jSetBoundary(this, parent, _gIndex(node), true);
};

Range.prototype.setStartAfter = function(node) {
    var parent = _jParentOf(node);
    _jSetBoundary(this, parent, _gIndex(node) + 1, true);
};

Range.prototype.setEndBefore = function(node) {
    var parent = _jParentOf(node);
    _jSetBoundary(this, parent, _gIndex(node), false);
};

Range.prototype.setEndAfter = function(node) {
    var parent = _jParentOf(node);
    _jSetBoundary(this, parent, _gIndex(node) + 1, false);
};

Range.prototype.collapse = function(toStart) {
    if (toStart) {
        this._ec = this._sc;
        this._eo = this._so;
    } else {
        this._sc = this._ec;
        this._so = this._eo;
    }
};

Range.prototype.selectNode = function(node) {
    var parent = _jParentOf(node);
    var index = _gIndex(node);
    this._sc = parent;
    this._so = index;
    this._ec = parent;
    this._eo = index + 1;
};

Range.prototype.selectNodeContents = function(node) {
    if (_jRangeNode(node).nodeType === 10) {
        throw _domError("InvalidNodeTypeError", "a doctype has no contents");
    }
    this._sc = node;
    this._so = 0;
    this._ec = node;
    this._eo = _gLength(node);
};

Range.prototype.compareBoundaryPoints = function(how, other) {
    var h = Number(how);
    if (h !== 0 && h !== 1 && h !== 2 && h !== 3) {
        throw _domError("NotSupportedError", "unknown comparison");
    }
    if (_gRoot(this._sc) !== _gRoot(other._sc)) {
        throw _domError("WrongDocumentError", "the ranges are in different trees");
    }
    var thisPoint = h === 0 || h === 3 ? [this._sc, this._so] : [this._ec, this._eo];
    var otherPoint = h === 0 || h === 1 ? [other._sc, other._so] : [other._ec, other._eo];
    return _jComparePoints(thisPoint[0], thisPoint[1], otherPoint[0], otherPoint[1]);
};

Range.prototype.comparePoint = function(node, offset) {
    if (_gRoot(_jRangeNode(node)) !== _gRoot(this._sc)) {
        throw _domError("WrongDocumentError", "the node is in another tree");
    }
    if (node.nodeType === 10) {
        throw _domError("InvalidNodeTypeError", "a doctype cannot hold a boundary point");
    }
    var o = Number(offset) >>> 0;
    if (o > _gLength(node)) {
        throw _domError("IndexSizeError", "the offset is past the node's length");
    }
    if (_jComparePoints(node, o, this._sc, this._so) < 0) {
        return -1;
    }
    if (_jComparePoints(node, o, this._ec, this._eo) > 0) {
        return 1;
    }
    return 0;
};

Range.prototype.isPointInRange = function(node, offset) {
    if (_gRoot(_jRangeNode(node)) !== _gRoot(this._sc)) {
        return false;
    }
    return this.comparePoint(node, offset) === 0;
};

Range.prototype.intersectsNode = function(node) {
    if (_gRoot(_jRangeNode(node)) !== _gRoot(this._sc)) {
        return false;
    }
    var parent = node.parentNode;
    if (!parent) {
        return true;
    }
    var offset = _gIndex(node);
    return _jComparePoints(parent, offset, this._ec, this._eo) < 0
        && _jComparePoints(parent, offset + 1, this._sc, this._so) > 0;
};

Range.prototype.cloneRange = function() {
    var doc = this._sc.nodeType === 9 ? this._sc : this._sc.ownerDocument;
    var r = _jNewRange(doc);
    r._sc = this._sc;
    r._so = this._so;
    r._ec = this._ec;
    r._eo = this._eo;
    return r;
};

Range.prototype.detach = function() {};

function _jRangeContains(range, node) {
    return _gRoot(node) === _gRoot(range._sc)
        && _jComparePoints(node, 0, range._sc, range._so) > 0
        && _jComparePoints(node, _gLength(node), range._ec, range._eo) < 0;
}

function _jRangePartiallyContains(range, node) {
    var a = _gIsInclusiveAncestor(node, range._sc);
    var b = _gIsInclusiveAncestor(node, range._ec);
    return a !== b;
}

function _jKids(node) {
    var out = [];
    for (var k = node.firstChild; k; k = k.nextSibling) {
        out.push(k);
    }
    return out;
}

function _jOwnerOf(node) {
    return node.nodeType === 9 ? node : node.ownerDocument;
}

// DOM's "extract" (`clone` false) and "clone the contents" (`clone` true).
function _jRangeTake(range, clone) {
    var fragment = _jOwnerOf(range._sc).createDocumentFragment();
    if (range.collapsed) {
        return fragment;
    }
    var osn = range._sc;
    var oso = range._so;
    var oen = range._ec;
    var oeo = range._eo;
    if (osn === oen && _jIsCharacterData(osn)) {
        var only = osn.cloneNode(false);
        only.data = osn.substringData(oso, oeo - oso);
        fragment.appendChild(only);
        if (!clone) {
            osn.replaceData(oso, oeo - oso, "");
        }
        return fragment;
    }
    var common = osn;
    while (!_gIsInclusiveAncestor(common, oen)) {
        common = common.parentNode;
    }
    var kids = _jKids(common);
    var firstPartial = null;
    if (!_gIsInclusiveAncestor(osn, oen)) {
        firstPartial = kids.filter(function(k) { return _jRangePartiallyContains(range, k); })[0] || null;
    }
    var lastPartial = null;
    if (!_gIsInclusiveAncestor(oen, osn)) {
        lastPartial = kids.filter(function(k) { return _jRangePartiallyContains(range, k); }).pop() || null;
    }
    var contained = kids.filter(function(k) { return _jRangeContains(range, k); });
    if (contained.some(function(k) { return k.nodeType === 10; })) {
        throw _domError("HierarchyRequestError", "a doctype cannot be moved");
    }
    var newNode;
    var newOffset;
    if (!clone) {
        if (_gIsInclusiveAncestor(osn, oen)) {
            newNode = osn;
            newOffset = oso;
        } else {
            var ref = osn;
            while (!_gIsInclusiveAncestor(ref.parentNode, oen)) {
                ref = ref.parentNode;
            }
            newNode = ref.parentNode;
            newOffset = _gIndex(ref) + 1;
        }
    }
    if (firstPartial && _jIsCharacterData(firstPartial)) {
        var head = osn.cloneNode(false);
        head.data = osn.substringData(oso, _gLength(osn) - oso);
        fragment.appendChild(head);
        if (!clone) {
            osn.replaceData(oso, _gLength(osn) - oso, "");
        }
    } else if (firstPartial) {
        var firstCopy = firstPartial.cloneNode(false);
        fragment.appendChild(firstCopy);
        var sub = _jNewRange(_jOwnerOf(osn));
        sub._sc = osn;
        sub._so = oso;
        sub._ec = firstPartial;
        sub._eo = _gLength(firstPartial);
        firstCopy.appendChild(_jRangeTake(sub, clone));
        _jDropRange(sub);
    }
    contained.forEach(function(k) {
        fragment.appendChild(clone ? k.cloneNode(true) : k);
    });
    if (lastPartial && _jIsCharacterData(lastPartial)) {
        var tail = oen.cloneNode(false);
        tail.data = oen.substringData(0, oeo);
        fragment.appendChild(tail);
        if (!clone) {
            oen.replaceData(0, oeo, "");
        }
    } else if (lastPartial) {
        var lastCopy = lastPartial.cloneNode(false);
        fragment.appendChild(lastCopy);
        var sub2 = _jNewRange(_jOwnerOf(oen));
        sub2._sc = lastPartial;
        sub2._so = 0;
        sub2._ec = oen;
        sub2._eo = oeo;
        lastCopy.appendChild(_jRangeTake(sub2, clone));
        _jDropRange(sub2);
    }
    if (!clone) {
        range._sc = newNode;
        range._so = newOffset;
        range._ec = newNode;
        range._eo = newOffset;
    }
    return fragment;
}

function _jDropRange(range) {
    var doc = _jOwnerOf(range._sc);
    if (doc && doc._ranges) {
        var i = doc._ranges.indexOf(range);
        if (i !== -1) {
            doc._ranges.splice(i, 1);
        }
    }
}

Range.prototype.extractContents = function() {
    return _jRangeTake(this, false);
};

Range.prototype.cloneContents = function() {
    return _jRangeTake(this, true);
};

Range.prototype.deleteContents = function() {
    if (this.collapsed) {
        return;
    }
    var osn = this._sc;
    var oso = this._so;
    var oen = this._ec;
    var oeo = this._eo;
    if (osn === oen && _jIsCharacterData(osn)) {
        osn.replaceData(oso, oeo - oso, "");
        return;
    }
    var range = this;
    var remove = [];
    var common = osn;
    while (!_gIsInclusiveAncestor(common, oen)) {
        common = common.parentNode;
    }
    for (var n = common.firstChild; n; n = _gFollowing(n, common)) {
        if (_jRangeContains(range, n) && !(n.parentNode && _jRangeContains(range, n.parentNode))) {
            remove.push(n);
        }
    }
    var newNode;
    var newOffset;
    if (_gIsInclusiveAncestor(osn, oen)) {
        newNode = osn;
        newOffset = oso;
    } else {
        var ref = osn;
        while (!_gIsInclusiveAncestor(ref.parentNode, oen)) {
            ref = ref.parentNode;
        }
        newNode = ref.parentNode;
        newOffset = _gIndex(ref) + 1;
    }
    if (_jIsCharacterData(osn)) {
        osn.replaceData(oso, _gLength(osn) - oso, "");
    }
    remove.forEach(function(k) {
        if (k.parentNode) {
            k.parentNode.removeChild(k);
        }
    });
    if (_jIsCharacterData(oen)) {
        oen.replaceData(0, oeo, "");
    }
    this._sc = newNode;
    this._so = newOffset;
    this._ec = newNode;
    this._eo = newOffset;
};

Range.prototype.insertNode = function(node) {
    _jRangeNode(node);
    var start = this._sc;
    var st = start.nodeType;
    if (st === 7 || st === 8 || (st === 3 && !start.parentNode) || start === node) {
        throw _domError("HierarchyRequestError", "a node cannot be inserted here");
    }
    var ref = st === 3 ? start : _gChildAt(start, this._so);
    var parent = ref ? ref.parentNode : start;
    if (st === 3) {
        ref = start.splitText(this._so);
    }
    if (node === ref) {
        ref = ref.nextSibling;
    }
    if (node.parentNode) {
        node.parentNode.removeChild(node);
    }
    var newOffset = ref ? _gIndex(ref) : _gLength(parent);
    newOffset += node.nodeType === 11 ? _gLength(node) : 1;
    var collapsed = this.collapsed;
    parent.insertBefore(node, ref);
    if (collapsed) {
        this._ec = parent;
        this._eo = newOffset;
    }
};

Range.prototype.surroundContents = function(newParent) {
    var range = this;
    var common = this.commonAncestorContainer;
    for (var n = common; n; n = _gFollowing(n, common)) {
        if (n.nodeType !== 3 && _jRangePartiallyContains(range, n)) {
            throw _domError("InvalidStateError", "the range partially holds a non-text node");
        }
    }
    var t = _jRangeNode(newParent).nodeType;
    if (t === 9 || t === 10 || t === 11) {
        throw _domError("InvalidNodeTypeError", "this node cannot surround a range");
    }
    var fragment = this.extractContents();
    while (newParent.firstChild) {
        newParent.removeChild(newParent.firstChild);
    }
    this.insertNode(newParent);
    newParent.appendChild(fragment);
    this.selectNode(newParent);
};

Range.prototype.toString = function() {
    var s = "";
    if (this._sc === this._ec && this._sc.nodeType === 3) {
        return this._sc.data.slice(this._so, this._eo);
    }
    if (this._sc.nodeType === 3) {
        s += this._sc.data.slice(this._so);
    }
    var range = this;
    var common = this.commonAncestorContainer;
    for (var n = common; n; n = _gFollowing(n, common)) {
        if (n.nodeType === 3 && _jRangeContains(range, n)) {
            s += n.data;
        }
    }
    if (this._ec.nodeType === 3) {
        s += this._ec.data.slice(0, this._eo);
    }
    return s;
};

window.Range = Range;

// ---------------------------------------------------------------------------
// `document.createEvent` (DOM 2.5, legacy): an event its `init…` sets up.
// ---------------------------------------------------------------------------

var _EVENT_INTERFACES = {
    event: "Event", events: "Event", htmlevents: "Event", svgevents: "Event",
    uievent: "UIEvent", uievents: "UIEvent", focusevent: "UIEvent",
    mouseevent: "MouseEvent", mouseevents: "MouseEvent",
    customevent: "CustomEvent", keyboardevent: "UIEvent", compositionevent: "UIEvent",
    textevent: "UIEvent", messageevent: "Event", storageevent: "Event", hashchangeevent: "Event",
    devicemotionevent: "Event", deviceorientationevent: "Event", touchevent: "UIEvent", dragevent: "MouseEvent"
};

function createEvent(kind) {
    var iface = _EVENT_INTERFACES[String(kind).toLowerCase()];
    if (!iface) {
        throw _domError("NotSupportedError", "'" + kind + "' is not a known event interface");
    }
    var e = _uiEvent("", {});
    if (iface !== "MouseEvent") {
        _withoutPlace(e);
    }
    if (iface === "Event") {
        delete e.detail;
    }
    e._initialized = false;
    e.initEvent = function(type, bubbles, cancelable) {
        if (e._dispatching) {
            return;
        }
        e._initialized = true;
        e.type = String(type);
        e.bubbles = Boolean(bubbles);
        e.cancelable = Boolean(cancelable);
        e.defaultPrevented = false;
        e._propagationStopped = false;
        e._immediateStopped = false;
        e.target = null;
    };
    if (iface !== "Event") {
        e.initUIEvent = function(type, bubbles, cancelable, view, detail) {
            e.initEvent(type, bubbles, cancelable);
            e.view = view === undefined ? null : view;
            e.detail = detail === undefined ? 0 : Number(detail);
        };
    }
    if (iface === "MouseEvent") {
        e.initMouseEvent = function(type, bubbles, cancelable, view, detail, screenX, screenY, clientX, clientY,
                                    ctrlKey, altKey, shiftKey, metaKey, button, relatedTarget) {
            e.initUIEvent(type, bubbles, cancelable, view, detail);
            e.screenX = Number(screenX) || 0;
            e.screenY = Number(screenY) || 0;
            e.clientX = Number(clientX) || 0;
            e.clientY = Number(clientY) || 0;
            e.ctrlKey = Boolean(ctrlKey);
            e.altKey = Boolean(altKey);
            e.shiftKey = Boolean(shiftKey);
            e.metaKey = Boolean(metaKey);
            e.button = Number(button) || 0;
            e.relatedTarget = relatedTarget === undefined ? null : relatedTarget;
        };
    }
    if (iface === "CustomEvent") {
        e.initCustomEvent = function(type, bubbles, cancelable, detail) {
            e.initEvent(type, bubbles, cancelable);
            e.detail = detail === undefined ? null : detail;
        };
    }
    return e;
}

// ---------------------------------------------------------------------------
// HTML in and out for the documents of this file: a parser for the markup of
// `innerHTML`, `document.write` and the like (tags, attributes, text,
// comments, raw text, the elements an open `<p>` or list item closes, and a
// document's implied html, head and body), and HTML's fragment serializer.
// ---------------------------------------------------------------------------

var _J_ENTITIES = { amp: "&", lt: "<", gt: ">", quot: "\"", apos: "'", nbsp: " ", copy: "©", reg: "®" };

function _jDecodeEntities(s) {
    if (s.indexOf("&") === -1) {
        return s;
    }
    return s.replace(/&(#[xX][0-9a-fA-F]+|#[0-9]+|[a-zA-Z][a-zA-Z0-9]*);?/g, function(whole, ref) {
        if (ref.charAt(0) === "#") {
            var code = ref.charAt(1) === "x" || ref.charAt(1) === "X" ? parseInt(ref.slice(2), 16) : parseInt(ref.slice(1), 10);
            if (!(code > 0) || code > 0x10FFFF || (code >= 0xD800 && code <= 0xDFFF)) {
                return "�";
            }
            return String.fromCodePoint(code);
        }
        var named = _J_ENTITIES[ref];
        return named === undefined ? whole : named;
    });
}

// Start tags that close an open `<p>`.
var _J_CLOSES_P = /^(address|article|aside|blockquote|center|details|dialog|dir|div|dl|fieldset|figcaption|figure|footer|form|h[1-6]|header|hgroup|hr|li|listing|main|menu|nav|ol|p|pre|section|summary|table|ul|dd|dt)$/;
var _J_HEAD_TAGS = /^(base|basefont|bgsound|link|meta|noframes|script|style|template|title)$/;

function _jOpenTagName(stack) {
    var top = stack[stack.length - 1];
    return top._type === 1 ? top._local : "";
}

// Parses `src` into `parent`. `whole`: `parent` is a document, which gets
// the html, head and body elements HTML implies.
function _jParseInto(doc, parent, src, whole) {
    var stack = [parent];
    var head = null;
    var body = null;
    var html = null;
    function ensureHtml() {
        if (!html) {
            html = _jMakeElement(doc, "html", _HTML_NS, null);
            parent.appendChild(html);
            stack = [parent, html];
        }
    }
    function ensureHead() {
        ensureHtml();
        if (!head) {
            head = _jMakeElement(doc, "head", _HTML_NS, null);
            html.appendChild(head);
        }
    }
    function ensureBody() {
        ensureHead();
        if (!body) {
            body = _jMakeElement(doc, "body", _HTML_NS, null);
            html.appendChild(body);
            stack = [parent, html, body];
        }
    }
    function current() {
        return stack[stack.length - 1];
    }
    function text(s) {
        if (s === "") {
            return;
        }
        if (whole && !body) {
            var lead = /^[\t\n\f\r ]*/.exec(s)[0];
            if (lead.length === s.length) {
                if (html && current() !== parent) {
                    current().appendChild(_jMakeText(doc, s));
                }
                return;
            }
            s = s.slice(lead.length);
            if (current() === head) {
                stack.pop();
            }
            ensureBody();
        }
        var at = current();
        var last = at._kids[at._kids.length - 1];
        if (last && last._type === 3) {
            last._data += s;
        } else {
            at.appendChild(_jMakeText(doc, s));
        }
    }
    function closeTo(tag) {
        for (var i = stack.length - 1; i > 0; --i) {
            var el = stack[i];
            if (el._type === 1 && el._local === tag) {
                stack.length = i;
                return true;
            }
            if (/^(table|td|th|html|body)$/.test(el._local) && tag !== el._local) {
                return false;
            }
        }
        return false;
    }
    var tagRe = new RegExp(_HTML_OPEN_TAG, "y");
    var pos = 0;
    while (pos < src.length) {
        var lt = src.indexOf("<", pos);
        if (lt === -1) {
            text(_jDecodeEntities(src.slice(pos)));
            break;
        }
        text(_jDecodeEntities(src.slice(pos, lt)));
        pos = lt;
        if (src.startsWith("<!--", pos)) {
            var endC = src.indexOf("-->", pos + 4);
            var data = endC === -1 ? src.slice(pos + 4) : src.slice(pos + 4, endC);
            pos = endC === -1 ? src.length : endC + 3;
            var c = _jInit(new _JComment(), doc, 8);
            c._data = data;
            (whole && !html ? parent : current()).appendChild(c);
            continue;
        }
        if (src.startsWith("<!", pos) || src.startsWith("<?", pos)) {
            var gt = src.indexOf(">", pos);
            var inner = src.slice(pos + 2, gt === -1 ? src.length : gt);
            pos = gt === -1 ? src.length : gt + 1;
            var doctype = /^doctype\s*([^\s>]*)(?:\s+public\s*(?:"([^"]*)"|'([^']*)')(?:\s*(?:"([^"]*)"|'([^']*)'))?|\s+system\s*(?:"([^"]*)"|'([^']*)'))?/i.exec(inner);
            if (doctype && whole && !html && !parent.doctype) {
                var dt = _jInit(new _JDocumentType(), doc, 10);
                dt._name = doctype[1].toLowerCase();
                dt._publicId = doctype[2] || doctype[3] || "";
                dt._systemId = doctype[4] || doctype[5] || doctype[6] || doctype[7] || "";
                parent.appendChild(dt);
            } else if (!doctype) {
                var bogus = _jInit(new _JComment(), doc, 8);
                bogus._data = src.charAt(lt + 1) === "?" ? "?" + inner : inner;
                current().appendChild(bogus);
            }
            continue;
        }
        var endTag = /^<\/([a-zA-Z][a-zA-Z0-9-]*)[^>]*>?/.exec(src.slice(pos, pos + 256));
        if (endTag) {
            pos += endTag[0].length;
            var name = endTag[1].toLowerCase();
            if (whole && (name === "head" || name === "body" || name === "html")) {
                if (name === "head" && current() === head) {
                    stack.pop();
                }
                continue;
            }
            if (!closeTo(name) && name === "p") {
                current().appendChild(_jMakeElement(doc, "p", _HTML_NS, null));
            }
            continue;
        }
        tagRe.lastIndex = pos;
        var m = tagRe.exec(src);
        if (!m || m[4] === "") {
            if (!m) {
                text("<");
                pos += 1;
                continue;
            }
            break;
        }
        pos = tagRe.lastIndex;
        var tag = m[1].toLowerCase();
        if (whole) {
            if (tag === "html") {
                ensureHtml();
                _jParseAttrs(html, m[2], true);
                continue;
            }
            if (tag === "head" && !head) {
                ensureHead();
                _jParseAttrs(head, m[2], true);
                stack.push(head);
                continue;
            }
            if (tag === "body") {
                if (current() === head) {
                    stack.pop();
                }
                ensureBody();
                _jParseAttrs(body, m[2], true);
                continue;
            }
            if (!body && _J_HEAD_TAGS.test(tag)) {
                ensureHead();
                if (current() !== head) {
                    stack.push(head);
                }
            } else if (!body) {
                if (current() === head) {
                    stack.pop();
                }
                ensureBody();
            }
        }
        if (_J_CLOSES_P.test(tag)) {
            closeTo("p");
        }
        if (tag === "li") {
            closeTo("li");
        } else if (tag === "dd" || tag === "dt") {
            if (!closeTo("dd")) {
                closeTo("dt");
            }
        } else if (tag === "option") {
            closeTo("option");
        } else if (tag === "td" || tag === "th") {
            if (!closeTo("td")) {
                closeTo("th");
            }
        } else if (tag === "tr") {
            closeTo("tr");
        }
        var el = _jMakeElement(doc, tag, _HTML_NS, null);
        _jParseAttrs(el, m[2], true);
        current().appendChild(el);
        if (_RAW_TEXT_TAGS[tag] === true) {
            var ends = _rawTextEnd(src, tag, pos);
            var raw = src.slice(pos, ends[0]);
            if (raw !== "") {
                el.appendChild(_jMakeText(doc, _RCDATA_TAGS[tag] === true ? _jDecodeEntities(raw) : raw));
            }
            pos = ends[1];
            continue;
        }
        if (m[3] !== "/" && _VOID_TAGS[tag] !== true) {
            stack.push(el);
        }
    }
    if (whole) {
        ensureBody();
    }
}

function _jParseAttrs(el, attrStr, keep) {
    if (!attrStr) {
        return;
    }
    var re = new RegExp(_HTML_ATTR.source, "g");
    var match;
    while ((match = re.exec(attrStr)) !== null) {
        var name = match[1].toLowerCase();
        if (keep && _jFindAttr(el, name)) {
            continue;
        }
        var value = match[2] !== undefined ? match[2] : (match[3] !== undefined ? match[3] : (match[4] !== undefined ? match[4] : ""));
        el._attrs.push(_jMakeAttr(el._doc, name, null, null, _jDecodeEntities(value)));
        el._attrs[el._attrs.length - 1]._owner = el;
    }
}

function _jParseHtmlDocument(doc, src) {
    _jReplaceAll(null, doc);
    _jParseInto(doc, doc, src, true);
}

function _jSetInnerHTML(el, src) {
    var fragment = _jInit(new _JDocumentFragment(), el._doc, 11);
    _jParseInto(el._doc, fragment, src, false);
    _jReplaceAll(fragment, el);
}

function _jEscapeText(s, attr) {
    s = s.replace(/&/g, "&amp;").replace(/ /g, "&nbsp;");
    return attr ? s.replace(/"/g, "&quot;") : s.replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

function _jSerializeChildren(node) {
    var out = "";
    var rawParent = node._type === 1 && _jIsHtmlElement(node) && (_RAW_TEXT_TAGS[node._local] === true && _RCDATA_TAGS[node._local] !== true || node._local === "noscript");
    for (var k = node.firstChild; k; k = k.nextSibling) {
        if (k.nodeType === 3 && rawParent) {
            out += k.data;
        } else {
            out += _jSerialize(k);
        }
    }
    return out;
}

function _jSerialize(node) {
    switch (node.nodeType) {
    case 1:
        var tag = node._type === 1 && _jIsHtmlElement(node) ? node._local : (node._type === 1 ? _jQualifiedName(node) : node.localName);
        var s = "<" + tag;
        var attrs = node.attributes;
        for (var i = 0; i < attrs.length; ++i) {
            s += " " + attrs[i].name + "=\"" + _jEscapeText(attrs[i].value, true) + "\"";
        }
        s += ">";
        if (node._type === 1 && _jIsHtmlElement(node) && _VOID_TAGS[node._local] === true) {
            return s;
        }
        return s + _jSerializeChildren(node) + "</" + tag + ">";
    case 3:
    case 4:
        return _jEscapeText(node.data, false);
    case 7:
        return "<?" + node.target + " " + node.data + ">";
    case 8:
        return "<!--" + node.data + "-->";
    case 10:
        return "<!DOCTYPE " + node.name + ">";
    default:
        return _jSerializeChildren(node);
    }
}

// ---------------------------------------------------------------------------
// Form controls of this file's documents: what selectors such as `:checked`
// read, and what a click changes.
// ---------------------------------------------------------------------------

function _jIsInput(el, type) {
    return el._type === 1 && el._ns === _HTML_NS && el._local === "input" && (type === undefined || el.type === type);
}

function _jRadioGroup(el) {
    var name = el.getAttribute("name");
    if (!name) {
        return [];
    }
    var root = _gRoot(el);
    var form = _jFormOwner(el);
    return _jDescendants(root, []).filter(function(n) {
        return n !== el && _jIsInput(n, "radio") && n.getAttribute("name") === name && _jFormOwner(n) === form;
    });
}

function _jFormOwner(el) {
    for (var p = el._parent; p; p = p._parent) {
        if (p._type === 1 && p._local === "form" && p._ns === _HTML_NS) {
            return p;
        }
    }
    return null;
}

function _jSetChecked(el, on) {
    el._checked = Boolean(on);
    el._checkedSet = true;
    if (el._checked && el.type === "radio") {
        _jRadioGroup(el).forEach(function(other) {
            other._checked = false;
            other._checkedSet = true;
        });
    }
    _jChanged(el);
}

_jDefine(_JElement.prototype, {
    checked: {
        get: function() { return this._checkedSet ? this._checked : this.hasAttribute("checked"); },
        set: function(v) { _jSetChecked(this, v); }
    },
    defaultChecked: {
        get: function() { return this.hasAttribute("checked"); },
        set: function(v) { this.toggleAttribute("checked", Boolean(v)); }
    },
    disabled: {
        get: function() { return this.hasAttribute("disabled"); },
        set: function(v) { this.toggleAttribute("disabled", Boolean(v)); }
    },
    type: {
        get: function() {
            var v = this.getAttribute("type");
            if (this._local === "button") {
                v = v === null ? "" : v.toLowerCase();
                return v === "reset" || v === "button" ? v : "submit";
            }
            var known = /^(hidden|text|search|tel|url|email|password|date|month|week|time|datetime-local|number|range|color|checkbox|radio|file|submit|image|reset|button)$/;
            v = v === null ? "" : v.toLowerCase();
            return known.test(v) ? v : "text";
        },
        set: function(v) { this.setAttribute("type", v); }
    },
    name: {
        get: function() { var v = this.getAttribute("name"); return v === null ? "" : v; },
        set: function(v) { this.setAttribute("name", v); }
    },
    value: {
        get: function() {
            if (this._valueSet) {
                return this._value;
            }
            var v = this.getAttribute("value");
            if (v === null && _jIsInput(this) && (this.type === "checkbox" || this.type === "radio")) {
                return "on";
            }
            return v === null ? "" : v;
        },
        set: function(v) { this._value = String(v); this._valueSet = true; }
    },
    href: {
        get: function() { var v = this.getAttribute("href"); return v === null ? "" : v; },
        set: function(v) { this.setAttribute("href", v); }
    },
    src: {
        get: function() { var v = this.getAttribute("src"); return v === null ? "" : v; },
        set: function(v) { this.setAttribute("src", v); }
    },
    form: function() { return _jFormOwner(this); }
});

// ---------------------------------------------------------------------------
// SVG geometry (SVG 2 §4.6.10, SVGLength and SVGAnimatedLength): an element's
// length attributes, read live from the attribute. Nothing animates, so
// `animVal` says what `baseVal` does.
// ---------------------------------------------------------------------------

var _SVG_LENGTH_UNITS = ["", "", "%", "em", "ex", "px", "cm", "mm", "in", "pt", "pc"];
// CSS Values §6.2: user units are px.
var _SVG_LENGTH_PX = [0, 1, 0, 0, 0, 1, 96 / 2.54, 96 / 25.4, 96, 96 / 72, 16];

function SVGLength() {
    throw new TypeError("Illegal constructor");
}
_withConstants(SVGLength, {
    SVG_LENGTHTYPE_UNKNOWN: 0, SVG_LENGTHTYPE_NUMBER: 1, SVG_LENGTHTYPE_PERCENTAGE: 2,
    SVG_LENGTHTYPE_EMS: 3, SVG_LENGTHTYPE_EXS: 4, SVG_LENGTHTYPE_PX: 5, SVG_LENGTHTYPE_CM: 6,
    SVG_LENGTHTYPE_MM: 7, SVG_LENGTHTYPE_IN: 8, SVG_LENGTHTYPE_PT: 9, SVG_LENGTHTYPE_PC: 10
});

var _SVG_LENGTH_ATTRS = {
    svg: ["x", "y", "width", "height"],
    rect: ["x", "y", "width", "height", "rx", "ry"],
    circle: ["cx", "cy", "r"],
    ellipse: ["cx", "cy", "rx", "ry"],
    line: ["x1", "y1", "x2", "y2"],
    image: ["x", "y", "width", "height"],
    foreignObject: ["x", "y", "width", "height"],
    use: ["x", "y", "width", "height"],
    pattern: ["x", "y", "width", "height"],
    mask: ["x", "y", "width", "height"],
    filter: ["x", "y", "width", "height"],
    linearGradient: ["x1", "y1", "x2", "y2"],
    radialGradient: ["cx", "cy", "r", "fx", "fy", "fr"]
};

// [unit type, number in those units] of a length attribute's text; what does
// not parse is the attribute's initial value, 0.
function _jSvgParseLength(text) {
    var m = /^\s*([+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?)(%|[a-zA-Z]*)\s*$/.exec(text === null ? "" : String(text));
    if (!m) {
        return null;
    }
    var type = _SVG_LENGTH_UNITS.indexOf(m[2].toLowerCase(), 1);
    return type === -1 ? null : [type, Number(m[1])];
}

// A length in user units. A document drawn nowhere has no viewport and no
// font: a percentage is of nothing, and em and ex are of the initial `medium`.
function _jSvgToPx(type, n) {
    if (type === 3) {
        return n * 16;
    }
    if (type === 4) {
        return n * 8;
    }
    return n * _SVG_LENGTH_PX[type];
}

function _jSvgLength(el, attr, animated) {
    var read = function() {
        var parsed = _jSvgParseLength(el.getAttribute(attr));
        return parsed || [1, 0];
    };
    var write = function(type, n) {
        if (animated) {
            throw _domError("NoModificationAllowedError", "an animated value is read-only");
        }
        el.setAttribute(attr, String(n) + _SVG_LENGTH_UNITS[type]);
    };
    var length = Object.create(SVGLength.prototype);
    _jDefine(length, {
        unitType: function() { return read()[0]; },
        valueInSpecifiedUnits: {
            get: function() { return read()[1]; },
            set: function(v) { write(read()[0], Number(v)); }
        },
        value: {
            get: function() { var l = read(); return _jSvgToPx(l[0], l[1]); },
            set: function(v) {
                var type = read()[0];
                var one = _jSvgToPx(type, 1);
                write(one === 0 ? 1 : type, one === 0 ? Number(v) : Number(v) / one);
            }
        },
        valueAsString: {
            get: function() { var l = read(); return String(l[1]) + _SVG_LENGTH_UNITS[l[0]]; },
            set: function(v) {
                var parsed = _jSvgParseLength(v);
                if (!parsed) {
                    throw _domError("SyntaxError", "not a length: " + v);
                }
                write(parsed[0], parsed[1]);
            }
        }
    });
    length.newValueSpecifiedUnits = function(type, v) {
        if (!(type >= 1 && type <= 10)) {
            throw _domError("NotSupportedError", "no length unit " + type);
        }
        write(type, Number(v));
    };
    length.convertToSpecifiedUnits = function(type) {
        if (!(type >= 1 && type <= 10)) {
            throw _domError("NotSupportedError", "no length unit " + type);
        }
        var one = _jSvgToPx(type, 1);
        write(type, one === 0 ? 0 : this.value / one);
    };
    return length;
}

function _jSvgAnimatedLength(el, attr) {
    var held = el._svgLengths || (el._svgLengths = {});
    if (!held[attr]) {
        held[attr] = { baseVal: _jSvgLength(el, attr, false), animVal: _jSvgLength(el, attr, true) };
    }
    return held[attr];
}

// One property per length attribute: an SVG element that has the attribute
// answers with its SVGAnimatedLength; any other element has no such property,
// and what a script stores there stays its own.
["x", "y", "width", "height", "rx", "ry", "cx", "cy", "r", "x1", "y1", "x2", "y2", "fx", "fy", "fr"].forEach(function(attr) {
    var desc = {};
    desc[attr] = {
        get: function() {
            if (_jIsImage(this, attr)) {
                return _jImageSize(this, attr);
            }
            var names = this._ns === _SVG_NS ? _SVG_LENGTH_ATTRS[this._local] : undefined;
            return names && names.indexOf(attr) !== -1 ? _jSvgAnimatedLength(this, attr) : undefined;
        },
        set: function(v) {
            if (_jIsImage(this, attr)) {
                this.setAttribute(attr, String(v >>> 0));
                return;
            }
            var names = this._ns === _SVG_NS ? _SVG_LENGTH_ATTRS[this._local] : undefined;
            if (!(names && names.indexOf(attr) !== -1)) {
                Object.defineProperty(this, attr, { value: v, writable: true, enumerable: true, configurable: true });
            }
        }
    };
    _jDefine(_JElement.prototype, desc);
});

function _jIsImage(el, attr) {
    return (attr === "width" || attr === "height") && el._ns === _HTML_NS && el._local === "img";
}

// HTML §4.8.4.3: an image's `width` and `height` are the size it is drawn
// at, which the cascade gives when its document is shown (the attributes are
// presentational hints under the author's rules); an image not drawn says
// its attribute. A document no frame shows draws nothing.
function _jImageSize(el, attr) {
    var doc = el._doc;
    var frame = doc && doc._view ? doc._view._frame : null;
    var hint = _jNonNegativeInt(el.getAttribute(attr));
    if (!frame || _jRoot(el) !== doc) {
        return hint;
    }
    for (var p = el; p && p._type === 1; p = p._parent) {
        if (_jComputedValue(p, "display", frame) === "none") {
            return hint;
        }
    }
    var won = _jCascade(el, frame)[attr];
    var px = won ? _jLengthPx(el, won.value, frame) : null;
    return px === null ? hint : Math.floor(px);
}

function _jNonNegativeInt(text) {
    var m = text === null ? null : /^[\t\n\f\r ]*\+?(\d+)/.exec(text);
    return m ? parseInt(m[1], 10) : 0;
}

// A length in px, or null for one this does not resolve (`auto`, percent).
function _jLengthPx(el, value, frame) {
    var m = /^([+-]?(?:\d+\.?\d*|\.\d+))(px|em|rem|pt|pc|in|cm|mm)?$/i.exec(String(value).trim());
    if (!m || (!m[2] && parseFloat(m[1]) !== 0)) {
        return null;
    }
    var n = parseFloat(m[1]);
    switch ((m[2] || "px").toLowerCase()) {
    case "em":
        // A font size in other units than px reads as the initial 16px.
        var size = _jComputedValue(el, "font-size", frame);
        var fs = /^\d*\.?\d+px$/.test(size) ? parseFloat(size) : 16;
        return n * fs;
    case "rem": return n * 16;
    case "pt": return n * 4 / 3;
    case "pc": return n * 16;
    case "in": return n * 96;
    case "cm": return n * 96 / 2.54;
    case "mm": return n * 96 / 25.4;
    default: return n;
    }
}

// SVG 2 §11.10.1, SVGTextContentElement: the characters an element draws,
// counted in UTF-16 code units, after the white space of its whole `<text>`
// collapses as CSS's `normal` has it. A document a frame does not show draws
// nothing, and so has none.
var _SVG_TEXT_CONTENT = /^(text|tspan|textPath)$/;

function _jSvgNumberOfChars(el) {
    if (!el._doc || !el._doc._view || _jRoot(el) !== el._doc) {
        return 0;
    }
    var top = el;
    for (var p = el._parent; p && p._type === 1 && p._ns === _SVG_NS && _SVG_TEXT_CONTENT.test(p._local); p = p._parent) {
        top = p;
    }
    var count = 0;
    var space = true;
    var pending = null;
    var walk = function(node, inside) {
        var kids = node._kids || [];
        for (var i = 0; i < kids.length; ++i) {
            var kid = kids[i];
            var mine = inside || kid === el;
            if (kid._type === 3 || kid._type === 4) {
                var data = kid._data;
                for (var c = 0; c < data.length; ++c) {
                    if (/[ \t\n\r\f]/.test(data.charAt(c))) {
                        if (!space) {
                            pending = mine;
                            space = true;
                        }
                        continue;
                    }
                    if (pending !== null) {
                        count += pending ? 1 : 0;
                        pending = null;
                    }
                    count += mine ? 1 : 0;
                    space = false;
                }
            } else if (kid._type === 1 && kid._ns === _SVG_NS && _SVG_TEXT_CONTENT.test(kid._local)) {
                walk(kid, mine);
            }
        }
    };
    walk(top, top === el);
    return count;
}

_jDefine(_JElement.prototype, {
    getNumberOfChars: function() {
        if (this._ns !== _SVG_NS || !_SVG_TEXT_CONTENT.test(this._local)) {
            return undefined;
        }
        var el = this;
        return function() { return _jSvgNumberOfChars(el); };
    }
});

// A click: a checkbox toggles and a radio button checks before the event,
// and both go back if a listener cancels it (HTML's legacy-pre-activation
// behaviour).
_JElement.prototype.click = function() {
    if (this.disabled && /^(input|button|select|textarea)$/.test(this._local)) {
        return;
    }
    var input = _jIsInput(this);
    var type = input ? this.type : "";
    var was = input ? this.checked : false;
    var group = type === "radio" ? _jRadioGroup(this).filter(function(r) { return r.checked; }) : [];
    if (type === "checkbox") {
        _jSetChecked(this, !was);
    } else if (type === "radio") {
        _jSetChecked(this, true);
    }
    var e = createEvent("MouseEvents");
    e.initMouseEvent("click", true, true, null, 1, 0, 0, 0, 0, false, false, false, false, 0, null);
    var ok = this.dispatchEvent(e);
    if (!ok && type === "checkbox") {
        _jSetChecked(this, was);
    } else if (!ok && type === "radio") {
        _jSetChecked(this, was);
        group.forEach(function(r) { _jSetChecked(r, true); });
    }
};

// ---------------------------------------------------------------------------
// Selectors (Selectors 4) over this file's nodes: `querySelector`, `matches`
// and the cascade of a document that is never drawn.
// ---------------------------------------------------------------------------

function _jSelectorError(text) {
    return _domError("SyntaxError", "'" + text + "' is not a valid selector");
}

// Parses selector list `text` into [[{comb, tests}...]...], each chain read
// right to left by the matcher. Throws on what Selectors 4 does not parse.
function _jParseSelectorList(text) {
    var s = String(text);
    var i = 0;
    function fail() {
        throw _jSelectorError(s);
    }
    function ws() {
        var start = i;
        while (i < s.length) {
            var c = s.charAt(i);
            if (c === " " || c === "\t" || c === "\n" || c === "\r" || c === "\f") {
                ++i;
            } else if (s.startsWith("/*", i)) {
                var e = s.indexOf("*/", i + 2);
                i = e === -1 ? s.length : e + 2;
            } else {
                break;
            }
        }
        return i > start;
    }
    function isNameChar(c) {
        return /[A-Za-z0-9_\-]/.test(c) || c.charCodeAt(0) >= 0x80;
    }
    function escape() {
        ++i;
        if (i >= s.length) {
            return "�";
        }
        var hex = /^[0-9a-fA-F]{1,6}/.exec(s.slice(i, i + 6));
        if (hex) {
            i += hex[0].length;
            if (s.startsWith("\r\n", i)) {
                i += 2;
            } else if (/[ \t\n\r\f]/.test(s.charAt(i))) {
                ++i;
            }
            var code = parseInt(hex[0], 16);
            return code === 0 || code > 0x10FFFF || (code >= 0xD800 && code <= 0xDFFF) ? "�" : String.fromCodePoint(code);
        }
        if (s.charAt(i) === "\n") {
            fail();
        }
        var ch = String.fromCodePoint(s.codePointAt(i));
        i += ch.length;
        return ch;
    }
    function ident(optional) {
        var start = i;
        var out = "";
        if (s.charAt(i) === "-") {
            out += "-";
            ++i;
        }
        var c = s.charAt(i);
        if (c === "\\") {
            out += escape();
        } else if (c !== "" && (/[A-Za-z_]/.test(c) || c.charCodeAt(0) >= 0x80 || (c === "-" && out === "-"))) {
            out += c;
            ++i;
        } else {
            i = start;
            if (optional) {
                return null;
            }
            fail();
        }
        for (;;) {
            c = s.charAt(i);
            if (c === "\\") {
                out += escape();
            } else if (c !== "" && isNameChar(c)) {
                out += c;
                ++i;
            } else {
                return out;
            }
        }
    }
    function string() {
        var q = s.charAt(i++);
        var out = "";
        while (i < s.length && s.charAt(i) !== q) {
            if (s.charAt(i) === "\\") {
                if (s.charAt(i + 1) === "\n") {
                    i += 2;
                    continue;
                }
                out += escape();
            } else if (s.charAt(i) === "\n") {
                fail();
            } else {
                out += s.charAt(i++);
            }
        }
        ++i;
        return out;
    }
    function args() {
        var depth = 1;
        var start = i;
        while (i < s.length && depth > 0) {
            var c = s.charAt(i);
            if (c === "(") {
                ++depth;
            } else if (c === ")") {
                --depth;
            } else if (c === "\"" || c === "'") {
                string();
                continue;
            } else if (c === "\\") {
                ++i;
            }
            ++i;
        }
        if (depth > 0) {
            fail();
        }
        return s.slice(start, i - 1);
    }
    function compound() {
        var tests = [];
        var c = s.charAt(i);
        if (c === "*" || c === "|" || (c !== "" && (c === "\\" || c === "-" || /[A-Za-z_]/.test(c) || c.charCodeAt(0) >= 0x80))) {
            var name = c === "*" ? (++i, "*") : (c === "|" ? "" : ident(false));
            if (s.charAt(i) === "|" && s.charAt(i + 1) !== "=") {
                ++i;
                var ns = name;
                name = s.charAt(i) === "*" ? (++i, "*") : ident(false);
                tests.push({ kind: "ns", ns: ns });
            }
            if (name !== "*") {
                tests.push({ kind: "tag", name: name });
            }
        }
        for (;;) {
            c = s.charAt(i);
            if (c === "#") {
                ++i;
                var idStart = i;
                var id = ident(true);
                if (id === null) {
                    // An id may start with a digit after `#`... not in a selector.
                    i = idStart;
                    fail();
                }
                tests.push({ kind: "id", value: id });
            } else if (c === ".") {
                ++i;
                tests.push({ kind: "class", value: ident(false) });
            } else if (c === "[") {
                ++i;
                ws();
                var aname;
                var ans = null;
                if (s.charAt(i) === "*" && s.charAt(i + 1) === "|") {
                    i += 2;
                    ans = "*";
                } else if (s.charAt(i) === "|") {
                    ++i;
                    ans = "";
                }
                aname = ident(false);
                if (s.charAt(i) === "|" && s.charAt(i + 1) !== "=") {
                    ++i;
                    ans = aname;
                    aname = ident(false);
                }
                ws();
                var op = null;
                var value = null;
                var flag = null;
                var opm = /^([~|^$*]?=)/.exec(s.slice(i, i + 2));
                if (opm) {
                    op = opm[1];
                    i += op.length;
                    ws();
                    var q = s.charAt(i);
                    value = q === "\"" || q === "'" ? string() : ident(false);
                    ws();
                    var f = /^[iIsS](?![A-Za-z0-9_\-])/.exec(s.slice(i, i + 2));
                    if (f) {
                        flag = f[0].toLowerCase();
                        ++i;
                        ws();
                    }
                }
                if (s.charAt(i) !== "]") {
                    fail();
                }
                ++i;
                tests.push({ kind: "attr", ns: ans, name: aname, op: op, value: value, flag: flag });
            } else if (c === ":") {
                ++i;
                if (s.charAt(i) === ":") {
                    ++i;
                    ident(false);
                    tests.push({ kind: "never" });
                    continue;
                }
                var pname = ident(false).toLowerCase();
                if (s.charAt(i) === "(") {
                    ++i;
                    var arg = args();
                    tests.push(_jFunctionalPseudo(pname, arg, fail));
                } else {
                    if (/^(before|after|first-line|first-letter)$/.test(pname)) {
                        tests.push({ kind: "never" });
                    } else if (!_J_PSEUDOS.hasOwnProperty(pname)) {
                        fail();
                    } else {
                        tests.push({ kind: "pseudo", name: pname });
                    }
                }
            } else {
                return tests;
            }
        }
    }
    var list = [];
    ws();
    for (;;) {
        var chain = [];
        var comb = null;
        for (;;) {
            var start = i;
            var tests = compound();
            if (i === start) {
                fail();
            }
            chain.push({ comb: comb, tests: tests });
            var spaced = ws();
            var c = s.charAt(i);
            if (c === ">" || c === "+" || c === "~") {
                comb = c;
                ++i;
                ws();
            } else if (c === "," || c === "") {
                break;
            } else if (spaced) {
                comb = " ";
            } else {
                fail();
            }
        }
        list.push(chain);
        if (s.charAt(i) === ",") {
            ++i;
            ws();
            continue;
        }
        break;
    }
    if (i < s.length) {
        fail();
    }
    return list;
}

// `an+b` of `:nth-child()` and its kin, as [a, b].
function _jParseNth(text, fail) {
    var t = text.trim().toLowerCase();
    if (t === "odd") {
        return [2, 1];
    }
    if (t === "even") {
        return [2, 0];
    }
    var m = /^([+-]?\d*)n(?:\s*([+-])\s*(\d+))?$/.exec(t);
    if (m) {
        var a = m[1] === "" || m[1] === "+" ? 1 : (m[1] === "-" ? -1 : parseInt(m[1], 10));
        var b = m[2] ? parseInt(m[3], 10) * (m[2] === "-" ? -1 : 1) : 0;
        return [a, b];
    }
    if (/^[+-]?\d+$/.test(t)) {
        return [0, parseInt(t, 10)];
    }
    fail();
}

function _jFunctionalPseudo(name, arg, fail) {
    switch (name) {
    case "not":
    case "is":
    case "matches":
    case "where":
    case "any":
        return { kind: name === "not" ? "not" : "is", list: _jParseSelectorList(arg) };
    case "nth-child":
    case "nth-last-child":
    case "nth-of-type":
    case "nth-last-of-type":
        var of = null;
        var ofAt = /\s+of\s+/i.exec(arg);
        if (ofAt && (name === "nth-child" || name === "nth-last-child")) {
            of = _jParseSelectorList(arg.slice(ofAt.index + ofAt[0].length));
            arg = arg.slice(0, ofAt.index);
        }
        var ab = _jParseNth(arg, fail);
        return { kind: "nth", name: name, a: ab[0], b: ab[1], of: of };
    case "lang":
        var langs = arg.split(",").map(function(x) { return x.trim().replace(/^["']|["']$/g, ""); });
        if (langs.some(function(x) { return x === ""; })) {
            fail();
        }
        return { kind: "lang", langs: langs };
    default:
        fail();
    }
}

function _jParent(el) {
    var p = el.parentNode;
    return p && p.nodeType === 1 ? p : null;
}

function _jSiblingElements(el) {
    var p = el.parentNode;
    if (!p) {
        return [el];
    }
    var out = [];
    for (var k = p.firstChild; k; k = k.nextSibling) {
        if (k.nodeType === 1) {
            out.push(k);
        }
    }
    return out;
}

function _jEnabledControl(el) {
    return el.namespaceURI === _HTML_NS && /^(button|input|select|textarea|optgroup|option|fieldset)$/.test(el.localName);
}

// The simple pseudo-classes by name, each a test of an element.
var _J_PSEUDOS = {
    "root": function(el) { var p = el.parentNode; return p !== null && p.nodeType === 9; },
    "empty": function(el) {
        for (var k = el.firstChild; k; k = k.nextSibling) {
            if (k.nodeType === 1 || ((k.nodeType === 3 || k.nodeType === 4) && k.data.length > 0)) {
                return false;
            }
        }
        return true;
    },
    "first-child": function(el) { return _jSiblingElements(el)[0] === el; },
    "last-child": function(el) { var all = _jSiblingElements(el); return all[all.length - 1] === el; },
    "only-child": function(el) { return _jSiblingElements(el).length === 1; },
    "first-of-type": function(el) { return _jOfType(el)[0] === el; },
    "last-of-type": function(el) { var all = _jOfType(el); return all[all.length - 1] === el; },
    "only-of-type": function(el) { return _jOfType(el).length === 1; },
    "checked": function(el) {
        if (el.namespaceURI !== _HTML_NS) {
            return false;
        }
        if (el.localName === "input") {
            var t = el.type;
            return (t === "checkbox" || t === "radio") && el.checked;
        }
        return el.localName === "option" && el.hasAttribute("selected");
    },
    "enabled": function(el) { return _jEnabledControl(el) && !el.hasAttribute("disabled"); },
    "disabled": function(el) { return _jEnabledControl(el) && el.hasAttribute("disabled"); },
    "link": function(el) { return el.namespaceURI === _HTML_NS && /^(a|area|link)$/.test(el.localName) && el.hasAttribute("href"); },
    "any-link": function(el) { return _J_PSEUDOS.link(el); },
    "visited": function() { return false; },
    "hover": function() { return false; },
    "active": function() { return false; },
    "focus": function() { return false; },
    "focus-within": function() { return false; },
    "focus-visible": function() { return false; },
    "target": function() { return false; },
    "scope": function(el, scope) { return scope ? el === scope : _J_PSEUDOS.root(el); },
    "defined": function() { return true; },
    "indeterminate": function() { return false; },
    "default": function() { return false; },
    "required": function(el) { return el.namespaceURI === _HTML_NS && /^(input|select|textarea)$/.test(el.localName) && el.hasAttribute("required"); },
    "optional": function(el) { return el.namespaceURI === _HTML_NS && /^(input|select|textarea)$/.test(el.localName) && !el.hasAttribute("required"); }
};

function _jOfType(el) {
    return _jSiblingElements(el).filter(function(k) {
        return k.localName === el.localName && k.namespaceURI === el.namespaceURI;
    });
}

// HTML attributes whose values selectors match without regard to ASCII case
// on an HTML element of an HTML document.
var _J_CASELESS_ATTRS = /^(accept|accept-charset|align|alink|axis|bgcolor|charset|checked|clear|codetype|color|compact|declare|defer|dir|direction|disabled|enctype|face|frame|hreflang|http-equiv|lang|language|link|media|method|multiple|nohref|noresize|noshade|nowrap|readonly|rel|rev|rules|scope|scrolling|selected|shape|target|text|type|valign|valuetype|vlink)$/;

function _jHtmlish(el) {
    var doc = el.ownerDocument;
    return el.namespaceURI === _HTML_NS && doc && (doc._html === true || doc === document);
}

function _jAttrList(el) {
    if (el._attrs) {
        return el._attrs.map(function(a) { return { local: a._local, ns: a._ns, qname: a.name, value: a._value }; });
    }
    var out = [];
    var attrs = el.attributes || [];
    for (var i = 0; i < attrs.length; ++i) {
        out.push({ local: attrs[i].localName || attrs[i].name, ns: attrs[i].namespaceURI || null, qname: attrs[i].name, value: attrs[i].value });
    }
    return out;
}

function _jTestAttr(el, t) {
    var html = _jHtmlish(el);
    var name = html ? t.name.toLowerCase() : t.name;
    var attrs = _jAttrList(el).filter(function(a) {
        if (t.ns === null) {
            return a.qname === name || (a.ns === null && a.local === name);
        }
        if (t.ns === "*") {
            return a.local === name;
        }
        return a.local === name && (a.ns || "") === t.ns;
    });
    if (t.op === null) {
        return attrs.length > 0;
    }
    return attrs.some(function(a) {
        var have = a.value;
        var want = t.value;
        if (t.flag === "i" || (t.flag === null && html && _J_CASELESS_ATTRS.test(name))) {
            have = have.toLowerCase();
            want = want.toLowerCase();
        }
        switch (t.op) {
        case "=": return have === want;
        case "~=": return want !== "" && !/\s/.test(want) && have.split(/[\t\n\f\r ]+/).indexOf(want) !== -1;
        case "|=": return have === want || have.startsWith(want + "-");
        case "^=": return want !== "" && have.startsWith(want);
        case "$=": return want !== "" && have.endsWith(want);
        case "*=": return want !== "" && have.indexOf(want) !== -1;
        }
        return false;
    });
}

function _jLangOf(el) {
    for (var n = el; n && n.nodeType === 1; n = n.parentNode) {
        var attrs = _jAttrList(n);
        for (var i = 0; i < attrs.length; ++i) {
            if (attrs[i].ns === _XML_NS && attrs[i].local === "lang") {
                return attrs[i].value;
            }
        }
        for (var j = 0; j < attrs.length; ++j) {
            if (attrs[j].ns === null && attrs[j].local === "lang") {
                return attrs[j].value;
            }
        }
    }
    return "";
}

function _jNthMatches(a, b, index) {
    if (a === 0) {
        return index === b;
    }
    var n = (index - b) / a;
    return n >= 0 && n === Math.floor(n);
}

function _jTestCompound(el, tests, scope) {
    for (var i = 0; i < tests.length; ++i) {
        var t = tests[i];
        switch (t.kind) {
        case "never":
            return false;
        case "ns":
            if (t.ns !== "*" && (el.namespaceURI || "") !== t.ns) {
                return false;
            }
            break;
        case "tag":
            var local = el.localName;
            if (_jHtmlish(el) ? local !== t.name.toLowerCase() : local !== t.name) {
                return false;
            }
            break;
        case "id":
            if (el.getAttribute("id") !== t.value) {
                return false;
            }
            break;
        case "class":
            var cls = el.getAttribute("class");
            if (cls === null || cls.split(/[\t\n\f\r ]+/).indexOf(t.value) === -1) {
                return false;
            }
            break;
        case "attr":
            if (!_jTestAttr(el, t)) {
                return false;
            }
            break;
        case "pseudo":
            if (!_J_PSEUDOS[t.name](el, scope)) {
                return false;
            }
            break;
        case "not":
            if (_jMatchesList(el, t.list, scope)) {
                return false;
            }
            break;
        case "is":
            if (!_jMatchesList(el, t.list, scope)) {
                return false;
            }
            break;
        case "lang":
            var lang = _jLangOf(el).toLowerCase();
            if (!t.langs.some(function(l) { l = l.toLowerCase(); return lang === l || lang.startsWith(l + "-"); })) {
                return false;
            }
            break;
        case "nth":
            var sibs = t.name.indexOf("of-type") !== -1 ? _jOfType(el) : _jSiblingElements(el);
            if (t.of) {
                sibs = sibs.filter(function(k) { return _jMatchesList(k, t.of, scope); });
                if (sibs.indexOf(el) === -1) {
                    return false;
                }
            }
            var at = sibs.indexOf(el);
            var index = t.name.indexOf("last") !== -1 ? sibs.length - at : at + 1;
            if (!_jNthMatches(t.a, t.b, index)) {
                return false;
            }
            break;
        }
    }
    return true;
}

function _jMatchesChain(el, chain, at, scope) {
    var part = chain[at];
    if (!_jTestCompound(el, part.tests, scope)) {
        return false;
    }
    if (at === 0) {
        return true;
    }
    var comb = part.comb;
    var n;
    if (comb === ">") {
        n = _jParent(el);
        return n !== null && _jMatchesChain(n, chain, at - 1, scope);
    }
    if (comb === " ") {
        for (n = _jParent(el); n; n = _jParent(n)) {
            if (_jMatchesChain(n, chain, at - 1, scope)) {
                return true;
            }
        }
        return false;
    }
    if (comb === "+") {
        n = el.previousElementSibling;
        return n !== null && n !== undefined && _jMatchesChain(n, chain, at - 1, scope);
    }
    for (n = el.previousElementSibling; n; n = n.previousElementSibling) {
        if (_jMatchesChain(n, chain, at - 1, scope)) {
            return true;
        }
    }
    return false;
}

function _jMatchesList(el, list, scope) {
    for (var i = 0; i < list.length; ++i) {
        if (_jMatchesChain(el, list[i], list[i].length - 1, scope)) {
            return true;
        }
    }
    return false;
}

function _jMatchesSelector(el, sel) {
    return _jMatchesList(el, _jParseSelectorList(sel), el);
}

function _jQuery(root, sel, firstOnly) {
    var list = _jParseSelectorList(sel);
    var scope = root.nodeType === 1 ? root : null;
    var out = [];
    var all = _jDescendants(root, []);
    for (var i = 0; i < all.length; ++i) {
        var n = all[i];
        if (n.nodeType === 1 && _jMatchesList(n, list, scope)) {
            out.push(n);
            if (firstOnly) {
                break;
            }
        }
    }
    return out;
}

// The specificity of `chain` as one number (ids, classes, types), as the
// cascade orders rules by it.
function _jSpecificity(chain) {
    var a = 0;
    var b = 0;
    var c = 0;
    function add(tests) {
        tests.forEach(function(t) {
            if (t.kind === "id") {
                ++a;
            } else if (t.kind === "class" || t.kind === "attr" || t.kind === "pseudo" || t.kind === "lang" || t.kind === "nth") {
                ++b;
            } else if (t.kind === "tag" || t.kind === "never") {
                ++c;
            } else if (t.kind === "not" || t.kind === "is") {
                var best = 0;
                t.list.forEach(function(ch) { best = Math.max(best, _jSpecificity(ch)); });
                a += Math.floor(best / 1000000);
                b += Math.floor(best / 1000) % 1000;
                c += best % 1000;
            }
        });
    }
    chain.forEach(function(part) { add(part.tests); });
    return a * 1000000 + b * 1000 + c;
}

// ---------------------------------------------------------------------------
// Frames: an `<iframe>`'s or `<object>`'s document is one of this file's,
// the blank HTML document a frame starts with (html, head, body), since the
// converter draws no page inside a page. Its window is what its scripts see
// as `defaultView`: the frame's document, its cascade and the frame's size.
// ---------------------------------------------------------------------------

function _frameDocument(raw) {
    var m = _meta(raw);
    if (m.frameDocument) {
        return m.frameDocument;
    }
    var doc = _jMakeDocument(true, "text/html");
    _jParseInto(doc, doc, "", true);
    doc._view = _frameWindow(raw, doc);
    m.frameDocument = doc;
    return doc;
}

function _frameWindow(raw, doc) {
    var view = {
        _listeners: null,
        _parent: null,
        document: doc,
        parent: window,
        top: window,
        _frame: raw,
        get frameElement() { return wrap(raw); },
        get innerWidth() { return _frameSize(raw)[0]; },
        get innerHeight() { return _frameSize(raw)[1]; },
        getComputedStyle: function(el, pseudo) { return _jComputedStyle(el, pseudo, raw); },
        addEventListener: function(type, fn, options) { _jListen(view, type, fn, options); },
        removeEventListener: function(type, fn, options) { _jUnlisten(view, type, fn, options); },
        dispatchEvent: function(ev) { return _jDispatch(view, ev); }
    };
    view.window = view;
    view.self = view;
    return view;
}

// The documents a frame or an object can load: what the converter read for
// each URL the page names one by (scripts/frames.rs), as markup for HTML or
// as a tree for XML, which kept what came before a well-formedness error,
// with the XHTML scripts in it compiled. Setting `src` (`data` of an object)
// navigates; the load runs as a task once the element is in the document,
// replaces its document and fires `load` at it.
var _frameSources = Object.create(null);
var _handlerSources = Object.create(null);
var _pendingFrames = [];
var _frameLoadsQueued = false;

function frameDocument(url, spec) {
    _frameSources[url] = spec;
}

// A handler a script sets as an `on…` attribute's text, compiled beforehand
// since nothing compiles source at run time.
function handlerSource(source, fn) {
    _handlerSources[source] = fn;
}

// A URL with a query or a fragment the page made up at run time still names
// the file the converter read.
function _frameSourceFor(url) {
    if (url in _frameSources) {
        return _frameSources[url];
    }
    var bare = url.replace(/[?#].*$/, "");
    return bare in _frameSources ? _frameSources[bare] : null;
}

// The page's own frames and objects, which load as it does.
function navigateFrames(list) {
    for (var i = 0; i < list.length; ++i) {
        var el = list[i];
        var raw = _unwrap(el);
        var url = el.getAttribute(_nodeTag(raw) === "object" ? "data" : "src");
        if (raw && url !== null) {
            _frameNavigate(raw, url);
        }
    }
}

function _frameNavigate(raw, url) {
    _meta(raw).frameUrl = String(url);
    if (_pendingFrames.indexOf(raw) < 0) {
        _pendingFrames.push(raw);
    }
    _queueFrameLoads();
}

function _queueFrameLoads() {
    if (_frameLoadsQueued || _pendingFrames.length === 0) {
        return;
    }
    _frameLoadsQueued = true;
    _queueHostTask(_runFrameLoads);
}

function _runFrameLoads() {
    _frameLoadsQueued = false;
    var due = _pendingFrames.filter(_isConnected);
    _pendingFrames = _pendingFrames.filter(function(raw) { return due.indexOf(raw) < 0; });
    due.forEach(function(raw) {
        var m = _meta(raw);
        var spec = _frameSourceFor(m.frameUrl);
        if (!spec && _nodeTag(raw) === "object") {
            return;
        }
        if (spec) {
            _frameLoad(raw, spec);
        }
        var ev = createEvent("HTMLEvents");
        ev.initEvent("load", false, false);
        wrap(raw).dispatchEvent(ev);
    });
}

function _frameLoad(raw, spec) {
    var doc;
    if (typeof spec.html === "string") {
        doc = _jMakeDocument(true, spec.type);
        _jParseInto(doc, doc, spec.html, true);
    } else {
        doc = _jMakeDocument(false, spec.type);
        spec.tree.forEach(function(node) { _jFromTree(doc, doc, node); });
    }
    doc._view = _frameWindow(raw, doc);
    _meta(raw).frameDocument = doc;
    (spec.scripts || []).forEach(function(run) {
        try {
            run.call(doc._view, doc._view, doc, doc._view);
        } catch (e) {
            console.warn("eldur: a script of a frame's document threw: " + e);
        }
    });
    return doc;
}

// A node of a frame's XML document from the converter's tree: an element
// `{e: local, ns, p: prefix, a: [[local, ns, prefix, value]], k: children}`,
// text `{t}`, a CDATA section `{d}`, a comment `{c}`, a processing
// instruction `{pi: [target, data]}` or a doctype `{dt: [name, public, system]}`.
function _jFromTree(doc, parent, n) {
    var node;
    if (n.e !== undefined) {
        node = _jMakeElement(doc, n.e, n.ns, n.p);
        (n.a || []).forEach(function(a) {
            var attr = _jMakeAttr(doc, a[0], a[1], a[2], a[3]);
            attr._owner = node;
            node._attrs.push(attr);
        });
        parent.appendChild(node);
        (n.k || []).forEach(function(kid) { _jFromTree(doc, node, kid); });
        return;
    }
    if (n.t !== undefined) {
        node = _jMakeText(doc, n.t);
    } else if (n.d !== undefined) {
        node = _jInit(new _JCDATASection(), doc, 4);
        node._data = n.d;
    } else if (n.c !== undefined) {
        node = _jInit(new _JComment(), doc, 8);
        node._data = n.c;
    } else if (n.pi !== undefined) {
        node = _jInit(new _JProcessingInstruction(), doc, 7);
        node._target = n.pi[0];
        node._data = n.pi[1];
    } else {
        node = _jInit(new _JDocumentType(), doc, 10);
        node._name = n.dt[0];
        node._publicId = n.dt[1];
        node._systemId = n.dt[2];
    }
    parent.appendChild(node);
}

// The frame's viewport: its item's size, which its `style` sets.
// A frame's viewport is its content box.
function _frameSize(raw) {
    var fixed = _frameFixedSize(raw);
    if (fixed) {
        return fixed;
    }
    _layoutForRead();
    var w = typeof raw.width === "number" ? raw.width : 0;
    var h = typeof raw.height === "number" ? raw.height : 0;
    if (_gHasCascade() && !raw.__eldurInline && typeof raw.visible === "boolean") {
        var e = _gEdges(raw, _gStyle(raw), raw.parent ? raw.parent.width : 0);
        w -= e.pl + e.pr + e.bl + e.br;
        h -= e.pt + e.pb + e.bt + e.bb;
    }
    return [Math.max(0, w), Math.max(0, h)];
}

// A frame whose own style sizes it in absolute lengths has that size wherever
// it sits, outside a flex or grid container that may stretch or shrink it: a
// media query on it (Acid3's test 46, three times a turn) is answered without
// settling and laying out the page. Null when its size depends on layout, on
// a running animation, or on an ancestor not displayed.
function _frameFixedSize(raw) {
    if (!_gHasCascade() || !raw || raw.__eldurInline || typeof raw.visible !== "boolean") {
        return null;
    }
    _pendSync();
    var s = _gFreshStyle(raw);
    if (!/^(block|inline|inline-block|flow-root|list-item)$/.test(String(s.display))
        || _meta(raw).gOverlay || /[1-9]/.test(String(s["transition-duration"] || ""))
        || !/^(none)?$/.test(String(s["animation-name"] || "").trim())) {
        return null;
    }
    var px = function(prop, none) {
        var text = String(s[prop] === undefined ? "" : s[prop]);
        if (text.indexOf("%") !== -1 || /content|stretch|fit/.test(text)) {
            return NaN;
        }
        var v = _gPx(text, NaN, s.fontSize, s.rootSize);
        return v === null ? none : v;
    };
    if (/%/.test([s["padding-top"], s["padding-right"], s["padding-bottom"], s["padding-left"]].join(" "))) {
        return null;
    }
    var e = _gEdges(raw, s, NaN);
    var size = [];
    var axes = [["width", e.pl + e.pr + e.bl + e.br], ["height", e.pt + e.pb + e.bt + e.bb]];
    for (var i = 0; i < 2; ++i) {
        var name = axes[i][0];
        // CSS 2 §10.4: the maximum applies first and the minimum wins over it.
        var v = Math.max(px("min-" + name, 0), Math.min(px("max-" + name, Infinity), px(name, NaN)));
        if (s["box-sizing"] === "border-box") {
            v -= axes[i][1];
        }
        if (!isFinite(v) || !isFinite(axes[i][1])) {
            return null;
        }
        size.push(Math.max(0, v));
    }
    var m = _meta(raw);
    for (var up = m.gStyleParent, first = true; up; up = _meta(up).gStyleParent, first = false) {
        var display = String(_gStyle(up).display);
        if (display === "none" || (first && /flex|grid/.test(display))) {
            return null;
        }
    }
    return size;
}

function _isFrameTag(tag) {
    return tag === "iframe" || tag === "frame" || tag === "object";
}

Object.defineProperty(_DRAWN_NODE_PROTO, "contentDocument", {
    get: function() {
        var raw = _unwrap(this);
        return raw && _isFrameTag(String(this.tagName).toLowerCase()) ? _frameDocument(raw) : undefined;
    },
    configurable: true
});

// The SVG document a frame or an object holds; none when it holds another.
Object.defineProperty(_DRAWN_NODE_PROTO, "getSVGDocument", {
    get: function() {
        var el = this;
        if (!_isFrameTag(String(el.tagName).toLowerCase())) {
            return undefined;
        }
        return function() {
            var doc = el.contentDocument;
            return doc && doc._contentType === "image/svg+xml" ? doc : null;
        };
    },
    configurable: true
});

Object.defineProperty(_DRAWN_NODE_PROTO, "contentWindow", {
    get: function() {
        var doc = this.contentDocument;
        return doc ? doc._view : undefined;
    },
    configurable: true
});

// An element's on… handler (HTML's GlobalEventHandlers): what a script or
// its attribute set, or null.
Object.keys(_BUBBLES).concat(["load", "error", "abort", "focus", "blur", "scroll", "resize",
    "mouseenter", "mouseleave", "pointerenter", "pointerleave", "toggle", "invalid"]).forEach(function(type) {
    Object.defineProperty(_DRAWN_NODE_PROTO, "on" + type, {
        get: function() {
            var handler = _listenerMeta(_listenerHome(this, type)).onHandlers[type];
            return typeof handler === "function" ? handler : null;
        },
        set: function(handler) {
            setOn(this, type, handler);
        },
        configurable: true
    });
});

// ---------------------------------------------------------------------------
// The cascade of a document of this file (CSS Cascade 4, for what scripts
// read back through `getComputedStyle`): the rules of its `<style>`
// elements, under the media queries that hold in its frame, then each
// element's `style` attribute, by importance, specificity and order.
// Inherited properties come from the parent; the others start at their
// initial values. Each property keeps only the values it accepts.
// ---------------------------------------------------------------------------

var _J_INHERITED = { color: true, cursor: true, "font-size": true, "font-family": true, "font-style": true,
    "font-weight": true, "line-height": true, "text-align": true, "text-transform": true, "white-space": true,
    visibility: true, "letter-spacing": true, "word-spacing": true, direction: true, "list-style-type": true };

var _J_CURSORS = /^(auto|default|none|context-menu|help|pointer|progress|wait|cell|crosshair|text|vertical-text|alias|copy|move|no-drop|not-allowed|grab|grabbing|e-resize|n-resize|ne-resize|nw-resize|s-resize|se-resize|sw-resize|w-resize|ew-resize|ns-resize|nesw-resize|nwse-resize|col-resize|row-resize|all-scroll|zoom-in|zoom-out)$/;

// What a declaration's value computes to, or null when the property does not
// take it.
var _J_VALUES = {
    "z-index": function(v) { return /^(auto|[+-]?\d+)$/.test(v) ? String(v === "auto" ? v : parseInt(v, 10)) : null; },
    "text-transform": function(v) { return /^(none|capitalize|uppercase|lowercase|full-width)$/.test(v) ? v : null; },
    "white-space": function(v) { return /^(normal|pre|nowrap|pre-wrap|pre-line|break-spaces)$/.test(v) ? v : null; },
    "cursor": function(v) { return _J_CURSORS.test(v) ? v : null; },
    "position": function(v) { return /^(static|relative|absolute|fixed|sticky)$/.test(v) ? v : null; },
    "display": function(v) { return /^(none|block|inline|inline-block|list-item|table|flex|grid|contents|inline-flex|inline-grid|table-row|table-cell)$/.test(v) ? v : null; },
    "visibility": function(v) { return /^(visible|hidden|collapse)$/.test(v) ? v : null; },
    "float": function(v) { return /^(none|left|right)$/.test(v) ? v : null; }
};

var _J_INITIAL = { "z-index": "auto", "text-transform": "none", "white-space": "normal", cursor: "auto",
    position: "static", visibility: "visible", "float": "none" };

function _jCssWide(v) {
    return v === "inherit" || v === "initial" || v === "unset";
}

// Declarations of a block's text: [{name, value, important}].
function _jDeclarations(text) {
    var out = [];
    String(text).split(";").forEach(function(part) {
        var colon = part.indexOf(":");
        if (colon === -1) {
            return;
        }
        var name = part.slice(0, colon).trim().toLowerCase();
        var value = part.slice(colon + 1).trim();
        var important = /!\s*important\s*$/i.test(value);
        if (important) {
            value = value.replace(/!\s*important\s*$/i, "").trim();
        }
        if (name !== "" && value !== "") {
            out.push({ name: name, value: value.toLowerCase() === value ? value : value, important: important });
        }
    });
    return out;
}

function _jStripComments(css) {
    return String(css).replace(/\/\*[\s\S]*?(\*\/|$)/g, " ");
}

// The rules of `css` that hold in `frame`'s viewport: [{list, decls}],
// descending into `@media` blocks whose query holds.
function _jRules(css, frame, out) {
    var s = _jStripComments(css);
    var i = 0;
    while (i < s.length) {
        var open = s.indexOf("{", i);
        var semi = s.indexOf(";", i);
        if (open === -1) {
            break;
        }
        var prelude = s.slice(i, open).trim();
        if (prelude.charAt(0) === "@" && semi !== -1 && semi < open) {
            i = semi + 1;
            continue;
        }
        var close = _jBlockEnd(s, open);
        var body = s.slice(open + 1, close);
        i = close + 1;
        if (prelude.charAt(0) === "@") {
            var media = /^@media\s*([\s\S]*)$/i.exec(prelude);
            if (media && _jMediaHolds(media[1], frame)) {
                _jRules(body, frame, out);
            }
            continue;
        }
        var list;
        try {
            list = _jParseSelectorList(prelude);
        } catch (e) {
            continue;
        }
        out.push({ list: list, decls: _jDeclarations(body) });
    }
    return out;
}

function _jBlockEnd(s, open) {
    var depth = 0;
    for (var i = open; i < s.length; ++i) {
        var c = s.charAt(i);
        if (c === "{") {
            ++depth;
        } else if (c === "}") {
            if (--depth === 0) {
                return i;
            }
        } else if (c === "\"" || c === "'") {
            var end = s.indexOf(c, i + 1);
            i = end === -1 ? s.length : end;
        }
    }
    return s.length;
}

// Media Queries 4 for a frame: a list holds when one of its queries does; a
// query that does not parse, or names a feature not known, is `not all`.
function _jMediaHolds(text, frame) {
    var queries = String(text).split(",");
    return queries.some(function(q) { return _jMediaQueryHolds(q.trim().toLowerCase(), frame); });
}

function _jMediaQueryHolds(q, frame) {
    if (q === "") {
        return false;
    }
    var m = /^(?:(not|only)\s+)?([a-z-]+)((?:\s+and\s+\([^()]*\))*)$/.exec(q);
    var negate = false;
    var type = "all";
    var rest;
    if (m) {
        negate = m[1] === "not";
        type = m[2];
        rest = m[3];
        if (type === "and" || type === "not" || type === "only") {
            return false;
        }
    } else {
        var bare = /^\(([^()]*)\)((?:\s+and\s+\([^()]*\))*)$/.exec(q);
        if (!bare) {
            return false;
        }
        rest = " and (" + bare[1] + ")" + bare[2];
    }
    var holds = type === "all" || type === "screen";
    var features = rest.match(/\(([^()]*)\)/g) || [];
    for (var i = 0; i < features.length; ++i) {
        var f = _jMediaFeature(features[i].slice(1, -1).trim(), frame);
        if (f === null) {
            return false;
        }
        holds = holds && f;
    }
    return negate ? !holds : holds;
}

function _jMediaLength(v) {
    var m = /^(-?[\d.]+)(px|em|rem)?$/.exec(v.trim());
    if (!m || (m[2] === undefined && Number(m[1]) !== 0)) {
        return null;
    }
    return Number(m[1]) * (m[2] === "em" || m[2] === "rem" ? 16 : 1);
}

// Whether feature `f` (`name` or `name: value`) holds, or null when it is not
// known or its value does not parse.
function _jMediaFeature(f, frame) {
    var colon = f.indexOf(":");
    var name = (colon === -1 ? f : f.slice(0, colon)).trim();
    var value = colon === -1 ? null : f.slice(colon + 1).trim();
    var range = /^(min|max)-(.*)$/.exec(name);
    var base = range ? range[2] : name;
    if (range && value === null) {
        return null;
    }
    var have;
    var want;
    switch (base) {
    case "width":
    case "height":
        _jSizeAsked = true;
        var size = frame ? _frameSize(frame) : [Number(window.innerWidth) || 0, Number(window.innerHeight) || 0];
        have = base === "width" ? size[0] : size[1];
        if (value === null) {
            return have > 0;
        }
        want = _jMediaLength(value);
        break;
    case "color":
    case "monochrome":
    case "color-index":
    case "grid":
        have = base === "color" ? 8 : 0;
        if (value === null) {
            return have > 0;
        }
        want = /^\d+$/.test(value) ? Number(value) : null;
        break;
    default:
        return null;
    }
    if (want === null) {
        return null;
    }
    if (!range) {
        return have === want;
    }
    return range[1] === "min" ? have >= want : have <= want;
}

function _jStyleSheetsText(doc) {
    return _jSheets(doc).map(function(sheet) { return sheet._rules.map(function(r) { return r._text; }).join("\n"); });
}

// CSSOM §6.1: a connected `<style>` of a CSS type has a style sheet; a sheet
// is made again from the element's text when that text changes, and until
// then keeps what `insertRule` and `deleteRule` do to its rules.
function _jIsStyleSheetOwner(n) {
    if (_isJNode(n) && (n._type !== 1 || n._local !== "style" || n._ns !== _HTML_NS)) {
        return false;
    }
    var t = n.getAttribute("type");
    return t === null || t === "" || /^text\/css$/i.test(t);
}

function _jSheets(doc) {
    var out = [];
    _jDescendants(doc, []).forEach(function(n) {
        if (_jIsStyleSheetOwner(n)) {
            out.push(_jSheetOf(n));
        }
    });
    return out;
}

function _jSheetOf(el) {
    var text = _jTextOf(el);
    if (!el._sheet || el._sheet._source !== text) {
        el._sheet = _jMakeSheet(el, text);
    }
    return el._sheet;
}

function _drawnSheetOf(raw) {
    var owner = wrap(raw);
    var text = owner.textContent;
    var m = _meta(raw);
    if (!m.sheet || m.sheet._source !== text) {
        m.sheet = _jMakeSheet(owner, text);
    }
    return m.sheet;
}

// The top-level rules of a sheet's text, each as the text it was written as:
// a block's prelude and block, or an at-rule's statement up to its `;`.
function _jSplitRules(css) {
    var s = _jStripComments(css);
    var out = [];
    var i = 0;
    while (i < s.length) {
        var open = s.indexOf("{", i);
        var semi = s.indexOf(";", i);
        var lead = s.slice(i).replace(/^\s+/, "");
        if (lead === "") {
            break;
        }
        if (lead.charAt(0) === "@" && semi !== -1 && (open === -1 || semi < open)) {
            out.push(s.slice(i, semi + 1).trim());
            i = semi + 1;
            continue;
        }
        if (open === -1) {
            out.push(null);
            break;
        }
        var close = _jBlockEnd(s, open);
        out.push(s.slice(i, close + 1).trim());
        i = close + 1;
    }
    return out.filter(function(r) { return r !== null; });
}

function _jRuleType(text) {
    var at = /^@([a-z-]+)/i.exec(text);
    if (!at) {
        return 1;
    }
    return { "charset": 2, "import": 3, "media": 4, "font-face": 5, "page": 6, "keyframes": 7, "namespace": 10, "supports": 12 }[at[1].toLowerCase()] || 0;
}

function _jMakeRule(sheet, text) {
    var open = text.indexOf("{");
    var prelude = open === -1 ? text : text.slice(0, open).trim();
    var body = open === -1 ? "" : text.slice(open + 1, _jBlockEnd(text, open));
    var rule = { _text: text, type: _jRuleType(text), parentStyleSheet: sheet, parentRule: null };
    Object.defineProperty(rule, "cssText", {
        enumerable: true,
        get: function() {
            if (rule.type !== 1) {
                return rule._text;
            }
            var decls = _jDeclarations(body).map(function(d) {
                return d.name + ": " + d.value + (d.important ? " !important" : "") + ";";
            });
            return prelude + " { " + (decls.length ? decls.join(" ") + " " : "") + "}";
        }
    });
    if (rule.type === 1) {
        rule.selectorText = prelude;
    }
    return rule;
}

function _jMakeSheet(owner, text) {
    var sheet = {
        _source: text,
        _rules: [],
        ownerNode: owner,
        ownerRule: null,
        parentStyleSheet: null,
        href: null,
        type: "text/css",
        title: owner.getAttribute("title"),
        disabled: false,
        insertRule: function(rule, index) {
            var at = index === undefined ? 0 : index >>> 0;
            if (at > sheet._rules.length) {
                throw _domError("IndexSizeError", "The index provided (" + at + ") is larger than the maximum index (" + sheet._rules.length + ").");
            }
            var parsed = _jSplitRules(String(rule));
            if (parsed.length !== 1 || (_jRuleType(parsed[0]) === 1 && parsed[0].indexOf("{") === -1)) {
                throw _domError("SyntaxError", "Failed to parse the rule '" + rule + "'.");
            }
            sheet._rules.splice(at, 0, _jMakeRule(sheet, parsed[0]));
            _jChanged(owner);
            return at;
        },
        deleteRule: function(index) {
            var at = index >>> 0;
            if (at >= sheet._rules.length) {
                throw _domError("IndexSizeError", "The index provided (" + at + ") is larger than the maximum index (" + (sheet._rules.length - 1) + ").");
            }
            sheet._rules.splice(at, 1);
            _jChanged(owner);
        }
    };
    sheet.media = { mediaText: owner.getAttribute("media") || "" };
    sheet.cssRules = _jLiveList(function() { return sheet._rules; });
    sheet.rules = sheet.cssRules;
    sheet._rules = _jSplitRules(text).map(function(r) { return _jMakeRule(sheet, r); });
    return sheet;
}

// Whether a media query read the viewport's size while rules were gathered.
var _jSizeAsked = false;

function _jCascade(el, frame) {
    var doc = el._doc;
    var cache = doc._cascadeCache;
    // Which `@media` blocks hold changes with the frame's size as well; the size
    // is the page's layout, which only a query on it waits for.
    var stale = !cache || cache.version !== doc._version
        || (cache.sized && (frame ? _frameSize(frame).join("x") : "") !== cache.viewport);
    if (stale) {
        var rules = [];
        _jSizeAsked = false;
        _jStyleSheetsText(doc).forEach(function(css) { _jRules(css, frame, rules); });
        var sized = _jSizeAsked;
        cache = doc._cascadeCache = { version: doc._version, sized: sized,
            viewport: sized && frame ? _frameSize(frame).join("x") : "", rules: rules };
    }
    var winners = {};
    function offer(name, value, important, weight) {
        var have = winners[name];
        var rank = (important ? 1e12 : 0) + weight;
        if (!have || rank >= have.rank) {
            winners[name] = { value: value, rank: rank };
        }
    }
    var order = 0;
    cache.rules.forEach(function(rule) {
        ++order;
        var best = -1;
        rule.list.forEach(function(chain) {
            if (_jMatchesChain(el, chain, chain.length - 1, null)) {
                best = Math.max(best, _jSpecificity(chain));
            }
        });
        if (best < 0) {
            return;
        }
        rule.decls.forEach(function(d) {
            var check = _J_VALUES[d.name];
            if (!_jCssWide(d.value) && check && check(d.value) === null) {
                return;
            }
            offer(d.name, d.value, d.important, best * 1e4 + order);
        });
    });
    var inline = el.getAttribute("style");
    if (inline !== null) {
        _jDeclarations(inline).forEach(function(d) {
            var check = _J_VALUES[d.name];
            if (!_jCssWide(d.value) && check && check(d.value) === null) {
                return;
            }
            offer(d.name, d.value, d.important, 1e11);
        });
    }
    return winners;
}

function _jComputedValue(el, name, frame) {
    if (!el || el._type !== 1) {
        return _J_INITIAL[name] === undefined ? "" : _J_INITIAL[name];
    }
    var won = _jCascade(el, frame)[name];
    var value = won ? won.value : (_J_INHERITED[name] ? "inherit" : "initial");
    if (value === "unset") {
        value = _J_INHERITED[name] ? "inherit" : "initial";
    }
    if (value === "inherit") {
        var parent = el._parent && el._parent._type === 1 ? el._parent : null;
        return parent ? _jComputedValue(parent, name, frame) : (_J_INITIAL[name] === undefined ? "" : _J_INITIAL[name]);
    }
    if (value === "initial") {
        return _J_INITIAL[name] === undefined ? "" : _J_INITIAL[name];
    }
    var check = _J_VALUES[name];
    return check ? check(value) : value;
}

function _jCamelToCss(prop) {
    if (prop === "cssFloat") {
        return "float";
    }
    return String(prop).replace(/[A-Z]/g, function(c) { return "-" + c.toLowerCase(); });
}

function _jComputedStyle(el, pseudo, frame) {
    if (!_isJNode(el) || el._type !== 1) {
        throw new TypeError("parameter 1 is not of type 'Element'");
    }
    var target = el;
    return new Proxy({}, {
        get: function(_, prop) {
            if (typeof prop !== "string") {
                return undefined;
            }
            if (prop === "getPropertyValue") {
                return function(name) { return _jComputedValue(target, String(name).toLowerCase(), frame); };
            }
            if (prop === "length") {
                return 0;
            }
            if (prop === "cssText") {
                return "";
            }
            return _jComputedValue(target, _jCamelToCss(prop), frame);
        }
    });
}
