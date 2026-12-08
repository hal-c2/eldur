//! A visited link's colours are drawn, and its transitions animate them, but
//! a script never sees them (Selectors 4 §8.2): not in `getAnimations()`, not
//! in an effect's `getKeyframes()`, and not in `getComputedStyle` while a
//! transition runs. A link that becomes visited starts no transition a script
//! can see, as nothing changed in the world where no link is visited; a class
//! change starts the transitions of that world.
//!
//! The expected lines are Chromium's: Playwright's Chromium 158.0.8127.18,
//! launched with `--disable-gpu`, loading the same page at 800x600 from a
//! `file://` URL and calling, through `page.evaluate`, `state()`, `visit()`,
//! (100 ms), `held()`, `finish()`, `restyle()`, (100 ms), `held()`,
//! `finish()`, (100 ms) and `state()`.

mod support;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:0;font:16px/20px sans-serif}
a{display:block;width:100px;height:20px;color:rgb(0,0,255);background-color:rgb(255,255,255);transition:color 1s linear,background-color 1s linear}
a:visited{color:rgb(255,0,0);background-color:rgb(0,128,0)}
a.x{color:rgb(0,0,0);background-color:rgb(0,0,0)}
</style></head><body><a id="a" href="elsewhere.html">link</a>
<script>
var a = document.getElementById("a");
document.createElement("div");
function state() {
  var cs = getComputedStyle(a);
  var an = a.getAnimations();
  return cs.color + " " + cs.backgroundColor + " n=" + an.length + an.map(function (x) {
    return " " + x.transitionProperty + ":" + x.effect.getKeyframes().map(function (k) {
      return k.color || k.backgroundColor;
    }).join(">");
  }).join("");
}
function visit() { a.href = location.href; return state(); }
function restyle() { a.className = "x"; return state(); }
function held() {
  a.getAnimations().forEach(function (x) { x.pause(); x.currentTime = 500; });
  return state();
}
function finish() { a.getAnimations().forEach(function (x) { x.finish(); }); return state(); }
</script></body></html>"##;

const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "VisitedMotion"
    when: windowShown

    // An open page builds the link's item again when it restyles it, so the
    // drawn link is whichever item named "a" is still in the scene.
    function drawnLink(item) {
        for (const child of item.children) {
            if (child.objectName === "a" && child.visible)
                return child
            const found = drawnLink(child)
            if (found)
                return found
        }
        return null
    }

    function test_scripts_see_no_visited_colour_move() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
        const said = []
        const step = name => said.push(name + " => " + page.callForTest(name))
        step("state")
        step("visit")
        // What is drawn is the visited colour, which the transition moves to.
        tryVerify(() => Qt.colorEqual(drawnLink(page).color, "#008000"), 3000, "drawn visited")
        step("held")
        step("finish")
        step("restyle")
        wait(100)
        step("held")
        step("finish")
        wait(100)
        step("state")
        const chromium = [
            "state => rgb(0, 0, 255) rgb(255, 255, 255) n=0",
            "visit => rgb(0, 0, 255) rgb(255, 255, 255) n=0",
            "held => rgb(0, 0, 255) rgb(255, 255, 255) n=0",
            "finish => rgb(0, 0, 255) rgb(255, 255, 255) n=0",
            "restyle => rgb(0, 0, 255) rgb(255, 255, 255) n=2 background-color:rgb(255, 255, 255)>rgb(0, 0, 0) color:rgb(0, 0, 255)>rgb(0, 0, 0)",
            "held => rgb(0, 0, 128) rgb(128, 128, 128) n=2 background-color:rgb(255, 255, 255)>rgb(0, 0, 0) color:rgb(0, 0, 255)>rgb(0, 0, 0)",
            "finish => rgb(0, 0, 0) rgb(0, 0, 0) n=0",
            "state => rgb(0, 0, 0) rgb(0, 0, 0) n=0"
        ]
        for (let i = 0; i < chromium.length; ++i)
            compare(said[i], chromium[i])
        // Drawing still reaches the class's colour.
        tryVerify(() => Qt.colorEqual(drawnLink(page).color, "#000000"), 3000, "drawn restyled")
    }
}
}
"##;

#[test]
fn scripts_see_no_visited_colour_move() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    let dir = std::env::temp_dir().join(format!("eldur-visited-motion-{}", std::process::id()));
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
    std::fs::write(dir.join("tst_visited_motion.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_visited_motion.qml"))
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
