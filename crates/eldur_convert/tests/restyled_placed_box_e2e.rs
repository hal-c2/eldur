//! An inline-block the converter places in an item of its own
//! (`eldurPlacesBox`, for its margin and `vertical-align: <length>`) stays
//! in that item when a script's class change lays its line out again: the
//! item, not the box, is what the line holds, so no empty item is left
//! taking the box's room. Acid3's six buckets are such boxes, restyled by
//! `className += 'P'`. The expected values are Chromium's: Playwright's
//! Chromium 158.0.8127.18, launched with `--disable-gpu`, loading the same
//! page at 800x600 and calling `boxes()`, `step()` and `boxes()`: each time
//! "7,32 58,16 119,0 114".

mod support;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0}
.b{font:0/0 sans-serif;padding:0 0 0 3px}
.b p{display:inline-block;vertical-align:2em;border:1px solid;padding:1em 0 1em 2em;margin:0}
#p1{font-size:20px;margin-left:4px}
#p2{font-size:24px;margin-left:9px;margin-right:2px}
#p3{font-size:28px;margin-left:9px;margin-right:12px}
.z{visibility:hidden}
.zP{background:black}
</style></head><body><div class="b" id="b"><p id="p1" class="z"></p><p id="p2" class="z"></p><p id="p3" class="z"></p></div>
<script>
function step() { for (var n = 1; n <= 3; ++n) document.getElementById("p" + n).className += "P"; }
function boxes() {
  var b = document.getElementById("b").getBoundingClientRect();
  var out = [];
  for (var n = 1; n <= 3; ++n) {
    var r = document.getElementById("p" + n).getBoundingClientRect();
    out.push(Math.round(r.left - b.left) + "," + Math.round(r.top - b.top));
  }
  return out.join(" ") + " " + Math.round(b.height);
}
</script></body></html>"##;

const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "RestyledPlacedBox"
    when: windowShown

    function test_a_restyled_line_keeps_its_placing_items() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
        const chromium = "7,32 58,16 119,0 114"
        tryVerify(() => page.callForTest("boxes") === chromium, 2000, page.callForTest("boxes"))
        page.callForTest("step")
        waitForRendering(page)
        // Laid out again, the line is as it was.
        tryVerify(() => page.callForTest("boxes") === chromium, 2000, page.callForTest("boxes"))
        // Every box is still in the item placing it.
        for (const id of ["p1", "p2", "p3"]) {
            const box = findChild(page, id)
            verify(box, id)
            verify(box.parent.eldurPlacesBox === true, id + " in " + box.parent)
        }
    }
}
}
"##;

#[test]
fn a_restyled_line_keeps_its_placing_items() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    let dir =
        std::env::temp_dir().join(format!("eldur-restyled-placed-box-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    let main_text = std::fs::read_to_string(dir.join("Main.qml")).expect("Main.qml");
    assert!(main_text.contains("eldurPlacesBox"), "{main_text}");
    // A test can only reach the page's functions through the page's root.
    let main = dir.join("Main.qml");
    let at = main_text.rfind('}').expect("root object");
    let hooks = "    function callForTest(name, arg) { return Page[name](arg); }\n";
    std::fs::write(
        &main,
        format!("{}{hooks}{}", &main_text[..at], &main_text[at..]),
    )
    .expect("write");
    std::fs::write(dir.join("tst_restyled.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_restyled.qml"))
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
    assert!(!text.contains("eldur:"), "{text}");
    assert!(!text.contains("Warning:"), "{text}");
}
