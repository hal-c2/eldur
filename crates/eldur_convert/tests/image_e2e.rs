//! `<img>` becomes an `Image` of a copy of the file under `assets/`, sized
//! as Chromium sizes it: intrinsic size, one given dimension and the
//! aspect ratio, percentage widths, and padding and borders around the
//! image. Sizes are run in qmltestrunner against Chromium's.

mod support;

use std::path::Path;

use eldur_convert::{Input, Options, Resource, Resources, RootKind};

const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="220" viewBox="0 0 320 220"><rect width="320" height="220" fill="#9cc3d5"/></svg>"##;

const PAGE: &str = r#"<!DOCTYPE html><html><head><style>img{display:block}</style></head><body style="margin:0">
<img id="a" src="harbour.svg" alt="Harbour">
<div style="width:500px"><img id="b" src="harbour.svg" style="width:100%"></div>
<img id="c" src="harbour.svg" width="160">
<img id="d" src="harbour.svg" style="height:110px">
<img id="e" src="harbour.svg" style="width:200px;height:50px">
<div style="width:200px"><img id="f" src="harbour.svg" style="width:100%;border:1px solid red;border-radius:8px;box-sizing:border-box"></div>
<div style="width:300px"><img id="g" src="harbour.svg" style="max-width:100%;padding:4px"></div>
<div style="display:flex"><a href="/"><img id="h" src="harbour.svg" style="max-width:100%"></a></div>
<div style="display:flex;width:200px"><a href="/"><img id="i" src="harbour.svg" style="max-width:100%"></a></div>
<div style="display:flex"><a href="/"><img id="j" src="harbour.svg" style="width:128px;max-width:100%"></a></div>
<div style="display:flex;width:100px"><a href="/"><img id="k" src="harbour.svg" style="width:128px;max-width:100%"></a></div>
<script>
// Named so that they get an objectName the test can find.
var named = [document.getElementById('a'),
  document.getElementById('b'),
  document.getElementById('c'),
  document.getElementById('d'),
  document.getElementById('e'),
  document.getElementById('f'),
  document.getElementById('g'),
  document.getElementById('h'),
  document.getElementById('i'),
  document.getElementById('j'),
  document.getElementById('k')];
</script></body></html>"#;

/// Chromium, `getBoundingClientRect()` at 1280×800.
const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "Images"
    when: windowShown

    property var page
    function find(name) { return findChild(page, name) }
    function box(name) {
        const item = find(name)
        const p = item.parent.mapToItem(page, item.x, item.y)
        return [p.x, p.y, item.width, item.height]
    }
    // Qt Layouts round each cell up to whole pixels, so the y of a box
    // below a fractional height drifts by up to a pixel per box above it;
    // the size itself is exact.
    function compareBox(name, expected, drift) {
        const b = box(name)
        compare([b[0], b[2], b[3]], [expected[0], expected[2], expected[3]])
        fuzzyCompare(b[1], expected[1], drift === undefined ? 1.5 : drift)
    }

    function init() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
    }

    function test_intrinsic_size() {
        compareBox("a", [0, 0, 320, 220])
    }

    function test_percentage_width_keeps_the_ratio() {
        compareBox("b", [0, 220, 500, 343.75])
    }

    function test_one_dimension_keeps_the_ratio() {
        compareBox("c", [0, 563.75, 160, 110])
        compareBox("d", [0, 673.75, 160, 110])
    }

    function test_both_dimensions_stretch() {
        compareBox("e", [0, 783.75, 200, 50])
    }

    function test_border_box_percentage() {
        compareBox("f", [0, 833.75, 200, 138.125])
    }

    function test_max_width_with_padding() {
        compareBox("g", [0, 971.875, 308, 214.25])
    }

    // The item is as wide as its content, so the percentage is cyclic: it
    // does not cap the image's own width, only the item's final one.
    function test_max_width_in_a_shrink_to_fit_item() {
        // b, f and g above round up by 0.25 + 0.875 + 0.75.
        compareBox("h", [0, 1186.125, 320, 220], 1.875)
        compareBox("i", [0, 1406.125, 200, 137.5], 1.875)
        // And i by 0.5.
        compareBox("j", [0, 1543.625, 128, 88], 2.375)
        compareBox("k", [0, 1631.625, 100, 68.75], 2.375)
    }
}
}
"##;

