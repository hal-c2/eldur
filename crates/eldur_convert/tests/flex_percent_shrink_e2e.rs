//! A row item that shrinks from a percentage basis keeps that share of the
//! row beside growing items, whether their `flex-grow` factors are equal
//! or not (Flexbox 1 §9.7). Boxes are run in qmltestrunner against
//! Chromium's.

mod support;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r#"<!doctype html><html><head><style>
body { margin: 0 }
.row { display: flex; width: 1000px; height: 40px }
.row div { background: #888 }
</style></head><body>
<div class=row><div id=a style="flex: 1"></div><div id=b style="flex: 2"></div><div id=c style="flex: 0 1 20%"></div></div>
<div class=row><div id=d style="flex: 1"></div><div id=e style="flex: 1"></div><div id=f style="flex: 0 1 20%"></div></div>
<script>var named = ["a","b","c","d","e","f"].map(i => document.getElementById(i));</script>
</body></html>"#;

/// Chromium's `getBoundingClientRect()` at 1280×800, as x and width.
const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "FlexPercentShrink"
    when: windowShown

    property var page
    function box(name, x, w) {
        const item = findChild(page, name)
        verify(item, name)
        const at = item.mapToItem(page, 0, 0).x
        verify(Math.abs(at - x) <= 0.5 && Math.abs(item.width - w) <= 0.5,
               name + " " + at + "+" + item.width + ", Chromium " + x + "+" + w)
    }

    function init() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
    }

    // Chromium: a 0+266.67, b 266.67+533.33. Qt's stretch factors do not
    // split free space in their ratio (the converter reports this), so the
    // growers are held to sharing what the percentage leaves, b the larger.
    function test_unequal_growers_stay_unequal() {
        const a = findChild(page, "a"), b = findChild(page, "b")
        verify(b.width > a.width, "a " + a.width + ", b " + b.width)
        verify(Math.abs(a.width + b.width - 800) <= 0.5, "a + b " + (a.width + b.width))
        box("c", 800, 200)
    }

    function test_equal_growers_leave_the_percentage() {
        box("d", 0, 400)
        box("e", 400, 400)
        box("f", 800, 200)
    }
}
}
"##;

#[test]
fn a_percentage_shrink_basis_sits_beside_growers() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    let dir =
        std::env::temp_dir().join(format!("eldur-flex-percent-shrink-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    std::fs::write(dir.join("tst_flex_percent_shrink.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_flex_percent_shrink.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
        out.main_qml().unwrap_or_default()
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    assert!(output.status.success(), "{text}");
    assert!(!text.contains("recursive rearrange"), "{text}");
}
