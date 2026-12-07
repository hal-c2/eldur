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

/// Images CSS sizes on one axis, or none, given a source by a script. The
/// expected sizes are Chromium's (as above), before `show()` and 300 ms after.
const AXES: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>body{margin:8px}div{width:200px}img{display:block}</style></head><body>
<div><img id="half" alt="" style="width:50%"></div>
<div><img id="tall" alt="" style="height:30px"></div>
<div><img id="wide" alt="" style="width:60px"></div>
<div><img id="free" alt=""></div>
<script>
var ids = ["half", "tall", "wide", "free"];
function show() {
  ids.forEach(function(id) {
    document.getElementById(id).src = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAIAAAASFvFNAAAAEklEQVR4nGP4z8AAQVDqPwMDAEHSBfsl0XwmAAAAAElFTkSuQmCC";
  });
}
function size() {
  return ids.map(function(id) {
    var r = document.getElementById(id).getBoundingClientRect();
    return id + " " + r.width.toFixed(1) + "x" + r.height.toFixed(1);
  }).join(" ");
}
</script></body></html>"##;

const AXES_TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "ImageAxes"
    when: windowShown

    function test_page() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        compare(page.sizeForTest(), "half 100.0x0.0 tall 0.0x30.0 wide 60.0x0.0 free 0.0x0.0")
        page.showForTest()
        const want = "half 100.0x66.7 tall 45.0x30.0 wide 60.0x40.0 free 3.0x2.0"
        // A Qt layout places a cell at whole pixels (docs/spec/layout.md), so
        // 66.7 lands at 67: each size may be half a pixel off Chromium's.
        function near() {
            const got = page.sizeForTest().split(/[ x]/)
            const exp = want.split(/[ x]/)
            return got.length === exp.length && got.every(function(g, i) {
                return isNaN(Number(exp[i])) ? g === exp[i] : Math.abs(Number(g) - Number(exp[i])) <= 0.5
            })
        }
        // Polled rather than `tryVerify`ed, so a failure shows the sizes.
        for (let i = 0; i < 40 && !near(); ++i) {
            wait(50)
        }
        verify(near(), page.sizeForTest())
    }
}
}
"##;

#[test]
fn an_image_sized_on_one_axis_takes_the_other_from_the_source_a_script_gives() {
    if support::no_qt() {
        return;
    }
    run("axes", AXES, AXES_TEST, &["show", "size"]);
}

/// The images above with padding and a border, which the box adds around the
/// content the source a script gives fills: a source-less image without them
/// still takes the source's 3×2 (`bare`). Chromium (as above), border boxes:
/// before `show()`, then 300 ms after it.
const INSETS: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>body{margin:8px}div{width:200px}img{display:block}</style></head><body>
<div><img id="half" alt="" style="width:50%;padding:5px"></div>
<div><img id="tall" alt="" style="height:30px;padding:4px;border:1px solid red"></div>
<div><img id="wide" alt="" style="width:60px;padding:0 10px 6px 0"></div>
<div><img id="free" alt="" style="padding:5px"></div>
<div><img id="bare" alt=""></div>
<script>
var ids = ["half", "tall", "wide", "free", "bare"];
function show() {
  ids.forEach(function(id) {
    document.getElementById(id).src = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAIAAAASFvFNAAAAEklEQVR4nGP4z8AAQVDqPwMDAEHSBfsl0XwmAAAAAElFTkSuQmCC";
  });
}
function size() {
  return ids.map(function(id) {
    var r = document.getElementById(id).getBoundingClientRect();
    return id + " " + r.width.toFixed(1) + "x" + r.height.toFixed(1);
  }).join(" ");
}
</script></body></html>"##;

#[test]
fn an_image_without_a_source_keeps_its_insets_around_the_one_a_script_gives() {
    if support::no_qt() {
        return;
    }
    let test = AXES_TEST
        .replace("ImageAxes", "ImageInsets")
        .replace(
            "half 100.0x0.0 tall 0.0x30.0 wide 60.0x0.0 free 0.0x0.0",
            "half 110.0x10.0 tall 10.0x40.0 wide 70.0x6.0 free 10.0x10.0 bare 0.0x0.0",
        )
        .replace(
            "half 100.0x66.7 tall 45.0x30.0 wide 60.0x40.0 free 3.0x2.0",
            "half 110.0x76.7 tall 55.0x40.0 wide 70.0x46.0 free 13.0x12.0 bare 3.0x2.0",
        );
    assert!(test.contains("free 10.0x10.0") && test.contains("free 13.0x12.0"));
    run("insets", INSETS, &test, &["show", "size"]);
}

