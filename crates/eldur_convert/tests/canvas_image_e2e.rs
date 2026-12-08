//! The canvas takes the root's background, or the body's when the root has
//! none, images and all (CSS Backgrounds 3 §2.11.2): it paints the whole
//! canvas, however small the box it came from, and is placed against the root
//! element's box. Acid3's reference rendering is a body of absolutely placed
//! boxes, and so no height, with its picture in the body's background.
//!
//! The test reads where the layer puts its tiles, not the pixels: Qt's
//! software renderer, the only one off-screen, fills a `ShapePath`'s
//! `fillItem` with the path's plain `fillColor`, so a picture shows white
//! there whatever is drawn. ljos draws the picture (`mise run acid`).

mod support;

use eldur_convert::{Input, Options, Resource, Resources, RootKind};

const DOT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="#ff0000"/></svg>"##;

struct Files;

impl Resources for Files {
    fn read(&mut self, url: &str, _base: &str) -> Option<Resource> {
        (url == "dot.svg").then(|| Resource {
            resolved: "/page/dot.svg".to_owned(),
            bytes: DOT.as_bytes().to_vec(),
        })
    }
}

/// The body's image, on a body with no height of its own.
const BODY: &str = r###"<!DOCTYPE html><html><head><style>
html{margin:0;padding:0}
body{background:#c0c0c0 url(dot.svg) top left no-repeat;margin:0;padding:0}
#a{position:absolute;top:100px;left:100px;color:#000}
</style></head><body><div id="a">x</div></body></html>"###;

/// The root's image, placed against the root's box and tiled over the
/// whole canvas, outside that box too.
const ROOT: &str = r###"<!DOCTYPE html><html><head><style>
html{margin:20px 0 0 30px;padding:0;background:#c0c0c0 url(dot.svg) 0 0 repeat-x}
body{margin:0;padding:0;height:40px}
</style></head><body></body></html>"###;

const TEST: &str = r###"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "CanvasImage"
    when: windowShown

    function layers(item, out) {
        if (item.source !== undefined && item.tileX !== undefined && String(item.source).endsWith("dot.svg"))
            out.push(item)
        for (let i = 0; i < item.children.length; ++i)
            layers(item.children[i], out)
        return out
    }

    function test_the_canvas_takes_the_background() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        const found = layers(page, [])
        compare(found.length, 1, "layers with the picture")
        const layer = found[0]
        tryCompare(layer, "naturalWidth", 8)
        // It covers the canvas, the window's whole size.
        const at = layer.mapToItem(page, 0, 0)
        compare([at.x, at.y, layer.width, layer.height].join(","), "0,0,1280,800", "layer")
        const tile = layer.mapToItem(page, layer.tileX, layer.tileY)
        const want = EXPECT
        compare([tile.x, tile.y, layer.tileWidth, layer.tileHeight].join(","), want.tile, "tile")
        compare([layer.paintLeft, layer.paintTop, layer.paintRight, layer.paintBottom].join(","),
                want.paint, "painted")
    }
}
}
"###;

fn run(page: &str, expect: &str, name: &str) {
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = eldur_convert::convert(
        &Input {
            html: page.to_owned(),
            url: "/page/index.html".to_owned(),
        },
        &options,
        &mut Files,
    );
    let dir =
        std::env::temp_dir().join(format!("eldur-canvas-image-{name}-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("assets")).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    std::fs::write(
        dir.join("tst_canvas_image.qml"),
        TEST.replace("EXPECT", expect),
    )
    .expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_canvas_image.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        // ljos draws with the software renderer, and so do the Acid runs.
        .env("QT_QUICK_BACKEND", "software")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
        out.main_qml().unwrap_or_default()
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    assert!(output.status.success(), "{text}");
}

#[test]
fn the_bodys_image_paints_the_canvas() {
    if support::no_qt() {
        return;
    }
    run(
        BODY,
        // One tile, in the corner, and nothing else of it.
        r#"{tile: "0,0,8,8", paint: "0,0,8,8"}"#,
        "body",
    );
}

#[test]
fn the_roots_image_is_placed_against_the_root_and_tiles_the_canvas() {
    if support::no_qt() {
        return;
    }
    run(
        ROOT,
        // The tiles start at the root's corner (30, 20) and repeat both ways
        // along that row, past the root's left edge, across the canvas.
        r#"{tile: "30,20,8,8", paint: "0,20,1280,28"}"#,
        "root",
    );
}
