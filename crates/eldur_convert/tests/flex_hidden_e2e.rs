//! A flex item that is `display: none` is not an item: `justify-content`
//! places the free space around the items that are shown (Flexbox 1 §4,
//! §8.2), and once a script shows the item, around it too. Positions are run
//! in qmltestrunner against Chromium's.

mod support;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r#"<!doctype html><html><head><style>
body { margin: 0 }
.row { display: flex; width: 600px; height: 20px }
.row div { width: 100px; flex: none; background: #888 }
.off { display: none }
</style></head><body>
<div class=row style="justify-content: space-between"><div id=a1></div><div id=b1></div><div id=c1 class=off></div></div>
<div class=row style="justify-content: space-between"><div id=a2></div><div id=b2 class=off></div><div id=c2></div></div>
<div class=row style="justify-content: space-around"><div id=a3 class=off></div><div id=b3></div><div id=c3></div></div>
<div class=row style="justify-content: space-evenly"><div id=a4></div><div id=b4 class=off></div><div id=c4 class=off></div><div id=d4></div></div>
<div class=row><div id=a5 style="margin-right: auto"></div><div id=b5 class=off></div><div id=c5></div></div>
<script>
// Named so that they get an objectName the test can find, and kept though
// hidden, because a script could show them.
var named = ['a1','b1','c1','a2','b2','c2','a3','b3','c3','a4','b4','c4','d4','a5','b5','c5']
  .map(function (id) { return document.getElementById(id); });
</script></body></html>"#;

/// Chromium, `getBoundingClientRect().x` at 1280×800, as loaded and with
/// `c1`, `b2` and `a3` shown.
const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "FlexHidden"
    when: windowShown

    property var page
    function check(name, x) {
        const item = findChild(page, name)
        verify(item, name)
        const at = item.mapToItem(page, 0, 0).x
        verify(Math.abs(at - x) <= 0.5, name + " x " + at + ", Chromium " + x)
    }
    function show(names) {
        for (const name of names)
            findChild(page, name).visible = true
        waitForRendering(page)
    }

    function init() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
    }

    function test_a_hidden_last_item_leaves_the_space_between_the_others() {
        check("a1", 0)
        check("b1", 500)
        show(["c1"])
        check("a1", 0)
        check("b1", 250)
        check("c1", 500)
    }

    function test_a_hidden_middle_item_leaves_one_space() {
        check("a2", 0)
        check("c2", 500)
        show(["b2"])
        check("b2", 250)
        check("c2", 500)
    }

    function test_a_hidden_first_item_takes_no_space_around() {
        check("b3", 100)
        check("c3", 400)
        show(["a3"])
        check("a3", 50)
        check("b3", 250)
        check("c3", 450)
    }

    // An auto margin is its item's: a hidden neighbour does not take it away.
    function test_an_auto_margin_stays_beside_a_hidden_item() {
        check("a5", 0)
        check("c5", 500)
        show(["b5"])
        check("a5", 0)
        check("b5", 400)
        check("c5", 500)
    }

    function test_two_hidden_items_take_no_space_evenly() {
        check("a4", 133.328125)
        check("d4", 366.65625)
    }
}
}
"##;

#[test]
fn hidden_flex_items_take_no_free_space() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    let dir = std::env::temp_dir().join(format!("eldur-flex-hidden-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    std::fs::write(dir.join("tst_flex_hidden.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_flex_hidden.qml"))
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
}
