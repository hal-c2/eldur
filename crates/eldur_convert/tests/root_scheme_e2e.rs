//! A page that picks its colour scheme with an attribute on `<html>` (a script
//! setting `data-theme` before the body paints, or a toggle later) repaints all
//! of its text, not only the boxes whose own rules name a custom property.
//!
//! Text that only inherits `color` from `body`, a box's inner text, a block
//! made of one inline element, a run's link colour and a border all follow the
//! scheme. A block of one element also takes the font its block now has, as Qt
//! holds it (a whole pixel size, never below 1), and is not rewritten while
//! it stays. Blocks in a state (two hovered at once, one pressed) keep that
//! state's values in the new scheme, and the rest take the new scheme. Text a
//! script moved onto a line beside an inline control follows too, while a run
//! with its own colour keeps it; a line height that goes back to `normal` is
//! as tall as a plain line again. The
//! expected colours are what Chromium computes for the same page after the
//! same steps.

mod support;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r##"<!DOCTYPE html>
<html><head><style>
:root { --fg: #c1c3c8; --bg: #130f0a; --link: #ff8800; --hover: #44ffaa; --wrap: #997700; --act: #3366ff; --size: 14px; --weight: 400; --frac: 16px; --tiny: 2px; --lh: normal; --big: 22.4px; }
:root[data-theme='light'] { --fg: #23262f; --bg: #ffffff; --link: #0044aa; --hover: #aa0044; --wrap: #007799; --act: #cc3300; --size: 22px; --weight: 700; --frac: 13.6px; --tiny: 0.4px; --lh: 24px; --big: 13px; }
body { margin: 0; background: var(--bg); color: var(--fg); font: 16px sans-serif; }
a { color: var(--link); }
a:hover { color: var(--hover); }
.hov:hover { color: var(--hover); }
.wrap:hover { color: var(--wrap); }
.act:active { color: var(--act); }
.frac { font-size: var(--frac); }
.tiny { font-size: var(--tiny); }
:root[data-theme='light'] .shy { display: none; }
.sized { font-size: var(--size); }
.weighted { font-weight: var(--weight); }
.box { border: 1px solid var(--fg); padding: 4px; }
.hl { color: var(--link); }
.mine { color: var(--link); }
.lined { line-height: var(--lh); }
.ring { border: 1px solid var(--fg); }
.big { font-size: var(--big); }
</style>
<script>document.documentElement.dataset.theme = 'light';</script>
</head><body>
<h1>Title</h1>
<p id="p">Body <b>bold</b> and <a href="#x">a link</a>.</p>
<p><b>Only bold</b></p>
<div>Text <i>only italic</i></div>
<div class="wrap">Outer <p class="hov"><b>Only hovered</b></p></div>
<p class="act"><b>Only pressed</b></p>
<p class="frac"><em>Only fractional</em></p>
<p class="tiny"><em>Only tiny</em></p>
<p class="frac shy"><em>Shy fractional</em></p>
<p class="tiny shy"><em>Shy tiny</em></p>
<p class="sized"><em id="sized">Only sized</em></p>
<p class="weighted"><span id="weighted">Only weighted</span></p>
<p id="out">-</p>
<div class="box" id="box">Boxed</div>
<p><span>Run</span> <em>with</em> <code>parts</code> and <span class="hl">a mark</span></p>
<div>Line text <button>Inline</button> after</div>
<div id="grow">Grown text</div>
<div class="big">Big <span class="ring">ringed</span></div>
<div class="big">Big plain</div>
<p class="lined">Lined text</p>
<p>Plain line</p>
<button id="t">Toggle</button>
<button id="poke">Poke</button>
<button id="grower">Grow</button>
<script>
// An inline control a script puts beside a block's own text takes the text
// onto a line with it; a run of its own colour joins them.
document.getElementById('grower').addEventListener('click', () => {
  const grow = document.getElementById('grow');
  grow.appendChild(document.createElement('button')).textContent = 'Added';
  const mine = grow.appendChild(document.createElement('span'));
  mine.className = 'mine';
  mine.textContent = 'Own colour';
});
// A key, as the pointer is busy pressing. On the body: the runtime's
// `document` is every page's in one engine, and keeps an earlier page's (#30).
document.body.addEventListener('keydown', e => {
  if (e.key === 't') {
    const r = document.documentElement;
    r.dataset.theme = r.dataset.theme === 'light' ? 'dark' : 'light';
  }
});
document.getElementById('poke').addEventListener('click', () => {
  document.documentElement.dataset.poked = 'yes';
});
document.getElementById('t').addEventListener('click', () => {
  const r = document.documentElement;
  r.dataset.theme = r.dataset.theme === 'light' ? 'dark' : 'light';
  document.getElementById('out').textContent = getComputedStyle(document.getElementById('sized')).fontSize
    + ' ' + getComputedStyle(document.getElementById('weighted')).fontWeight;
});
</script>
</body></html>
"##;

const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "RootScheme"
    when: windowShown

    // Every piece of page text the converter made, skipping controls, whose
    // text the style draws.
    // A `.shy` block the scheme hides is not painted, so its colours are
    // asked for only while it shows. `.mine` has a colour of its own.
    function texts(item, out) {
        if (item.eldurTag === "button")
            return out
        if (item.text !== undefined && item.color !== undefined && item.font !== undefined
                && String(item.text).trim() !== ""
                && (String(item.text).indexOf("Shy") < 0 || item.visible)
                && String(item.text).indexOf("Own colour") < 0)
            out.push(item)
        for (const child of item.children)
            texts(child, out)
        return out
    }

    function find(item, test) {
        if (test(item))
            return item
        for (const child of item.children) {
            const got = find(child, test)
            if (got)
                return got
        }
        return null
    }

    function textOf(page, words) {
        return find(page, i => i.text !== undefined && i.font !== undefined && String(i.text).indexOf(words) >= 0)
    }

    // What a block of one element inherits from the block: on its `Text`, and
    // as a script reads it.
    function fonts(page, size, weight, step) {
        const sized = textOf(page, "Only sized")
        verify(sized !== null, "no #sized")
        compare(sized.font.pixelSize, size, step + ": #sized is " + sized.font.pixelSize + " px")
        // The element's own style is on the `Text` or in its markup.
        verify(sized.font.italic || /<i>|font-style: ?italic/.test(sized.text),
               step + ": #sized is not italic: " + sized.text)
        const weighted = textOf(page, "Only weighted")
        verify(weighted !== null, "no #weighted")
        compare(weighted.font.weight, weight, step + ": #weighted weighs " + weighted.font.weight)
    }

    // The colour the text is drawn in: what its markup writes, which wins
    // over the `Text`'s own, or else the `Text`'s. A markup colour left from
    // another scheme is not the one asked for, whatever the `Text` says.
    function painted(t, c) {
        const markup = String(t.text)
        const baked = markup.match(/#[0-9a-f]{6}/gi) || []
        if (!baked.every(b => Qt.colorEqual(b, c)))
            return false
        // Text outside a coloured `<font>` is drawn in the item's colour.
        const inherited = markup.replace(/<font\b[^>]*>[\s\S]*?<\/font>/gi, "")
                                .replace(/<[^>]*>/g, "").trim()
        return (baked.length > 0 && inherited.length === 0) || Qt.colorEqual(t.color, c)
    }

    // `.lined` is 24 px in one scheme and `normal` in the other, as tall as
    // a plain paragraph's.
    function lined(page, px, step) {
        const t = textOf(page, "Lined text")
        verify(t !== null, "no .lined")
        const plain = textOf(page, "Plain line")
        verify(plain !== null, "no plain paragraph")
        compare(t.lineHeight, px === null ? plain.lineHeight : px,
                step + ": .lined is " + t.lineHeight + " high, a plain line " + plain.lineHeight)
        if (px === null)
            verify(t.lineHeight !== 24, step + ": .lined keeps the other scheme's 24 px")
    }

    // A run with a box of its own puts its block on lines, whose strut is
    // the block's size in each scheme (22.4 px, which the converter writes
    // on the lines, and 13 px): as tall as a plain line of that size.
    function tall(page, step) {
        let line = textOf(page, "ringed")
        while (line && typeof line.firstBaseline !== "number")
            line = line.parent
        verify(line, step + ": .ring is not on lines")
        const plain = textOf(page, "Big plain")
        verify(plain !== null, "no plain .big line")
        verify(Math.abs(line.height - plain.height) <= 1,
               step + ": .ring's line is " + line.height + " high, a plain line " + plain.height
               + " (" + line.cssSize + " px)")
    }

    // The run with its own colour keeps it, in the new scheme's value.
    function own(page, link, step) {
        const t = textOf(page, "Own colour")
        verify(t !== null, "no .mine")
        verify(painted(t, link), step + ": .mine is " + t.color + " " + t.text + ", not " + link)
    }

    function scheme(page, fg, bg, link, step) {
        if (page.color !== undefined)
            verify(Qt.colorEqual(page.color, bg), step + ": canvas " + page.color + " is not " + bg)
        // The repaint comes with the cascade's next settle, which a loaded
        // machine can hold back past a fixed wait: give it a bounded time,
        // then say what is wrong.
        let waited = 0
        for (; waited < 40 && !texts(page, []).every(t => Qt.colorEqual(t.color, fg)); ++waited)
            wait(50)
        const found = texts(page, [])
        verify(found.length >= 4, step + ": only " + found.length + " texts")
        const stale = found.filter(t => !Qt.colorEqual(t.color, fg))
        verify(stale.length === 0, step + ": after " + waited * 50 + " ms " + stale.length + " of "
               + found.length + " texts are not " + fg + ": "
               + stale.map(t => (t.eldurTag || "text") + " \"" + String(t.text).slice(0, 20) + "\" " + t.color).join(", "))
        for (const t of found) {
            const what = step + ": " + (t.eldurTag || "text") + " \"" + String(t.text).slice(0, 40) + "\""
            verify(Qt.colorEqual(t.color, fg), what + " is painted " + t.color + ", not " + fg)
            // A run's own colours are written into its markup.
            const baked = String(t.text).match(/#[0-9a-f]{6}/gi) || []
            for (const c of baked)
                verify(Qt.colorEqual(c, fg) || Qt.colorEqual(c, link), what + " keeps " + c)
            if (t.linkColor !== undefined && String(t.text).indexOf("<a ") >= 0)
                verify(Qt.colorEqual(t.linkColor, link), what + " links in " + t.linkColor + ", not " + link)
        }
        const box = find(page, i => i.eldurTag === "div" && i.border !== undefined)
        verify(box !== null, "no #box")
        verify(Qt.colorEqual(box.border.color, fg), step + ": #box border " + box.border.color + " is not " + fg)
    }

    Component {
        id: stale
        Text {
            textFormat: Text.StyledText
        }
    }

    // A `Text` in the new colour whose markup still writes the old one is
    // drawn in the old one: it is not painted, and a run in only the new
    // colour is.
    function test_painted_reads_the_markup() {
        const t = createTemporaryObject(stale, host, {
            color: "#c1c3c8", text: "<font color=\"#23262f\">Stale</font>" })
        verify(!painted(t, "#c1c3c8"), "stale markup passes as painted")
        verify(painted(t, "#23262f"), "the markup's colour is not what is drawn")
        t.text = "<font color=\"#c1c3c8\">Fresh</font> and <b>more</b>"
        verify(painted(t, "#c1c3c8"), "fresh markup is not painted")
        t.text = "<font color=\"#23262f\">Fresh</font> and more"
        verify(!painted(t, "#23262f"), "text outside the markup's colour passes as painted")
        t.color = "#23262f"
        verify(painted(t, "#23262f"), "markup and inherited text of one colour are not painted")
        t.color = "#c1c3c8"
        t.text = "Plain"
        verify(painted(t, "#c1c3c8") && !painted(t, "#23262f"), "a plain text is not its colour")
    }

    // The page is taller than the window, and a click below the window's
    // edge reaches the button only some of the time: scroll it into view
    // first, as a reader would.
    function reveal(page, item) {
        const view = find(page, i => i instanceof Flickable)
        verify(view !== null, "the page does not scroll")
        const top = item.mapToItem(view.contentItem, 0, 0).y
        view.contentY = Math.max(0, Math.min(top - 10, view.contentHeight - view.height))
        const y = item.mapToItem(page, 0, 0).y
        verify(y >= 0 && y + item.height <= page.height, "the button is still out of view at " + y)
    }

    function test_scheme() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
        wait(50)
        find(page, i => i.eldurTag === "button" && i.text === "Grow").clicked()
        wait(50)
        scheme(page, "#23262f", "#ffffff", "#0044aa", "load")
        fonts(page, 22, 700, "load")
        lined(page, 24, "load")
        own(page, "#0044aa", "load")
        tall(page, "load")
        const button = find(page, i => i.eldurTag === "button" && i.text === "Toggle")
        verify(button !== null, "no #t")
        reveal(page, button)
        mouseClick(button)
        wait(50)
        scheme(page, "#c1c3c8", "#130f0a", "#ff8800", "dark")
        fonts(page, 14, 400, "dark")
        lined(page, null, "dark")
        own(page, "#ff8800", "dark")
        tall(page, "dark")
        compare(textOf(page, "px").text, "14px 400", "dark: what the script reads")
        reveal(page, button)
        mouseClick(button)
        wait(50)
        scheme(page, "#23262f", "#ffffff", "#0044aa", "light")
        fonts(page, 22, 700, "light")
        lined(page, 24, "light")
        own(page, "#0044aa", "light")
        tall(page, "light")
        compare(textOf(page, "px").text, "22px 700", "light: what the script reads")
    }

    // A block under the pointer stays hovered while the scheme moves under it,
    // and its one element takes the new scheme's hover colour. The block is
    // above the text the scheme resizes, which would move it from under the
    // pointer.
    // The pointer over `.hov` is over `.wrap` too: both blocks are hovered.
    function test_hover_survives() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
        wait(50)
        const link = textOf(page, "Only hovered")
        verify(link !== null, "no .hov")
        const outer = textOf(page, "Outer")
        verify(outer !== null, "no .wrap")
        const bold = textOf(page, "Only bold")
        const button = find(page, i => i.eldurTag === "button" && i.text === "Toggle")
        mouseMove(link, 10, link.height / 2)
        wait(50)
        verify(painted(link, "#aa0044"), "light: hovered block is " + link.color + " " + link.text)
        verify(painted(outer, "#007799"), "light: hovered outer block is " + outer.color + " " + outer.text)
        // Clicked without the pointer leaving the blocks.
        button.clicked()
        wait(50)
        verify(painted(link, "#44ffaa"), "dark: hovered block is " + link.color + " " + link.text)
        verify(painted(outer, "#997700"), "dark: hovered outer block is " + outer.color + " " + outer.text)
        verify(painted(bold, "#c1c3c8"), "dark: a block nobody hovers is " + bold.color + " " + bold.text)
        mouseMove(page, 790, 590)
        wait(50)
        verify(!painted(link, "#44ffaa") && painted(link, "#c1c3c8"),
               "dark: left block is still hovered: " + link.color + " " + link.text)
        verify(!painted(outer, "#997700") && painted(outer, "#c1c3c8"),
               "dark: left outer block is still hovered: " + outer.color + " " + outer.text)
    }

    // A block pressed while the scheme moves (from a key: the pointer is
    // busy) stays pressed in the new one's colour; let go, it is the new
    // scheme's.
    function test_pressed_survives() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
        wait(50)
        const act = textOf(page, "Only pressed")
        verify(act !== null, "no .act")
        const bold = textOf(page, "Only bold")
        // A window gives the page's keys focus as it shows; the test's host
        // does not.
        find(page, i => typeof i.keyStep === "function").forceActiveFocus()
        mousePress(act, 10, act.height / 2)
        wait(50)
        verify(painted(act, "#cc3300"), "light: pressed block is " + act.color + " " + act.text)
        keyClick(Qt.Key_T)
        wait(50)
        verify(painted(act, "#3366ff"), "dark: pressed block is " + act.color + " " + act.text)
        verify(painted(bold, "#c1c3c8"), "dark: a block nobody presses is " + bold.color + " " + bold.text)
        mouseRelease(act, 10, act.height / 2)
        wait(50)
        verify(!painted(act, "#3366ff") && painted(act, "#c1c3c8"),
               "dark: released block is " + act.color + " " + act.text)
    }

    // The converter gives `.frac` and `.tiny` the scheme without the
    // attribute (16 and 2 px); the head script's scheme gives them 13.6 and
    // 0.4 px. Qt holds a whole pixel size of at least 1: 14 and 1. The `.shy`
    // ones are hidden in that scheme, so only their first render sizes them.
    // A repaint that changes none of them does not write them again.
    function test_sizes_as_qt_holds_them() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
        wait(50)
        const frac = textOf(page, "Only fractional")
        verify(frac !== null, "no .frac")
        const tiny = textOf(page, "Only tiny")
        verify(tiny !== null, "no .tiny")
        const shyFrac = textOf(page, "Shy fractional")
        verify(shyFrac !== null, "no .frac.shy")
        const shyTiny = textOf(page, "Shy tiny")
        verify(shyTiny !== null, "no .tiny.shy")
        const sized = [frac, tiny, shyFrac, shyTiny]
        compare(frac.font.pixelSize, 14, "light: .frac")
        compare(tiny.font.pixelSize, 1, "light: .tiny")
        compare(shyFrac.font.pixelSize, 14, "light: .frac.shy")
        compare(shyTiny.font.pixelSize, 1, "light: .tiny.shy")
        verify(!shyFrac.visible && !shyTiny.visible, "light: a .shy block is on screen")
        let writes = 0
        const count = () => ++writes
        sized.forEach(t => t.fontChanged.connect(count))
        find(page, i => i.eldurTag === "button" && i.text === "Poke").clicked()
        wait(50)
        sized.forEach(t => t.fontChanged.disconnect(count))
        compare(writes, 0, "a repaint wrote the same sizes again")
        const button = find(page, i => i.eldurTag === "button" && i.text === "Toggle")
        button.clicked()
        wait(50)
        compare(frac.font.pixelSize, 16, "dark: .frac")
        compare(tiny.font.pixelSize, 2, "dark: .tiny")
        compare(shyFrac.font.pixelSize, 16, "dark: .frac.shy")
        compare(shyTiny.font.pixelSize, 2, "dark: .tiny.shy")
        verify(shyFrac.visible && shyTiny.visible, "dark: a .shy block is not shown")
        button.clicked()
        wait(50)
        compare(frac.font.pixelSize, 14, "light again: .frac")
        compare(tiny.font.pixelSize, 1, "light again: .tiny")
        verify(!shyFrac.visible && !shyTiny.visible, "light again: a .shy block is on screen")
    }
}
}
"##;

