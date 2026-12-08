//! A root element wider than the window scrolls sideways as far as its
//! margin box reaches. At 800×600 Chromium 158 (Playwright, `--disable-gpu`)
//! gives the scrolling element's `scrollWidth`, and `scrollX` after
//! `scrollTo(1e6, 0)`, as in `CASES`; an `overflow-x: hidden` root scrolls
//! there too. Whether the user moves it sideways is Chromium's too, from
//! Playwright's `mouse.wheel(150, 0)` and an `ArrowRight` press: not past an
//! `overflow-x: hidden` root, which still scrolls down by the wheel.

mod support;

use eldur_convert::{Input, NoResources, Options};

/// The root's style, Chromium's `scrollWidth`, its furthest `scrollX`, and
/// whether the wheel and the keys move it sideways.
const CASES: &[(&str, &str, f64, f64, bool)] = &[
    ("wide", "width:1200px", 1200.0, 400.0, true),
    ("left", "width:1200px;margin-left:50px", 1250.0, 450.0, true),
    (
        "right",
        "width:1200px;margin-right:50px",
        1250.0,
        450.0,
        true,
    ),
    (
        "padded",
        "width:1200px;padding:0 100px",
        1400.0,
        600.0,
        true,
    ),
    ("centred", "width:1200px;margin:0 auto", 1200.0, 400.0, true),
    ("least", "min-width:1000px", 1000.0, 200.0, true),
    (
        "hidden",
        "width:1200px;overflow-x:hidden",
        1200.0,
        400.0,
        false,
    ),
    ("auto", "width:1200px;overflow-x:auto", 1200.0, 400.0, true),
    ("plain", "", 800.0, 0.0, false),
];

const TEST: &str = r###"
import QtQuick
import QtTest

Item {
    id: host

TestCase {
    name: "ViewportWidth"
    when: windowShown

    function flickableIn(item) {
        for (const child of item.children) {
            if (child instanceof Flickable)
                return child
            const inner = flickableIn(child)
            if (inner)
                return inner
        }
        return null
    }
    // What moves the page as keys and the wheel do.
    function inputOf(item, flick) {
        for (const child of item.children) {
            if (child.scroller === flick && typeof child.moveTo === "function")
                return child
            const inner = inputOf(child, flick)
            if (inner)
                return inner
        }
        return null
    }

    function test_the_page_scrolls_as_wide_as_its_root_data() {
        return CASES
    }
    function test_the_page_scrolls_as_wide_as_its_root(data) {
        const component = Qt.createComponent(data.tag + "/Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        verify(page !== null, "no window")
        const flick = flickableIn(page.contentItem)
        verify(flick, "no flickable")
        tryCompare(flick, "width", 800)
        tryVerify(() => Math.abs(flick.contentWidth - data.scrollWidth) < 1, 2000,
                  "contentWidth " + flick.contentWidth)
        const input = inputOf(flick, flick)
        verify(input, "no scroll input")
        page.visible = true
        const view = page.contentItem
        waitForRendering(view)
        mouseMove(view, 400, 300)
        mouseWheel(view, 400, 300, -120, 0)
        compare(flick.contentX > 0, data.user, "wheel sideways: contentX " + flick.contentX)
        flick.contentX = 0
        input.keyStep(Qt.Key_Right)
        compare(flick.contentX > 0, data.user, "right arrow: contentX " + flick.contentX)
        flick.contentX = 0
        mouseWheel(view, 400, 300, 0, -120)
        verify(flick.contentY > 0, "wheel down: contentY " + flick.contentY)
        input.moveTo(1e6, 0)
        verify(Math.abs(flick.contentX - data.furthest) < 1, "contentX " + flick.contentX)
    }
}
}
"###;

#[test]
fn a_root_wider_than_the_window_scrolls_sideways() {
    if support::no_qt() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("eldur-viewport-width-{}", std::process::id()));
    let mut cases = String::from("[");
    for (tag, style, scroll_width, furthest, user) in CASES {
        // Tall enough that the wheel has somewhere to take it down.
        let html = format!(
            "<!DOCTYPE html><html style=\"{style}\"><body style=\"margin:0;height:2000px\"><p>x</p></body></html>"
        );
        let out = eldur_convert::convert(
            &Input {
                html,
                url: "/page/index.html".to_owned(),
            },
            &Options::default(),
            &mut NoResources,
        );
        let case = dir.join(tag);
        std::fs::create_dir_all(&case).expect("temp dir");
        for file in &out.files {
            let path = case.join(&file.path);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("output dir");
            }
            std::fs::write(path, &file.contents).expect("write output");
        }
        cases.push_str(&format!(
            "{{ tag: \"{tag}\", scrollWidth: {scroll_width}, furthest: {furthest}, user: {user} }}, "
        ));
    }
    cases.push(']');
    let test = TEST.replace("return CASES", &format!("return {cases}"));
    std::fs::write(dir.join("tst_viewport_width.qml"), test).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_viewport_width.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    assert!(output.status.success(), "{text}");
}
