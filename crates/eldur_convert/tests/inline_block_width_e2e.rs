//! An inline-block's shrink-to-fit width (CSS 2.2 §10.3.9): its preferred
//! width, no wider than the line less its margins, capped by `max-width`.
//! The expected widths are Chromium's.

mod support;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r##"<!doctype html><style>
body{margin:0;font:16px/20px sans-serif}
div{width:200px}
.ib{display:inline-block;background:#ccc}
</style>
<div><button id="capped" style="max-width:60px">Lorem ipsum dolor sit</button></div>
<div><button id="capwide" style="max-width:150px">Lorem ipsum dolor sit amet consectetur</button></div>
<div style="width:100px"><button id="overb" style="margin:0 80px">some text here</button></div>
<div><button id="nowrap" style="white-space:nowrap;max-width:60px">Lorem ipsum</button></div>
<div style="width:100px"><span id="over" class="ib" style="margin:0 80px">some text here</span></div>
<script>
for (const id of ["capped", "capwide", "overb", "nowrap", "over"]) {
    console.log("IB " + id + " " + document.getElementById(id).getBoundingClientRect().width.toFixed(1));
}
</script>
"##;

const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "InlineBlockWidth"
    when: windowShown

    function test_page() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
    }
}
}
"##;

/// Chromium's widths of the page above, at 800×600 (`--disable-gpu`).
const CHROMIUM: [(&str, f32); 4] = [
    // `max-width` caps a button whose label wraps; the label's widest word
    // and the line are what it may not shrink below, not what it may not
    // grow past.
    ("capped", 60.0),
    ("capwide", 150.0),
    // The line less the margins is negative: the label's widest word.
    ("overb", 48.6),
    // A label that does not wrap is capped too.
    ("nowrap", 60.0),
];

#[test]
fn an_inline_block_is_capped_by_max_width_and_never_narrower_than_nothing() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    let dir = std::env::temp_dir().join(format!("eldur-inline-block-width-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    std::fs::write(dir.join("tst_width.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_width.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    let width = |id: &str| -> f32 {
        let tag = format!("IB {id} ");
        let line = text
            .lines()
            .find_map(|l| l.find(&tag).map(|at| &l[at + tag.len()..]))
            .unwrap_or_else(|| panic!("no width of {id}\n{text}"));
        line.trim().parse().expect("a width")
    };
    let mut wrong = Vec::new();
    for (id, want) in CHROMIUM {
        let got = width(id);
        // A pixel for the fonts' rounding, which differs between the two.
        if (got - want).abs() > 1.0 {
            wrong.push(format!("{id}: {got}, Chromium {want}"));
        }
    }
    // Chromium gives the text-only inline-block its widest word (39.1px),
    // which Eldur does not measure for a box that is not a button: it is
    // given what the line leaves it, which is nothing, not a negative width
    // that would pull what follows it into its margin.
    let over = width("over");
    if !(0.0..=40.0).contains(&over) {
        wrong.push(format!("over: {over}, Chromium 39.1"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}\n{text}");
    let problems = support::problem_lines(&text, |l| {
        l.contains("FAIL!") || l.contains("QWARN") || l.contains("Error:")
    });
    assert!(problems.is_empty(), "{problems:?}\n{text}");
    // A runner that ends abnormally after printing every width says so only
    // in its exit status.
    assert!(output.status.success(), "{text}");
}
