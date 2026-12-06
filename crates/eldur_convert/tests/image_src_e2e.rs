//! An `<img>` a script reaches is converted to a box, holding the `Image` that
//! draws it or, with no `src`, nothing: a literal URL the script writes to its
//! `src` is drawn in the box, which takes the image's natural size as an
//! unsized `<img>` does. The expected sizes are Chromium's: Playwright's
//! Chromium 158.0.8127.18, launched with `--disable-gpu`, loading the same
//! page and reading `size()` before `show()` and 300 ms after it.

mod support;

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r##"<!doctype html><html><head><meta charset="utf-8"></head><body>
<img id="preview" alt="">
<script>
function show() {
  document.getElementById("preview").src = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAIAAAASFvFNAAAAEklEQVR4nGP4z8AAQVDqPwMDAEHSBfsl0XwmAAAAAElFTkSuQmCC";
}
function size() {
  var p = document.getElementById("preview");
  return p.offsetWidth + "x" + p.offsetHeight;
}
</script></body></html>"##;

const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "ImageSrc"
    when: windowShown

    function test_page() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        compare(page.sizeForTest(), "0x0")
        page.showForTest()
        tryVerify(function() { return page.sizeForTest() === "3x2" }, 2000, page.sizeForTest())
    }
}
}
"##;

#[test]
fn a_literal_src_a_script_writes_is_drawn_in_the_images_box() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    let said: Vec<String> = out.diagnostics.iter().map(ToString::to_string).collect();
    assert!(
        !said.iter().any(|d| d.contains("no QML object")),
        "{said:?}"
    );
    let dir = std::env::temp_dir().join(format!("eldur-image-src-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    // A test can only reach the page's functions through the page's root.
    let main = dir.join("Main.qml");
    let qml = std::fs::read_to_string(&main).expect("Main.qml");
    let at = qml.rfind('}').expect("root object");
    let hooks = "    function showForTest() { Page.show(); }\n    function sizeForTest() { return Page.size(); }\n";
    std::fs::write(&main, format!("{}{hooks}{}", &qml[..at], &qml[at..])).expect("write");
    std::fs::write(dir.join("tst_image_src.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_image_src.qml"))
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
