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
//! `tests/font_face/script.html`, converted under `script/`, has a script
//! that sets a run's family before a face of the run's stack loads.

mod support;

#[path = "support/box_font.rs"]
mod box_font;

use std::collections::BTreeMap;
use std::path::Path;

use eldur_convert::{Input, Options, Resource, Resources, RootKind, Severity, convert};

const PAGE: &str = include_str!("font_face/page.html");
const CHROMIUM: &str = include_str!("font_face/chromium.json");
const SCRIPT_PAGE: &str = include_str!("font_face/script.html");

/// A directory of its own for one run, removed however the test ends.
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir =
            std::env::temp_dir().join(format!("eldur-font-face-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const TEST: &str = r##"
import QtQuick
import QtTest
import "eldur_fonts.js" as EldurFonts
import "script/eldur_fonts.js" as ScriptFonts
import "script/eldur_runtime.js" as ScriptRuntime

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

    // What a test registers in place of a FontLoader: the module reads a
    // source's status and name.
    function fakeLoader(status, name) {
        return Qt.createQmlObject(`
            import QtQuick
            QtObject { property int status: ${status}; property string name: "${name}" }`,
            host, Qt.resolvedUrl("fake.qml"))
    }

    // Qt completes sibling loaders in no set order: a later source that
    // registers first serves until the one before it loads, and no longer.
    function test_faces_follow_the_src_order() {
        const second = fakeLoader(1, "Second Face")
        const first = fakeLoader(2, "")
        EldurFonts.addFace("Order Box", second, 1)
        EldurFonts.addFace("Order Box", first, 0)
        compare(EldurFonts.family("Order Box, serif"), "Second Face")
        first.name = "First Face"
        first.status = 1
        compare(EldurFonts.family("Order Box, serif"), "First Face")
        second.destroy()
        first.destroy()
    }

    // What a stack resolves to resolves to itself, a loaded face's family as
    // an installed one: the lines leave a family bound to a class as it is.
    function test_a_resolved_family_resolves_to_itself() {
        const mono = EldurFonts.family("monospace")
        compare(EldurFonts.family(mono), mono)
        const loader = fakeLoader(1, "Self Face")
        EldurFonts.addFace("Self Box", loader, 0)
        compare(EldurFonts.family("Self Box, monospace"), "Self Face")
        compare(EldurFonts.family("Self Face"), "Self Face")
        loader.destroy()
    }

    // A family is any name: one an Object has as a member is no face until
    // a rule declares it.
    function test_a_family_named_like_an_object_member() {
        const mono = EldurFonts.family("monospace")
        for (const name of ["constructor", "toString", "__proto__", "hasOwnProperty"]) {
            verify(!EldurFonts.namesFace(name), name)
            compare(EldurFonts.family(name + ", monospace"), mono, name)
        }
        const loader = fakeLoader(1, "Constructor Face")
        EldurFonts.addFace("Constructor", loader, 0)
        verify(EldurFonts.namesFace("constructor"))
        compare(EldurFonts.family("constructor, monospace"), "Constructor Face")
        loader.destroy()
    }

    // A run another block's lines take over keeps the stack it was written
    // with, after the lines that first resolved it are gone.
    function test_a_moved_run_keeps_its_stack() {
        const make = () => Qt.createQmlObject(`
            import QtQuick
            import "eldur_fonts.js" as EldurFonts
            EldurLines {
                width: 400
                font.family: EldurFonts.family("sans-serif")
                font.pixelSize: 10
                lineHeight: 10
            }`, host, Qt.resolvedUrl("moved.qml"))
        const before = make()
        const run = Qt.createQmlObject(`
            import QtQuick
            EldurRun { text: "moved"; font.family: "Moved Box, monospace"; font.pixelSize: 20 }`,
            host, Qt.resolvedUrl("run.qml"))
        run.parent = before
        tryVerify(() => before.implicitHeight > 0, 2000)
        compare(run.font.family, EldurFonts.family("monospace"))
        const after = make()
        run.parent = after
        before.destroy()
        tryVerify(() => after.implicitHeight > 0, 2000)
        const loader = fakeLoader(1, "Moved Face")
        EldurFonts.addFace("Moved Box", loader, 0)
        tryVerify(() => run.font.family === "Moved Face", 2000, "family " + run.font.family)
        after.destroy()
        loader.destroy()
    }

    function findHaving(item, text) {
        if (typeof item.text === "string" && item.text.indexOf(text) === 0 && item.font !== undefined)
            return item
        for (let i = 0; i < item.children.length; i++) {
            const found = findHaving(item.children[i], text)
            if (found !== null)
                return found
        }
        return null
    }

    // The family a class a script sets gives a run replaces the one the
    // lines resolved, and a face of the stack the run had leaves it.
    function test_a_family_a_script_set_stays() {
        const component = Qt.createComponent("script/Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const scripted = createTemporaryObject(component, host, { width: 1280, height: 800 })
        tryVerify(() => {
            const set = findHaving(scripted, "set")
            return set !== null && Qt.colorEqual(set.color, "blue")
        }, 2000, "the script ran")
        compare(findHaving(scripted, "kept").font.family, ScriptFonts.family("monospace"))
        const serif = ScriptFonts.family("serif")
        compare(findHaving(scripted, "set").font.family, serif)
        const loader = fakeLoader(1, "Script Face")
        ScriptFonts.addFace("Script Box", loader, 0)
        tryVerify(() => findHaving(scripted, "kept").font.family === "Script Face", 2000,
            "kept " + findHaving(scripted, "kept").font.family)
        wait(100)
        compare(findHaving(scripted, "set").font.family, serif)
        loader.destroy()
    }

    // A family the runtime writes on a script's behalf is the run's from then
    // on, though it resolves to the font the run already had: a face of the
    // stack the converter wrote no longer reaches it.
    function test_a_family_the_runtime_writes_is_the_runs() {
        const lines = Qt.createQmlObject(`
            import QtQuick
            import "eldur_fonts.js" as EldurFonts
            EldurLines {
                width: 400
                font.family: EldurFonts.family("sans-serif")
                font.pixelSize: 10
                lineHeight: 10
                EldurRun { text: "written"; font.family: "Written Box, monospace"; font.pixelSize: 20 }
            }`, host, Qt.resolvedUrl("script/written.qml"))
        const run = find(lines, "written")
        tryVerify(() => lines.implicitHeight > 0, 2000)
        const mono = ScriptFonts.family("monospace")
        compare(run.font.family, mono)
        ScriptRuntime._gRepaintFont(run, {
            fontSize: 20, "font-weight": "400", "font-style": "normal", "font-family": "monospace"
        })
        compare(run.font.family, mono)
        const loader = fakeLoader(1, "Written Face")
        ScriptFonts.addFace("Written Box", loader, 0)
        wait(100)
        compare(run.font.family, mono)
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
    let dir = TempDir::new();
    let dir = dir.0.as_path();
    for file in &out.files {
        let path = dir.join(&file.path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("dir");
        std::fs::write(path, &file.contents).expect("write output");
    }
    // The page with a script goes under `script/`, with the font module it
    // reaches, which the test calls as that page does.
    let scripted = convert(
        &Input {
            html: SCRIPT_PAGE.to_owned(),
            url: "script.html".to_owned(),
        },
        &Options {
            root: RootKind::Item,
            runtime_uses: ["addFace", "family", "_gRepaintFont"]
                .map(str::to_owned)
                .to_vec(),
            ..Options::default()
        },
        &mut files(),
    );
    for file in &scripted.files {
        let path = dir.join("script").join(&file.path);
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
