//! A wheel over a scrolling box inside another goes to the inner box, and once
//! that is at its end, to the outer one, not past it to the page. At 800×600
//! Chromium 158 (Playwright, `--disable-gpu`), a 300×200 `overflow: auto` box
//! holding a 200×100 one over 400×300 content, and 900×800 below it, with the
//! pointer on the inner box: `mouse.wheel(0, 150)` scrolls the inner box 150
//! down, and with the inner box at its end, the outer box 150 down; the page
//! stays. A pair built by a script is checked as well as one in the markup.

mod support;

use eldur_convert::{Input, NoResources, Options, RootKind};

const TEST: &str = r###"
import QtQuick
import QtTest

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "NestedScroll"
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

    function test_a_box_at_its_end_hands_the_wheel_to_the_one_around_it_data() {
        return CASES
    }
    function test_a_box_at_its_end_hands_the_wheel_to_the_one_around_it(data) {
        const component = Qt.createComponent(data.tag + "/Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        verify(page !== null, "no page")
        waitForRendering(page)
        const root = find(page, c => c instanceof Flickable)
        verify(root, "no page scroller")
        let outer = null
        let inner = null
        tryVerify(() => (outer = find(root, c => c instanceof Flickable && c.width === 300)) !== null
                  && (inner = find(root, c => c instanceof Flickable && c.width === 200)) !== null,
                  3000, "no box scrollers")
        tryVerify(() => outer.contentHeight > 800 && inner.contentHeight > 200, 3000,
                  "content " + outer.contentHeight + " " + inner.contentHeight)
        const at = inner.mapToItem(page, 100, 50)
        mouseMove(page, at.x, at.y)
        mouseWheel(page, at.x, at.y, 0, -120)
        verify(inner.contentY > 0, "first wheel: inner " + inner.contentY)
        compare(outer.contentY, 0, "first wheel: outer")
        inner.contentY = inner.contentHeight - inner.height
        mouseWheel(page, at.x, at.y, 0, -120)
        verify(outer.contentY > 0, "wheel at the inner end: outer " + outer.contentY)
        compare(root.contentY, 0, "wheel at the inner end: page")
    }
}
}
"###;

#[test]
fn a_box_at_its_end_hands_the_wheel_to_the_box_around_it() {
    if support::no_qt() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("eldur-nested-scroll-{}", std::process::id()));
    let outer = "position:absolute;left:100px;top:100px;width:300px;height:200px;overflow:auto";
    let inner = "width:200px;height:100px;overflow:auto";
    let pages = [
        (
            "markup",
            format!(
                "<div style=\"{outer}\"><div style=\"{inner}\">\
                 <div style=\"width:400px;height:300px\"></div></div>\
                 <div style=\"width:900px;height:800px\"></div></div>"
            ),
        ),
        // On a page that keeps the elements it creates open to restyling.
        (
            "built",
            format!(
                "<script>var o = document.createElement(\"div\"); o.setAttribute(\"style\", \"{outer}\"); \
                 var i = document.createElement(\"div\"); i.setAttribute(\"style\", \"{inner}\"); \
                 i.innerHTML = '<div style=\"width:400px;height:300px\"></div>'; o.appendChild(i); \
                 var f = document.createElement(\"div\"); f.setAttribute(\"style\", \"width:900px;height:800px\"); \
                 o.appendChild(f); document.body.appendChild(o);</script>"
            ),
        ),
    ];
    let mut cases = String::from("[");
    for (name, body) in pages {
        let html = format!(
            "<!DOCTYPE html><html><body style=\"margin:0;height:3000px\">{body}</body></html>"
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
        let case = dir.join(name);
        std::fs::create_dir_all(&case).expect("temp dir");
        for file in &out.files {
            let path = case.join(&file.path);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("output dir");
            }
            std::fs::write(path, &file.contents).expect("write output");
        }
        cases.push_str(&format!("{{ tag: \"{name}\" }}, "));
    }
    cases.push(']');
    let test = TEST.replace("return CASES", &format!("return {cases}"));
    std::fs::write(dir.join("tst_nested_scroll.qml"), test).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_nested_scroll.qml"))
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
