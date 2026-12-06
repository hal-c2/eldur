//! Every `tests/component/` case's QML passes `qmllint`, loads in Qt off
//! screen without a warning, and takes the size it had in Chromium
//! (`tools/visual/geometry.mjs`, 1280×800) when nothing sets one, and the
//! width it is given when something does.

mod support;

use std::fs;
use std::path::Path;
use std::process::Command;

use eldur_convert::{Input, NoResources, Options};

const CASES: &[&str] = &[
    "button",
    "card",
    "fallback-children",
    "fallback-body",
    "missing",
    "fullscreen",
    "skeleton",
    "capped-button",
    "margins",
    "margins-padded",
];

const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "Component"
    when: windowShown

    function make(name, props) {
        const component = Qt.createComponent(name + "/Main.qml")
        verify(component.status === Component.Ready, name + ": " + component.errorString())
        const item = createTemporaryObject(component, host, props || {})
        verify(item, name)
        waitForRendering(item)
        return item
    }

    // Chromium's border boxes; text widths differ a little between the
    // browser's shaping and Qt's.
    function size(name, item, width, height, slack) {
        verify(Math.abs(item.width - width) <= slack,
               name + " width " + item.width + ", Chromium " + width)
        verify(Math.abs(item.height - height) <= 1,
               name + " height " + item.height + ", Chromium " + height)
    }

    function test_button() {
        const button = make("button")
        size("button", button, 156.08, 41, 1)
        verify(button.x === 0 && button.y === 0, "no ancestor offsets")
    }

    function test_card() {
        const card = make("card")
        size("card", card, 1248, 143, 0)
        // Its width is the user's: narrower, it is still laid out in it.
        const narrow = make("card", { width: 400 })
        compare(narrow.width, 400)
        verify(narrow.height >= 143, "narrow card height " + narrow.height)
    }

    function test_fallback_children() {
        size("tag", make("fallback-children"), 56.92, 22, 1)
    }

    function test_fallback_body() {
        size("notice", make("fallback-body"), 1264, 42, 0)
    }

    function test_missing() {
        const empty = make("missing")
        compare(empty.width, 0)
        compare(empty.height, 0)
    }

    function test_fullscreen() {
        size("banner", make("fullscreen"), 1280, 50, 0)
    }

    // Empty, sized by its inline-size and min-block-size alone.
    function test_skeleton() {
        size("placeholder", make("skeleton"), 150, 48, 0)
    }

    // A maximum alone does not size it: its label and padding do.
    function test_capped_button() {
        size("capped button", make("capped-button"), 114.70, 48, 1)
    }

    // Its first and last children's margins collapse through its top and
    // bottom, outside its box (CSS 2.2 §8.3.1); padding keeps the bottom's in.
    function test_margins() {
        size("note", make("margins"), 1248, 64, 0)
        size("padded note", make("margins-padded"), 1248, 84, 0)
    }
}
}
"##;

#[test]
fn components_load_without_warnings_at_chromium_sizes() {
    if support::no_qt() {
        return;
    }
    let cases = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/component");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("component-e2e");
    if dir.exists() {
        fs::remove_dir_all(&dir).expect("clear the last run's output");
    }
    let mut qml_files = Vec::new();
    for name in CASES {
        let html = fs::read_to_string(cases.join(format!("{name}.html"))).expect("readable");
        let out = eldur_convert::convert_component(
            &Input {
                html,
                url: format!("{name}.html"),
            },
            &Options::default(),
            &mut NoResources,
        );
        let case_dir = dir.join(name);
        fs::create_dir_all(&case_dir).expect("mkdir");
        let main = case_dir.join("Main.qml");
        fs::write(&main, out.document.to_qml()).expect("write the component");
        qml_files.push(main);
        for file in &out.files {
            let path = case_dir.join(&file.path);
            fs::create_dir_all(path.parent().expect("a file has a directory")).expect("mkdir");
            fs::write(&path, &file.contents).expect("write output");
            if path.extension().is_some_and(|e| e == "qml") {
                qml_files.push(path);
            }
        }
    }

    if let Some(qmllint) = support::qmllint() {
        let run = Command::new(&qmllint)
            .args(&qml_files)
            .output()
            .expect("qmllint starts");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
        assert!(run.status.success() && text.trim().is_empty(), "{text}");
    }

    fs::write(dir.join("tst_component.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_component.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let problems = support::problem_lines(&text, |l| {
        l.contains("FAIL!")
            || l.contains("QWARN")
            || l.contains("Warning:")
            || l.contains("Error:")
            || l.contains("qrc:")
            || l.contains("file://")
    });
    assert!(problems.is_empty(), "{problems:?}\n{text}");
    assert!(text.contains("Totals: 11 passed, 0 failed"), "{text}");
}