struct Files;

impl Resources for Files {
    fn read(&mut self, url: &str, _base: &str) -> Option<Resource> {
        (url == "harbour.svg").then(|| Resource {
            resolved: "/page/harbour.svg".to_owned(),
            bytes: SVG.as_bytes().to_vec(),
        })
    }
}

fn convert() -> eldur_convert::Output {
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    eldur_convert::convert(
        &Input {
            html: PAGE.to_owned(),
            url: "/page/index.html".to_owned(),
        },
        &options,
        &mut Files,
    )
}

#[test]
fn image_is_copied_to_assets() {
    let out = convert();
    let asset = out
        .files
        .iter()
        .find(|f| f.path == Path::new("assets/harbour.svg"))
        .expect("assets/harbour.svg is written");
    assert_eq!(asset.contents, SVG.as_bytes());
    // One copy however often the page uses it.
    assert_eq!(
        out.files
            .iter()
            .filter(|f| f.path.starts_with("assets"))
            .count(),
        1
    );
    let qml = out.main_qml().expect("Main.qml");
    assert!(qml.contains("source: \"assets/harbour.svg\""), "{qml}");
    assert!(qml.contains("Accessible.name: \"Harbour\""), "{qml}");
}

#[test]
fn image_sizes_match_chromium() {
    if support::no_qt() {
        return;
    }
    let out = convert();
    let dir = std::env::temp_dir().join(format!("eldur-image-{}", std::process::id()));
    run(&dir, &out, "tst_image.qml", TEST);
}

const WIDE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="200"><rect width="400" height="200" fill="#c60"/></svg>"##;

/// `width`/`height` attributes are presentational hints (HTML §15.4.3):
/// any author rule beats them, `height: auto` and a layered rule included,
/// and they parse as dimension values (`80px`, ` 30.5`, `50%`).
const HINTS_PAGE: &str = r#"<!doctype html><html><head><style>
body { margin: 0 }
img { display: block }
@layer base { .auto { height: auto } }
</style></head><body>
<div style="width:300px"><img id=h src="wide.svg" width="400" height="400" style="width:100%;height:auto"></div>
<div id=after style="height:10px"></div>
<img id=i src="wide.svg" width="100" height="100">
<img id=j src="wide.svg" height="100">
<img id=k class=auto src="wide.svg" width="120" height="400">
<div style="width:300px"><img id=l src="wide.svg" width="50%"></div>
<img id=m src="wide.svg" width="80px" height=" 30.5">
<script>
// Named so that they get an objectName the test can find.
var named = [document.getElementById('h'), document.getElementById('after'), document.getElementById('i'), document.getElementById('j'), document.getElementById('k'), document.getElementById('l'), document.getElementById('m')];
</script></body></html>"#;

/// Chromium, `getBoundingClientRect()` at 1280×800.
const HINTS_TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "ImageHints"
    when: windowShown

    property var page
    function box(name) {
        const item = findChild(page, name)
        verify(item, name)
        const p = item.mapToItem(page, 0, 0)
        return [p.x, p.y, item.width, item.height]
    }
    // Qt Layouts round each cell up to whole pixels: y within a pixel.
    function compareBox(name, expected) {
        const b = box(name)
        compare([b[0], b[2], b[3]], [expected[0], expected[2], expected[3]], name)
        fuzzyCompare(b[1], expected[1], 1.5, name + " y")
    }

    function init() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
    }

    function test_author_rules_beat_the_attributes() {
        compareBox("h", [0, 0, 300, 150])
        compareBox("after", [0, 150, 1280, 10])
        compareBox("i", [0, 160, 100, 100])
        compareBox("j", [0, 260, 200, 100])
        compareBox("k", [0, 360, 120, 60])
        compareBox("l", [0, 420, 150, 75])
        compareBox("m", [0, 495, 80, 30.5])
    }
}
}
"##;

