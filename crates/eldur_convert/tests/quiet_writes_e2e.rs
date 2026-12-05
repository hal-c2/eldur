//! A write no selector of the page can notice restyles nothing: a progress
//! bar's numbers move what fills the bar, and the text of an inline element
//! that held only text moves nothing but its own line. A page that sends data
//! in a loop, writing both each round (WebRTC's datachannel/datatransfer
//! sample), otherwise works out every element's style again each round.
//!
//! A page whose rules do name what changes (`progress[value]`, `:empty`) still
//! takes the new styles. The expected values are Chromium's: Playwright's
//! Chromium 158.0.8127.18, launched with `--disable-gpu`, loading the same
//! pages and calling the same functions.

mod support;

use eldur_convert::{Options, RootKind, convert_str};

/// No rule names a progress bar's attributes or `:empty`.
const QUIET: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:8px;font:16px Arial}
b{color:rgb(0, 128, 0)}
</style></head><body>
<p>Status: <span id="stat">idle</span></p>
<p>Other <b id="bold">bold</b> and <i>it</i></p>
<progress id="bar" max="4"></progress>
<script>
var stat = document.querySelector("#stat");
var bar = document.querySelector("#bar");
function sending() {
  for (var i = 1; i <= 4; ++i) {
    stat.textContent = "Sending " + i;
    bar.value += 1;
  }
  return [stat.textContent, bar.value, bar.getAttribute("value"), bar.position, getComputedStyle(document.querySelector("#bold")).color].join(" ");
}
</script></body></html>"##;

/// The same writes, on a page whose rules notice them.
const NOTICED: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:8px;font:16px Arial}
progress[value="3"] + span{color:rgb(200, 0, 0)}
#gone:empty + b{color:rgb(0, 0, 200)}
</style></head><body>
<p>Status: <span id="stat">idle</span></p>
<progress id="bar" max="4"></progress> <span id="mark">mark</span>
<p><span id="gone">x</span> <b id="after">after</b></p>
<script>
var stat = document.querySelector("#stat");
var bar = document.querySelector("#bar");
function C(sel) { return getComputedStyle(document.querySelector(sel)).color; }
function marking() {
  var before = C("#mark");
  for (var i = 1; i <= 3; ++i) {
    stat.textContent = "Sending " + i;
    bar.value += 1;
  }
  return [before, C("#mark"), bar.getAttribute("value")].join(" ");
}
function emptying() {
  var before = C("#after");
  document.querySelector("#gone").textContent = "";
  return [before, C("#after")].join(" ");
}
</script></body></html>"##;

const TEST: &str = r##"
import QtQuick
import QtTest
import "eldur_runtime.js" as Eldur

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "QuietWrites"
    when: windowShown

    property var page

    function init() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        wait(50)
    }

    // What the `Text` of a line draws, for the line holding `word`.
    function drawn(word) {
        const found = []
        const walk = function(item) {
            if (typeof item.text === "string" && item.text.indexOf(word) !== -1 && item.visible)
                found.push(item.text)
            for (let i = 0; i < item.children.length; ++i)
                walk(item.children[i])
        }
        walk(page)
        return found.join("|")
    }

@TESTS@
}
}
"##;

const QUIET_TESTS: &str = r##"
    function test_writes_no_rule_notices_restyle_nothing() {
        const writes = Eldur._gWrites
        const looked = Eldur._vOthersLooked
        // Chromium: "Sending 4 4 4 1 rgb(0, 128, 0)".
        compare(page.sendingForTest(), "Sending 4 4 4 1 rgb(0, 128, 0)")
        compare(Eldur._gWrites - writes, 0, "writes that restyle the page")
        compare(Eldur._vOthersLooked - looked, 0, "other lines looked at")
        verify(drawn("Sending").indexOf("Sending 4") !== -1, drawn("Sending"))
    }
"##;

const NOTICED_TESTS: &str = r##"
    function test_a_value_a_selector_names_restyles() {
        const writes = Eldur._gWrites
        // Chromium: "rgb(0, 0, 0) rgb(200, 0, 0) 3".
        compare(page.markingForTest(), "rgb(0, 0, 0) rgb(200, 0, 0) 3")
        verify(Eldur._gWrites > writes, "a write the rules name restyles the page")
    }

    function test_text_emptied_under_an_empty_rule_restyles() {
        const looked = Eldur._vOthersLooked
        // Chromium: "rgb(0, 0, 0) rgb(0, 0, 200)".
        compare(page.emptyingForTest(), "rgb(0, 0, 0) rgb(0, 0, 200)")
        verify(Eldur._vOthersLooked > looked, "the other lines were looked at")
        verify(/#0000c8|rgb\(0,\s*0,\s*200\)|#0000C8/i.test(drawn("after")), drawn("after"))
    }
"##;

/// Converts `html`, gives its root a `<name>ForTest()` for each page function
/// in `calls`, and runs `tests` on it in qmltestrunner.
fn check(name: &str, html: &str, calls: &[&str], tests: &str) {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(html, &options);
    let dir = std::env::temp_dir().join(format!("eldur-quiet-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    // A test can only reach the page's functions through the page's root.
    let main = dir.join("Main.qml");
    let qml = std::fs::read_to_string(&main).expect("Main.qml");
    let at = qml.rfind('}').expect("root object");
    let functions: String = calls
        .iter()
        .map(|call| format!("    function {call}ForTest() {{ return Page.{call}(); }}\n"))
        .collect();
    std::fs::write(&main, format!("{}{functions}{}", &qml[..at], &qml[at..])).expect("write");
    std::fs::write(dir.join("tst_quiet.qml"), TEST.replace("@TESTS@", tests)).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_quiet.qml"))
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

#[test]
fn writes_no_rule_notices_restyle_nothing() {
    check("quiet", QUIET, &["sending"], QUIET_TESTS);
}

#[test]
fn writes_the_rules_notice_still_restyle() {
    check("noticed", NOTICED, &["marking", "emptying"], NOTICED_TESTS);
}
