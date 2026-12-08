//! A file input with two `change` listeners: choosing a file runs each of them
//! once. The listeners are added with `Eldur.listen` by the page's script, so
//! the slot that hands the input's event to them is not one of them; were it,
//! it would hand the event on to itself without end.
//!
//! The expected value is Chromium's: Playwright's Chromium 158.0.8127.18,
//! launched with `--disable-gpu`, loading the same page and given `data.txt`
//! by `setInputFiles`, 3 runs.

mod support;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r##"<!doctype html><html><head><meta charset="utf-8"></head><body>
<p><input type="file" id="f"></p>
<script>
var f = document.getElementById("f");
var log = [];
function first() { log.push("first " + f.files.length); }
function second(e) { log.push("second " + f.files.length + " " + e.type); }
f.addEventListener("change", first);
f.addEventListener("change", second);
function events() { return log.join(","); }
</script></body></html>"##;

const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "FileListeners"
    when: windowShown

    function test_each_change_listener_runs_once() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        let input = null
        const walk = function(item) {
            if (item.objectName === "f")
                input = item
            for (let i = 0; i < item.children.length && !input; ++i)
                walk(item.children[i])
        }
        walk(page)
        verify(input, "the file input")
        input.eldurChoose([Qt.resolvedUrl("file://@FILES@/data.txt")])
        // Chromium: "first 1,second 1 change".
        tryCompare(page, "eventsForTest", "first 1,second 1 change")
    }
}
}
"##;

#[test]
fn a_file_inputs_change_listeners_each_run_once() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    let dir = std::env::temp_dir().join(format!("eldur-file-listeners-{}", std::process::id()));
    let files = dir.join("files");
    std::fs::create_dir_all(&files).expect("temp dir");
    std::fs::write(files.join("data.txt"), b"h\xc3\xa9llo world\n").expect("write file");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    // A test can only reach the page's functions through the page's root; a
    // property, so that `tryCompare` can wait for the files to be read.
    let main = dir.join("Main.qml");
    let qml = std::fs::read_to_string(&main).expect("Main.qml");
    let at = qml.rfind('}').expect("root object");
    let events = "    property string eventsForTest: \"\"\n    \
                  Timer { interval: 20; running: true; repeat: true; \
                  onTriggered: parent.eventsForTest = Page.events() }\n";
    std::fs::write(&main, format!("{}{events}{}", &qml[..at], &qml[at..])).expect("write");
    let test = TEST.replace("@FILES@", &files.display().to_string());
    std::fs::write(dir.join("tst_file_listeners.qml"), test).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_file_listeners.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .env("QML_XHR_ALLOW_FILE_READ", "1")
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