struct Wide;

impl Resources for Wide {
    fn read(&mut self, url: &str, _base: &str) -> Option<Resource> {
        (url == "wide.svg").then(|| Resource {
            resolved: "/page/wide.svg".to_owned(),
            bytes: WIDE.as_bytes().to_vec(),
        })
    }
}

#[test]
fn image_attributes_are_hints_as_in_chromium() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = eldur_convert::convert(
        &Input {
            html: HINTS_PAGE.to_owned(),
            url: "/page/index.html".to_owned(),
        },
        &options,
        &mut Wide,
    );
    let dir = std::env::temp_dir().join(format!("eldur-image-hints-{}", std::process::id()));
    run(&dir, &out, "tst_image_hints.qml", HINTS_TEST);
}

/// An SVG with no `width`, `height` or `viewBox`: no natural size and no
/// natural ratio, so only the `img` attributes can give it a ratio.
const BARE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg"><rect width="1000" height="1000" fill="#c60"/></svg>"##;

/// The attributes map to `aspect-ratio` through the same rule they are
/// hints with (HTML §15.4.3, §2.3.4.4): `80junk` is 80, `60e1` is 60, `45.`
/// is 45, while `+80`, a percentage or a zero gives no ratio. A natural
/// width or height the file lacks is the default object size's, 300×150
/// (CSS 2.2 §10.3.2, §10.6.2); a zero one is kept.
const BARE_PAGE: &str = r##"<!doctype html><html><head><style>
body { margin: 0 }
img, svg { display: block }
</style></head><body>
<img id=n src="bare.svg" width="80junk" height="40" style="height:auto">
<img id=o src="bare.svg" width="80" height="40.5px" style="width:auto">
<img id=p src="bare.svg" width=" 120" height="60e1" style="height:auto">
<img id=q src="bare.svg" width="90" height="45." style="height:auto">
<div style="width:300px"><img id=r src="bare.svg" width="50%" height="40" style="height:auto"></div>
<img id=s src="bare.svg" width="80" height="0" style="height:auto">
<img id=t src="bare.svg" width="+80" height="40" style="height:auto">
<img id=za src="z80x0.svg">
<img id=zb src="z0x80.svg">
<img id=zc src="w80.svg">
<img id=zd src="h60.svg">
<img id=ze src="pct.svg">
<img id=zf src="z0vb.svg">
<img id=zg src="z80x0.svg" width="100">
<img id=zh src="w80.svg" width="100" height="50" style="height:auto">
<img id=zi src="z80x0.svg" width="100" height="50" style="height:auto">
<img id=zj src="z00vb.svg">
<img id=zk src="z040vb.svg">
<img id=zl src="w0vb.svg">
<img id=zm src="h0vb.svg">
<img id=zn src="z040vb.svg" style="width:100px">
<img id=zo src="both.svg">
<img id=zp src="both.svg" style="width:100px">
<img id=zq src="negw-vb.svg">
<img id=zr src="negh-vb.svg">
<img id=zs src="vb-0w.svg">
<img id=zt src="vb-negh.svg">
<img id=zu src="vb-negw.svg">
<img id=zv src="negwh.svg">
<img id=zw src="vb-negw.svg" style="width:100px">
<svg id=ia xmlns="http://www.w3.org/2000/svg" width="-80" height="40" viewBox="0 0 20 10"><rect width="20" height="10" fill="#c60"/></svg>
<svg id=ib xmlns="http://www.w3.org/2000/svg" width="80" height="-40" viewBox="0 0 20 10"><rect width="20" height="10" fill="#c60"/></svg>
<svg id=ic xmlns="http://www.w3.org/2000/svg" width="-80" height="-40"><rect width="20" height="10" fill="#c60"/></svg>
<svg id=ie xmlns="http://www.w3.org/2000/svg"><rect width="20" height="10" fill="#c60"/></svg>
<svg id=ig xmlns="http://www.w3.org/2000/svg" width="-80"><rect width="20" height="10" fill="#c60"/></svg>
<svg id=ih xmlns="http://www.w3.org/2000/svg" width="-80" height="40"><rect width="20" height="10" fill="#c60"/></svg>
<svg id=ij xmlns="http://www.w3.org/2000/svg" width="80"><rect width="20" height="10" fill="#c60"/></svg>
<svg id=ik xmlns="http://www.w3.org/2000/svg" width="-80" viewBox="0 0 20 10"><rect width="20" height="10" fill="#c60"/></svg>
<svg id=ja xmlns="http://www.w3.org/2000/svg" width="80" style="width:200px"><rect width="20" height="10" fill="#c60"/></svg>
<svg id=jb xmlns="http://www.w3.org/2000/svg" style="width:50%"><rect width="20" height="10" fill="#c60"/></svg>
<svg id=jc xmlns="http://www.w3.org/2000/svg" width="80" height="40" style="width:200px;height:auto"><rect width="20" height="10" fill="#c60"/></svg>
<svg id=jd xmlns="http://www.w3.org/2000/svg" width="80" height="40" viewBox="0 0 20 20" style="width:200px;height:auto"><rect width="20" height="10" fill="#c60"/></svg>
<svg id=je xmlns="http://www.w3.org/2000/svg" width="80" height="0" style="width:200px;height:auto"><rect width="20" height="10" fill="#c60"/></svg>
<svg id=jf xmlns="http://www.w3.org/2000/svg" width="-80" height="40" style="width:200px;height:auto"><rect width="20" height="10" fill="#c60"/></svg>
<svg id=jg xmlns="http://www.w3.org/2000/svg" width="100%"><rect width="20" height="10" fill="#c60"/></svg>
<svg id=jh xmlns="http://www.w3.org/2000/svg" width="100%" height="40"><rect width="20" height="10" fill="#c60"/></svg>
<svg id=ji xmlns="http://www.w3.org/2000/svg" width="100%" viewBox="0 0 20 10"><rect width="20" height="10" fill="#c60"/></svg>
<svg id=jj xmlns="http://www.w3.org/2000/svg" width="50%" height="100%"><rect width="20" height="10" fill="#c60"/></svg>
<svg id=jk xmlns="http://www.w3.org/2000/svg" width="80" height="100%"><rect width="20" height="10" fill="#c60"/></svg>
<script>
// Named so that they get an objectName the test can find.
var named = "n o p q r s t za zb zc zd ze zf zg zh zi zj zk zl zm zn zo zp zq zr zs zt zu zv zw ia ib ic ie ig ih ij ik ja jb jc jd je jf jg jh ji jj jk".split(" ").map(function (id) { return document.getElementById(id) });
</script></body></html>"##;

