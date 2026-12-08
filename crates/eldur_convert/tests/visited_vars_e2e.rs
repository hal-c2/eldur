//! A `:visited` rule's colour is drawn when it waits on `var()`, whether a
//! longhand (`background-color`) or a shorthand that sets it (`background`)
//! names it, on a block link or an inline one, and a script still reads the
//! unvisited colour (Selectors 4 §8.2).
//!
//! Chromium 158.0.8127.18 (Playwright's full Chromium, new headless mode, a
//! persistent profile, `--disable-gpu`, 800x600) draws all three links of
//! the same page, served over http, in rgb(0, 128, 0) once the page's URL
//! has been visited (by clicking a link to it and loading it again): the
//! inline link's box at (1, 2), (20, 2) and (36, 17), the blocks at (50, 30),
//! (50, 50) and (50, 70), with (60, 10), beside the inline link, white.
//! `getComputedStyle` gives rgb(255, 255, 255) for each. Playwright's headless shell keeps no history, so draws none as
//! visited.

mod support;

use eldur_convert::{Options, RootKind, convert_str};

// The links are a script's, so the runtime styles them; each is a link to the
// page itself, which is visited.
const PAGE: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>
:root{--c: rgb(0, 128, 0)}
body{margin:0;font:16px/20px sans-serif}
a{display:block;width:100px;height:20px;color:rgb(0,0,0)}
#a{background:rgb(255,255,255)}
#a:visited{background:var(--c)}
#b{background-color:rgb(255,255,255)}
#b:visited{background-color:var(--c)}
#c{background-color:rgb(255,255,255)}
#c:visited{background-color:rgb(0,128,0)}
#i{display:inline;background:rgb(255,255,255)}
#i:visited{background:var(--c)}
</style></head><body><p style="margin:0" id="p"></p>
<script>
var links = ["a", "b", "c"].map(function (id) {
  var a = document.createElement("a");
  a.id = id;
  a.href = "";
  a.textContent = id;
  document.body.appendChild(a);
  return a;
});
var inline = document.createElement("a");
inline.id = "i";
inline.href = "";
inline.textContent = "inline";
document.getElementById("p").appendChild(inline);
function read() {
  return links.concat([inline]).map(function (a) { return getComputedStyle(a).backgroundColor; }).join(" ");
}
</script></body></html>"##;

const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "VisitedVars"
    when: windowShown

    // An open page builds a link's item again when it restyles it, so the
    // drawn link is whichever item of its name is still in the scene.
    function drawn(item, name) {
        for (const child of item.children) {
            if (child.objectName === name && child.visible)
                return child
            const found = drawn(child, name)
            if (found)
                return found
        }
        return null
    }

    function test_visited_colour_through_var() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
        const white = "rgb(255, 255, 255) rgb(255, 255, 255) rgb(255, 255, 255) rgb(255, 255, 255)"
        compare(page.callForTest("read"), white)
        for (const name of ["c", "b", "a"])
            tryVerify(() => {
                const link = drawn(page, name)
                return link !== null && Qt.colorEqual(link.color, "#008000")
            }, 3000, name + " drawn visited")
        // An inline link is painted on its line, from the style the runtime
        // draws it with.
        tryVerify(() => page.inlineDrawnForTest() === "rgb(0, 128, 0)", 3000, "inline drawn visited")
        compare(page.inlineDrawnForTest(), "rgb(0, 128, 0)")
        compare(page.callForTest("read"), white)
    }
}
}
"##;

#[test]
fn visited_colour_through_var() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    let dir = std::env::temp_dir().join(format!("eldur-visited-vars-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    // A test can only reach the page's functions through the page's root.
    let main = dir.join("Main.qml");
    let main_text = std::fs::read_to_string(&main).expect("Main.qml");
    let at = main_text.rfind('}').expect("root object");
    let hooks = "    function callForTest(name) { return Page[name](); }\n\
                 function inlineDrawnForTest() { return Eldur._vStyle(Eldur._unwrap(Page.inline)).bg; }\n";
    std::fs::write(
        &main,
        format!("{}{hooks}{}", &main_text[..at], &main_text[at..]),
    )
    .expect("write");
    std::fs::write(dir.join("tst_visited_vars.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_visited_vars.qml"))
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
