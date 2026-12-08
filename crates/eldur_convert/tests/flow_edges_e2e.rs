//! Edges of block flow that the Acid pages reach: the root element's box
//! (its width floored at its own padding and borders, centred by `auto`
//! margins when `max-width` narrows it), floats a script keeps hidden, and a
//! paragraph whose text goes on past an anchored float while a block beside
//! that float has floats of its own.
//!
//! Each page in `tests/flow_edges/` is converted and compared, through
//! qmltestrunner, with what Chromium gives it, recorded in
//! `tests/flow_edges/chromium.json` by
//! `node crates/eldur_convert/tests/flow_edges/gen.mjs`: the box of every
//! element with an id, and the top and left of each line box of an element
//! marked `data-lines`. A QML warning fails the page.

mod support;

use std::path::Path;

use eldur_convert::{Options, RootKind, convert_str};

const CHROMIUM: &str = include_str!("flow_edges/chromium.json");

/// Runs one page; `Err` has what went wrong.
fn run(name: &str, html: &str) -> Result<(), String> {
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(html, &options);
    let dir = std::env::temp_dir().join(format!("eldur-flow-edges-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    let test = TEST.replace("@CHROMIUM@", CHROMIUM).replace("@CASE@", name);
    std::fs::write(dir.join("tst_flow_edges.qml"), test).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_flow_edges.qml"))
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
            l.contains("FAIL!")
                || l.contains("Actual")
                || l.contains("Warning:")
                || l.contains("QWARN")
        });
        if lines.is_empty() {
            lines.push(text.trim().to_owned());
        }
        return Err(format!("{name}: {}", lines.join("\n  ")));
    }
    Ok(())
}

const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "FlowEdges"
    when: windowShown

    readonly property var chromium: (@CHROMIUM@)["@CASE@"]
    property var page

    function near(a, b, by) { return Math.abs(a - b) <= by }

    function boxesMatch() {
        for (const id in chromium.boxes) {
            const want = chromium.boxes[id]
            const item = findChild(page, id)
            if (item === null) return id + ": no item"
            if (want[2] === 0 && want[3] === 0 && !item.visible) continue
            if (!item.visible) return id + " is hidden"
            const r = item.mapToItem(page, Qt.rect(0, 0, item.width, item.height))
            const got = [r.x, r.y, r.width, r.height]
            for (let i = 0; i < 4; i++)
                if (!near(got[i], want[i], 1.5))
                    return id + ": got " + got + ", Chromium " + want
        }
        return ""
    }

    // The top and left of each line box of `name`'s Texts, from its top
    // left. Chromium's are of the glyphs' box within the line, a pixel or two
    // under its top; the lefts are compared to the pixel.
    function lines(name) {
        const p = findChild(page, name)
        const boxes = []
        const texts = []
        const walk = item => {
            if (item instanceof Text && item.visible && item.text.length > 0)
                texts.push(item)
            for (const child of item.children)
                walk(child)
        }
        walk(p)
        for (const text of texts) {
            const out = []
            const record = line => out[line.number] = { x: line.x, y: line.y, width: line.width }
            text.lineLaidOut.connect(record)
            text.forceLayout()
            text.lineLaidOut.disconnect(record)
            out.length = text.lineCount
            const at = text.mapToItem(p, text.leftPadding, text.topPadding)
            for (const l of out) {
                if (!l || l.width === 0) continue
                const y = Math.round(at.y + l.y)
                const same = boxes.find(b => Math.abs(b.y - y) < 1)
                if (same) same.left = Math.min(same.left, at.x + l.x)
                else boxes.push({ y: y, left: at.x + l.x })
            }
        }
        return boxes.sort((a, b) => a.y - b.y)
    }

    function linesMatch() {
        for (const name in chromium.lines) {
            const want = chromium.lines[name]
            const got = lines(name)
            const same = got.length === want.length
                && want.every((w, i) => near(got[i].y, w[0], 2) && near(got[i].left, w[1], 1))
            if (!same)
                return name + ": got " + JSON.stringify(got.map(l => [l.y, l.left]))
                    + ", Chromium " + JSON.stringify(want)
        }
        return ""
    }

    function test_flow() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        tryVerify(() => boxesMatch() === "", 2000, boxesMatch())
        tryVerify(() => linesMatch() === "", 2000, linesMatch())
    }
}
}
"##;

#[test]
fn flow_edges_match_chromium() {
    if support::no_qt() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/flow_edges");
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
