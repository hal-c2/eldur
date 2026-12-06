//! A `<meter>`'s and a `<progress>`'s `value` are doubles (HTML §4.10.13,
//! §4.10.14), so a compound assignment a script makes to one adds numbers,
//! whatever the runtime kept of what was last written. The expected values are
//! Chromium's: Playwright's Chromium 158.0.8127.18, launched with
//! `--disable-gpu`, loading the same page and calling `bump()`, 3 runs.

mod support;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r##"<!doctype html><html><head><meta charset="utf-8"></head><body>
<meter id="m" max="100" value="2"></meter>
<meter id="z" max="10" value="3"></meter>
<progress id="p" max="100" value="2"></progress>
<script>
var m = document.getElementById("m");
var z = document.getElementById("z");
var p = document.getElementById("p");
function bump() {
  m.value += 1;
  m.value += 1;
  p.value += 1;
  p.value += 1;
  z.value = 0;
  z.value ||= 5;
  return [m.value, typeof m.value, p.value, typeof p.value, z.value].join(" ");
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
    name: "MeterValue"
    when: windowShown

    function test_compound_assignments_add_numbers() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        // Chromium: "4 number 4 number 5".
        compare(page.bumpForTest(), "4 number 4 number 5")
    }
}
}
"##;

#[test]
fn a_meters_compound_assignment_adds_numbers() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    let dir = std::env::temp_dir().join(format!("eldur-meter-value-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    // A test can only reach the page's functions through the page's root.
    let main = dir.join("Main.qml");
    let qml = std::fs::read_to_string(&main).expect("Main.qml");
    let at = qml.rfind('}').expect("root object");
    let bump = "    function bumpForTest() { return Page.bump(); }\n";
    std::fs::write(&main, format!("{}{bump}{}", &qml[..at], &qml[at..])).expect("write");
    std::fs::write(dir.join("tst_meter.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_meter.qml"))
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