// The page of #29 as written, with a paragraph after the hidden one and a
// toggle. Chromium, after the head script: `.shy` is `display: none`, out of
// the flow; toggled to `dark`, `.shy` is 18 px tall in `#c1c3c8` and
// `#after` is 34 px lower, `.shy`'s line and the 16 px margin it brings back
// (#51); toggled back, it is gone again and so is that margin.
// `#kept` is `.shy` too, but a script wrote its display: it shows throughout.
const SHY_PAGE: &str = r##"<style>
:root { --fg: #c1c3c8; }
:root[data-theme='light'] { --fg: #23262f; }
body { color: var(--fg); }
:root[data-theme='light'] .shy { display: none; }
</style>
<script>document.documentElement.dataset.theme = 'light';</script>
<p class="shy"><em>Shy</em></p>
<p id="after">After</p>
<p class="shy" id="kept"><em>Kept</em></p>
<button id="t">Toggle</button>
<script>
// What a script writes on the element wins over the scheme's rule.
document.getElementById('kept').style.display = 'block';
document.getElementById('t').addEventListener('click', () => {
  const r = document.documentElement;
  r.dataset.theme = r.dataset.theme === 'light' ? 'dark' : 'light';
});
</script>
"##;

const SHY_TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "RootSchemeDisplay"
    when: windowShown

    function find(item, test) {
        if (test(item))
            return item
        for (const child of item.children) {
            const got = find(child, test)
            if (got)
                return got
        }
        return null
    }

    function textOf(page, words) {
        return find(page, i => i.text !== undefined && i.font !== undefined && String(i.text).indexOf(words) >= 0)
    }

    // Where an item is on the page, whatever holds it.
    function pageY(page, item) {
        return item.mapToItem(page, 0, 0).y
    }

    // The scheme's settle can come after a fixed wait on a loaded machine:
    // wait a bounded time for what is asked, then say what is wrong.
    function settle(test) {
        for (let waited = 0; waited < 40 && !test(); ++waited)
            wait(50)
    }

    function hidden(page, shy, step) {
        settle(() => shy.visible === false)
        verify(shy.visible === false, step + ": .shy is on screen in " + shy.color + " " + shy.text)
    }

    function test_display_follows_scheme() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
        wait(50)
        const shy = textOf(page, "Shy")
        verify(shy !== null, "no .shy")
        const after = textOf(page, "After")
        verify(after !== null, "no #after")
        const button = find(page, i => i.eldurTag === "button" && i.text === "Toggle")
        verify(button !== null, "no #t")
        const kept = textOf(page, "Kept")
        verify(kept !== null, "no #kept")
        hidden(page, shy, "load")
        verify(kept.visible, "load: #kept, which a script shows, is hidden")
        verify(Qt.colorEqual(kept.color, "#23262f"), "load: #kept is painted " + kept.color)
        const light = pageY(page, after)

        button.clicked()
        settle(() => shy.visible === true && Qt.colorEqual(shy.color, "#c1c3c8"))
        verify(shy.visible === true, "dark: .shy is not shown")
        verify(Qt.colorEqual(shy.color, "#c1c3c8"), "dark: .shy is painted " + shy.color)
        verify(Qt.colorEqual(after.color, "#c1c3c8"), "dark: #after is painted " + after.color)
        verify(kept.visible && Qt.colorEqual(kept.color, "#c1c3c8"),
               "dark: #kept is " + (kept.visible ? "painted " + kept.color : "hidden"))
        settle(() => pageY(page, after) > light)
        // Chromium: 34 px, .shy's 18 px line and the 16 px margin (#51).
        compare(pageY(page, after) - light, shy.height + 16,
                "dark: #after moved " + (pageY(page, after) - light) + " px for a .shy "
                + shy.height + " px tall and its 16 px margin")

        button.clicked()
        hidden(page, shy, "light")
        verify(Qt.colorEqual(after.color, "#23262f"), "light: #after is painted " + after.color)
        verify(kept.visible && Qt.colorEqual(kept.color, "#23262f"),
               "light: #kept is " + (kept.visible ? "painted " + kept.color : "hidden"))
        settle(() => pageY(page, after) === light)
        compare(pageY(page, after), light, "light: #after did not move back up")
    }
}
}
"##;

