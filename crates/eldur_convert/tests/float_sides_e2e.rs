//! Floats to both sides share a line, the floats of a block that holds
//! nothing else go on in the flow around it, and a block that clears floats
//! a block before it holds starts at their bottom, though that block ends
//! above it (CSS 2.2 §9.5). Positions are run in qmltestrunner against
//! Chromium's.

mod support;

use std::path::Path;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r#"<!doctype html><html><body style="margin:0;font:10px/1 sans-serif">
<div id=outer style="width:400px;padding:5px"><div id=l style="float:left;width:20%;height:100px;padding:5px;border:5px solid">l</div><div id=r style="float:right;width:200px;height:90px;margin-left:10px;border:10px solid;padding:10px"><ul style="margin:0;padding:0"><li id=a style="display:block;float:left;width:40px;height:50px;border:5px solid;padding:5px">a</li><li id=b style="display:block;float:left;width:50%;margin:0 10px;height:70px">b</li><li id=c style="display:block;float:left;width:40px;height:60px">c</li></ul><div id=d style="float:left;width:60px;height:30px;margin:5px 0">d</div></div></div>
<p id=after style="clear:both;margin:0">after</p>
<script>
var named = [document.getElementById('outer'), document.getElementById('l'), document.getElementById('r'),
  document.getElementById('a'), document.getElementById('b'), document.getElementById('c'),
  document.getElementById('d'), document.getElementById('after')];
</script></body></html>"#;

/// Chromium, `getBoundingClientRect()` at 800×600.
const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "FloatSides"
    when: windowShown

    property var page
    function find(name) { return findChild(page, name) }
    // The item's box, without the half-leading `Translate` of its glyphs.
    function box(name) {
        const item = find(name)
        const p = item.parent.mapToItem(page, item.x, item.y)
        return [p.x, p.y, item.width, item.height]
    }

    function init() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
    }

    // A left and a right float share the line.
    function test_left_and_right_floats_share_a_line() {
        compare(box("l"), [5, 5, 100, 120])
        compare(box("r"), [165, 5, 240, 130])
    }

    // The list holds only floats: they line up with the float after it,
    // and wrap below the tallest when one does not fit.
    function test_floats_of_a_block_of_floats_go_on_after_it() {
        compare(box("a"), [185, 25, 60, 70])
        compare(box("b"), [255, 25, 100, 70])
        compare(box("c"), [185, 95, 40, 60])
        compare(box("d"), [225, 100, 60, 30])
    }

    // The floats overflow the block that holds them; the block that
    // clears them starts at their bottom.
    function test_a_block_of_floats_ends_above_them_and_clearance_passes_them() {
        compare(box("outer"), [0, 0, 410, 10])
        compare(box("after")[1], 135)
    }
}
}
"##;

#[test]
fn floats_to_both_sides_match_chromium() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    let warnings: Vec<String> = out.diagnostics.iter().map(ToString::to_string).collect();
    assert!(
        !warnings.iter().any(|w| w.contains("float")),
        "{warnings:#?}"
    );
    let dir = std::env::temp_dir().join(format!("eldur-float-sides-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    write(&dir, &out);
    std::fs::write(dir.join("tst_float_sides.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_float_sides.qml"))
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
}

fn write(dir: &Path, out: &eldur_convert::Output) {
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
}
