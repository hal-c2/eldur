//! `aspect-ratio` gives a box with an `auto` height its height from its
//! width (CSS Sizing 4 §5.1), clamped by `max-height`; with
//! `box-sizing: content-box` the ratio is the content box's. Run in
//! qmltestrunner against Chromium's `getBoundingClientRect()` at 1280×800.

mod support;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r#"<!doctype html><html><head><style>
body { margin: 0 }
.r { aspect-ratio: 0.8/1; width: 100%; max-width: 532px; max-height: 665px; background: #c33; box-sizing: border-box }
</style></head><body>
<div style="width:400px"><div id=a class=r></div></div>
<div style="width:1000px"><div id=b class=r></div></div>
<div style="display:flex;align-items:flex-start;justify-content:center;width:1000px"><div id=c1 style="width:250px;height:20px;flex-shrink:0;background:#999"></div><div id=c class=r></div><div id=c3 style="width:136px;height:40px;flex-shrink:0;background:#999"></div></div>
<div id=d style="aspect-ratio:2;width:200px;padding:10px;background:#36c"></div>
<div style="display:flex;flex-direction:column;align-items:flex-start;width:400px"><div id=g style="width:200px;aspect-ratio:1;flex:0 1 100px;background:#999"></div><div id=h style="width:200px;aspect-ratio:2;min-height:0;flex:0 1 30px;background:#c33"></div><div id=i style="width:200px;aspect-ratio:2;background:#36c"></div><div id=j style="width:200px;aspect-ratio:1;flex:0 1 100px;overflow:auto;background:#999"></div></div>
<div id=k style="width:100px;aspect-ratio:1;background:#c33"><div style="width:50px;height:200px;background:#999"></div></div>
<div id=k2 style="width:100px;height:20px;background:#36c"></div>
<div style="display:flex;flex-direction:column;align-items:flex-start;width:400px"><div id=l style="width:200px;aspect-ratio:1;flex:0 1 100px;background:#999"><div style="width:10px;height:300px;min-height:300px;background:#c33"></div></div></div>
<div style="width:100px"><svg id=m viewBox="0 0 10 10" style="display:block;width:200px;max-width:100%;aspect-ratio:1"><rect width=10 height=10 fill=blue /></svg></div>
<script>var named = ["a","b","c1","c","c3","d","g","h","i","j","k","k2","l","m"].map(i => document.getElementById(i));</script>
</body></html>"#;

/// Chromium's boxes, as x, y, width, height.
const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "AspectRatio"
    when: windowShown

    property var page

    function init() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
    }

    function box(id, x, y, w, h) {
        const item = findChild(page, id)
        verify(item, id)
        const p = item.mapToItem(page, 0, 0)
        compare([id, p.x, p.y, item.width, item.height], [id, x, y, w, h])
    }

    function test_a_block_takes_its_height_from_its_width() {
        box("a", 0, 0, 400, 500)
    }

    function test_its_width_is_held_by_max_width() {
        box("b", 0, 500, 532, 665)
    }

    function test_a_flex_item_takes_its_height_from_its_width() {
        box("c1", 41, 1165, 250, 20)
        box("c", 291, 1165, 532, 665)
        box("c3", 823, 1165, 136, 40)
    }

    function test_the_ratio_is_the_content_boxs() {
        box("d", 0, 1830, 220, 120)
    }

    // A column's flex basis sets the height; the ratio is only the
    // automatic minimum, which an explicit `min-height` replaces.
    function test_a_column_basis_gives_way_only_to_the_ratios_minimum() {
        box("g", 0, 1950, 200, 200)
        box("h", 0, 2150, 200, 30)
        box("i", 0, 2180, 200, 100)
    }

    // A scroll container has no automatic minimum: its basis holds.
    function test_a_scrolling_column_item_keeps_its_basis() {
        box("j", 0, 2280, 200, 100)
    }

    // Taller content is the automatic minimum: the box grows to hold it.
    function test_taller_content_makes_the_box_taller() {
        box("k", 0, 2380, 100, 200)
        box("k2", 0, 2580, 100, 20)
    }

    // In a column, too, content taller than the ratio is the minimum.
    function test_taller_content_holds_a_column_item_over_its_basis() {
        box("l", 0, 2600, 200, 300)
    }

    // A replaced box has no content minimum: the ratio follows the used width.
    function test_a_replaced_box_follows_its_used_width() {
        box("m", 0, 2900, 100, 100)
    }
}
}
"##;

#[test]
fn aspect_ratio_gives_an_auto_height() {
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    if support::no_qt() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("eldur-aspect-ratio-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        let path = dir.join(&file.path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("output dir");
        }
        std::fs::write(path, &file.contents).expect("write output");
    }
    std::fs::write(dir.join("tst_aspect_ratio.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_aspect_ratio.qml"))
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
    // A height bound to the width the layout gives must not set it
    // rearranging again.
    assert!(!text.contains("recursive rearrange"), "{text}");
}
