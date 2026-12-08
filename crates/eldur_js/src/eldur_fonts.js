.pragma library

// Which font a CSS family stack reaches, and the line it gets, at run time
// (docs/spec/layout.md §1.3). Generated pages and the runtime share this
// module, so one font has one set of numbers, and the converter reads the same
// table for the estimates it lays out with; it never looks at the machine's
// fonts, so converting gives the same output on every machine.

// The JSON between the markers is parsed by the converter too.
var TABLE = /*TABLE*/{
"families": {
  "helvetica": ["Liberation Sans", "Arimo", "Helvetica", "Arial"],
  "arial": ["Liberation Sans", "Arimo", "Arial", "Helvetica"],
  "-apple-system": ["Liberation Sans", "Arimo", "Noto Sans", "DejaVu Sans"],
  "blinkmacsystemfont": ["Liberation Sans", "Arimo", "Noto Sans", "DejaVu Sans"],
  "system-ui": ["Liberation Sans", "Arimo", "Noto Sans", "DejaVu Sans"],
  "sans-serif": ["Liberation Sans", "Arimo", "Noto Sans", "DejaVu Sans"],
  "times": ["Liberation Serif", "Tinos", "Times", "Times New Roman"],
  "times new roman": ["Liberation Serif", "Tinos", "Times New Roman", "Times"],
  "serif": ["Liberation Serif", "Tinos", "Noto Serif", "DejaVu Serif"],
  "cursive": ["Liberation Serif", "Tinos", "Noto Serif", "DejaVu Serif"],
  "fantasy": ["Liberation Serif", "Tinos", "Noto Serif", "DejaVu Serif"],
  "math": ["Liberation Serif", "Tinos", "Noto Serif", "DejaVu Serif"],
  "fangsong": ["Liberation Serif", "Tinos", "Noto Serif", "DejaVu Serif"],
  "emoji": ["Liberation Serif", "Tinos", "Noto Serif", "DejaVu Serif"],
  "courier": ["Liberation Mono", "Cousine", "Courier", "Courier New"],
  "courier new": ["Liberation Mono", "Cousine", "Courier New", "Courier"],
  "monospace": ["JetBrainsMono Nerd Font", "Liberation Mono", "Cousine", "Noto Sans Mono", "DejaVu Sans Mono"]
},
"default": ["Liberation Serif", "Tinos", "Noto Serif", "DejaVu Serif"],
"covered": [[0, 591], [880, 1279], [8192, 8303], [8352, 8399]],
"faces": {
  "liberation sans": {"x": 0.5283125, "regular": [0.905273, 0.211914, 0.032715]},
  "liberation serif": {"x": 0.459, "regular": [0.891113, 0.216309, 0.042480]},
  "liberation mono": {"x": 0.5283125, "regular": [0.832520, 0.300293, 0]},
  "nimbus sans": {"x": 0.516, "xs": [0.516, 0.526, 0.516, 0.526], "regular": [0.729, 0.271, 0.2], "italic": [0.9, 0.25, 0.2], "bolditalic": [0.9, 0.25, 0.2]},
  "nimbus roman": {"x": 0.45, "xs": [0.45, 0.459, 0.43, 0.449], "regular": [0.683, 0.317, 0.2], "bold": [0.676, 0.324, 0.2], "bolditalic": [0.699, 0.301, 0.2]},
  "nimbus mono ps": {"x": 0.417, "xs": [0.417, 0.422, 0.417, 0.422], "regular": [0.603, 0.397, 0.2]},
  "nimbus sans narrow": {"x": 0.524, "xs": [0.524, 0.532, 0.524, 0.532], "regular": [0.718, 0.282, 0.2]},
  "noto sans": {"x": 0.536, "xs": [0.536, 0.546, 0.536, 0.546], "regular": [1.069, 0.293, 0]},
  "noto serif": {"x": 0.536, "regular": [1.069, 0.293, 0]},
  "noto sans mono": {"x": 0.536, "xs": [0.536, 0.546, 0.536, 0.546], "regular": [1.069, 0.293, 0]},
  "jetbrainsmono nerd font": {"x": 0.55, "regular": [1.02, 0.3, 0]}
}
}/*TABLE*/;

