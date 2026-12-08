//! A float among a paragraph's text leaves the paragraph whole: the float's
//! top is the top of the line its place in the text falls on, and that line
//! and the ones after it beside the float are shortened by it (CSS 2.2
//! §9.5.1 rule 6). A float that does not fit beside what is on that line
//! before it goes one line down. Lines are `<br>`-separated words, so where
//! they break does not depend on the fonts; the expected floats and line
//! edges are Chromium's for the same page (Range and element client rects),
//! relative to each paragraph (Chromium 158, Playwright with `--disable-gpu`,
//! for the paragraph that does not wrap, the boxes beside a
//! float and the floats whose margin box has no height).

mod support;

use eldur_convert::{Input, NoResources, Options, RootKind};

const PAGE: &str = r#"<!DOCTYPE html><html><head><style>
body{margin:0;font:16px/20px sans-serif}
.c{width:400px;display:flow-root}
.l{float:left;width:100px;height:30px;margin-right:10px;background:#ccc}
.r{float:right;width:100px;height:30px;margin-left:20px;background:#ccc}
p{margin:0}
.end{text-align:right}
.pad{width:200px;padding-right:20px}
.n{float:right;width:20px;height:20px;margin-right:-20px;background:#ccc}
.t{float:left;width:100px;height:60px;margin-right:10px;background:#ccc}
.ib{display:inline-block;width:10px;height:10px;background:#c00}
.z{float:right;width:20px;height:20px;margin-bottom:-20px;background:#ccc}
</style></head><body>
<div class="c"><p id="mid">aa<br>bb<span id="fmid" class="l"></span> cc<br>dd<br>ee</p></div>
<div class="c"><p id="first" class="end">ff<span id="ffirst" class="r"></span> gg<br>hh<br>ii</p></div>
<div class="c"><p id="after">aa<br><span id="fafter" class="l"></span>bb<br>cc</p></div>
<div class="c"><p id="last">aa<br>bb<span id="flast" class="l"></span></p></div>
<div class="c"><p id="full" class="end">xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx<span id="ffull" class="r"></span> yy<br>zz<br>ww</p></div>
<div class="c"><p id="neg" class="pad">aa<span id="fneg" class="n"></span> bb</p></div>
<div class="c"><p id="nowrap" style="white-space:nowrap">aa<br>bb<span id="fnowrap" class="r"></span> cc<br>dd</p></div>
<div class="c">aa<br>bb<span id="fboxes" class="t"></span> cc<div id="boxes"><span id="ib1" class="ib"></span>xx<br>yy<br><span id="ib3" class="ib"></span>zz<br>ww</div></div>
<div class="c"><p id="flat" class="end">aa<span id="fflat" class="z"></span> bb<br>cc</p></div>
<div class="c"><span id="fblock" class="z"></span><p id="below" class="end">dd<br>ee</p></div>
<script>
var named = ['mid', 'fmid', 'first', 'ffirst', 'after', 'fafter', 'last', 'flast', 'full', 'ffull', 'neg', 'fneg', 'nowrap', 'fnowrap', 'boxes', 'fboxes', 'ib1', 'ib3', 'flat', 'fflat', 'fblock', 'below']
  .map(function (id) { return document.getElementById(id); });
</script></body></html>"#;

const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "FloatAnchor"
    when: windowShown

    property var page
    // The paragraph's Texts: the parts before and after the float.
    function textOf(name) {
        const texts = []
        const walk = item => {
            if (item instanceof Text && item.visible && item.text.length > 0)
                texts.push(item)
            for (const child of item.children)
                walk(child)
        }
        walk(findChild(page, name))
        return texts
    }
    // The edges of paragraph `name`'s line boxes, from the paragraph's top
    // left: this handler runs after the page's own. A line the text before
    // the float and the text after it share is one line box, from the
    // left of the one to the right of the other.
    function lines(name) {
        const p = findChild(page, name)
        const boxes = []
        for (const text of textOf(name)) {
            // The last pass's lines: Qt may first lay the text out for its
            // natural width.
            const out = []
            const record = line => out[line.number] = { x: line.x, y: line.y, width: line.width }
            text.lineLaidOut.connect(record)
            text.forceLayout()
            text.lineLaidOut.disconnect(record)
            out.length = text.lineCount
            const at = text.mapToItem(p, text.leftPadding, text.topPadding)
            for (const l of out) {
                const y = Math.round(at.y + l.y)
                const left = at.x + l.x
                const right = left + l.width
                const same = boxes.find(b => Math.abs(b.y - y) < 1)
                if (same) {
                    same.left = Math.min(same.left, left)
                    same.right = Math.max(same.right, right)
                } else {
                    boxes.push({ y: y, left: left, right: right })
                }
            }
        }
        return boxes.sort((a, b) => a.y - b.y)
    }
    // The float's box from the paragraph's top left.
    function float(name, paragraph) {
        const f = findChild(page, name)
        const at = f.mapToItem(findChild(page, paragraph), 0, 0)
        return { x: at.x, y: at.y, width: f.width, height: f.height }
    }
    function near(a, b) { return Math.abs(a - b) < 1 }
    function edges(l, side, want) {
        return l.length === want.length && want.every((w, i) => near(l[i][side], w))
    }

    function init() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
    }

    function test_a_float_mid_paragraph_stands_on_its_line() {
        tryVerify(() => {
            const f = float("fmid", "mid")
            return near(f.x, 0) && near(f.y, 20)
                && edges(lines("mid"), "left", [0, 110, 110, 0])
        }, 2000, JSON.stringify([float("fmid", "mid"), lines("mid")]))
    }

    function test_a_float_on_the_first_line_shortens_it() {
        tryVerify(() => {
            const f = float("ffirst", "first")
            return near(f.x, 300) && near(f.y, 0)
                && edges(lines("first"), "right", [280, 280, 400])
        }, 2000, JSON.stringify([float("ffirst", "first"), lines("first")]))
    }

    function test_a_float_after_a_line_break_starts_the_next_line() {
        tryVerify(() => {
            const f = float("fafter", "after")
            return near(f.x, 0) && near(f.y, 20)
                && edges(lines("after"), "left", [0, 110, 110])
        }, 2000, JSON.stringify([float("fafter", "after"), lines("after")]))
    }

    function test_a_float_at_the_end_stands_on_the_last_line() {
        tryVerify(() => {
            const f = float("flast", "last")
            return near(f.x, 0) && near(f.y, 20)
                && edges(lines("last"), "left", [0, 110])
        }, 2000, JSON.stringify([float("flast", "last"), lines("last")]))
    }

    function test_a_float_that_does_not_fit_beside_its_line_goes_below_it() {
        tryVerify(() => {
            const f = float("ffull", "full")
            return near(f.x, 300) && near(f.y, 20)
                && edges(lines("full"), "right", [400, 280, 280])
        }, 2000, JSON.stringify([float("ffull", "full"), lines("full")]))
    }

    // A margin box of no width is still placed: Qt's positioners leave an
    // item of no width where it is, and hide it.
    function test_a_float_that_takes_no_room_stands_at_its_side() {
        tryVerify(() => {
            const f = float("fneg", "neg")
            return near(f.x, 200) && near(f.y, 0) && findChild(page, "fneg").parent.visible
                && edges(lines("neg"), "left", [0])
        }, 2000, JSON.stringify([float("fneg", "neg"), lines("neg")]))
    }

    // Text that does not wrap still has lines a float stands on, which Qt
    // lays out at its largest width, far wider than the box.
    function test_a_float_in_text_that_does_not_wrap_stands_on_its_line() {
        tryVerify(() => {
            const f = float("fnowrap", "nowrap")
            return near(f.x, 300) && near(f.y, 20)
                && edges(lines("nowrap"), "left", [0, 0, 0])
        }, 2000, JSON.stringify([float("fnowrap", "nowrap"), lines("nowrap")]))
    }

    // Lines that hold boxes, in a block below the anchor's line, are
    // shortened by the float where it stands once the text before it is
    // laid out, not where it stood before that.
    function test_lines_with_boxes_beside_an_anchored_float_follow_it() {
        const at = name => findChild(page, name).mapToItem(findChild(page, "boxes"), 0, 0)
        tryVerify(() => near(at("ib1").x, 110) && near(at("ib3").x, 0)
            && near(at("ib3").y - at("ib1").y, 40),
            2000, JSON.stringify([at("ib1"), at("ib3"), float("fboxes", "boxes")]))
    }

    // A margin box of no height takes no room beside the lines, but the
    // float in it still shows where it stands: Qt's positioners do not
    // place an item of no height.
    function test_a_float_whose_margin_box_has_no_height_still_shows() {
        const shows = name => {
            for (let item = findChild(page, name); item; item = item.parent)
                if (!item.visible)
                    return false
            return true
        }
        // The float before the paragraph is no child of its Text, so it is
        // measured from the Text's box: the Text draws its glyphs shifted
        // by a transform that is no part of that box.
        const beside = (name, paragraph) => {
            const p = findChild(page, paragraph)
            const f = findChild(page, name)
            const at = f.mapToItem(p.parent, 0, 0)
            return { x: at.x - p.x, y: at.y - p.y, width: f.width, height: f.height }
        }
        tryVerify(() => {
            const f = float("fflat", "flat")
            const g = beside("fblock", "below")
            return near(f.x, 380) && near(f.y, 0) && shows("fflat")
                && near(g.x, 380) && near(g.y, 0) && shows("fblock")
                && edges(lines("flat"), "right", [400, 400])
                && edges(lines("below"), "right", [400, 400])
        }, 2000, JSON.stringify([float("fflat", "flat"), beside("fblock", "below"),
                                 shows("fflat"), shows("fblock"), lines("flat"), lines("below")]))
    }
}
}
"##;

#[test]
fn floats_stand_on_the_line_of_their_place_in_the_text_as_in_chromium() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = eldur_convert::convert(
        &Input {
            html: PAGE.to_owned(),
            url: "/page/index.html".to_owned(),
        },
        &options,
        &mut NoResources,
    );
    let dir = std::env::temp_dir().join(format!("eldur-float-anchor-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    std::fs::write(dir.join("tst_float_anchor.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_float_anchor.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
        out.main_qml().unwrap_or_default()
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    assert!(output.status.success(), "{text}");
    assert!(!text.contains("recursive"), "{text}");
    assert!(!text.contains("Binding loop"), "{text}");
}