// Blocks the scheme hides under a parent it hides too, and a block a closed
// `<details>` folds away. Chromium, after the head script (`light`): `.box`
// is `display: none`, and `#inner` with it. `dark` shows `.box` and its
// `#sibling`, and its own rule keeps `#inner` out; `light` hides `.box`
// again; `dim` says nothing of either, so both show. The `<details>` is
// closed: its summary shows in every scheme and `#folded` in none, though
// `dark` says it is a block. Opened, `#folded` shows; `dim` hides it, and
// `dark` shows it again.
const NEST_PAGE: &str = r##"<style>
:root { --fg: #c1c3c8; }
:root[data-theme='light'] { --fg: #23262f; }
body { color: var(--fg); }
:root[data-theme='light'] .box { display: none; }
:root[data-theme='dark'] .box .inner { display: none; }
:root[data-theme='dark'] .fold { display: block; }
:root[data-theme='dim'] .fold { display: none; }
</style>
<script>document.documentElement.dataset.theme = 'light';</script>
<div class="box"><p class="inner"><em>Inner</em></p><p><em>Sibling</em></p></div>
<details id="d"><summary>Summary</summary><p class="fold"><em>Folded</em></p></details>
<button id="light">Light</button>
<button id="dark">Dark</button>
<button id="dim">Dim</button>
<button id="open">Open</button>
<script>
for (const name of ['light', 'dark', 'dim']) {
  document.getElementById(name).addEventListener('click', () => {
    document.documentElement.dataset.theme = name;
  });
}
document.getElementById('open').addEventListener('click', () => {
  const d = document.getElementById('d');
  d.open = !d.open;
});
</script>
"##;

const NEST_TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "RootSchemeNested"
    when: windowShown

    function find(item, test) {
        if (test(item))
            return item
        for (const child of item.children) {
            const got = find(child, test)
            if (got)
                return got
        }
        return null
    }

    function textOf(page, words) {
        return find(page, i => i.text !== undefined && i.font !== undefined && String(i.text).indexOf(words) >= 0)
    }

    function press(page, label) {
        const b = find(page, i => i.eldurTag === "button" && i.text === label)
        verify(b !== null, "no " + label + " button")
        b.clicked()
    }

    // Each item's `visible`, which is false under a hidden ancestor too, as
    // Chromium's boxes are. The scheme's settle can come after a fixed wait
    // on a loaded machine: wait a bounded time, then say what is wrong.
    function shown(items, want, step) {
        const off = () => Object.keys(want).filter(k => items[k].visible !== want[k])
        for (let waited = 0; waited < 40 && off().length > 0; ++waited)
            wait(50)
        const wrong = off()
        verify(wrong.length === 0, step + ": " + wrong.map(k => k + (want[k] ? " is hidden" : " is on screen")).join(", "))
    }

    function test_nested_and_folded_blocks_follow_scheme() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
        wait(50)
        const items = {}
        for (const [key, words] of [["inner", "Inner"], ["sibling", "Sibling"],
                                    ["summary", "Summary"], ["folded", "Folded"]]) {
            items[key] = textOf(page, words)
            verify(items[key] !== null, "no #" + key)
        }
        shown(items, { inner: false, sibling: false, summary: true, folded: false }, "load")
        press(page, "Dark")
        shown(items, { inner: false, sibling: true, summary: true, folded: false }, "dark")
        press(page, "Light")
        shown(items, { inner: false, sibling: false, summary: true, folded: false }, "light")
        // Neither rule: a hold `dark` left on `#inner` is gone.
        press(page, "Dim")
        shown(items, { inner: true, sibling: true, summary: true, folded: false }, "dim")
        press(page, "Dark")
        shown(items, { inner: false, sibling: true, summary: true, folded: false }, "dark again")
        press(page, "Open")
        shown(items, { inner: false, sibling: true, summary: true, folded: true }, "dark, open")
        press(page, "Dim")
        shown(items, { inner: true, sibling: true, summary: true, folded: false }, "dim, open")
        press(page, "Dark")
        shown(items, { inner: false, sibling: true, summary: true, folded: true }, "dark, open again")
        press(page, "Open")
        shown(items, { inner: false, sibling: true, summary: true, folded: false }, "dark, closed")
        press(page, "Light")
        shown(items, { inner: false, sibling: false, summary: true, folded: false }, "light, closed")
    }
}
}
"##;

