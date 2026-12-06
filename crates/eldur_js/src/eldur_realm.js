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
var asyncRun = _host("asyncRun");
var atob = _host("atob");
var blur = _host("blur");
var btoa = _host("btoa");
var cancelAnimationFrame = _host("cancelAnimationFrame");
var classList = _host("classList");
var clearInterval = _host("clearInterval");
var clearTimeout = _host("clearTimeout");
var confirm = _host("confirm");
var connected = _host("connected");
var consoleTable = _host("consoleTable");
var customElements = _host("customElements");
var CustomEvent = _host("CustomEvent");
var dataset = _host("dataset");
var declareWindowNames = _host("declareWindowNames");
var deleteOnload = _host("deleteOnload");
var dispatchEvent = _host("dispatchEvent");
var document = _host("document");
var DOMException = _host("DOMException");
var dynamicImport = _host("dynamicImport");
var event = _host("event");
var Event = _host("Event");
var EventTarget = _host("EventTarget");
var fetch = _host("fetch");
var fire = _host("fire");
var fireListeners = _host("fireListeners");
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
var getOnload = _host("getOnload");
var getStyle = _host("getStyle");
var getText = _host("getText");
var getTitle = _host("getTitle");
var handlerSource = _host("handlerSource");
var hasAttribute = _host("hasAttribute");
var hiddenAttribute = _host("hiddenAttribute");
var history = _host("history");
var HTMLElement = _host("HTMLElement");
var importEager = _host("importEager");
var importModule = _host("importModule");
var inlineNode = _host("inlineNode");
var InputEvent = _host("InputEvent");
var IntersectionObserver = _host("IntersectionObserver");
var KeyboardEvent = _host("KeyboardEvent");
var listen = _host("listen");
var listenBound = _host("listenBound");
var localStorage = _host("localStorage");
var location = _host("location");
var matchMedia = _host("matchMedia");
var MouseEvent = _host("MouseEvent");
var MutationObserver = _host("MutationObserver");
var navigateFrames = _host("navigateFrames");
var navigator = _host("navigator");
var Node = _host("Node");
var NodeFilter = _host("NodeFilter");
var objectRest = _host("objectRest");
var onloadRef = _host("onloadRef");
var Option = _host("Option");
var performance = _host("performance");
var PointerEvent = _host("PointerEvent");
var Promise = _host("Promise");
var prompt = _host("prompt");
var queueListener = _host("queueListener");
var queueMicrotask = _host("queueMicrotask");
var Range = _host("Range");
var removeAttribute = _host("removeAttribute");
var reportError = _host("reportError");
var requestAnimationFrame = _host("requestAnimationFrame");
var ResizeObserver = _host("ResizeObserver");
var scroll = _host("scroll");
var scrollBy = _host("scrollBy");
var scrollTo = _host("scrollTo");
var sessionStorage = _host("sessionStorage");
var setAttribute = _host("setAttribute");
var setClassName = _host("setClassName");
var setInnerHTML = _host("setInnerHTML");
var setInterval = _host("setInterval");
var setOn = _host("setOn");
var setOnBound = _host("setOnBound");
var setOnload = _host("setOnload");
var setStyle = _host("setStyle");
var setText = _host("setText");
var setTimeout = _host("setTimeout");
var setTitle = _host("setTitle");
var sort = _host("sort");
var staticCollection = _host("staticCollection");
var staticNodeList = _host("staticNodeList");
var structuredClone = _host("structuredClone");
var SVGLength = _host("SVGLength");
var toggleAttribute = _host("toggleAttribute");
var unlisten = _host("unlisten");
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
