//! A name a script may have set on the window, through a parameter its
//! function may have replaced by an element of `arguments` first, is read
//! bare by a later script. In a browser the bare name is the window's
//! property when it has one and throws ReferenceError when nothing set it;
//! a bare call of one runs with the window as `this`, and a bare assignment
//! sets the window property.
//!
//! The expected value is V8's (Node 26, both scripts run in one `vm`
//! context whose global object is `window`): a bare name nothing declares
//! resolves through the global object (`void arguments[1]` replaces nothing
//! here, as no getter runs).

mod support;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r##"<!doctype html><html><head><meta charset="utf-8"></head><body>
<p>probe</p>
<script>
(function(w) {
  void arguments[1];
  w.Answer = 42;
  w.Who = function() { return this === window; };
  if (w.nothing) w.Never = 1;
})(window);
</script>
<script>
var log = [];
log.push(Answer);
log.push(typeof Never);
try { log.push(Never); } catch (e) { log.push(e.name); }
log.push(Who())
Who()
Answer = 7;
log.push(window.Answer);
function events() { return log.join(","); }
</script></body></html>"##;

const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 400
    height: 300

TestCase {
    name: "MaybeWindowGlobal"
    when: windowShown

    function test_a_name_maybe_set_on_the_window_is_read_from_it() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 400, height: 300 })
        // A browser: "42,undefined,ReferenceError,true,7".
        tryCompare(page, "eventsForTest", "42,undefined,ReferenceError,true,7")
    }
}
}
"##;

#[test]
fn a_name_a_script_may_set_on_the_window_is_read_from_it_when_set() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    let dir = std::env::temp_dir().join(format!("eldur-maybe-window-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    // A test can only reach the page's functions through the page's root.
    let main = dir.join("Main.qml");
    let qml = std::fs::read_to_string(&main).expect("Main.qml");
    let at = qml.rfind('}').expect("root object");
    let events = "    property string eventsForTest: \"\"\n    \
                  Timer { interval: 20; running: true; repeat: true; \
                  onTriggered: parent.eventsForTest = Page.events() }\n";
    std::fs::write(&main, format!("{}{events}{}", &qml[..at], &qml[at..])).expect("write");
    std::fs::write(dir.join("tst_maybe_window.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_maybe_window.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let page_js = std::fs::read_to_string(dir.join("page.js")).unwrap_or_default();
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    assert!(output.status.success(), "{text}\n{page_js}");
    assert!(!text.contains("eldur:"), "{text}");
    assert!(!text.contains("Warning:"), "{text}");
}
