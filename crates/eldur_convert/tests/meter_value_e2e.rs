//! A `<meter>`'s and a `<progress>`'s `value` are doubles (HTML §4.10.13,
//! §4.10.14), so a compound assignment a script makes to one adds numbers,
//! whatever the runtime kept of what was last written. A meter a script finds
//! at run time reflects `min`, `max`, `low`, `high` and `optimum` as doubles
//! too, each clamped as §4.10.14 says. The expected values are Chromium's:
//! Playwright's Chromium 158.0.8127.18, launched with `--disable-gpu`, loading
//! the same page and calling `bump()` (3 runs) or `run()`.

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

/// Meters found by a query, which the runtime's element wrapper serves.
const FOUND: &str = r##"<!doctype html><html><head><meta charset="utf-8"></head><body>
<meter max="100" value="2"></meter>
<meter min="10" max="5" value="20" low="1" high="50" optimum="7"></meter>
<meter></meter>
<script>
function run() {
  var ms = document.querySelectorAll("meter");
  var m = ms[0], k = ms[1], d = ms[2];
  var out = [];
  m.value += 1;
  m.value += 1;
  out.push(m.value, typeof m.value, m.min, m.max, m.low, m.high, m.optimum);
  out.push(k.value, k.min, k.max, k.low, k.high, k.optimum);
  out.push(d.value, d.min, d.max, d.low, d.high, d.optimum);
  m.value = 250; out.push(m.value, m.getAttribute("value"));
  m.value = -3; out.push(m.value);
  m.low = 20; m.high = 80; m.optimum = 90; m.min = 1; m.max = 50;
  out.push(m.low, m.high, m.optimum, m.min, m.max, m.value, typeof m.low, m.getAttribute("high"));
  try { m.value = NaN; out.push("no throw"); } catch (e) { out.push(e.name); }
  try { m.low = Infinity; out.push("no throw"); } catch (e) { out.push(e.name); }
  m.removeAttribute("max"); out.push(m.max, m.value);
  return out.join(" ");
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

    function test_page() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        compare(page.runForTest(), page.chromiumForTest())
    }
}
}
"##;

#[test]
fn a_meters_compound_assignment_adds_numbers() {
    run(PAGE, "bump", "4 number 4 number 5");
}

#[test]
fn a_meter_found_at_run_time_reflects_its_attributes_as_doubles() {
    run(
        FOUND,
        "run",
        "4 number 0 100 0 100 50 10 10 10 10 10 10 0 0 1 0 1 0.5 100 250 0 \
         20 50 50 1 50 1 number 80 TypeError TypeError 1 1",
    );
}

/// Runs the page's `function` in qmltestrunner, which compares what it
/// returns with `chromium`.
fn run(page: &str, function: &str, chromium: &str) {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(page, &options);
    let dir = std::env::temp_dir().join(format!(
        "eldur-meter-value-{function}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    // A test can only reach the page's functions through the page's root.
    let main = dir.join("Main.qml");
    let qml = std::fs::read_to_string(&main).expect("Main.qml");
    let at = qml.rfind('}').expect("root object");
    let hooks = format!(
        "    function runForTest() {{ return Page.{function}(); }}\n    function chromiumForTest() {{ return {chromium:?}; }}\n"
    );
    std::fs::write(&main, format!("{}{hooks}{}", &qml[..at], &qml[at..])).expect("write");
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
