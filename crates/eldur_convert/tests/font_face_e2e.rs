//! `@font-face` at run time, against Chromium: a face the page declares is
//! fetched, written beside the QML and loaded, and the text that names it,
//! generated content too, is set in it; a face whose file is broken or missing
//! leaves the text to the next family of its list.
//!
//! `tests/font_face/page.html` is converted with `box.ttf` (the font
//! `support/box_font.rs` writes), `broken.ttf` (its first 12 bytes) and no
//! `missing.ttf`, and run through qmltestrunner on the software renderer.
//! Widths, faces and real pixels are compared with
//! `tests/font_face/chromium.json`, recorded by
//! `node crates/eldur_convert/tests/font_face/gen.mjs` from the same files.

mod support;

#[path = "support/box_font.rs"]
mod box_font;

use std::collections::BTreeMap;
use std::path::Path;

use eldur_convert::{Input, Options, Resource, Resources, RootKind, Severity, convert};

const PAGE: &str = include_str!("font_face/page.html");
const CHROMIUM: &str = include_str!("font_face/chromium.json");

const TEST: &str = r##"
import QtQuick
import QtTest
import "eldur_fonts.js" as EldurFonts

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "FontFace"
    when: windowShown

    readonly property var chromium: (@CHROMIUM@)
    readonly property int tolerance: 16
    property var page

    function initTestCase() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        page = component.createObject(host, { width: 1280, height: 800 })
        waitForRendering(page)
    }

    function find(item, text) {
        if (item.text === text && item.font !== undefined)
            return item
        for (let i = 0; i < item.children.length; i++) {
            const found = find(item.children[i], text)
            if (found !== null)
                return found
        }
        return null
    }

    function element(id) {
        return chromium.elements.find(e => e.id === id)
    }

    // The face loads after the first bindings; the text follows it.
    function test_a_declared_face_sets_the_text() {
        const c = element("face")
        const text = find(page, c.text)
        verify(text !== null, "no text " + c.text)
        tryVerify(() => text.font.family === c.face, 2000,
            "family " + text.font.family + " want " + c.face)
        tryVerify(() => Math.abs(text.contentWidth - c.width) <= 0.5, 2000,
            "width " + text.contentWidth + " want " + c.width)
    }

    function test_a_face_that_does_not_load_falls_back() {
        for (const id of ["broken", "missing"]) {
            const c = element(id)
            const text = find(page, c.text)
            verify(text !== null, "no text " + c.text)
            compare(text.font.family, EldurFonts.family("monospace"), id)
        }
    }

    function test_generated_content_uses_the_face() {
        const text = find(page, "X")
        verify(text !== null, "no ::after text")
        tryVerify(() => text.font.family === element("face").face, 2000,
            "family " + text.font.family)
    }

    // A run of a block's lines (`EldurLines`) is resolved when the block first
    // lays out, which may be before the face has loaded.
    function test_an_inline_run_follows_the_face() {
        const text = find(page, "XX")
        verify(text !== null, "no inline ::after run")
        tryVerify(() => text.font.family === element("inline").face, 2000,
            "family " + text.font.family)
    }

    // A face Qt fetches itself loads after the lines are laid out; their runs
    // follow it, and are laid out again.
    function test_a_face_that_loads_late_reaches_laid_out_runs() {
        const lines = Qt.createQmlObject(`
            import QtQuick
            import "eldur_fonts.js" as EldurFonts
            EldurLines {
                width: 400
                font.family: EldurFonts.family("sans-serif")
                font.pixelSize: 10
                lineHeight: 10
                EldurRun { text: "ab"; font.family: "sans-serif"; font.pixelSize: 10 }
                EldurRun { text: "late"; font.family: "Late Box, monospace"; font.pixelSize: 20 }
            }`, host, Qt.resolvedUrl("late.qml"))
        const run = find(lines, "late")
        verify(run !== null, "no run")
        tryVerify(() => lines.implicitHeight > 0, 2000)
        compare(run.font.family, EldurFonts.family("monospace"))
        const loader = Qt.createQmlObject(`
            import QtQuick
            FontLoader { source: "assets/box.ttf" }`, host, Qt.resolvedUrl("loader.qml"))
        EldurFonts.addFace("Late Box", loader)
        tryVerify(() => run.font.family === element("face").face, 2000,
            "family " + run.font.family)
        tryVerify(() => Math.abs(run.contentWidth - 80) <= 0.5, 2000,
            "width " + run.contentWidth)
        lines.destroy()
        loader.destroy()
    }

    function test_pixels() {
        tryVerify(() => find(page, element("face").text).font.family === element("face").face, 2000)
        waitForRendering(page)
        wait(50)
        const image = grabImage(page)
        const wrong = []
        for (const e of chromium.elements) {
            for (const p of e.pixels) {
                const got = image.pixel(p.x, p.y)
                const near = Math.abs(got.r * 255 - p.rgb[0]) <= tolerance
                    && Math.abs(got.g * 255 - p.rgb[1]) <= tolerance
                    && Math.abs(got.b * 255 - p.rgb[2]) <= tolerance
                if (!near) {
                    wrong.push(e.id + "@" + p.at + ": got " + Math.round(got.r * 255) + ","
                        + Math.round(got.g * 255) + "," + Math.round(got.b * 255)
                        + " Chromium " + p.rgb)
                }
            }
        }
        compare(wrong.join("\n"), "")
    }
}
}
"##;

