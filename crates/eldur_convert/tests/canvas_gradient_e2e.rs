//! A gradient in the root's background paints the whole canvas, tiled from
//! the root's box (CSS Backgrounds 3 §2.11.2, §3.4), and shows in Qt's
//! software renderer, which ljos and the Acid runs draw with: that renderer
//! leaves a `ShapePath`'s `fillItem` white, so the gradient must be a
//! `fillGradient`. Each page in `tests/canvas_gradient/` is sampled at the
//! points Chromium's screenshot gave, recorded in
//! `tests/canvas_gradient/chromium.json` by
//! `node crates/eldur_convert/tests/canvas_gradient/gen.mjs`.

mod support;

use std::path::Path;

use eldur_convert::{Options, RootKind, convert_str};

const CHROMIUM: &str = include_str!("canvas_gradient/chromium.json");

const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "CanvasGradient"
    when: windowShown

    readonly property var chromium: (@CHROMIUM@)["@CASE@"]

    function test_the_canvas_shows_the_gradient() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        const image = grabImage(page)
        const wrong = []
        for (const [x, y, r, g, b] of chromium) {
            const c = image.pixel(x, y)
            const got = [Math.round(c.r * 255), Math.round(c.g * 255), Math.round(c.b * 255)]
            const want = [r, g, b]
            if (got.some((v, i) => Math.abs(v - want[i]) > 8))
                wrong.push(`(${x}, ${y}): got ${got}, Chromium ${want}`)
        }
        verify(wrong.length === 0, wrong.join("; "))
    }
}
}
"##;

fn run(name: &str, html: &str) -> Result<(), String> {
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(html, &options);
    let dir = std::env::temp_dir().join(format!(
        "eldur-canvas-gradient-{name}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    let test = TEST.replace("@CHROMIUM@", CHROMIUM).replace("@CASE@", name);
    std::fs::write(dir.join("tst_canvas_gradient.qml"), test).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_canvas_gradient.qml"))
        .env("QT_QUICK_BACKEND", "software")
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    if !output.status.success() || text.contains("Warning:") || text.contains("QWARN") {
        let mut lines = support::problem_lines(&text, |l| {
            l.contains("FAIL!") || l.contains("Warning:") || l.contains("QWARN")
        });
        if lines.is_empty() {
            lines.push(text.trim().to_owned());
        }
        return Err(format!("{name}: {}", lines.join("\n  ")));
    }
    Ok(())
}

#[test]
fn the_roots_gradient_paints_the_canvas_as_in_chromium() {
    if support::no_qt() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/canvas_gradient");
    let mut pages: Vec<_> = std::fs::read_dir(&dir)
        .expect("pages")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "html"))
        .collect();
    pages.sort();
    assert!(!pages.is_empty());
    let mut failures = Vec::new();
    for page in pages {
        let name = page
            .file_stem()
            .expect("stem")
            .to_string_lossy()
            .into_owned();
        let html = std::fs::read_to_string(&page).expect("page");
        if let Err(e) = run(&name, &html) {
            failures.push(e);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