/// Chromium, `getBoundingClientRect()` at 1280×800.
const BARE_TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "ImageRatioAttributes"
    when: windowShown

    property var page
    function box(name) {
        const item = findChild(page, name)
        verify(item, name)
        const p = item.mapToItem(page, 0, 0)
        return [p.x, p.y, item.width, item.height]
    }
    // Qt Layouts round each cell up to whole pixels: y within a pixel.
    function compareBox(name, expected) {
        const b = box(name)
        compare([b[0], b[2], b[3]], [expected[0], expected[2], expected[3]], name)
        fuzzyCompare(b[1], expected[1], 1.5, name + " y")
    }

    function init() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
    }

    function test_attributes_give_the_ratio_as_dimension_values() {
        compareBox("n", [0, 0, 80, 40])
        compareBox("o", [0, 40, 80, 40.5])
        compareBox("p", [0, 80.5, 120, 60])
        compareBox("q", [0, 140.5, 90, 45])
    }

    function test_no_ratio_takes_the_default_size() {
        compareBox("r", [0, 185.5, 150, 150])
        compareBox("s", [0, 335.5, 80, 150])
        compareBox("t", [0, 485.5, 300, 150])
    }

    function test_zero_and_single_natural_dimensions() {
        compareBox("za", [0, 635.5, 80, 0])
        compareBox("zb", [0, 635.5, 0, 80])
        compareBox("zc", [0, 715.5, 80, 150])
        compareBox("zd", [0, 865.5, 300, 60])
        compareBox("ze", [0, 925.5, 300, 40])
        compareBox("zf", [0, 965.5, 80, 40])
        compareBox("zg", [0, 1005.5, 100, 0])
        compareBox("zh", [0, 1005.5, 100, 50])
        compareBox("zi", [0, 1055.5, 100, 50])
    }

    function test_zero_lengths_beside_a_view_box() {
        compareBox("zj", [0, 1105.5, 0, 0])
        compareBox("zk", [0, 1105.5, 0, 0])
        compareBox("zl", [0, 1105.5, 0, 0])
        compareBox("zm", [0, 1105.5, 0, 0])
        compareBox("zn", [0, 1105.5, 100, 50])
        compareBox("zo", [0, 1155.5, 80, 20])
        compareBox("zp", [0, 1175.5, 100, 25])
    }

    // A negative length is a zero one; a viewBox with a zero or negative
    // size is no viewBox.
    function test_negative_lengths_and_empty_view_boxes() {
        compareBox("zq", [0, 1200.5, 0, 0])
        compareBox("zr", [0, 1200.5, 80, 40])
        compareBox("zs", [0, 1240.5, 80, 150])
        compareBox("zt", [0, 1390.5, 80, 150])
        compareBox("zu", [0, 1540.5, 300, 150])
        compareBox("zv", [0, 1690.5, 0, 0])
        compareBox("zw", [0, 1690.5, 100, 150])
    }

    // Inline, a negative length is no size but a zero natural length: a
    // viewBox carries the other side over (80×40), else the side is 0; a
    // missing length is the default object size's.
    function test_inline_svg_negative_lengths() {
        compareBox("ia", [0, 1840.5, 80, 40])
        compareBox("ib", [0, 1880.5, 80, 40])
        compareBox("ic", [0, 1920.5, 0, 0])
        compareBox("ie", [0, 1920.5, 300, 150])
        compareBox("ig", [0, 2070.5, 0, 150])
        compareBox("ih", [0, 2220.5, 0, 40])
        compareBox("ij", [0, 2260.5, 80, 150])
        compareBox("ik", [0, 2410.5, 0, 0])
    }

    // CSS over an inline svg's own lengths: a side CSS leaves auto takes the
    // natural length or the default one, and only two positive lengths (or
    // a viewBox) give a ratio, never a filled-in default.
    function test_inline_svg_under_css() {
        compareBox("ja", [0, 2410.5, 200, 150])
        compareBox("jb", [0, 2560.5, 640, 150])
        compareBox("jc", [0, 2710.5, 200, 100])
        compareBox("jd", [0, 2810.5, 200, 100])
        compareBox("je", [0, 2910.5, 200, 0])
        compareBox("jf", [0, 2910.5, 200, 40])
    }

    // Percentage attributes are CSS through the presentation hints: the
    // width fills the column, a percentage height of an auto-height block
    // is auto, and only a viewBox gives the filled width a height.
    function test_inline_svg_percentage_attributes() {
        compareBox("jg", [0, 2950.5, 1280, 150])
        compareBox("jh", [0, 3100.5, 1280, 40])
        compareBox("ji", [0, 3140.5, 1280, 640])
        compareBox("jj", [0, 3780.5, 640, 150])
        compareBox("jk", [0, 3930.5, 80, 150])
    }
}
}
"##;