var _installed = null;

// `table[key]` when it is the table's own: a family is any name, and one an
// Object has as a member (`constructor`) is none of the table's.
function _own(table, key) {
    return Object.prototype.hasOwnProperty.call(table, key) ? table[key] : undefined;
}

function _isInstalled(name) {
    if (_installed === null) {
        _installed = Object.create(null);
        var all = Qt.fontFamilies();
        for (var i = 0; i < all.length; ++i) {
            // fontconfig's foundry: "Nimbus Sans [UKWN]".
            _installed[all[i].replace(/ \[[^\]]*\]$/, "").toLowerCase()] = all[i].replace(/ \[[^\]]*\]$/, "");
        }
    }
    return _installed[name.toLowerCase()];
}

function _firstInstalled(candidates) {
    for (var i = 0; i < candidates.length; ++i) {
        var found = _isInstalled(candidates[i]);
        if (found !== undefined) {
            return found;
        }
    }
    return null;
}

// Keyed by any stack or family a page writes: no prototype, so none of them
// is taken for an Object's member.
var _families = Object.create(null);

// The page's `@font-face` rules: each family's FontLoaders, one per source,
// with its place in the rules' `src` lists, in that order.
var _webFaces = Object.create(null);
var _faceNotice = null;

// What every binding that resolves a stack reads, so that it runs again when
// a face is registered: Qt and Ljós complete the loaders after the first
// bindings, and a face comes before an installed font of its name.
function _faceGeneration() {
    if (_faceNotice === null) {
        _faceNotice = Qt.createQmlObject("import QtQuick; QtObject { property int generation: 0 }", Qt.application, "eldur_fonts");
    }
    return _faceNotice.generation;
}

// Registers `loader` (a FontLoader) as a source of the CSS family `name`, the
// `order`th of the page's sources: Qt completes the loaders in no set order,
// and the first in the list that loads is the one used. One with no `order`
// comes after those registered.
function addFace(name, loader, order) {
    var key = String(name).toLowerCase();
    var place = typeof order === "number" ? order : Infinity;
    var entries = _webFaces[key];
    if (entries === undefined) {
        entries = _webFaces[key] = [];
    }
    var at = entries.length;
    while (at > 0 && entries[at - 1].order > place) {
        --at;
    }
    entries.splice(at, 0, { loader: loader, order: place });
    _families = Object.create(null);
    _faceGeneration();
    // What resolved a stack once, as `EldurLines` does its runs', hears of the
    // load too (`watchFaces`).
    loader.statusChanged.connect(_faceNotice, _faceChanged);
    loader.nameChanged.connect(_faceNotice, _faceChanged);
    _faceChanged();
}

function _faceChanged() {
    _faceNotice.generation += 1;
}

// Calls `handler` whenever a face is registered or one of its sources loads or
// fails, for as long as `owner` lives.
function watchFaces(owner, handler) {
    _faceGeneration();
    _faceNotice.generationChanged.connect(owner, handler);
}

// Whether `stack` names a face the page declares.
function namesFace(stack) {
    return _names(String(stack || "")).some(function(n) {
        return _webFaces[n.toLowerCase()] !== undefined;
    });
}

