//! A positioned `<button>` is the containing block of the absolutely
//! positioned boxes inside it (CSS 2 §10.1): an `inset: 0` span covers the
//! button's padding box, not the page. A `position: fixed` box is not the
//! button's, but still hides with what holds it. Run in qmltestrunner against
//! Chromium's `getBoundingClientRect()` at 1280×800.

mod support;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r#"<!doctype html><html><head><style>
body { margin: 0 }
button { position: relative; display: inline-flex; align-items: center; justify-content: center; height: 48px; padding: 0 20px; border: 1px solid #f24; background: #f24; color: white; font: 18px sans-serif; margin: 40px }
.o { position: absolute; inset: 0 }
</style></head><body>
<div style="height:200px;background:#ccc"></div>
<button id=b><span id=t class=o style="background:rgba(0,0,0,0.5)"></span><span style="position:relative;z-index:10">Request a demo</span></button>
<div id=w><button id=b2>Menu<span id=f style="position:fixed;left:0;top:0;width:30px;height:30px;background:#36c"></span></button></div>
<button id=b3><span id=t3 class=o style="z-index:5;background:rgba(0,0,0,0.5)"></span><span style="position:relative;z-index:1">Under</span></button>
<button id=b4 style="position:absolute;left:0;top:600px;margin:0"><span class=o style="z-index:5"></span>Over</button>
<button id=b5><span style="position:relative;z-index:10">Hi</span><span id=t5 class=o style="z-index:5"></span><span style="position:relative;z-index:1">lo</span></button>
<div id=d4 style="position:absolute;left:0;top:600px;width:60px;height:60px;z-index:2;background:#36c"></div>
<script>var named = [document.getElementById('b'), document.getElementById('t'), document.getElementById('w'), document.getElementById('f'), document.getElementById('b3'), document.getElementById('t3'), document.getElementById('b4'), document.getElementById('d4'), document.getElementById('b5'), document.getElementById('t5')];</script>
</body></html>"#;

/// Chromium: the button at (40, 240), 48 high; the span 1px in from its
/// border on every side. The label's width is the font's, so the span's
/// is checked against the button's.
const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "ButtonOverlay"
    when: windowShown

    property var page

    function init() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
    }

    function test_an_inset_span_covers_the_buttons_padding_box() {
        const b = findChild(page, "b")
        const t = findChild(page, "t")
        verify(b && t)
        const bp = b.mapToItem(page, 0, 0)
        const tp = t.mapToItem(page, 0, 0)
        compare(bp.x, 40)
        compare(bp.y, 240)
        compare(b.height, 48)
        compare(tp.x - bp.x, 1)
        compare(tp.y - bp.y, 1)
        compare(t.width, b.width - 2)
        compare(t.height, 46)
    }

    // The label is positioned at `z-index: 10`, the span at `auto`: the
    // label paints over it.
    function test_a_label_with_a_z_index_paints_over_the_span() {
        const b = findChild(page, "b")
        const t = findChild(page, "t")
        verify(b.contentItem.z > t.z, b.contentItem.z + " over " + t.z)
    }

    // The span is at `z-index: 5`, the label at 1: the span paints over it.
    function test_a_span_with_a_higher_z_index_paints_over_the_label() {
        const b = findChild(page, "b3")
        const t = findChild(page, "t3")
        verify(b && t)
        verify(t.z > b.contentItem.z, t.z + " over " + b.contentItem.z)
    }

    // An absolute button at `z-index: auto` makes no stacking context, so
    // its span at 5 paints over the later box at 2, and the button with it.
    function test_an_absolute_buttons_overlay_lifts_it_over_a_later_box() {
        const b = findChild(page, "b4")
        const d = findChild(page, "d4")
        verify(b && d)
        verify(b.z > d.z, b.z + " over " + d.z)
    }

    // Labels at 10 and 1 share one holder: it stacks as the highest, over
    // the span at 5, whichever label comes last.
    function test_the_label_holder_stacks_as_its_highest_label() {
        const b = findChild(page, "b5")
        const t = findChild(page, "t5")
        verify(b && t)
        verify(b.contentItem.z > t.z, b.contentItem.z + " over " + t.z)
    }

    // The window places it, not the button, which still hides it.
    function test_a_fixed_box_in_a_button_hides_with_its_ancestor() {
        const w = findChild(page, "w")
        const f = findChild(page, "f")
        verify(w && f)
        verify(f.visible)
        w.visible = false
        verify(!f.visible)
    }
}
}
"##;

#[test]
fn an_absolute_box_in_a_positioned_button_is_placed_by_it() {
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.message.contains("cannot hold out-of-flow")),
        "{:?}",
        out.diagnostics
    );
    if support::no_qt() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("eldur-button-overlay-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    std::fs::write(dir.join("tst_button_overlay.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_button_overlay.qml"))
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

/// A fixed box escapes a positioned element, and so still hides with a
/// hidden ancestor beyond it; an absolute box after it stays in that element,
/// which hides it, so it needs no slot of its own to be hidden by.
#[test]
fn a_fixed_box_leaves_its_absolute_sibling_without_a_slot() {
    const PAGE: &str = r#"<!doctype html><html><head><style>body { margin: 0 }</style></head><body>
<div id=w><div style="position:relative;height:50px"><span id=f style="position:fixed;left:0;top:0;width:10px;height:10px"></span><span id=a style="position:absolute;left:20px;top:0;width:10px;height:10px"></span></div></div>
<script>var named = [document.getElementById('w'), document.getElementById('f'), document.getElementById('a')];</script>
</body></html>"#;
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    let qml = out.main_qml().unwrap_or_default();
    let slots = qml
        .lines()
        .filter(|l| l.trim_start().starts_with("id: ") && l.contains("Slot"))
        .count();
    assert_eq!(slots, 1, "{qml}");
}