/// Images a selector matches, only one of them with an id. Chromium:
/// `2 "first",""`.
const UNNAMED: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>body{margin:8px}img{display:block}</style></head><body>
<img class="pic" id="first" alt="a">
<img class="pic" alt="b">
<script>
function found() {
  var all = document.querySelectorAll(".pic");
  return all.length + " " + Array.prototype.map.call(all, function(i) { return JSON.stringify(i.id); }).join(",");
}
function show() {
  document.querySelectorAll(".pic").forEach(function(i) {
    i.src = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAIAAAASFvFNAAAAEklEQVR4nGP4z8AAQVDqPwMDAEHSBfsl0XwmAAAAAElFTkSuQmCC";
  });
}
function size() {
  return Array.prototype.map.call(document.querySelectorAll(".pic"), function(i) {
    return i.offsetWidth + "x" + i.offsetHeight;
  }).join(" ");
}
</script></body></html>"##;

const UNNAMED_TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "ImageUnnamed"
    when: windowShown

    function test_page() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        compare(page.foundForTest(), "2 \"first\",\"\"")
    }
}
}
"##;

#[test]
fn a_selector_finds_every_image_with_or_without_an_id() {
    if support::no_qt() {
        return;
    }
    run("unnamed", UNNAMED, UNNAMED_TEST, &["found"]);
}

const UNNAMED_SHOWN_TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "ImageUnnamedShown"
    when: windowShown

    function test_page() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        page.showForTest()
        // Chromium: "3x2 3x2".
        for (let i = 0; i < 40 && page.sizeForTest() !== "3x2 3x2"; ++i) {
            wait(50)
        }
        compare(page.sizeForTest(), "3x2 3x2")
    }
}
}
"##;

/// The page above has no run-time DOM, so its images carry no tag: each is
/// still an image a source is drawn in.
#[test]
fn an_untagged_image_without_a_source_draws_the_one_a_script_gives() {
    if support::no_qt() {
        return;
    }
    run(
        "unnamed-shown",
        UNNAMED,
        UNNAMED_SHOWN_TEST,
        &["show", "size"],
    );
}

/// Text a script writes into an image, which draws none of it. Chromium:
/// `"hi"`, then the image a script gives drawn at 3×2. (Chromium's image
/// then has one child node, which the runtime does not make: a known gap.)
const TEXT: &str = r##"<!doctype html><html><head><meta charset="utf-8"></head><body>
<img id="preview" alt="">
<script>
function write() {
  var p = document.getElementById("preview");
  p.textContent = "hi";
  return JSON.stringify(p.textContent);
}
function show() {
  document.getElementById("preview").src = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAIAAAASFvFNAAAAEklEQVR4nGP4z8AAQVDqPwMDAEHSBfsl0XwmAAAAAElFTkSuQmCC";
}
function size() {
  var p = document.getElementById("preview");
  return p.offsetWidth + "x" + p.offsetHeight;
}
</script></body></html>"##;

const TEXT_TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "ImageText"
    when: windowShown

    function test_page() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        compare(page.writeForTest(), "\"hi\"")
        page.showForTest()
        for (let i = 0; i < 40 && page.sizeForTest() !== "3x2"; ++i) {
            wait(50)
        }
        compare(page.sizeForTest(), "3x2")
    }
}
}
"##;

#[test]
fn text_a_script_writes_into_an_image_is_kept_not_drawn() {
    if support::no_qt() {
        return;
    }
    run("text", TEXT, TEXT_TEST, &["write", "show", "size"]);
}

/// A rounded image is drawn by a background layer, which a new `src` must
/// replace, not cover. `@SELECTOR@` is resolved statically (`img`, an
/// untagged box) or at run time (`img[alt]`, a tagged one). Chromium, at
/// (20, 20): red before `clear()`, white after it. The software backend the
/// tests run on does not paint a `Shape`'s fill item, the layer's way of
/// drawing, so the test reads which files the box shows instead of pixels:
/// the red one, then the transparent one alone.
const ROUNDED: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>body{margin:0;background:#fff}img{display:block;width:40px;height:40px;border-radius:8px}</style></head><body>
<img id="pic" alt="" src="data:image/png;base64,@RED@">
<script>
function clear() {
  document.querySelector("@SELECTOR@").src = "data:image/png;base64,@CLEAR@";
}
</script></body></html>"##;

const ROUNDED_TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "ImageRounded"
    when: windowShown

    function find(item, name) {
        if (item.objectName === name)
            return item
        for (const kid of item.children) {
            const found = find(kid, name)
            if (found)
                return found
        }
        return null
    }
    // The files drawn in `item`: an item that is not visible, or is inside
    // one that is not, draws nothing.
    function drawn(item, out) {
        if (!item.visible)
            return out
        if (item.source !== undefined && String(item.source) !== "")
            out.push(String(item.source))
        for (const kid of item.children)
            drawn(kid, out)
        return out
    }

    function test_page() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
        const pic = find(page, "pic")
        verify(pic, "no image box")
        compare(drawn(pic, []).join(" "), "@RED_URL@")
        page.clearForTest()
        waitForRendering(page)
        compare(drawn(pic, []).join(" "), "@CLEAR_URL@")
    }
}
}
"##;

