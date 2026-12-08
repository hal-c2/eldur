//! A box a margin puts in an item of its own (`eldurPlacesBox`) takes that
//! item with it when a script moves it: the line it left keeps none of its
//! room, a box hidden before the move stays hidden while its `display` is
//! `none`, and its margin goes with it. The expected values are Chromium's:
//! Playwright's Chromium 158.0.8127.18, launched with `--disable-gpu`,
//! loading the same page and calling `before()`, `step(1)`, `moved()`,
//! `step(2)` and `shown()`: "108 108", "none 0 0 0 10", "10 88". Its
//! parent is the one the script gave it, not the item: `parents()` gives
//! "true true true removed" (a box taken off its line has none, and one
//! moved can be taken out of where it went).

mod support;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0;font:16px/20px sans-serif}
p{margin:0}
</style></head><body>
<p id="line"><input id="i" style="margin:0 10px;width:80px"><span id="after">X</span></p>
<p id="line2"><input id="j" style="margin:0 10px;width:80px"><span id="after2">Y</span></p>
<p id="line3"><input id="k" style="margin:0 10px;width:80px"><span>Z</span></p>
<div id="dest"></div>
<script>
var i = document.getElementById("i"), j = document.getElementById("j");
var dest = document.getElementById("dest");
function leftOf(id, from) {
  return Math.round(document.getElementById(id).getBoundingClientRect().left
    - document.getElementById(from).getBoundingClientRect().left);
}
function before() { return [leftOf("after", "line"), leftOf("after2", "line2")].join(" "); }
function step(n) {
  if (n === 1) { i.style.display = "none"; dest.appendChild(i); dest.appendChild(j); }
  if (n === 2) { i.style.display = ""; }
}
function moved() {
  return [i.style.display, i.getBoundingClientRect().width, leftOf("after", "line"),
    leftOf("after2", "line2"), leftOf("j", "dest")].join(" ");
}
function parents() {
  var k = document.getElementById("k");
  k.remove();
  var out = [i.parentNode === dest, j.parentNode === dest, k.parentNode === null];
  try { dest.removeChild(j); out.push("removed"); } catch (e) { out.push(e.name); }
  return out.join(" ");
}
function shown() { return [leftOf("i", "dest"), Math.round(i.getBoundingClientRect().width)].join(" "); }
</script></body></html>"##;

const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "MovedPlacedBox"
    when: windowShown

    function test_the_placing_item_goes_with_the_box() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
        // Chromium's "108 108": both lines start with the input and its margins.
        const was = page.callForTest("before").split(" ").map(Number)
        verify(was[0] > 20 && was[0] === was[1], was.join(" "))
        page.callForTest("step", 1)
        // Chromium's "none 0 0 0 10": j's left margin goes with it.
        tryVerify(() => page.callForTest("moved") === "none 0 0 0 10", 2000,
            page.callForTest("moved"))
        const i = findChild(page, "i")
        verify(i, "the input")
        verify(!i.visible, "hidden as its display says")
        page.callForTest("step", 2)
        // Chromium's "10 88": shown again in #dest, first, after its margin.
        tryVerify(() => i.visible, 2000, "shown again")
        const now = page.callForTest("shown").split(" ").map(Number)
        compare(now[0], 10, "its left margin")
        compare(now[1], was[0] - 20, "its own width")
        compare(page.callForTest("parents"), "true true true removed")
    }
}
}
"##;

#[test]
fn a_moved_box_takes_the_item_placing_it() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    let dir = std::env::temp_dir().join(format!("eldur-moved-placed-box-{}", std::process::id()));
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
    std::fs::write(dir.join("tst_moved.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_moved.qml"))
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