/// The page's directory, holding the fonts the test makes.
struct Files(BTreeMap<&'static str, Vec<u8>>);

impl Resources for Files {
    fn read(&mut self, url: &str, _base: &str) -> Option<Resource> {
        self.0.get(url).map(|bytes| Resource {
            resolved: url.to_owned(),
            bytes: bytes.clone(),
        })
    }
}

fn files() -> Files {
    let font = box_font::ttf();
    Files(BTreeMap::from([
        ("broken.ttf", font[..12].to_vec()),
        ("box.ttf", font),
    ]))
}

fn converted() -> eldur_convert::Output {
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let input = Input {
        html: PAGE.to_owned(),
        url: "page.html".to_owned(),
    };
    convert(&input, &options, &mut files())
}

/// The face's file is written beside the QML, and one that is not there or
/// is cut off is reported.
#[test]
fn the_faces_files_are_written_and_a_missing_one_reported() {
    let out = converted();
    let font = box_font::ttf();
    let written = |path: &str| {
        out.files
            .iter()
            .find(|f| f.path == Path::new(path))
            .map(|f| f.contents.clone())
    };
    assert_eq!(written("assets/box.ttf"), Some(font));
    // Qt would warn about a cut-off file and fail to load it.
    assert_eq!(written("assets/broken.ttf"), None);
    let qml = out.main_qml().expect("Main.qml");
    assert!(qml.contains("source: \"assets/box.ttf\""), "{qml}");
    assert!(
        qml.contains("EldurFonts.addFace(\"Page Box\", eldurFace"),
        "{qml}"
    );
    for file in ["missing.ttf", "broken.ttf"] {
        let reported = out
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Warning && d.message.contains(file))
            .count();
        assert_eq!(reported, 1, "{file}: {:#?}", out.diagnostics);
    }
}

#[test]
fn declared_faces_load_as_in_chromium() {
    if support::no_qt() {
        return;
    }
    let out = converted();
    let dir = std::env::temp_dir().join(format!("eldur-font-face-{}", std::process::id()));
    for file in &out.files {
        let path = dir.join(&file.path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("dir");
        std::fs::write(path, &file.contents).expect("write output");
    }
    std::fs::write(
        dir.join("tst_font_face.qml"),
        TEST.replace("@CHROMIUM@", CHROMIUM.trim()),
    )
    .expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_font_face.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .env("QT_QUICK_BACKEND", "software")
        .output()
        .expect("run qmltestrunner");
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let problems = support::problem_lines(&text, |l| {
        l.contains("FAIL!") || l.contains("Warning:") || l.contains("QWARN") || l.contains("Error:")
    });
    assert!(
        output.status.success() && problems.is_empty(),
        "{}\n{text}",
        problems.join("\n")
    );
}
