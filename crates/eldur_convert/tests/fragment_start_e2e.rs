//! A page whose URL has a fragment opens scrolled to it, as a browser opens
//! it: Chromium at 1280×800 loads `page.html#b` at `scrollY` 650, the
//! same place following `#b` takes it to (`fragment_e2e.rs`). The layout
//! places the target after the page is made, so the scroll follows it there.

mod support;

use eldur_convert::{Input, NoResources, Options};

const PAGE: &str = r##"<!doctype html><html><body style="margin:0">
<p style="margin:0;height:20px">top</p>
<div style="height:600px"></div><h2 id=b style="margin:30px 0 0;border-top:5px solid red;height:40px">B</h2><div style="height:600px"></div><p id=last style="margin:0;height:20px">last</p><div style="height:1200px"></div>
</body></html>"##;

/// The same page with a script, which a page with a runtime handles too.
const SCRIPTED: &str = r##"<!doctype html><html><body style="margin:0">
<p style="margin:0;height:20px">top</p>
<div style="height:600px"></div><h2 id=b style="margin:30px 0 0;border-top:5px solid red;height:40px">B</h2><div style="height:600px"></div><p id=last style="margin:0;height:20px">last</p><div style="height:1200px"></div>
<script>document.getElementById("last").addEventListener("click", function () {});</script>
</body></html>"##;

const TEST: &str = r###"
import QtQuick
import QtTest

Item {
    id: host

TestCase {
    name: "FragmentStart"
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

    function test_the_page_opens_at_its_fragment() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        verify(page !== null, "no window")
        const flick = flickableIn(page.contentItem)
        verify(flick, "no flickable")
        tryCompare(flick, "contentY", 650)
        // Once the reader scrolls, the page stays where they put it, though
        // the view changes size.
        flick.contentY = 100
        page.height = 700
        tryCompare(flick, "height", 700)
        page.height = 750
        tryCompare(flick, "height", 750)
        wait(50)
        compare(flick.contentY, 100)
    }
}
}
"###;

#[test]
fn a_page_opens_at_its_urls_fragment() {
    run("plain", PAGE);
}

#[test]
fn a_page_with_scripts_opens_at_its_urls_fragment() {
    run("scripted", SCRIPTED);
}

fn run(name: &str, page: &str) {
    if support::no_qt() {
        return;
    }
    let out = eldur_convert::convert(
        &Input {
            html: page.to_owned(),
            url: "/page/index.html#b".to_owned(),
        },
        &Options::default(),
        &mut NoResources,
    );
    let dir = std::env::temp_dir().join(format!(
        "eldur-fragment-start-{name}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    std::fs::write(dir.join("tst_fragment_start.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_fragment_start.qml"))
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