// A `<details open>` a script makes, with `innerHTML` (`#made`) or with
// `createElement` and `setAttribute` (`#built`), was never folded: Chromium
// shows its paragraph, and a script's `style.display = 'none'` or `hidden`
// takes it off screen. The page keeps its rules for the runtime, but no
// script moves the root's attributes and no rule names a created element, so
// those are made from templates, as the static page's own are.
const MADE_PAGE: &str = r##"<style>
:root { --fg: #c1c3c8; }
:root[data-theme='light'] { --fg: #23262f; }
body { color: var(--fg); }
</style>
<div id="made-host"></div>
<div id="built-host"></div>
<button id="make">Make</button>
<button id="hide">Hide</button>
<script>
document.getElementById('make').addEventListener('click', () => {
  document.getElementById('made-host').innerHTML =
    '<details open><summary>Made summary</summary><p id="made"><em>Made inside</em></p></details>';
  const d = document.createElement('details');
  d.setAttribute('open', '');
  const s = document.createElement('summary');
  s.textContent = 'Built summary';
  const p = document.createElement('p');
  p.id = 'built';
  p.textContent = 'Built inside';
  d.append(s, p);
  document.getElementById('built-host').append(d);
});
document.getElementById('hide').addEventListener('click', () => {
  document.getElementById('made').style.display = 'none';
  document.getElementById('built').hidden = true;
});
</script>
"##;

const MADE_TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "RootSchemeMadeDetails"
    when: windowShown

    function find(item, test) {
        if (test(item))
            return item
        for (const child of item.children) {
            const got = find(child, test)
            if (got)
                return got
        }
        return null
    }

    function textOf(page, words) {
        return find(page, i => i.text !== undefined && i.font !== undefined && String(i.text).indexOf(words) >= 0)
    }

    function press(page, label) {
        const b = find(page, i => i.eldurTag === "button" && i.text === label)
        verify(b !== null, "no " + label + " button")
        b.clicked()
    }

    // Bounded, as the scheme's settle can come late on a loaded machine.
    function shown(page, want, step) {
        const off = () => Object.keys(want).filter(k => {
            const t = textOf(page, k)
            return !t || t.visible !== want[k]
        })
        for (let waited = 0; waited < 40 && off().length > 0; ++waited)
            wait(50)
        const wrong = off()
        verify(wrong.length === 0, step + ": " + wrong.map(k => k + (want[k] ? " is hidden" : " is on screen")).join(", "))
    }

    function test_a_script_made_open_details_follows_scripts() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
        wait(50)
        press(page, "Make")
        shown(page, { "Made summary": true, "Made inside": true, "Built summary": true, "Built inside": true }, "made")
        press(page, "Hide")
        shown(page, { "Made summary": true, "Made inside": false, "Built summary": true, "Built inside": false }, "hidden by a script")
    }
}
}
"##;