/// SVG files with a zero or a single natural dimension (SVG 2 §8.2).
const SVG_FILES: [(&str, &str); 17] = [
    ("z80x0.svg", r#"width="80" height="0""#),
    ("z0x80.svg", r#"width="0" height="80""#),
    ("w80.svg", r#"width="80""#),
    ("h60.svg", r#"height="60""#),
    ("pct.svg", r#"width="50%" height="40""#),
    ("z0vb.svg", r#"width="80" height="0" viewBox="0 0 20 10""#),
    ("z00vb.svg", r#"width="0" height="0" viewBox="0 0 20 10""#),
    ("z040vb.svg", r#"width="0" height="40" viewBox="0 0 20 10""#),
    ("w0vb.svg", r#"width="0" viewBox="0 0 20 10""#),
    ("h0vb.svg", r#"height="0" viewBox="0 0 20 10""#),
    ("both.svg", r#"width="80" height="20" viewBox="0 0 20 10""#),
    (
        "negw-vb.svg",
        r#"width="-80" height="40" viewBox="0 0 20 10""#,
    ),
    (
        "negh-vb.svg",
        r#"width="80" height="-40" viewBox="0 0 20 10""#,
    ),
    ("vb-0w.svg", r#"width="80" viewBox="0 0 0 10""#),
    ("vb-negh.svg", r#"width="80" viewBox="0 0 20 -10""#),
    ("vb-negw.svg", r#"viewBox="0 0 -20 10""#),
    ("negwh.svg", r#"width="-80" height="-40""#),
];

struct Bare;

impl Resources for Bare {
    fn read(&mut self, url: &str, _base: &str) -> Option<Resource> {
        let bytes = if url == "bare.svg" {
            BARE.to_owned()
        } else {
            let (_, attrs) = SVG_FILES.iter().find(|(name, _)| *name == url)?;
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" {attrs}><rect width="1000" height="1000" fill="#c60"/></svg>"##
            )
        };
        Some(Resource {
            resolved: format!("/page/{url}"),
            bytes: bytes.into_bytes(),
        })
    }
}

fn convert_bare() -> eldur_convert::Output {
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    eldur_convert::convert(
        &Input {
            html: BARE_PAGE.to_owned(),
            url: "/page/index.html".to_owned(),
        },
        &options,
        &mut Bare,
    )
}

/// The emitted `implicitWidth`/`implicitHeight` of `<img id=…>`.
fn implicit_size(qml: &str, id: &str) -> (String, String) {
    let start = qml
        .find(&format!("// <img id=\"{id}\">"))
        .unwrap_or_else(|| panic!("no img {id} in\n{qml}"));
    let block = &qml[start..];
    let value = |name: &str| {
        let at = block.find(&format!("{name}: ")).expect(name) + name.len() + 2;
        block[at..].lines().next().unwrap_or_default().to_owned()
    };
    (value("implicitWidth"), value("implicitHeight"))
}

#[test]
fn ratio_attributes_are_dimension_values() {
    let out = convert_bare();
    let qml = out.main_qml().expect("Main.qml");
    let size = |w: &str, h: &str| (w.to_owned(), h.to_owned());
    assert_eq!(implicit_size(qml, "n"), size("80", "40"), "80junk is 80");
    assert_eq!(implicit_size(qml, "p"), size("120", "60"), "60e1 is 60");
    assert_eq!(implicit_size(qml, "q"), size("90", "45"), "45. is 45");
    assert_eq!(
        implicit_size(qml, "t"),
        size("300", "150"),
        "+80 is no width"
    );
    assert_eq!(
        implicit_size(qml, "za"),
        size("80", "0"),
        "a zero height is kept"
    );
    assert_eq!(implicit_size(qml, "zc"), size("80", "150"), "only a width");
    assert_eq!(
        implicit_size(qml, "zj"),
        size("0", "0"),
        "zeros and a viewBox"
    );
    assert_eq!(
        implicit_size(qml, "zq"),
        size("0", "0"),
        "a negative width is a zero one"
    );
    assert_eq!(
        implicit_size(qml, "zv"),
        size("0", "0"),
        "negative lengths are zeros"
    );
    assert_eq!(
        implicit_size(qml, "zs"),
        size("80", "150"),
        "a zero-width viewBox is none"
    );
}

/// A remote image is not read, nor is the size of a `data:` one whose file
/// is cut short, so the converter has no natural size for it and gives it
/// none: the 300×150 default is for a file that was read and lacks a
/// dimension. Qt's `Image` sizes it once loaded.
#[test]
fn unread_images_take_no_default_size() {
    let html = r#"<!doctype html><html><head><style>body{margin:0} img{display:block}</style></head><body>
<img id=remote src="https://example.com/a.png" width="120">
<img id=inline src="data:image/png;base64,iVBORw0KGgo=">
<script>var named = [document.getElementById('remote'), document.getElementById('inline')];</script>
</body></html>"#;
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = eldur_convert::convert(
        &Input {
            html: html.to_owned(),
            url: "/page/index.html".to_owned(),
        },
        &options,
        &mut Bare,
    );
    let qml = out.main_qml().expect("Main.qml");
    let size = |w: &str, h: &str| (w.to_owned(), h.to_owned());
    assert_eq!(implicit_size(qml, "remote"), size("120", "0"));
    assert_eq!(implicit_size(qml, "inline"), size("0", "0"));
}

#[test]
fn image_ratio_attributes_match_chromium() {
    if support::no_qt() {
        return;
    }
    let out = convert_bare();
    let dir = std::env::temp_dir().join(format!("eldur-image-bare-{}", std::process::id()));
    run(&dir, &out, "tst_image_bare.qml", BARE_TEST);
}

/// Writes `out` and `test` to `dir` and runs the test in qmltestrunner.
fn run(dir: &Path, out: &eldur_convert::Output, name: &str, test: &str) {
    std::fs::create_dir_all(dir).expect("temp dir");
    for file in &out.files {
        let path = dir.join(&file.path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("asset dir");
        std::fs::write(path, &file.contents).expect("write output");
    }
    std::fs::write(dir.join(name), test).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join(name))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
        out.main_qml().unwrap_or_default()
    );
    std::fs::remove_dir_all(dir).expect("remove temp dir");
    assert!(output.status.success(), "{text}");
}

/// An inline `<svg>` with neither size nor `viewBox` has no ratio of its own,
/// even once its file is written at a box with one: `height: auto` beside a
/// clamped `width` keeps the 150 default, as in Chromium.
#[test]
fn an_inline_svg_box_lends_it_no_ratio() {
    let html = r#"<!doctype html><html><head><style>body{margin:0} svg{display:block}</style></head><body>
<svg id=m xmlns="http://www.w3.org/2000/svg" style="width:200px;height:auto;max-width:100px"><rect width="50" height="50" fill="red"/></svg>
<script>var named = [document.getElementById('m')];</script>
</body></html>"#;
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = eldur_convert::convert(
        &Input {
            html: html.to_owned(),
            url: "/page/index.html".to_owned(),
        },
        &options,
        &mut Bare,
    );
    let qml = out.main_qml().expect("Main.qml");
    assert!(
        !qml.contains("0.75"),
        "no ratio from the written box:\n{qml}"
    );
}

/// An inline `<svg>`'s natural size is read past an attribute holding `>`:
/// the `viewBox` after it still gives the ratio, so `height: 40px` is 80 wide.
#[test]
fn an_inline_svg_ratio_is_read_past_a_greater_than() {
    let html = r#"<!doctype html><html><head><style>body{margin:0} svg{display:block}</style></head><body>
<svg xmlns="http://www.w3.org/2000/svg" width="&gt;" viewBox="0 0 20 10" style="width:auto;height:40px"><rect width="20" height="10" fill="red"/></svg>
</body></html>"#;
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = eldur_convert::convert(
        &Input {
            html: html.to_owned(),
            url: "/page/index.html".to_owned(),
        },
        &options,
        &mut Bare,
    );
    let qml = out.main_qml().expect("Main.qml");
    assert!(
        qml.contains("implicitWidth: 80") && qml.contains("implicitHeight: 40"),
        "80x40 from the viewBox:\n{qml}"
    );
}
