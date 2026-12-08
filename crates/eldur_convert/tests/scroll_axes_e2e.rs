//! A scrolling box moves for the user only along an axis whose `overflow` is
//! not `hidden`; a script moves it along both. A wheel the box does not take
//! goes on to the page. At 800×600 Chromium 158 (Playwright, `--disable-gpu`)
//! over a 300×200 box holding a 900×800 one, with the pointer on the box:
//! `mouse.wheel(150, 0)` and `mouse.wheel(0, 150)`, then a click on the box and
//! `ArrowRight` and `ArrowDown`, give `CASES`; setting `scrollLeft` and
//! `scrollTop` to 100 sets both in every case, and with both at their end,
//! `mouse.wheel(0, 150)` scrolls the page. A box built by a script is checked
//! as well as one in the markup.
//!
//! Not yet followed: Chromium hands `ArrowDown` on the `overflow-y: hidden`
//! box on to the page too, which Eldur does not.

mod support;

use eldur_convert::{Input, NoResources, Options, RootKind};

/// The box's `overflow`; whether the wheel moves the box sideways, down, or
/// moves the page down; and whether the keys move the box sideways and down.
const CASES: &[(&str, &str, [bool; 5])] = &[
    (
        "xhidden",
        "overflow-x:hidden;overflow-y:auto",
        [false, true, false, false, true],
    ),
    (
        "yhidden",
        "overflow-x:auto;overflow-y:hidden",
        [true, false, true, true, false],
    ),
    ("auto", "overflow:auto", [true, true, false, true, true]),
    // Beside a hidden axis a visible one computes to `auto` (CSS Overflow 3).
    (
        "xonly",
        "overflow-x:hidden",
        [false, true, false, false, true],
    ),
    (
        "yonly",
        "overflow-y:hidden",
        [true, false, true, true, false],
    ),
];

const TEST: &str = r###"
import QtQuick
import QtTest

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "ScrollAxes"
    when: windowShown

    function find(item, test) {
        for (const child of item.children) {
            if (test(child))
                return child
            const inner = find(child, test)
            if (inner)
                return inner
        }
        return null
    }

    function test_the_user_scrolls_along_what_is_not_hidden_data() {
        return CASES
    }
    function test_the_user_scrolls_along_what_is_not_hidden(data) {
        const component = Qt.createComponent(data.tag + "/Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        verify(page !== null, "no page")
        waitForRendering(page)
        const root = find(page, c => c instanceof Flickable)
        verify(root, "no page scroller")
        let box = null
        tryVerify(() => (box = find(root, c => c instanceof Flickable && c.width === 300)) !== null,
                  3000, "no box scroller")
        tryVerify(() => box.contentWidth > 800 && box.contentHeight > 700, 3000,
                  "box content " + box.contentWidth + "x" + box.contentHeight)
        const reset = () => { box.contentX = 0; box.contentY = 0; root.contentY = 0 }
        const at = box.mapToItem(page, 150, 100)
        mouseMove(page, at.x, at.y)
        mouseWheel(page, at.x, at.y, -120, 0)
        compare(box.contentX > 0, data.wheelX, "wheel sideways: box " + box.contentX)
        reset()
        mouseWheel(page, at.x, at.y, 0, -120)
        compare(box.contentY > 0, data.wheelY, "wheel down: box " + box.contentY)
        compare(root.contentY > 0, data.pageY, "wheel down: page " + root.contentY)
        reset()
        mouseClick(page, at.x, at.y)
        keyClick(Qt.Key_Right)
        compare(box.contentX > 0, data.keyX, "right arrow: box " + box.contentX)
        reset()
        keyClick(Qt.Key_Down)
        compare(box.contentY > 0, data.keyY, "down arrow: box " + box.contentY)
        page.callForTest()
        compare(box.contentX, 100, "script sideways")
        compare(box.contentY, 100, "script down")
        // At its end, a box hands the wheel on to the page.
        box.contentX = box.contentWidth - box.width
        box.contentY = box.contentHeight - box.height
        root.contentY = 0
        mouseWheel(page, at.x, at.y, 0, -120)
        verify(root.contentY > 0, "wheel down at the end: page " + root.contentY)
    }
}
}
"###;

#[test]
fn the_user_scrolls_a_box_along_what_is_not_hidden() {
    if support::no_qt() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("eldur-scroll-axes-{}", std::process::id()));
    let mut cases = String::from("[");
    for (tag, overflow, [wheel_x, wheel_y, page_y, key_x, key_y]) in CASES {
        let content = "<div style=\"width:900px;height:800px\"></div>";
        let style =
            format!("position:absolute;left:100px;top:100px;width:300px;height:200px;{overflow}");
        // In the markup, and built by a script on a page that keeps the
        // elements it creates open to restyling.
        let pages = [
            (
                tag.to_string(),
                format!("<div id=\"b\" style=\"{style}\">{content}</div>"),
            ),
            (
                format!("{tag}-built"),
                format!(
                    "<script>var b = document.createElement(\"div\"); b.id = \"b\"; \
                     b.setAttribute(\"style\", \"{style}\"); b.innerHTML = '{content}'; \
                     document.body.appendChild(b);</script>"
                ),
            ),
        ];
        for (name, body) in pages {
            let html = format!(
                "<!DOCTYPE html><html><body style=\"margin:0;height:3000px\">{body}\
                 <script>function scrolled() {{ var e = document.getElementById(\"b\"); \
                 e.scrollLeft = 100; e.scrollTop = 100; }}</script></body></html>"
            );
            let out = eldur_convert::convert(
                &Input {
                    html,
                    url: "/page/index.html".to_owned(),
                },
                &Options {
                    root: RootKind::Item,
                    ..Options::default()
                },
                &mut NoResources,
            );
            let case = dir.join(&name);
            std::fs::create_dir_all(&case).expect("temp dir");
            for file in &out.files {
                let path = case.join(&file.path);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).expect("output dir");
                }
                std::fs::write(path, &file.contents).expect("write output");
            }
            // A test reaches the page's functions through its root.
            let main = case.join("Main.qml");
            let text = std::fs::read_to_string(&main).expect("Main.qml");
            let at = text.rfind('}').expect("root object");
            let hook = "    function callForTest() { return Page.scrolled(); }\n";
            std::fs::write(&main, format!("{}{hook}{}", &text[..at], &text[at..])).expect("write");
            cases.push_str(&format!(
                "{{ tag: \"{name}\", wheelX: {wheel_x}, wheelY: {wheel_y}, pageY: {page_y}, \
                 keyX: {key_x}, keyY: {key_y} }}, "
            ));
        }
    }
    cases.push(']');
    let test = TEST.replace("return CASES", &format!("return {cases}"));
    std::fs::write(dir.join("tst_scroll_axes.qml"), test).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_scroll_axes.qml"))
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
    assert!(!text.contains("eldur:"), "{text}");
}