// An absolutely placed block, which a layer above the page paints, and an
// in-flow one, both in a block a script hides while the scheme changes. In
// Chromium, once the block shows again, each is as the scheme now says:
// hidden after `light`, shown after `dark`. `#kept` says when a scheme has
// settled: it is painted in the scheme's colour.
const SLOT_PAGE: &str = r##"<style>
:root { --fg: #c1c3c8; }
:root[data-theme='light'] { --fg: #23262f; }
body { color: var(--fg); }
.wrap { position: relative; height: 60px; }
.pos { position: absolute; top: 24px; left: 0; margin: 0; }
:root[data-theme='light'] .pos, :root[data-theme='light'] .flow { display: none; }
</style>
<script>document.documentElement.dataset.theme = 'dark';</script>
<div class="wrap" id="wrap"><p class="flow"><em>Flowing</em></p><p class="pos"><em>Placed</em></p></div>
<p id="kept"><em>Kept</em></p>
<button id="fold">Fold</button>
<button id="unfold">Unfold</button>
<button id="light">Light</button>
<button id="dark">Dark</button>
<script>
document.getElementById('fold').addEventListener('click', () => {
  document.getElementById('wrap').style.display = 'none';
});
document.getElementById('unfold').addEventListener('click', () => {
  document.getElementById('wrap').style.display = '';
});
for (const name of ['light', 'dark']) {
  document.getElementById(name).addEventListener('click', () => {
    document.documentElement.dataset.theme = name;
  });
}
</script>
"##;

const SLOT_TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "RootSchemeUnderHiddenParent"
    when: windowShown

    function find(item, test) {
        if (test(item))
            return item
        for (const child of item.children) {
            const got = find(child, test)
            if (got)
                return got
        }
        return null
    }

    function textOf(page, words) {
        return find(page, i => i.text !== undefined && i.font !== undefined && String(i.text).indexOf(words) >= 0)
    }

    function press(page, label) {
        const b = find(page, i => i.eldurTag === "button" && i.text === label)
        verify(b !== null, "no " + label + " button")
        b.clicked()
    }

    // Bounded, as the scheme's settle can come late on a loaded machine.
    function shown(page, want, step) {
        const off = () => Object.keys(want).filter(k => {
            const t = textOf(page, k)
            return !t || t.visible !== want[k]
        })
        for (let waited = 0; waited < 40 && off().length > 0; ++waited)
            wait(50)
        const wrong = off()
        verify(wrong.length === 0, step + ": " + wrong.map(k => k + (want[k] ? " is hidden" : " is on screen")).join(", "))
    }

    // The scheme settles after the click: unfolding before it would test
    // nothing under a hidden block.
    function settled(page, color, step) {
        const kept = textOf(page, "Kept")
        verify(kept !== null, "no #kept")
        for (let waited = 0; waited < 40 && !Qt.colorEqual(kept.color, color); ++waited)
            wait(50)
        verify(Qt.colorEqual(kept.color, color), step + ": #kept is " + kept.color)
    }

    function test_a_scheme_change_under_a_hidden_block_holds_once_it_shows() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
        wait(50)
        shown(page, { Flowing: true, Placed: true }, "load")
        press(page, "Fold")
        shown(page, { Flowing: false, Placed: false }, "folded")
        press(page, "Light")
        settled(page, "#23262f", "light")
        press(page, "Unfold")
        shown(page, { Flowing: false, Placed: false }, "light while folded, unfolded")
        press(page, "Fold")
        press(page, "Dark")
        settled(page, "#c1c3c8", "dark")
        press(page, "Unfold")
        shown(page, { Flowing: true, Placed: true }, "dark while folded, unfolded")
    }
}
}
"##;

