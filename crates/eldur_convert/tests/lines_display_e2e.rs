//! A box among a block's lines that a script shows: a hidden `<video>`
//! between two text nodes, on a page without a run-time DOM, whose
//! `display` a script sets. Block-level, it takes a line of its own between
//! the text's; inline-level, it stays on the text's line. The expected
//! geometry is Chromium's.

mod support;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0;font:16px/20px Arial}
#d{width:300px}
video{width:60px;height:40px;background:#00f}
</style></head><body>
<div id="d">before <video id="v" style="display:none"></video> after</div>
<script>
function show() { var v = document.getElementById("v"); @SHOW@ }
function hide() { document.getElementById("v").style.display = "none"; }
function sizes() {
  var r = document.getElementById("v").getBoundingClientRect();
  var d = document.getElementById("d").getBoundingClientRect();
  return [r.left, r.top, r.width, r.height, d.height].map(function(n) { return n.toFixed(1); }).join(" ");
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
    name: "LinesDisplay"
    when: windowShown

    function test_page() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        compare(page.sizesForTest(), "0.0 0.0 0.0 0.0 20.0")
        page.showForTest()
        tryCompare(page, "sizesNow", "@SHOWN@", 2000)
        page.hideForTest()
        tryCompare(page, "sizesNow", "0.0 0.0 0.0 0.0 20.0", 2000)
        page.showForTest()
        tryCompare(page, "sizesNow", "@SHOWN@", 2000)
    }
}
}
"##;

/// Chromium 158 (Playwright's), 1280×800: the video's left, top, width and
/// height, and the `<div>`'s height, once `show()` has run.
const CHROMIUM: [(&str, &str); 3] = [
    // Its own line between "before" and "after": the lines are 20px each.
    ("block", "0.0 20.0 60.0 40.0 80.0"),
    // On the first line, its bottom on the baseline.
    ("inline-block", "49.8 0.0 60.0 40.0 45.0"),
    ("inline", "49.8 0.0 60.0 40.0 45.0"),
];

#[test]
fn a_box_a_script_shows_among_lines_is_placed_by_its_new_display() {
    if support::no_qt() {
        return;
    }
    for (display, shown) in CHROMIUM {
        run(display, &format!("v.style.display = \"{display}\";"), shown);
    }
}

/// A `display` that takes a custom property is placed by what it resolves
/// to, and again when the property changes: `var(--d)` with `--d: block` is
/// block-level, and one whose `--d` goes from `inline` to `block` leaves the
/// line, as each display written out does (the geometry is `CHROMIUM`'s).
/// What it resolves to is read as a written value is: `flow-root inline`
/// is `inline-block` and stays on the line, and `flow-root` is block-level
/// (Chromium 159.0.8154.6 gives them `inline-block`'s and `block`'s
/// geometry).
#[test]
fn a_display_through_a_custom_property_is_placed_by_what_it_resolves_to() {
    if support::no_qt() {
        return;
    }
    let [(_, block), (_, inline_block), (_, inline)] = CHROMIUM;
    for (name, show, shown) in [
        (
            "var-block",
            "v.style.setProperty(\"--d\", \"block\"); v.style.display = \"var(--d)\";",
            block,
        ),
        (
            "var-inline",
            "v.style.setProperty(\"--d\", \"inline\"); v.style.display = \"var(--d)\";",
            inline,
        ),
        (
            "var-changed",
            "v.style.setProperty(\"--d\", \"inline\"); v.style.display = \"var(--d)\"; \
             v.style.setProperty(\"--d\", \"block\");",
            block,
        ),
        (
            "var-flow-root-inline",
            "v.style.setProperty(\"--d\", \"flow-root inline\"); v.style.display = \"var(--d)\";",
            inline_block,
        ),
        (
            "var-flow-root",
            "v.style.setProperty(\"--d\", \"flow-root\"); v.style.display = \"var(--d)\";",
            block,
        ),
    ] {
        run(name, show, shown);
    }
}

fn run(display: &str, show: &str, shown: &str) {
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(&PAGE.replace("@SHOW@", show), &options);
    let dir = std::env::temp_dir().join(format!(
        "eldur-lines-display-{display}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    let main = dir.join("Main.qml");
    let qml = std::fs::read_to_string(&main).expect("Main.qml");
    // The runtime places a written display by its own rules only on a page
    // without cascade rules or open elements (`_gHasCascade`); with either,
    // the cascade decides, and these cases would test that path instead.
    for cascade in ["eldurCascadeRules", "eldurOpenElements"] {
        assert!(
            !qml.contains(cascade),
            "{display}: the page is meant to have no cascade, but sets {cascade}"
        );
    }
    let at = qml.rfind('}').expect("root object");
    // `sizesNow` is read again as the lines are laid out, which happens a
    // turn after the write.
    let hooks = "    property string sizesNow: \"\"\n\
        \x20   Timer { running: true; repeat: true; interval: 10; onTriggered: parent.sizesNow = Page.sizes() }\n\
        \x20   function showForTest() { return Page.show(); }\n\
        \x20   function hideForTest() { return Page.hide(); }\n\
        \x20   function sizesForTest() { return Page.sizes(); }\n";
    std::fs::write(&main, format!("{}{hooks}{}", &qml[..at], &qml[at..])).expect("write");
    std::fs::write(dir.join("tst_lines.qml"), TEST.replace("@SHOWN@", shown)).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_lines.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    assert!(output.status.success(), "{display}:\n{text}");
    assert!(!text.contains("eldur:"), "{display}:\n{text}");
    assert!(!text.contains("Warning:"), "{display}:\n{text}");
}
