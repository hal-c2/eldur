// Written by Eldur beside Main.qml: the lines of a block whose inline content
// holds boxes (docs/spec/layout.md). QtQuick's Text has no inline objects, so
// each run of text between boxes stays one Text, shaped whole, and this places
// its lines and the boxes on line boxes as CSS 2.2 §10.8 does. Children are the
// line's content in order; a script may add, remove or change them.
import QtQuick
import QtQuick.Layouts
import "eldur_fonts.js" as EldurFonts

Item {
    id: lines

    property font font
    // What a text node a script adds is painted in.
    property color color: "black"
    // Pixels; 0 is `line-height: normal`.
    property real lineHeight: 0
    property bool noWrap: false
    property bool preserveSpace: false
    property int textAlign: Text.AlignLeft
    // Lets the runtime take this for a layout of the block's children.
    property real spacing: 0
    property real firstBaseline: 0
    property real lastBaseline: 0
    // Whether a line box is left to give `lastBaseline`: with only
    // block-level boxes in it, an inline-block has none and sits on its
    // bottom margin edge (CSS 2.2 §10.8.1).
    property bool hasLines: false
    // Floats beside the lines, in this item's terms: `left`, `from`, `to`, `top`,
    // `bottom`. A line that passes them is shortened by them (CSS 2.2 §9.5).
    property var exclusion: null
    // Where the box of an inline element this is lies: its font's, on the first line.
    readonly property var fontExtents: EldurFonts.extents(font, cssSize > 0 ? cssSize : undefined)
    readonly property real fontTop: firstBaseline - fontExtents.ascent
    readonly property real fontHeight: fontExtents.ascent + fontExtents.descent

    property var _runs: new Map()
    property var _levels: new Map()
    property var _boxes: new Map()
    // Each watched item, and for a text with no `eldurFont` of its own the
    // stack its family was resolved from and what that gave (`_fontOf`).
    property var _watched: new Map()
    // The fractional CSS size, where the font's own is rounded to a whole one.
    property real cssSize: 0
    property var _ownLeading: new Map()
    // Boxes a script made block-level, which the converter wrote as boxes on
    // the lines: each takes a line of its own (CSS 2.2 §9.2.1.1).
    property var _blockLevel: new Set()
    // Those of them that are a formatting context's root (`flow-root`,
    // `flex`, `grid`, `table`): no margin collapses through one, however
    // empty it is (CSS 2.2 §8.3.1).
    property var _contextRoots: new Set()
    // Lines inside these, on a line, with whether they wrap of their own
    // (`white-space`): on a line they are kept to one, and that is theirs
    // again once they are block-level, or gone.
    property var _ownWrap: new Map()
    // The lines and block-level boxes the running layout has built so far,
    // each with its `top` once it is complete, and where the last of them
    // ends: `top`, and the margins `open` the next entry may collapse with
    // (`_adjoin`).
    property var _flow: ({ built: [], top: 0, open: null, strut: null, step: 0 })
    property bool _running: false
    property bool _scheduled: false
    property bool _laidOut: false

    FontMetrics {
        id: metrics
        font: lines.font
    }

    FontMetrics {
        id: runMetrics
    }

    // Not a child: nothing on the lines.
    property Text inkProbe: Text {
        visible: false
        textFormat: Text.PlainText
    }

    function schedule() {
        if (_running || _scheduled) {
            return;
        }
        _scheduled = true;
        Qt.callLater(_scheduledLayout);
    }

    function _scheduledLayout() {
        // The page may have gone by the time a delayed call comes.
        if (typeof lines.layout !== "function") {
            return;
        }
        // The runtime's settle lays these lines out when it ends, as the
        // styles it has yet to apply have them.
        if (EldurFonts.settleOpen()) {
            Qt.callLater(_scheduledLayout);
            return;
        }
        _scheduled = false;
        layout();
    }

    // A script reading a position wants this frame's lines.
    function settleLines() {
        if (_scheduled || !_laidOut) {
            layout();
            _scheduled = false;
        }
    }

    // A run keeps its font's natural height to be placed, so what its own
    // `line-height` asks of the line is told here. Null is `normal`.
    function setRunLineHeight(item, pixels) {
        // Its text may not have changed, and nothing else would lay the line out.
        if (_ownLeading.get(item) !== (pixels === null ? undefined : pixels)) {
            schedule();
        }
        if (pixels === null) {
            _ownLeading.delete(item);
        } else {
            _ownLeading.set(item, pixels);
        }
    }

    // Whether a point in a run's own coordinates is on one of its lines: its box
    // is their bounding box, and a press beside a short line is not on it.
    function runCovers(item, x, y) {
        const run = _runs.get(item);
        if (!run || !run.place) {
            return true;
        }
        return run.place.some(function(p) {
            return x >= p.x && x < p.x + p.width && y >= p.y && y < p.y + p.height;
        });
    }

    // What a script's changes make of a run's boxes; see `_runLevels`.
    function setRunLevels(item, levels) {
        _levels.set(item, levels);
        schedule();
    }

    // What the runtime makes of a run's inline boxes when it lays the runs out
    // again: the room they take at the run's ends, in place of the converter's
    // `eldurMarginLeft`/`eldurMarginRight`, and the `EldurInlineBox`es that
    // paint them on the run's lines.
    // `root` says a block-level box is a formatting context's root.
    function setBlockLevel(item, on, root) {
        const isRoot = on && root === true;
        if (on === _blockLevel.has(item) && isRoot === _contextRoots.has(item)) {
            return;
        }
        if (on) {
            _blockLevel.add(item);
        } else {
            _blockLevel.delete(item);
        }
        if (isRoot) {
            _contextRoots.add(item);
        } else {
            _contextRoots.delete(item);
        }
        schedule();
    }

    // A block-level box's vertical margins, apart from its height. A box a
    // margin put in an item of its own (`eldurPlacesBox`) has them in that
    // item's height, above and below the box it holds: `inset` is how far
    // down the item the box starts, and `start` how far across, `breadth`
    // being the box's own width.
    function _blockEdges(item) {
        const margin = item.Layout;
        const edges = { top: margin.topMargin, bottom: margin.bottomMargin, inset: 0, height: item.height,
                        start: 0, breadth: item.width };
        if (item.eldurPlacesBox === true) {
            const box = Array.from(item.children).find(k => !_layerPart(k));
            if (box) {
                edges.inset = box.y;
                edges.top += box.y;
                edges.bottom += item.height - box.y - box.height;
                edges.height = box.height;
                edges.start = box.x;
                edges.breadth = box.width;
            }
        }
        return edges;
    }

    // Replaced content made block-level is a box no float may overlap
    // (CSS 2.2 §9.5). As Chromium places it, it stays beside the float
    // when its border box fits there, a margin on the float's side lying
    // under the float, and otherwise goes down past the float at its own
    // margin. A box with no height at the float's top is beside it.
    function _besideFloat(entry, edges) {
        const ex = exclusion;
        if (!ex || !_replaced(entry.block)) {
            return;
        }
        const top = entry.top;
        const height = edges.height;
        if (top >= ex.bottom || (height > 0 ? top + height <= ex.top : top < ex.top)) {
            return;
        }
        const own = entry.x + edges.start;
        const left = ex.left ? Math.max(own, ex.to) : own;
        const end = ex.left ? width : ex.from;
        if (left + edges.breadth <= end) {
            entry.x = left - edges.start;
        } else {
            entry.top = ex.bottom;
        }
    }

    // Adjoining margins are one: the largest positive one less the most
    // negative one's size (CSS 2.2 §8.3.1). Each is kept, not their sum so
    // far: a margin that comes next may be larger than all but one of them.
    // A null group is no margin.
    function _adjoin(group, margin) {
        return { most: Math.max(group ? group.most : 0, margin),
                 least: Math.min(group ? group.least : 0, margin) };
    }

    function _gap(group) {
        return group === null ? 0 : group.most + group.least;
    }

    // Replaced content, which has a size of its own however empty it is:
    // its margins do not collapse through it (CSS 2.2 §8.3.1).
    readonly property var _replacedTags: ["audio", "canvas", "embed", "iframe", "img", "input",
                                          "object", "select", "textarea", "video"]

    // Whether margins collapse through a block-level box: one with no
    // height, no line box and nothing in flow with a height, that is not
    // replaced content or a formatting context's root (CSS 2.2 §8.3.1).
    function _collapsesThrough(item, edges) {
        if (edges.height !== 0 || _contextRoots.has(item) || _replaced(item)) {
            return false;
        }
        const box = item.eldurPlacesBox === true
            ? Array.from(item.children).find(k => !_layerPart(k)) || item : item;
        return !_holdsContent(box);
    }

    // Text drawn on a line, lines, or a box with a height, in `item` or what
    // it holds in flow: text that is only collapsible spaces makes no line.
    function _holdsContent(item) {
        if (_isText(item)) {
            return item.visible && /[^ \t\n\r\f]/.test(_plain(item));
        }
        if (typeof item.firstBaseline === "number" && item.hasLines === true) {
            return true;
        }
        for (const kid of Array.from(item.children)) {
            // A box taken out of flow has a slot where it would be.
            if (!kid.visible || _layerPart(kid) || kid.eldurSlot !== undefined) {
                continue;
            }
            if (kid.height > 0 || _replaced(kid) || _holdsContent(kid)) {
                return true;
            }
        }
        return false;
    }

    function _replaced(item) {
        const box = item.eldurPlacesBox === true
            ? Array.from(item.children).find(k => !_layerPart(k)) || item : item;
        return _replacedTags.indexOf(box.eldurTag) !== -1 || box instanceof Image
            || box.eldurPlayer !== undefined;
    }

    function setRunBox(item, left, right, paints) {
        _boxes.set(item, { left: left, right: right, paints: paints });
        schedule();
    }

    // The block's own box on each line.
    function lineStrut() {
        return EldurFonts.inlineBox({ size: cssSize > 0 ? cssSize : lines.font.pixelSize,
                                      family: lines.font.family, weight: lines.font.weight,
                                      italic: lines.font.italic, line: lineHeight });
    }

    // Where a run's lines are, in its own coordinates.
    function runLines(item) {
        const run = _runs.get(item);
        return run && run.place ? run.place : [];
    }

    function _isText(item) {
        return item.lineLaidOut !== undefined && typeof item.text === "string";
    }

    // Qt draws an item's layer by an item it puts beside it, in the same parent:
    // a ShaderEffectSource, or the effect that takes the layer in. That item
    // follows the one it draws, so it is no box on the line (the runtime's
    // `_layerPart`).
    function _layerPart(item) {
        return item.sourceItem !== undefined || item.fragmentShader !== undefined
            || item.blurMax !== undefined;
    }

    function _watch(item) {
        if (_watched.has(item)) {
            return;
        }
        _watched.set(item, null);
        // Connected through `lines` so the signals drop with it: a created box
        // regroups its lines, and the items outlive the lines they were in.
        item.visibleChanged.connect(lines, schedule);
        item.implicitWidthChanged.connect(lines, schedule);
        item.implicitHeightChanged.connect(lines, schedule);
        if (_isText(item)) {
            _resolveFamily(item);
            item.textChanged.connect(lines, schedule);
            item.lineLaidOut.connect(lines, function(line) { _placeLine(item, line); });
            // A `Text` lays out when its implicit size is first asked for: not in a
            // binding that asks, which would take in what the handler reads.
            void item.implicitHeight;
        } else {
            item.widthChanged.connect(lines, schedule);
            item.heightChanged.connect(lines, schedule);
        }
    }

    // The stack a text's family was resolved from and what that gave: kept on
    // the run (`EldurRun.eldurFont`), which outlives the lines it was in and
    // which the runtime tells when a script gives it a family; here for any
    // other text.
    function _fontOf(item) {
        return item.eldurFont !== undefined ? item.eldurFont : _watched.get(item);
    }

    function _keepFont(item, font) {
        if (item.eldurFont !== undefined) {
            item.eldurFont = font;
        } else {
            _watched.set(item, font);
        }
    }

    // The converter leaves a run's stack for here, resolved once, and again
    // when a face the page declares loads (`_facesChanged`). A run that comes
    // with its stack was resolved by lines it was in before: a face may have
    // loaded since. A family already resolved is not written again, so that
    // one bound to a class a script sets stays bound.
    function _resolveFamily(item) {
        const font = _fontOf(item);
        if (font) {
            _refamily(item, font);
            return;
        }
        const stack = item.font.family;
        const family = EldurFonts.family(stack);
        if (family !== stack) {
            item.font.family = family;
        }
        _keepFont(item, { stack: stack, family: item.font.family });
    }

    // Resolves `font`'s stack again for `item`; whether its family moved.
    function _refamily(item, font) {
        // Given another family since, by a binding or a script: not this one's.
        if (item.font.family !== font.family) {
            return false;
        }
        const family = EldurFonts.family(font.stack);
        if (family === font.family) {
            return false;
        }
        item.font.family = family;
        _keepFont(item, { stack: font.stack, family: item.font.family });
        return true;
    }

    // A face loaded after the runs were resolved (Qt fetches a remote one
    // itself): the runs that name it take it, and a line whose boxes name it
    // is laid out again.
    function _facesChanged() {
        let again = false;
        _watched.forEach((_, item) => {
            if (!item || !item.font) {
                return;
            }
            const font = _fontOf(item);
            if (font && _refamily(item, font)) {
                again = true;
            }
            const levels = _levels.get(item);
            if (!again && levels && levels.some(l => EldurFonts.namesFace(l.family))) {
                again = true;
            }
        });
        if (again) {
            schedule();
        }
    }

    // The boxes of `item`'s run on a line: what the converter or the runtime said,
    // or, for text a script made, its font on what it was told.
    function _runLevels(item) {
        const told = _levels.get(item);
        if (told) {
            return told;
        }
        if (item.eldurRun) {
            const parsed = JSON.parse(item.eldurRun);
            _levels.set(item, parsed);
            return parsed;
        }
        const leading = _ownLeading.get(item);
        const own = leading !== undefined ? leading : item.eldurOwnLine;
        if (own === undefined && item.font.family === lines.font.family
            && item.font.pixelSize === lines.font.pixelSize) {
            return [];
        }
        return [{ size: item.font.pixelSize, family: item.font.family, weight: item.font.weight,
                  italic: item.font.italic, line: own === undefined ? lineHeight : own }];
    }

    function _placeLine(item, line) {
        const run = _runs.get(item);
        if (!run) {
            return;
        }
        if (line.number === 0) {
            line.width = Math.max(1, run.room);
        } else if (exclusion && !run.place) {
            const cut = _runCut(item, run, line.number);
            line.width = Math.max(1, run.wraps - cut.start - cut.end);
            if (cut.start + cut.end > 0) {
                run.cuts[line.number] = line.width;
            }
        } else if (run.place && run.cuts && run.cuts[line.number] !== undefined) {
            // Laid out again at the run's width, a line beside a float
            // would take more words than were placed on it.
            line.width = run.cuts[line.number];
        }
        // A last word that cannot part from what comes next goes down with it.
        if (run.squeeze && run.squeeze.number === line.number) {
            line.width = Math.max(1, run.squeeze.width);
        }
        if (run.place) {
            const at = run.place[line.number];
            if (at) {
                // Qt spreads a line it justifies to this width.
                if (at.spread) {
                    line.width = at.spread;
                }
                line.x = at.x;
                line.y = at.y;
            }
        } else {
            run.measured.push({ width: line.implicitWidth, height: line.height, y: line.y });
        }
    }

    function _measure(item, run) {
        run.measured = [];
        run.cuts = [];
        run.place = null;
        item.forceLayout();
        // Qt's width of a line reaches past the last glyph's advance to its ink;
        // CSS puts what follows at the advance. One line in one font is known:
        // markup that only colours, links or decorates keeps the run's font.
        const plain = _plain(item);
        const styled = item.textFormat === Text.StyledText && !preserveSpace && _oneFont(item.text);
        if (run.measured.length === 0 || /\n/.test(plain)
            || !(item.textFormat === Text.PlainText || item.text.indexOf("<") === -1 || styled)) {
            return;
        }
        const keeps = item.textFormat === Text.PlainText || preserveSpace
            || item.textFormat === Text.AutoText;
        runMetrics.font = item.font;
        // Styled text drops a leading space and draws one a tag closes after.
        const drawn = styled && /\s(<[^>]*>)+$/.test(item.text) ? runMetrics.advanceWidth(" ") : 0;
        if (run.measured.length === 1) {
            run.measured[0].width = runMetrics.advanceWidth(
                keeps ? plain : plain.trim().replace(/\s+/g, " ")) + drawn;
            return;
        }
        if (keeps || drawn > 0) {
            return;
        }
        // What follows a run Qt wrapped starts at its last line's advance; the
        // line's width reaches past it by its last glyph's ink, as one line's does.
        const last = plain.trim().slice(-1);
        inkProbe.font = item.font;
        inkProbe.text = last;
        const end = run.measured[run.measured.length - 1];
        end.width -= Math.max(0, inkProbe.implicitWidth - runMetrics.advanceWidth(last));
    }

    // Markup with entities in it measures other characters than it draws.
    function _oneFont(text) {
        return text.indexOf("&") === -1 && text.replace(/<\/?(?:font(?: color="[^"]*")?|a(?: href="[^"]*")?|u|s)>/g, "").indexOf("<") === -1;
    }

    // What markup draws, as characters: an entity is the one it stands for.
    function _plain(item) {
        const text = item.text;
        if (item.textFormat === Text.PlainText) {
            return text;
        }
        return text.replace(/<[^>]*>/g, "").replace(/&(lt|gt|quot|apos|nbsp|amp);/g, function(all, name) {
            return { lt: "<", gt: ">", quot: "\"", apos: "'", nbsp: "\u00a0", amp: "&" }[name];
        });
    }

    // The spaces inside each measured line of a run. Qt says nothing about
    // which characters a line holds, so its words are walked off by width.
    function _innerSpaces(item, measured) {
        runMetrics.font = item.font;
        const gap = runMetrics.advanceWidth(" ");
        const words = _plain(item).trim().split(/\s+/);
        let at = 0;
        return measured.map(function(m) {
            let used = 0;
            let count = 0;
            while (at < words.length) {
                const next = used + (count > 0 ? gap : 0) + runMetrics.advanceWidth(words[at]);
                if (count > 0 && next > m.width + 1) {
                    break;
                }
                used = next;
                count += 1;
                at += 1;
            }
            return Math.max(0, count - 1);
        });
    }

    // Spreads what a justified line has left over across its spaces, those
    // between its items and those in its text (CSS Text 3 §7.3).
    function _justify(l, free) {
        const parts = l.texts.concat(l.boxes).sort(function(a, b) { return a.x - b.x; });
        let spaces = 0;
        for (const part of parts) {
            spaces += (part.gap ? 1 : 0) + (part.inner || 0);
        }
        if (spaces === 0) {
            return;
        }
        const extra = free / spaces;
        let moved = 0;
        for (const part of parts) {
            moved += part.gap ? extra : 0;
            part.x += moved;
            if (part.inner) {
                part.spread = part.width + part.inner * extra;
                part.perSpace = extra;
                moved += part.inner * extra;
            }
        }
    }

    // The first line box's edge from the top of `item`, or null with none.
    function _baselineOf(item) {
        const kind = item.eldurBaseline;
        if (kind === "none") {
            return null;
        }
        // A check box or slider has no text: the line sits on the box's edge.
        if (item.checkState !== undefined || item.stepSize !== undefined && item.handle) {
            return item.height;
        }
        // A scroller's baseline is its bottom margin edge.
        if (item.textDocument !== undefined) {
            return null;
        }
        if (typeof item.lastBaseline === "number" && item.textAlign !== undefined) {
            return item.hasLines === false ? null : item.lastBaseline;
        }
        if (_isText(item)) {
            const count = Math.max(1, item.lineCount);
            // A box's Text is moved to where a browser puts its half-leading, from
            // Qt's baseline, which is the font's rounded ascent as a run's is here.
            const moved = item.transform.length === 1 ? item.transform[0].y || 0 : 0;
            return moved + Math.round(item.baselineOffset) + (count - 1) * item.contentHeight / count;
        }
        // Chromium rounds a font's ascent, so a control's text sits on a whole pixel.
        if (item.contentItem && item.contentItem.baselineOffset > 0) {
            return item.topPadding + Math.round(item.contentItem.baselineOffset);
        }
        if (typeof item.selectByMouse === "boolean") {
            return Math.round(item.baselineOffset);
        }
        // A box taken out of flow (it has a slot where it would be) gives
        // its container no baseline (CSS 2.2 §10.8.1).
        const kids = Array.from(item.children).filter(k => k.visible && k.eldurSlot === undefined);
        // A flex row, wrapping or not, takes its first item's baseline, that
        // item's bottom edge when it has no text (css-flexbox §8.5); a spacer
        // here has no height.
        if (item instanceof RowLayout || item.eldurFlowLines === true) {
            const first = kids.find(k => k.height > 0);
            if (first) {
                const inside = _baselineOf(first);
                return first.y + (inside === null ? first.height : inside);
            }
            return null;
        }
        if (kind !== "first") {
            kids.reverse();
        }
        for (const kid of kids) {
            // A Text with nothing in it has no line, so gives no baseline.
            if (_isText(kid) && kid.text === "") {
                continue;
            }
            const inside = _baselineOf(kid);
            if (inside !== null) {
                return kid.y + inside;
            }
        }
        return null;
    }

    // What must stay on the line after `item` with no break: the next run's first
    // word, and the words after it while nothing in those runs allows a break.
    function _glued(children, index) {
        let width = 0;
        for (let i = index + 1; i < children.length; ++i) {
            const next = children[i];
            if (!next.visible) {
                continue;
            }
            if (!_isText(next)) {
                return width;
            }
            const plain = _plain(next);
            if (plain === "") {
                continue;
            }
            const word = /^\S*/.exec(plain)[0];
            if (word === "") {
                return width;
            }
            runMetrics.font = next.font;
            width += runMetrics.advanceWidth(word);
            if (word.length < plain.length) {
                return width;
            }
        }
        return width;
    }

    function _newLine() {
        return { texts: [], boxes: [], blanks: [], end: 0, empty: true };
    }

    // Where line `index` starts: a complete entry says, and the line being
    // filled starts where the last complete one ends. The lines of a run
    // past the one being filled are `_runLineTop`'s.
    function _lineTop(index) {
        const flow = _flow;
        const built = flow.built;
        if (index < built.length) {
            return built[index].top;
        }
        return flow.top + _gap(flow.open);
    }

    // Where the next entry starts, once `entry` is built: a line is counted
    // at its own height, which its tallest box may set, a block-level box as
    // its margin box with adjoining margins collapsed, and an empty line as
    // nothing.
    function _complete(entry) {
        const flow = _flow;
        if (entry.block) {
            const edges = _blockEdges(entry.block);
            const above = _adjoin(flow.open, edges.top);
            entry.top = flow.top + _gap(above);
            entry.inset = edges.inset;
            _besideFloat(entry, edges);
            if (_collapsesThrough(entry.block, edges)) {
                // Its margins adjoin each other, and so do those before it
                // and those after it: it is where it would be without its
                // bottom one, and the flow has not moved.
                flow.open = _adjoin(above, edges.bottom);
            } else {
                flow.top = entry.top + edges.height;
                flow.open = _adjoin(null, edges.bottom);
            }
        } else if (entry.empty) {
            entry.top = flow.top;
        } else {
            // A line after a block-level box starts past its bottom margin.
            flow.top += _gap(flow.open);
            flow.open = null;
            _lineBox(entry, flow.strut);
            entry.top = flow.top;
            flow.top += entry.above + entry.below;
        }
        flow.built.push(entry);
    }

    // How far line `l` reaches above and below its baseline, with what its
    // runs and boxes need to be placed on it, worked out once it is
    // complete: the floats beside later lines are measured from it.
    function _lineBox(l, strutBox) {
        let above = strutBox.above;
        let below = strutBox.below;
        const late = [];
        const groups = new Map();
        // Every inline box with something on this line takes part, its own
        // font and line height on its own baseline (layout.md §1.3).
        const reach = function(placed) {
            for (const b of placed.boxes) {
                if (b.group) {
                    const g = groups.get(b.group.id) || { align: b.group.align, above: 0, below: 0 };
                    g.above = Math.max(g.above, b.above);
                    g.below = Math.max(g.below, b.below);
                    groups.set(b.group.id, g);
                } else {
                    above = Math.max(above, b.above);
                    below = Math.max(below, b.below);
                }
            }
        };
        for (const t of l.texts) {
            t.placed = EldurFonts.placeRun(_runLevels(t.item), strutBox);
            reach(t.placed);
        }
        for (const blank of l.blanks) {
            if (blank.box) {
                blank.placed = EldurFonts.placeRun(_runLevels(blank.item), strutBox);
                reach(blank.placed);
            }
        }
        for (const b of l.boxes) {
            const item = b.item;
            const align = item.eldurVAlign || "baseline";
            const h = item.height;
            if (align === "top" || align === "bottom") {
                late.push(b);
                continue;
            }
            let from;
            if (align === "middle") {
                from = -metrics.xHeight / 2 - h / 2;
            } else if (align === "text-top") {
                from = -lines.fontExtents.ascent;
            } else if (align === "text-bottom") {
                from = lines.fontExtents.descent - h;
            } else {
                const own = b.wholeAscent ? Math.round(item.baselineOffset) : _baselineOf(item);
                from = -(own === null ? h + b.bottom : own);
                if (align === "sub") {
                    from += lines.font.pixelSize / 5 + 1;
                } else if (align === "super") {
                    from -= lines.font.pixelSize / 3 + 1;
                } else if (align === "length") {
                    from -= item.eldurVShift;
                }
            }
            b.from = from;
            above = Math.max(above, b.top - from);
            below = Math.max(below, from + h + b.bottom);
        }
        for (const b of late) {
            const missing = b.item.height + b.top + b.bottom - above - below;
            if (missing > 0) {
                if (b.item.eldurVAlign === "top") {
                    below += missing;
                } else {
                    above += missing;
                }
            }
        }
        groups.forEach(function(g) {
            const missing = g.above + g.below - above - below;
            if (missing > 0) {
                if (g.align === "top") {
                    below += missing;
                } else {
                    above += missing;
                }
            }
        });
        l.above = above;
        l.below = below;
        l.groups = groups;
    }

    // Where line `number` of `item`'s run starts while the run is being
    // broken into lines, before any of them is complete. The lines before
    // it are known all the same: the first holds what the line being
    // filled had and the run's first line, each after it a line of the run
    // alone, so each is as tall as it will be once complete, and the floats
    // a line's words are broken for are the ones it is placed beside.
    function _runLineTop(item, run, number) {
        if (number === 0) {
            return run.top;
        }
        if (!run.heights) {
            const own = { item: item };
            const first = { texts: run.line.texts.concat([own]), boxes: run.line.boxes,
                            blanks: run.line.blanks };
            const alone = { texts: [{ item: item }], boxes: [], blanks: [] };
            _lineBox(first, _flow.strut);
            _lineBox(alone, _flow.strut);
            run.heights = { first: first.above + first.below, alone: alone.above + alone.below };
        }
        return run.top + run.heights.first + (number - 1) * run.heights.alone;
    }

    // What the floats take from line `number` of a run being broken.
    function _runCut(item, run, number) {
        return _cutAt(_runLineTop(item, run, number));
    }

    // What the floats take from line `index` at its start and end.
    function _cut(index) {
        return _cutAt(_lineTop(index));
    }

    // What the floats take from a line starting at `top`.
    function _cutAt(top) {
        const ex = exclusion;
        if (!ex) {
            return { start: 0, end: 0 };
        }
        // A line is taken to be the strut's height, as it is while it is
        // filled, so it is placed beside what its words were broken for.
        const step = _flow.step;
        if (top >= ex.bottom || top + step <= ex.top) {
            return { start: 0, end: 0 };
        }
        return ex.left ? { start: Math.max(0, ex.to), end: 0 } : { start: 0, end: Math.max(0, width - ex.from) };
    }

    function layout() {
        if (_running) {
            return;
        }
        _running = true;
        _laidOut = true;
        const children = Array.from(lines.children).filter(k => !_layerPart(k));
        // A box moved away is the lines' it went to; one coming back is told again.
        for (const item of Array.from(_blockLevel)) {
            if (children.indexOf(item) === -1) {
                _blockLevel.delete(item);
                _contextRoots.delete(item);
            }
        }
        for (const [item, own] of Array.from(_ownWrap)) {
            if (children.indexOf(item) === -1) {
                _ownWrap.delete(item);
                if (item && typeof item.noWrap === "boolean") {
                    item.noWrap = own;
                }
            }
        }
        const wraps = !noWrap && width > 0;
        const room = wraps ? width : 1e6;
        const space = metrics.advanceWidth(" ");
        const built = [];
        // Lines add up as the block's do, so a fractional line height stays fractional.
        const strutBox = lineStrut();
        _flow = { built: built, top: 0, open: null, strut: strutBox, step: strutBox.above + strutBox.below };
        let line = _newLine();
        let pending = false;
        // The last thing on the line was a word with no space after it.
        let inWord = false;
        let natural = 0;
        let naturalPending = false;
        // The widest of the stretches block-level boxes part.
        let naturalWidest = 0;
        const runs = new Map();
        // The room on the line being filled, past what the floats take.
        const roomAt = function(index) {
            const cut = _cut(index);
            return room - (wraps ? cut.start + cut.end : 0);
        };
        // Breaks `item`'s run into lines from the line being filled.
        const measure = function(item, run) {
            run.line = line;
            run.top = _lineTop(run.firstLine);
            run.heights = null;
            _measure(item, run);
        };

        for (const item of children) {
            _watch(item);
            if (!item.visible) {
                continue;
            }
            if (!_isText(item) && _blockLevel.has(item)) {
                // What came before ends its line, and a space either side of
                // the box collapses away as one at a line's edge does.
                if (!line.empty || line.blanks.length > 0) {
                    _complete(line);
                }
                // That line ends an anonymous block: it is a last line, which
                // justification leaves as it is.
                for (let k = built.length - 1; k >= 0 && !built[k].block; --k) {
                    if (!built[k].empty) {
                        built[k].last = true;
                        break;
                    }
                }
                const margin = item.Layout;
                // Lines inside these are a block's: as wide as these past
                // their margins, wrapping as they would.
                if (typeof item.firstBaseline === "number") {
                    if (_ownWrap.has(item)) {
                        item.noWrap = _ownWrap.get(item);
                        _ownWrap.delete(item);
                    }
                    item.width = Math.max(0, width - margin.leftMargin - margin.rightMargin);
                }
                _complete({ block: item, x: margin.leftMargin, empty: false });
                line = _newLine();
                pending = false;
                inWord = false;
                naturalWidest = Math.max(naturalWidest, natural,
                    (item.implicitWidth || item.width) + margin.leftMargin + margin.rightMargin);
                natural = 0;
                naturalPending = false;
                continue;
            }
            if (!_isText(item)) {
                // A line a script put inside this one is as wide as its content.
                if (typeof item.firstBaseline === "number") {
                    // Kept to one line here, it wraps only as the script
                    // has said since.
                    if (!_ownWrap.has(item) || !item.noWrap) {
                        _ownWrap.set(item, item.noWrap);
                    }
                    item.noWrap = true;
                    item.width = Math.min(item.implicitWidth, room);
                }
                const margin = item.Layout;
                const across = margin.leftMargin + margin.rightMargin;
                let start = line.end + (pending && !line.empty ? space : 0);
                if (wraps && !line.empty && start + across + item.width > roomAt(built.length)) {
                    _complete(line);
                    line = _newLine();
                    start = 0;
                }
                line.boxes.push({ item: item, x: start + margin.leftMargin,
                                  gap: pending && !line.empty,
                                  top: margin.topMargin, bottom: margin.bottomMargin });
                line.end = start + across + item.width;
                line.empty = false;
                pending = false;
                inWord = false;
                natural += (item.implicitWidth || item.width) + across + (naturalPending ? space : 0);
                naturalPending = false;
                continue;
            }
            const plain = _plain(item);
            const told = _boxes.get(item);
            const marginLeft = told ? told.left : item.eldurMarginLeft || 0;
            const marginRight = told ? told.right : item.eldurMarginRight || 0;
            natural += marginLeft + marginRight;
            if (plain === "") {
                item.width = 0;
                line.blanks.push({ item: item, x: line.end + marginLeft, box: true });
                line.end += marginLeft + marginRight;
                continue;
            }
            // A created element's `Text` is AutoText: with no tag, Qt draws its edge spaces.
            const keeps = item.textFormat === Text.PlainText || preserveSpace
                || item.textFormat === Text.AutoText && item.text.indexOf("<") === -1;
            if (!preserveSpace && /^\s*$/.test(plain)) {
                item.width = 0;
                line.blanks.push({ item: item, x: line.end + (line.empty ? 0 : space) + marginLeft, box: true });
                if (marginLeft + marginRight > 0) {
                    line.end += (line.empty ? 0 : space) + marginLeft + marginRight;
                }
                pending = true;
                naturalPending = natural > 0;
                continue;
            }
            // A `<br>` at either end is no space to take off, and one at the end
            // Qt lays out no line after, so the next run has to be told.
            const lead = !preserveSpace && /^\s/.test(plain) && plain[0] !== "\n";
            const trail = !preserveSpace && /\s$/.test(plain) && !/\n$/.test(plain);
            const leadWidth = lead && keeps ? space : 0;
            // Rich text drops a leading space but draws a trailing one, and
            // styled text draws one that a tag closes after.
            const keepsTrail = keeps || item.textFormat === Text.RichText && item.text.indexOf("<") !== -1
                || item.textFormat === Text.StyledText && /\s(<[^>]*>)+$/.test(item.text);
            const trailWidth = trail && keepsTrail ? space : 0;
            const before = (pending || lead) && !line.empty ? space : 0;
            let start = line.end + before + marginLeft;
            // The gap is this run's own space when the last thing on the line
            // ended with none to collapse it into: its element's box covers it.
            let ownLead = lead && !pending ? before : 0;

            const justified = textAlign === Text.AlignJustify && !noWrap;
            if (justified && item.font.wordSpacing !== 0) {
                item.font.wordSpacing = 0;
            }
            const run = { room: room, measured: [], cuts: [], place: null, squeeze: null,
                          firstLine: built.length, wraps: room };
            runs.set(item, run);
            _runs.set(item, run);
            item.width = room;
            run.room = roomAt(built.length) - start + leadWidth;
            measure(item, run);
            let first = run.measured[0];
            const glued = wraps && !trail ? _glued(children, children.indexOf(item)) : 0;
            const single = run.measured.length === 1;
            // No break inside a word that runs over from the last run.
            if (wraps && !line.empty && first && !(inWord && !lead && !pending)
                && start + first.width - leadWidth - (single ? trailWidth : 0)
                   + (single && !/\s/.test(plain.trim()) ? glued : 0) > roomAt(built.length) + 0.01) {
                _complete(line);
                line = _newLine();
                start = marginLeft;
                ownLead = 0;
                run.firstLine = built.length;
                run.room = roomAt(built.length) + leadWidth - marginLeft;
                measure(item, run);
                first = run.measured[0];
            }
            if (glued > 0 && first) {
                const last = run.measured.length - 1;
                const cut = _runCut(item, run, last);
                const left = last === 0 ? run.room : room - cut.start - cut.end;
                if (run.measured[last].width + glued > left + 0.01 && /\s/.test(plain.trim())) {
                    run.squeeze = { number: last, width: left - glued };
                    measure(item, run);
                    first = run.measured[0];
                }
            }
            // RichText has no `lineLaidOut`, so nothing can move its lines: after
            // something on this line it moves as a whole, as a box does.
            if (run.measured.length === 0 && !line.empty) {
                runs.delete(item);
                _runs.delete(item);
                item.width = Math.min(item.implicitWidth, room - start);
                line.boxes.push({ item: item, x: start, gap: before > 0, top: 0, bottom: 0, wholeAscent: true });
                line.end = start + item.width + marginRight;
                pending = trail;
                inWord = !trail;
                natural += item.implicitWidth + ((naturalPending || lead) && natural > 0 ? space : 0);
                naturalPending = trail;
                continue;
            }
            const ascent = item.baselineOffset - (first ? first.y : 0);
            const inner = justified ? _innerSpaces(item, run.measured) : [];
            for (let n = 0; n < run.measured.length; ++n) {
                const m = run.measured[n];
                const last = n === run.measured.length - 1;
                const x = n === 0 ? start : 0;
                const width = m.width - (n === 0 ? leadWidth : 0) - (last ? trailWidth : 0);
                line.texts.push({ item: item, run: run, number: n, x: x, width: width,
                                  height: m.height, ascent: ascent, lead: n === 0 ? leadWidth : 0,
                                  gap: n === 0 && before > 0, inner: inner[n] || 0,
                                  trail: last ? trailWidth : 0, ownLead: n === 0 ? ownLead : 0,
                                  ownTrail: last && trail && trailWidth === 0 ? space : 0 });
                line.end = x + width + (last ? marginRight : 0);
                line.empty = false;
                if (!last) {
                    _complete(line);
                    line = _newLine();
                }
            }
            const broken = /\n$/.test(plain);
            if (broken) {
                _complete(line);
                line = _newLine();
            }
            pending = trail;
            inWord = !trail && !broken;
            // Once a narrower room has broken a word, Qt's implicit width can be
            // well past the text's: on one line it is no wider than its lines end to end.
            let unbroken = ((lead ? 1 : 0) + (trail ? 1 : 0) - 1) * space;
            for (const m of run.measured) {
                unbroken += m.width + space;
            }
            const own = run.measured.length > 0 ? Math.min(item.implicitWidth, unbroken) : item.implicitWidth;
            // An edge space is the lines' to count: one Qt drew is taken off above,
            // and styled and rich text drop a leading one.
            natural += own - leadWidth - trailWidth
                + ((naturalPending || lead) && natural > 0 ? space : 0);
            naturalPending = trail;
        }
        _complete(line);

        const round = Math.round;
        const strutAbove = strutBox.above;
        let baseline = 0;
        // A block-level box first is no line: the first baseline is the first line's.
        let first = null;
        // Each entry is where it was built: what was built after it was
        // measured from there.
        built.forEach(function(l, index) {
            const top = l.top;
            // A block-level box is no line box: no strut, no alignment.
            if (l.block) {
                l.block.x = l.x;
                l.block.y = top - l.inset;
                return;
            }
            // A line with nothing on it has no strut (CSS 2.2 §9.4.2), and is
            // as if it were not there to the margins either side of it.
            if (l.empty) {
                for (const blank of l.blanks) {
                    blank.item.x = blank.x;
                    blank.item.y = top;
                }
                return;
            }
            const above = l.above;
            const below = l.below;
            const groups = l.groups;
            baseline = top + above;
            // The baseline a run hangs from: the line's, or its aligned box's.
            const hung = function(placed) {
                if (!placed.group) {
                    return baseline;
                }
                const g = groups.get(placed.group.id);
                return placed.group.align === "top" ? top + g.above : top + above + below - g.below;
            };
            if (first === null) {
                first = baseline;
            }
            const cut = _cut(index);
            let shift = cut.start;
            const free = width - cut.start - cut.end - l.end;
            // The last line stays as it is, as a browser leaves it.
            if (free > 0 && textAlign === Text.AlignJustify && !noWrap && index < built.length - 1 && !l.last) {
                _justify(l, free);
            }
            if (free > 0 && !(noWrap && textAlign === Text.AlignLeft)) {
                if (textAlign === Text.AlignHCenter) {
                    shift += free / 2;
                } else if (textAlign === Text.AlignRight) {
                    shift += free;
                }
            }
            for (const b of l.boxes) {
                const align = b.item.eldurVAlign;
                b.item.x = b.x + shift;
                if (align === "top") {
                    b.item.y = top + b.top;
                } else if (align === "bottom") {
                    b.item.y = top + above + below - b.item.height - b.bottom;
                } else {
                    b.item.y = baseline + b.from;
                }
            }
            for (const blank of l.blanks) {
                blank.item.x = blank.x + shift;
                blank.item.y = (blank.placed ? hung(blank.placed) + blank.placed.shift : baseline)
                    - blank.item.baselineOffset;
                // An empty element still has a box where it is, for a script to ask.
                _runs.set(blank.item, { place: [{ x: 0, y: 0, width: 0, baseline: baseline,
                                                  hung: blank.placed ? hung(blank.placed) : baseline,
                                                  lead: 0, trail: 0 }] });
            }
            for (const t of l.texts) {
                if (!t.run.place) {
                    t.run.place = [];
                }
                // A trailing space hangs at the line's end; before more it is in the box.
                const more = l.boxes.concat(l.texts).some(function(o) { return o.x > t.x; });
                const followed = t.trail > 0 && more;
                // Qt draws a line on its own whole pixel, adding the ascent rounded to
                // the row its Text starts on, so the row must come from the same sum.
                const runBase = hung(t.placed) + t.placed.shift;
                t.run.place[t.number] = { x: t.x + shift - t.lead, y: runBase - round(t.ascent), height: t.height,
                                          baseline: baseline, hung: hung(t.placed),
                                          lead: t.lead, trail: t.trail || 0,
                                          // Edge spaces of its own the line put beside it, not in it.
                                          ownLead: t.ownLead || 0, ownTrail: more ? t.ownTrail || 0 : 0,
                                          ascent: round(t.ascent),
                                          // The box of its inline element, as far under this row.
                                          boxTop: round(t.ascent) - (t.placed.box || strutBox).ascent,
                                          boxHeight: (t.placed.box || strutBox).ascent + (t.placed.box || strutBox).descent,
                                          width: (t.spread || t.width) + t.lead + (followed ? t.trail : 0) };
                if (t.spread) {
                    // Qt justifies every line of a Text but its last, whose
                    // words word-spacing spreads when it is the only one.
                    if (t.run.measured.length === 1) {
                        t.item.font.wordSpacing = t.perSpace;
                    } else {
                        t.item.horizontalAlignment = Text.AlignJustify;
                        t.run.place[t.number].spread = t.spread + t.lead;
                    }
                }
            }
        });
        const height = _flow.top + _gap(_flow.open);
        // With no line, where an empty first line's strut would put it, not
        // the last layout's.
        firstBaseline = first === null ? strutAbove : first;
        lastBaseline = baseline;
        hasLines = first !== null;

        // A Text covers only what it draws, so it neither catches a press
        // beside its words nor measures wider than they are.
        runs.forEach(function(run, item) {
            const place = run.place || [];
            run.place = place;
            let left = 1e9;
            let right = 0;
            let high = 1e9;
            place.forEach(function(p) {
                left = Math.min(left, p.x);
                right = Math.max(right, p.x + p.width);
                high = Math.min(high, p.y);
            });
            if (left === 1e9) {
                left = 0;
                high = 0;
            }
            place.forEach(function(p) {
                p.x -= left;
                p.y -= high;
            });
            // `position: relative` moves what the line placed, and nothing else on it.
            const moved = _runLevels(item).reduce(function(sum, level) {
                return { x: sum.x + (level.relX || 0), y: sum.y + (level.relY || 0) };
            }, { x: 0, y: 0 });
            item.x = left + moved.x;
            item.y = high + moved.y;
            item.width = Math.max(0, right - left);
            item.forceLayout();
            // An inline element's own box is painted on these.
            if (item.eldurFragments !== undefined) {
                item.eldurFragments = place;
            }
            const box = _boxes.get(item);
            if (box) {
                box.paints.forEach(function(paint) { paint.fragments = place; });
            }
        });
        implicitHeight = height;
        implicitWidth = Math.max(naturalWidest, natural);
        _running = false;
    }

    // A box holding these lines sits on its own line by their baseline, which
    // its size need not change with: that line has to be told.
    function _baselineMoved() {
        for (let at = parent; at; at = at.parent) {
            if (typeof at.firstBaseline === "number" && typeof at.schedule === "function") {
                at.schedule();
                return;
            }
        }
    }

    onFirstBaselineChanged: _baselineMoved()
    onLastBaselineChanged: _baselineMoved()
    onChildrenChanged: schedule()
    // Not at once: a table reads implicit sizes while working out this width.
    onWidthChanged: schedule()
    // Lines on lines are kept to one, and wrap again once block-level, often
    // at a width that has not changed.
    onNoWrapChanged: schedule()
    onFontChanged: schedule()
    onExclusionChanged: schedule()
    Component.onCompleted: {
        EldurFonts.watchFaces(lines, _facesChanged);
        layout();
    }
}