// A rule names an attribute the script writes, but for a value it never
// writes: `.never` is counted as a block the scheme could hide, so it gets
// an id and its margins become cases on its `visible`. It never hides, so
// every block keeps Chromium's places at load and after each toggle:
// 16, 50, 84, 118 for 18 px lines and 16 px margins.
const NEVER_PAGE: &str = r##"<!doctype html>
<style>
:root[data-theme='sepia'] .never { display: none; }
</style>
<script>document.documentElement.dataset.theme = 'light';</script>
<p class="never">Top</p>
<p>First</p>
<p class="never">Middle</p>
<p>Next</p>
<button id="t">Toggle</button>
<script>
document.getElementById('t').addEventListener('click', () => {
  const r = document.documentElement;
  r.dataset.theme = r.dataset.theme === 'light' ? 'dark' : 'light';
});
</script>
"##;

const NEVER_TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "RootSchemeNever"
    when: windowShown

    function find(item, test) {
        if (test(item))
            return item
        for (const child of item.children) {
            const got = find(child, test)
            if (got)
                return got
        }
        return null
    }

    function textOf(page, words) {
        return find(page, i => i.text !== undefined && i.font !== undefined && String(i.text).indexOf(words) >= 0)
    }

    function pageY(page, item) {
        return item.mapToItem(page, 0, 0).y
    }

    function places(page, lines, step) {
        for (const line of lines)
            verify(line.visible, step + ": " + line.text + " is hidden")
        let y = pageY(page, lines[0])
        compare(y, 16, step + ": Top is at " + y)
        for (let i = 1; i < lines.length; ++i) {
            const gap = pageY(page, lines[i]) - pageY(page, lines[i - 1])
            compare(gap, lines[i - 1].height + 16,
                    step + ": " + lines[i].text + " is " + gap + " px below a line "
                    + lines[i - 1].height + " px tall")
        }
    }

    function test_margins_hold() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
        wait(50)
        const lines = ["Top", "First", "Middle", "Next"].map(w => textOf(page, w))
        for (let i = 0; i < lines.length; ++i)
            verify(lines[i] !== null, "no line " + i)
        const button = find(page, i => i.eldurTag === "button" && i.text === "Toggle")
        verify(button !== null, "no #t")
        places(page, lines, "load")
        for (const step of ["dark", "light"]) {
            mouseClick(button)
            wait(100)
            places(page, lines, step)
        }
    }
}
}
"##;

