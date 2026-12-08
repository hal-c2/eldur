//! On a closed page (no `eldurOpenElements`), a transition runs as a QML
//! Behavior and a script's `getComputedStyle` reads the colour on its way off
//! the drawn item (`_gInFlight`). That read must stay in the world where no
//! link is visited (Selectors 4 §8.2), even for a link a frame has made
//! `:visited`: while its background moves, a script sees only the unvisited
//! white going to black, never the visited green.
//!
//! The expected values are Chromium's: Playwright's Chromium 158.0.8127.18,
//! launched with `--disable-gpu`, loading the same page (and an empty
//! `frame.html`) at 800x600 from a `file://` URL and calling `state()`, then
//! `restyle()` and `state()` every 200 ms: "rgb(0, 0, 255) rgb(255, 255,
//! 255)" before, grey backgrounds (204, 153, 102, 47) on the way, and
//! "rgb(0, 0, 0) rgb(0, 0, 0)" at the end. Headless Chromium keeps no
//! history, so it never draws the visited green; what holds the visited world
//! apart here is the read, which a script gets the same in either case.
//!
//! What this does not yet cover: a closed page draws no `:visited` colour at
//! all (the link stays white until the class change), so the drawn item never
//! holds green for the read to leak; this test keeps that so when closed pages
//! learn to draw it. A closed page's script also reads `color` at its end
//! value at once rather than on its way, as Chromium does, so only the
//! background is checked mid-flight.

mod support;

use eldur_convert::{Input, NoResources, Options, RootKind};

const PAGE: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0;font:16px/20px sans-serif}
a{display:block;width:100px;height:20px;color:rgb(0,0,255);background-color:rgb(255,255,255);transition:color 1s linear,background-color 1s linear}
a:visited{color:rgb(255,0,0);background-color:rgb(0,128,0)}
a.x{color:rgb(0,0,0);background-color:rgb(0,0,0)}
</style></head><body><iframe src="frame.html" style="display:block;width:0;height:0;border:0"></iframe><a id="a" href="frame.html">link</a>
<script>
var a = document.getElementById("a");
function state() { var cs = getComputedStyle(a); return cs.color + " " + cs.backgroundColor; }
function restyle() { a.className = "x"; return state(); }
</script></body></html>"##;

const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "VisitedMotionClosed"
    when: windowShown

    function background(said) {
        const m = /rgb\((\d+), (\d+), (\d+)\)$/.exec(said)
        verify(m, said)
        return [Number(m[1]), Number(m[2]), Number(m[3])]
    }

    function test_a_closed_page_reads_no_visited_colour_on_its_way() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
        // The page is closed: the in-flight value comes off the drawn item.
        verify(page.eldurOpenElements !== true, "a closed page")
        wait(500)
        compare(page.callForTest("state"), "rgb(0, 0, 255) rgb(255, 255, 255)")
        page.callForTest("restyle")
        let moving = 0
        for (let i = 0; i < 8; ++i) {
            wait(150)
            const said = page.callForTest("state")
            const [r, g, b] = background(said)
            // White to black is grey all the way; green would be the visited world.
            verify(r === g && g === b, said)
            if (r > 0 && r < 255)
                ++moving
        }
        verify(moving >= 2, "the background was read on its way " + moving + " times")
        const done = "rgb(0, 0, 0) rgb(0, 0, 0)"
        tryVerify(() => page.callForTest("state") === done, 3000, page.callForTest("state"))
    }
}
}
"##;

#[test]
fn a_closed_page_reads_no_visited_colour_on_its_way() {
    if support::no_qt() {
        return;
    }
    let out = eldur_convert::convert(
        &Input {
            html: PAGE.to_owned(),
            url: "visited/index.html".to_owned(),
        },
        &Options {
            root: RootKind::Item,
            ..Options::default()
        },
        &mut NoResources,
    );
    let dir = std::env::temp_dir().join(format!(
        "eldur-visited-motion-closed-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    // A test can only reach the page's functions through the page's root.
    let main = dir.join("Main.qml");
    let main_text = std::fs::read_to_string(&main).expect("Main.qml");
    let at = main_text.rfind('}').expect("root object");
    let hooks = "    function callForTest(name) { return Page[name](); }\n";
    std::fs::write(
        &main,
        format!("{}{hooks}{}", &main_text[..at], &main_text[at..]),
    )
    .expect("write");
    std::fs::write(dir.join("tst_visited_motion_closed.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_visited_motion_closed.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    assert!(output.status.success(), "{text}");
    assert!(!text.contains("eldur:"), "{text}");
    assert!(!text.contains("Warning:"), "{text}");
}
