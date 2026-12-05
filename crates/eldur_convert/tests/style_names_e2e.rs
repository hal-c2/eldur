//! An element's `style` answers only the names of CSS properties: any other
//! name reads `undefined`. Ljós compiles `a.style.color = v` so that it first
//! asks whether `a.style` is a Qt value type, by reading a member of its own
//! (`__ljos_with`) from it; a declaration that answered every name with `""`
//! looked like one, and the write threw. WebRTC's datachannel/filetransfer
//! sample stopped there, at `downloadAnchor.style.display = 'block'`.
//!
//! A computed style answers the same names. Chromium also gives a
//! declaration a `Symbol.iterator`, which Eldur's does not, so it is not
//! compared here.
//!
//! The expected values are Chromium's: Playwright's Chromium 158.0.8127.18,
//! launched with `--disable-gpu`, loading the same page and calling the same
//! functions.

mod support;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>body{margin:8px;font:16px Arial}</style></head><body>
<p>Get <a id="link" href="#x">the file</a> and <span id="word">word</span>.</p>
<div id="box">box</div>
<script>
function names() {
  var out = [];
  ["#link", "#word", "#box"].forEach(function (sel) {
    var s = document.querySelector(sel).style;
    s.setProperty("--x", "1px");
    out.push([typeof s.__ljos_with, typeof s._private, typeof s["--x"], JSON.stringify(s.color), JSON.stringify(s.fontSize), JSON.stringify(s["font-size"]), JSON.stringify(s.cssFloat), JSON.stringify(s.getPropertyValue("--x")), typeof getComputedStyle(document.querySelector(sel)).__ljos_with, typeof getComputedStyle(document.querySelector(sel))["--x"]].join(","));
  });
  return out.join(" | ");
}
function writes() {
  var out = [];
  ["#link", "#word", "#box"].forEach(function (sel) {
    var el = document.querySelector(sel);
    el.style.display = "block";
    el.style.color = "rgb(1, 2, 3)";
    out.push([el.style.display, el.style.color, getComputedStyle(el).display, getComputedStyle(el).color].join(","));
  });
  return out.join(" | ");
}
</script></body></html>"##;

const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "StyleNames"
    when: windowShown

    property var page

    function init() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        wait(50)
    }

    function test_a_declaration_answers_only_property_names() {
        // Chromium, for the link, the span and the div alike.
        const one = "undefined,undefined,undefined,\"\",\"\",\"\",\"\",\"1px\",undefined,undefined"
        compare(page.namesForTest(), [one, one, one].join(" | "))
    }

    function test_writes_through_a_queried_elements_style() {
        // Chromium, for the link, the span and the div alike.
        const one = "block,rgb(1, 2, 3),block,rgb(1, 2, 3)"
        compare(page.writesForTest(), [one, one, one].join(" | "))
    }
}
}
"##;

#[test]
fn a_declaration_answers_only_property_names() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    let dir = std::env::temp_dir().join(format!("eldur-style-names-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    // A test can only reach the page's functions through the page's root.
    let main = dir.join("Main.qml");
    let qml = std::fs::read_to_string(&main).expect("Main.qml");
    let at = qml.rfind('}').expect("root object");
    let functions = "    function namesForTest() { return Page.names(); }\n    function writesForTest() { return Page.writes(); }\n";
    std::fs::write(&main, format!("{}{functions}{}", &qml[..at], &qml[at..])).expect("write");
    std::fs::write(dir.join("tst_style_names.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_style_names.qml"))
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
}