#[test]
fn a_root_attribute_repaints_inherited_text() {
    run(PAGE, TEST, "eldur-root-scheme");
}

#[test]
fn a_root_attribute_hides_and_shows_blocks() {
    run(SHY_PAGE, SHY_TEST, "eldur-root-scheme-shy");
}

#[test]
fn a_root_attribute_hides_nested_and_folded_blocks() {
    run(NEST_PAGE, NEST_TEST, "eldur-root-scheme-nest");
}

#[test]
fn a_script_made_open_details_is_not_folded() {
    run(MADE_PAGE, MADE_TEST, "eldur-root-scheme-made");
}

#[test]
fn a_root_attribute_holds_under_a_hidden_block() {
    run(SLOT_PAGE, SLOT_TEST, "eldur-root-scheme-slot");
}

#[test]
fn a_block_a_written_attribute_could_hide_keeps_its_margins() {
    run(NEVER_PAGE, NEVER_TEST, "eldur-root-scheme-never");
}

fn run(page: &str, test: &str, name: &str) {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(page, &options);
    let dir = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    std::fs::write(dir.join("tst_scheme.qml"), test).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_scheme.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    assert!(output.status.success(), "{text}");
    assert!(!text.contains("Warning:"), "{text}");
    // Qt's own warnings, such as a font's pixel size below 1.
    assert!(!text.contains("QWARN"), "{text}");
    assert!(!text.contains("Pixel size <= 0"), "{text}");
}
