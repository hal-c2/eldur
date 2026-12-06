//! Grid items placed in the same area overlap there (CSS Grid 2 §9.1); a
//! Qt `GridLayout` holds one item in a cell and refuses the others with a
//! warning. A button's loading spinner over its hidden label is the common
//! case. Positions are run in qmltestrunner against Chromium's.

mod support;

use std::path::Path;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r#"<!doctype html><html><head><style>
body { margin: 0 }
.c { display: grid; width: 200px; grid-template-columns: min-content minmax(0px, auto) min-content;
     grid-template-areas: "lead text trail"; align-items: center }
.lead { grid-area: lead; width: 10px; height: 10px; background: #888 }
.trail { grid-area: trail; width: 10px; height: 10px; background: #888 }
.spin { grid-area: text; place-self: center; width: 16px; height: 16px; background: #00f }
.label { grid-area: text; width: 60px; height: 30px; visibility: hidden; background: #f00 }
.s { display: grid; width: 300px }
.big { grid-area: 1 / 1; width: 100px; height: 40px; background: #ccc }
.corner { grid-area: 1 / 1; justify-self: end; align-self: end; width: 30px; height: 20px; background: #0a0 }
.fill { grid-area: 1 / 1; background: #00a3 }
.p { display: grid; grid-template-columns: 50px 50px }
.wide { grid-area: 1 / 1 / 2 / 3; height: 20px; background: #ccc }
.half { grid-column: 2; grid-row: 1; height: 10px; background: #0a0 }
</style></head><body>
<div class=c><div id=lead class=lead></div><div id=spin class=spin></div><div id=label class=label></div><div id=trail class=trail></div></div>
<div class=s><div id=big class=big></div><div id=corner class=corner></div><div id=fill class=fill></div></div>
<div class=p><div class=wide></div><div class=half></div></div>
<script>
// Named so that they get an objectName the test can find.
var named = ['lead', 'spin', 'label', 'trail', 'big', 'corner', 'fill'].map(function (id) {
  return document.getElementById(id);
});
</script></body></html>"#;

/// Chromium, `getBoundingClientRect()` at 1280×800: `[x, y, width,
/// height]`.
const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "GridSharedArea"
    when: windowShown

    property var page
    function check(name, x, y, width, height) {
        const item = findChild(page, name)
        verify(item, name)
        const at = item.mapToItem(page, 0, 0)
        verify(Math.abs(at.x - x) <= 0.5, name + " x " + at.x + ", Chromium " + x)
        verify(Math.abs(at.y - y) <= 0.5, name + " y " + at.y + ", Chromium " + y)
        verify(Math.abs(item.width - width) <= 0.5, name + " width " + item.width + ", Chromium " + width)
        verify(Math.abs(item.height - height) <= 0.5, name + " height " + item.height + ", Chromium " + height)
    }

    function init() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
    }

    function test_items_share_their_area() {
        check("lead", 0, 10, 10, 10)
        check("spin", 92, 7, 16, 16)
        check("label", 10, 0, 60, 30)
        check("trail", 190, 10, 10, 10)
        check("big", 0, 30, 100, 40)
        check("corner", 270, 50, 30, 20)
        check("fill", 0, 30, 300, 40)
    }
}
}
"##;

/// Areas that overlap without being the same share the one that holds them
/// both, which places the smaller item wrong: said so.
#[test]
fn areas_that_only_overlap_are_reported() {
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    let said: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("whose areas overlap"))
        .collect();
    // The `.p` grid, not the ones whose items share an area exactly.
    assert_eq!(said.len(), 1, "{:?}", out.diagnostics);
}

#[test]
fn items_in_one_grid_area_overlap_as_in_chromium() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    let dir = std::env::temp_dir().join(format!("eldur-grid-shared-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    write(&dir, &out);
    std::fs::write(dir.join("tst_grid_shared.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_grid_shared.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let log = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let text = format!("{log}\n{}", out.main_qml().unwrap_or_default());
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    assert!(output.status.success(), "{text}");
    // A refused item still loads and draws, at the grid's origin.
    assert!(!log.contains("QGridLayoutEngine"), "{text}");
}

fn write(dir: &Path, out: &eldur_convert::Output) {
    for f in &out.files {
        let path = dir.join(&f.path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("dir");
        }
        std::fs::write(path, &f.contents).expect("write");
    }
}