function _names(stack) {
    return stack.split(",").map(function(n) { return n.trim().replace(/^["']|["']$/g, ""); })
        .filter(function(n) { return n !== ""; });
}

// The family a loaded source of a page's face gives Qt; `undefined` for a name
// no `@font-face` declares, `null` while none of its sources has loaded, which
// leaves the name to the next one of the list, as CSS does with a face it
// could not load. Reading the loaders' status and name makes the binding that
// asked run again once one loads.
function _webFace(name) {
    var entries = _webFaces[name.toLowerCase()];
    if (entries === undefined) {
        return undefined;
    }
    for (var i = 0; i < entries.length; ++i) {
        var loader = entries[i].loader;
        if (loader.status === 1 && loader.name !== "") {
            return loader.name;
        }
    }
    return null;
}

// The family a source of a page's face loaded as, by that name: what a stack
// resolved to resolves to itself, as an installed family does, though Qt
// added it after the installed ones were listed. `undefined` for any other.
function _loadedFace(name) {
    var low = name.toLowerCase();
    for (var key in _webFaces) {
        var entries = _webFaces[key];
        for (var i = 0; i < entries.length; ++i) {
            var loader = entries[i].loader;
            if (loader.status === 1 && loader.name !== "" && loader.name.toLowerCase() === low) {
                return loader.name;
            }
        }
    }
    return undefined;
}

// The family to give Qt for a CSS stack: the first name the machine can show,
// as Chromium skips a font it does not have. A face the page declares comes
// before an installed font of the same name, as in CSS. QML's `font` holds one
// family, so the walk is done here. If nothing is there Qt's own fallback has
// the first name.
function family(stack) {
    _faceGeneration();
    var key = String(stack || "");
    var known = _families[key];
    if (known !== undefined) {
        return known;
    }
    var names = _names(key);
    var found = null;
    // A stack that names a page face changes as its loaders do.
    var live = false;
    for (var i = 0; i < names.length && found === null; ++i) {
        var web = _webFace(names[i]);
        if (web === undefined) {
            web = _loadedFace(names[i]);
        }
        if (web !== undefined) {
            live = true;
            found = web;
            continue;
        }
        var candidates = _own(TABLE.families, names[i].toLowerCase());
        if (candidates !== undefined) {
            found = _firstInstalled(candidates);
        } else {
            found = _isInstalled(names[i]) || null;
        }
    }
    if (found === null) {
        found = _firstInstalled(TABLE["default"]);
    }
    if (found === null) {
        found = names.length > 0 ? names[0] : "serif";
    }
    if (!live) {
        _families[key] = found;
    }
    return found;
}

var _measured = {};

// Qt's own metrics of what it loaded: one object per font, kept for the page's life.
function _qtFont(name, pixels, weight, italic) {
    var key = name + "|" + pixels + "|" + weight + "|" + italic;
    var metrics = _measured[key];
    if (metrics === undefined) {
        metrics = Qt.createQmlObject("import QtQuick; FontMetrics {}", Qt.application, "eldur_fonts");
        metrics.font = Qt.font({ family: name, pixelSize: pixels, weight: weight, italic: italic });
        _measured[key] = metrics;
    }
    return metrics;
}

// A face's hhea ascent, descent and line gap in em, which is what Chromium lays
// out with and Qt does not expose: `null` for a face nobody measured.
function _face(name, bold, italic) {
    var face = _own(TABLE.faces, name.toLowerCase());
    if (face === undefined) {
        return null;
    }
    var style = bold ? (italic ? "bolditalic" : "bold") : (italic ? "italic" : "regular");
    return face[style] || face.regular;
}

// The size Chromium uses is fractional and Qt's is whole; the fractional one is
// passed along, and stands for as long as the font still has that whole size.
function _cssSize(pixels, size) {
    return size !== undefined && Math.max(1, Math.round(size)) === pixels ? size : pixels;
}

var _strayPattern = null;

// The characters of `text` a listed face may not have, once each: those every
// one of them covers (the table's `covered`) are not looked at.
function _strays(text) {
    if (_strayPattern === null) {
        var hex = function(n) { return "\\u{" + n.toString(16) + "}"; };
        _strayPattern = new RegExp("[^" + TABLE.covered.map(function(r) { return hex(r[0]) + "-" + hex(r[1]); }).join("")
            + "]", "gu");
    }
    var found = String(text || "").match(_strayPattern);
    if (found === null) {
        return "";
    }
    var out = [];
    found.forEach(function(ch) {
        if (out.indexOf(ch) === -1) {
            out.push(ch);
        }
    });
    return out.sort().join("");
}

var _fallbacks = {};
var _probe = null;

// The ascent and descent Qt lays `strays` out with in this font, when a face it
// falls back on for them reaches further than the font's own: `null` when none
// does. QML cannot ask a face whether it has a glyph, but the logical box of
// laid-out text reaches as far as the faces drawn in it.
function _fallback(name, pixels, weight, italic, strays) {
    var key = name + "|" + pixels + "|" + weight + "|" + italic + "|" + strays;
    var known = _fallbacks[key];
    if (known !== undefined) {
        return known;
    }
    if (_probe === null) {
        _probe = Qt.createQmlObject("import QtQuick; TextMetrics {}", Qt.application, "eldur_fonts");
    }
    _probe.font = Qt.font({ family: name, pixelSize: pixels, weight: weight, italic: italic });
    _probe.text = strays;
    var box = _probe.boundingRect;
    var qt = _qtFont(name, pixels, weight, italic);
    var found = { ascent: -box.y > qt.ascent + 1 / 128 ? -box.y : null,
                  descent: box.y + box.height > qt.descent + 1 / 128 ? box.y + box.height : null };
    known = found.ascent === null && found.descent === null ? null : found;
    _fallbacks[key] = known;
    return known;
}

// Chromium rounds ascent, descent and gap each, at the fractional size.
function _extents(name, pixels, weight, italic, size) {
    var bold = weight >= 600;
    var face = _face(name, bold, italic);
    var css = _cssSize(pixels, size);
    if (face !== null) {
        return { ascent: Math.round(face[0] * css), descent: Math.round(face[1] * css), gap: Math.round(face[2] * css) };
    }
    var qt = _qtFont(name, pixels, weight, italic);
    var scale = css / pixels;
    return { ascent: Math.round(qt.ascent * scale), descent: Math.round(qt.descent * scale), gap: Math.round(qt.leading * scale) };
}

// The faces `text` is drawn in, rounded: the font's own, and one it falls back
// on that reaches further, which counts as a face not in the table does, with
// Qt's metrics and no gap. `qtAscent` is where Qt puts the baseline of a line
// of them.
function _faces(name, pixels, weight, italic, size, text) {
    var own = _extents(name, pixels, weight, italic, size);
    var out = { list: [own], qtAscent: _qtFont(name, pixels, weight, italic).ascent };
    var strays = text ? _strays(text) : "";
    var other = strays !== "" ? _fallback(name, pixels, weight, italic, strays) : null;
    if (other !== null) {
        var scale = _cssSize(pixels, size) / pixels;
        out.list.push({ ascent: other.ascent === null ? 0 : Math.round(other.ascent * scale),
                        descent: other.descent === null ? 0 : Math.round(other.descent * scale), gap: 0 });
        if (other.ascent !== null) {
            out.qtAscent = other.ascent;
        }
    }
    return out;
}

// Where a line of `faces` has its baseline below its top, and how far it
// reaches below that: each face is centred in the line on its own (half-
// leading), and the line reaches as far as the furthest. `line` 0 is `normal`.
function _reach(faces, line) {
    var above = 0, below = 0;
    faces.list.forEach(function(e) {
        // In Chromium's 1/64 px units, so that 19.2 - 17 is not just under 2.2.
        var leading = line > 0 ? Math.round(line * 64) / 64 - e.ascent - e.descent : e.gap;
        var up = e.ascent + Math.floor(leading / 2 + 1e-4);
        above = Math.max(above, up);
        below = Math.max(below, e.ascent + e.descent + leading - up);
    });
    return { above: above, below: below };
}

// A resolved `font`'s rounded ascent, descent and gap.
function extents(font, size) {
    return _extents(font.family, font.pixelSize, font.weight, font.italic, size);
}

// `line-height: normal` of a resolved `font`, and of the faces `text`
// (optional) falls back on.
function normalLine(font, size, text) {
    var r = _reach(_faces(font.family, font.pixelSize, font.weight, font.italic, size, text), 0);
    return r.above + r.below;
}

// What moves a fixed-height Qt line's glyphs to Chromium's baseline: Qt's baseline
// is the tallest rounded ascent below the line's top. `line` 0 is `normal`.
function shift(stack, size, weight, italic, line, text) {
    var name = family(stack);
    var faces = _faces(name, Math.max(1, Math.round(size)), weight, italic, size, text);
    return _reach(faces, line).above - Math.round(faces.qtAscent);
}

// Qt gives a fixed-height text's last line the font's own height when that is
// taller (its own face's, whatever else the line falls back on); CSS keeps every
// line box `line` tall. Whole, as Qt rounds a `Text`'s height up and the column
// carries that (layout.md §1.1).
function slack(font, line) {
    return Math.min(0, Math.ceil(line) - Math.ceil(_qtFont(font.family, font.pixelSize, font.weight, font.italic).height));
}

// Chromium's boxes are in 1/64 px, and what it works out is cut down to them.
function _unit(px) {
    return Math.floor(px * 64 + 1e-3) / 64;
}

// Bold and slanted faces of some families have another x-height, which `middle`
// sits on.
function _xHeightOf(face, box) {
    if (!face) {
        return 0.5;
    }
    return face.xs ? face.xs[((box.weight || 400) >= 600 ? 1 : 0) + (box.italic ? 2 : 0)] : face.x;
}

// What one `ex` or `ch` is in pixels for `box`'s font: its x-height, and the
// advance of "0" (CSS Values 4 §6.1.1).
function fontUnit(unit, box) {
    var name = family(box.family);
    var size = box.size;
    if (unit === "ex") {
        return _xHeightOf(_own(TABLE.faces, name.toLowerCase()), box) * size;
    }
    var pixels = Math.max(1, Math.round(size));
    return _qtFont(name, pixels, box.weight || 400, !!box.italic).advanceWidth("0") * size / pixels;
}

// One inline box on its own baseline (layout.md §1.3). `box` has the CSS size and
// stack; `line` absent is `normal`. Above and below take the half-leading, floored.
function inlineBox(box) {
    var name = family(box.family);
    var size = box.size;
    var e = _extents(name, Math.max(1, Math.round(size)), box.weight || 400, !!box.italic, size);
    var line = box.line > 0 ? _unit(box.line) : e.ascent + e.descent + e.gap;
    var above = e.ascent + Math.floor((line - e.ascent - e.descent) / 2 + 1e-4);
    var face = _own(TABLE.faces, name.toLowerCase());
    return { size: size, ascent: e.ascent, descent: e.descent, above: above, below: line - above,
             xHeight: _xHeightOf(face, box) * size };
}

// How far below its parent's baseline `vertical-align` puts a box. Top and bottom
// are not here: they align against the finished line.
function _alignShift(level, own, parent) {
    switch (level.align) {
    case "sub": return _unit(parent.size / 5 + 1);
    case "super": return -_unit(parent.size / 3 + 1);
    case "middle": return Math.floor(-parent.xHeight / 2 * 64) / 64 + (own.above - own.below) / 2;
    case "text-top": return own.above - parent.ascent;
    case "text-bottom": return parent.descent - own.below;
    }
    if (level.percent) {
        return -_unit((own.above + own.below) * level.percent / 100);
    }
    return level.shift ? -_unit(level.shift) : 0;
}

// Where a run's boxes reach about the baseline it hangs from, in order from the
// block's strut: `boxes` extend the line (or their `group`, for one aligned against
// the line), and `shift` is how far below that baseline the run's own text is.
function placeRun(levels, strut) {
    var parent = strut;
    var shift = 0;
    var group = null;
    var boxes = [];
    for (var i = 0; i < levels.length; ++i) {
        var own = inlineBox(levels[i]);
        if (levels[i].align === "top" || levels[i].align === "bottom") {
            group = { align: levels[i].align, id: levels[i].group, above: 0, below: 0 };
            shift = 0;
        } else {
            shift += _alignShift(levels[i], own, parent);
        }
        boxes.push({ above: own.above - shift, below: own.below + shift, group: group });
        parent = own;
    }
    return { boxes: boxes, shift: shift, group: group, box: parent };
}

// Whether the runtime's settle stopped part way, to go on in a later dispatch.
// Lines laid out then would be placed from styles half applied, which the rest
// of the settle need not tell them about; its end lays them out
// (`settleLines`), so their own delayed layout waits for it. The one module
// both the runtime and the generated components import holds it.
var _settleOpen = false;

function settleOpen(open) {
    if (open !== undefined) {
        _settleOpen = open;
    }
    return _settleOpen;
}
