//! A link to a URL the page has loaded in a frame is `:visited` (HTML
//! §4.6.3: a hyperlink is visited when its URL is in the user agent's
//! history; a frame's navigation puts it there). As Selectors 4 §8.2 and
//! every engine since 2010 have it, a `:visited` rule changes only colours:
//! here its `width` is not used, its `background-color` is. Acid3's #linktest
//! (test 48) is this page: its link turns white when its frame has loaded the
//! URL, and the reference rendering shows nothing there.
//!
//! Chromium is no oracle here: headless Chromium keeps no history, so it
//! never matches `:visited`, persistent profile or not. The colours are read
//! off what Qt draws: a script cannot tell a visited link from another.

mod support;

use eldur_convert::{Input, NoResources, Options, RootKind};

const PAGE: &str = r###"<!DOCTYPE html><html><head><style>
* { margin: 0 }
body { background: white }
a { display: block; width: 200px; height: 40px; font: 40px/1 sans-serif; text-decoration: none; }
a:link { color: blue; background-color: rgb(0, 0, 255); }
a.pending, a:visited { color: yellow; background-color: rgb(255, 255, 0); width: 10px; }
iframe { display: block; width: 0; height: 0; border: 0 }
</style></head><body><iframe id="f" src="frame.html"></iframe><a id="other" href="other.html"></a><script>
var f = document.getElementById("f");
f.onload = function () {
  f.onload = null;
  var a = document.createElement("a");
  a.id = "l";
  a.className = "pending";
  a.setAttribute("href", f.getAttribute("src") + "?" + 7);
  document.body.appendChild(a);
  f.setAttribute("onload", "document.getElementById('l').removeAttribute('class'); console.log('V loaded')");
  f.src = a.getAttribute("href");
};
</script></body></html>"###;

const TEST: &str = r###"
import QtQuick
import QtTest

Item {
    id: host
    width: 400
    height: 200

TestCase {
    name: "VisitedLinks"
    when: windowShown

    function ink(image, x, y) {
        const c = image.pixel(x, y)
        if (c.r > 0.99 && c.g > 0.99 && c.b < 0.01)
            return "yellow"
        if (c.r < 0.01 && c.g < 0.01 && c.b > 0.99)
            return "blue"
        if (c.r > 0.99 && c.g > 0.99 && c.b > 0.99)
            return "white"
        return "other " + c
    }

    function test_a_loaded_url_is_visited() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 400, height: 200 })
        waitForRendering(page)
        let seen = ""
        for (let i = 0; i < 40; ++i) {
            wait(50)
            const image = grabImage(page)
            // The unvisited link is the first 40 rows, the visited one the next.
            seen = [ink(image, 5, 20), ink(image, 100, 20), ink(image, 5, 60), ink(image, 100, 60)].join(" ")
            if (seen === EXPECT)
                break
        }
        compare(seen, EXPECT)
    }
}
}
"###;

/// The other link is unvisited: blue across its width. The frame's link is
/// visited: yellow, and as wide as unvisited, since `:visited` sets no width.
const EXPECT: &str = "blue blue yellow yellow";

#[test]
fn a_link_to_a_url_a_frame_loaded_is_visited() {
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
    let dir = std::env::temp_dir().join(format!("eldur-visited-links-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    std::fs::write(
        dir.join("tst_visited.qml"),
        TEST.replace("EXPECT", &format!("{EXPECT:?}")),
    )
    .expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_visited.qml"))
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
    assert!(text.contains("Totals: 3 passed, 0 failed"), "{text}");
    assert!(
        text.contains("V loaded"),
        "the frame loaded its second URL: {text}"
    );
}
