//! A text-only inline-block of a fixed width is a box holding its Text, and a
//! script that hides the element hides the box: what follows it on the line
//! takes its room, and showing it puts it back, with what a script wrote to
//! its text. The positions are Chromium's `getBoundingClientRect().left` of
//! `#after` (Playwright's Chromium, `tools/visual/geometry.mjs`) after each
//! step; so do the boxes a margin puts in an item of their own. `hidden` does not hide it, as the author's `display` wins over the
//! UA sheet's `[hidden]`.

mod support;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0;font:16px/20px sans-serif}
p{margin:0}
.ib{display:inline-block;width:100px}
.off{display:none}
</style></head><body>
<p id="line"><span id="a" class="ib">ab</span><span id="after">X</span></p>
<p id="line2"><button id="b" style="margin:0 10px;width:80px">B</button><span id="after2">Y</span></p>
<p id="line3"><span id="c" class="ib" style="margin-left:10px">ab</span><span id="after3">Z</span></p>
<script>
var a = document.getElementById("a");
function leftIn(n) {
  return document.getElementById("after" + n).getBoundingClientRect().left
    - document.getElementById("line" + n).getBoundingClientRect().left;
}
function left() { return leftIn(""); }
// The boxes a margin puts in an item of their own.
function others(shown) {
  document.getElementById("b").style.display = shown ? "" : "none";
  document.getElementById("c").style.display = shown ? "" : "none";
  return [leftIn(2), leftIn(3)].join(" ");
}
function step(n) {
  if (n === 0) a.style.display = "none";
  if (n === 1) { a.textContent = "cd"; a.style.display = ""; }
  if (n === 2) a.hidden = true;
  if (n === 3) a.hidden = false;
  if (n === 4) a.classList.add("off");
  if (n === 5) a.classList.remove("off");
  return a.textContent;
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
    name: "InlineBlockHiding"
    when: windowShown

    function test_hiding_takes_its_room() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
        compare(Math.round(page.leftForTest()), 100, "as loaded")
        // Chromium's left of #after after each step.
        const want = [0, 100, 100, 100, 0, 100]
        for (let n = 0; n < want.length; ++n) {
            page.stepForTest(n)
            tryVerify(() => Math.round(page.leftForTest()) === want[n], 2000,
                "step " + n + ": " + page.leftForTest() + ", Chromium " + want[n])
        }
        const a = findChild(page, "a")
        verify(a, "the element's Text")
        compare(a.text, "cd")
        verify(a.visible)
        // Chromium: "100 110" shown, "0 0" hidden.
        compare(page.othersForTest(true), "100 110")
        page.othersForTest(false)
        tryVerify(() => page.othersForTest(false) === "0 0", 2000, page.othersForTest(false))
        page.othersForTest(true)
        tryVerify(() => page.othersForTest(true) === "100 110", 2000, page.othersForTest(true))
    }
}
}
"##;

#[test]
fn hiding_a_fixed_width_text_inline_block_takes_its_room() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    let dir =
        std::env::temp_dir().join(format!("eldur-inline-block-hiding-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    // A test can only reach the page's functions through the page's root.
    let main = dir.join("Main.qml");
    let qml = std::fs::read_to_string(&main).expect("Main.qml");
    let at = qml.rfind('}').expect("root object");
    let hooks = "    function leftForTest() { return Page.left(); }\n    function stepForTest(n) { return Page.step(n); }\n    function othersForTest(shown) { return Page.others(shown); }\n";
    std::fs::write(&main, format!("{}{hooks}{}", &qml[..at], &qml[at..])).expect("write");
    std::fs::write(dir.join("tst_hiding.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_hiding.qml"))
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
