//! A page's object URLs in a converted page: an `<img>` given one shows its
//! Blob, and a link to one, followed by a press, says once that QML cannot
//! open it instead of handing `blob:` to the desktop.
//!
//! Chromium (158.0.8127.18, Playwright's) loads the same 1×1 PNG from the
//! object URL: `naturalWidth` 1, `img.src` the `blob:` URL as set.

mod support;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r##"<!doctype html><style>
body{margin:0;font:16px/20px sans-serif}
img{display:block;width:20px;height:20px}
a{display:block;width:100px}
</style>
<!-- A source to start with makes the <img> an Image: one without is a placeholder. -->
<img id="im" alt="" src="data:image/gif;base64,R0lGODlhAQABAAAAACw=">
<script>
document.addEventListener("DOMContentLoaded", function () {
    var png = atob("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==");
    var bytes = new Uint8Array(png.length);
    for (var i = 0; i < png.length; i++) { bytes[i] = png.charCodeAt(i); }
    var url = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
    var im = document.getElementById("im");
    im.src = url;
    // A page offers a Blob as a link it makes, as a download would be.
    var link = document.createElement("a");
    link.id = "link";
    link.href = url;
    link.download = "dot.png";
    link.textContent = "the file";
    document.body.appendChild(link);
    // A page that hears its clicks has the runtime's input, which follows
    // a link a script made.
    document.addEventListener("click", function (e) {
        console.log("OU click " + e.target.tagName + " " + (e.target.href === url));
    });
    console.log("OU src " + (im.src === url) + " " + url.indexOf("blob:"));
});
</script>
"##;

const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "ObjectUrls"
    when: windowShown

    function element(item, id) {
        if (item.objectName === id) {
            return item
        }
        for (let i = 0; i < item.children.length; ++i) {
            const found = element(item.children[i], id)
            if (found) {
                return found
            }
        }
        return null
    }

    function test_page() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
        // An `<img>` is an Image in an item that keeps its CSS size.
        const box = element(page, "im")
        const im = box.source !== undefined ? box : box.children[0]
        tryVerify(function() { return im.status === Image.Ready && String(im.source).indexOf("data:image/png") === 0 },
            2000, "the object URL's image never loaded: " + im.status + " " + String(im.source).slice(0, 30))
        console.log("OU image " + im.sourceSize.width + " " + String(im.source).slice(0, 22))
        // The runtime follows a link a script made on Enter; a press
        // follows only the links the converter saw in the markup. The link
        // is the page's one stop for Tab.
        keyClick(Qt.Key_Tab)
        wait(50)
        keyClick(Qt.Key_Return)
        wait(50)
        keyClick(Qt.Key_Return)
        wait(50)
        console.log("OU done")
    }
}
}
"##;

#[test]
fn an_image_shows_an_object_url_and_a_link_to_one_says_it_cannot_open() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    let dir = std::env::temp_dir().join(format!("eldur-object-urls-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    std::fs::write(dir.join("tst_object_urls.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_object_urls.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    for want in [
        "OU src true 0",
        "OU image 1 data:image/png;base64,",
        "OU click A true",
        "OU done",
    ] {
        assert!(text.contains(want), "{want}\n{text}");
    }
    // Two presses, one warning: it is told once, not on every press.
    assert_eq!(text.matches("cannot open a blob: URL").count(), 1, "{text}");
    assert!(!text.contains("Protocol \"blob\" is unknown"), "{text}");
    let problems = support::problem_lines(&text, |l| {
        l.contains("FAIL!")
            || l.contains("Error:")
            || (l.contains("QWARN") && !l.contains("cannot open a blob: URL"))
    });
    assert!(problems.is_empty(), "{problems:?}\n{text}");
}