#[test]
fn a_rounded_image_draws_the_source_a_script_gives_in_place_of_its_own() {
    if support::no_qt() {
        return;
    }
    for (name, selector) in [("rounded", "img"), ("rounded-tagged", "img[alt]")] {
        let page = ROUNDED
            .replace("@SELECTOR@", selector)
            .replace("@RED@", RED_PNG)
            .replace("@CLEAR@", CLEAR_PNG);
        let test = ROUNDED_TEST
            .replace("@RED_URL@", &format!("data:image/png;base64,{RED_PNG}"))
            .replace("@CLEAR_URL@", &format!("data:image/png;base64,{CLEAR_PNG}"));
        run(name, &page, &test, &["clear"]);
    }
}

/// Source-less images with `object-fit: scale-down`, given a 20×10 source:
/// the smaller of `none` and `contain` (CSS Images 3 §5.5), so a 100×100 box
/// draws it at 20×10 and a 10×9 box at 10×5. Chromium's boxes stay
/// 100×100 and 10×9.
const SCALE_DOWN: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>img{display:block;object-fit:scale-down}</style></head><body>
<img id="room" alt="" style="width:100px;height:100px">
<img id="tight" alt="" style="width:10px;height:9px">
<script>
function show() {
  ["room", "tight"].forEach(function(id) {
    document.getElementById(id).src = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABQAAAAKCAIAAAA7N+mxAAAAFUlEQVR42mP4z8BANmIY1TyqmRACADFExzlExWpRAAAAAElFTkSuQmCC";
  });
}
function size() {
  return ["room", "tight"].map(function(id) {
    var i = document.getElementById(id);
    return id + " " + i.offsetWidth + "x" + i.offsetHeight;
  }).join(" ");
}
</script></body></html>"##;

const SCALE_DOWN_TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "ImageScaleDown"
    when: windowShown

    function find(item, name) {
        if (item.objectName === name) {
            return item
        }
        for (let i = 0; i < item.children.length; ++i) {
            const found = find(item.children[i], name)
            if (found) {
                return found
            }
        }
        return null
    }

    // What the box draws: the size of the `Image` the source went to.
    function painted(page) {
        return ["room", "tight"].map(function(id) {
            const box = find(page, id)
            const shown = box && box.children.length > 0 ? box.children[box.children.length - 1] : null
            return shown && shown.status === Image.Ready
                ? id + " " + shown.paintedWidth.toFixed(1) + "x" + shown.paintedHeight.toFixed(1)
                : id + " -"
        }).join(" ")
    }

    function test_page() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        page.showForTest()
        // Chromium draws "room 20.0x10.0 tight 10.0x5.0".
        for (let i = 0; i < 40 && painted(page) !== "room 20.0x10.0 tight 10.0x5.0"; ++i) {
            wait(50)
        }
        compare(painted(page), "room 20.0x10.0 tight 10.0x5.0")
        compare(page.sizeForTest(), "room 100x100 tight 10x9")
    }
}
}
"##;

#[test]
fn a_source_less_image_scales_down_the_source_a_script_gives() {
    if support::no_qt() {
        return;
    }
    run("scale-down", SCALE_DOWN, SCALE_DOWN_TEST, &["show", "size"]);
}

/// 4×4 PNGs: opaque red, and fully transparent.
const RED_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAYAAACp8Z5+AAAAEklEQVR4nGP4z8DwHxkzkC4AADxAH+HggXe0AAAAAElFTkSuQmCC";
const CLEAR_PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAYAAACp8Z5+AAAADElEQVR4nGNgoBwAAABEAAHX40j9AAAAAElFTkSuQmCC";

/// Converts `html`, gives its root a `<name>ForTest()` for each page function
/// in `calls`, and runs `test` on it in qmltestrunner.
fn run(name: &str, html: &str, test: &str, calls: &[&str]) {
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(html, &options);
    let dir = std::env::temp_dir().join(format!("eldur-image-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    let main = dir.join("Main.qml");
    let qml = std::fs::read_to_string(&main).expect("Main.qml");
    let at = qml.rfind('}').expect("root object");
    let hooks: String = calls
        .iter()
        .map(|call| format!("    function {call}ForTest() {{ return Page.{call}(); }}\n"))
        .collect();
    std::fs::write(&main, format!("{}{hooks}{}", &qml[..at], &qml[at..])).expect("write");
    std::fs::write(dir.join("tst_image.qml"), test).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_image.qml"))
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
