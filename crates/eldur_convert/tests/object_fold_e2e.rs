//! An object whose data loads draws its own border and what it loaded, never
//! what it holds, even when it loaded under a box that is not drawn. At
//! 800×600 Chromium 158 (Playwright, `--disable-gpu`), a block object with a
//! 10px `rgb(0,0,200)` border, its top green or not, loading
//! `_frame_loads.html`, in a box shown from the start or a `display: none`
//! one shown 300ms later: its border is drawn and its fallback text is not.
//! Checked with the object in the markup and built by a script, whose border
//! the runtime paints; in the markup, its `rgb(200,0,0)` gradient background
//! stays shown too. There the border and the background are items of their
//! own: strips for a border of two colours, and an outline over the gradient
//! for one of one; and for one that clips and casts a shadow, the item that
//! clips is inside one for the shadow. The gradient is a layer the offscreen grab does not draw,
//! so it is its item that is checked.
//!
//! Not yet followed: a box in the markup under a `visibility: hidden` one a
//! script makes visible stays hidden, object or not; and the runtime draws no
//! gradient on a box a script builds, object or not, so a built object has
//! none here.

mod support;

use std::path::Path;

use eldur_convert::{Input, Options, Resource, Resources, RootKind};

/// The files beside the pages of `tests/dom_api/` whose names start with `_`.
struct Beside<'a>(&'a Path);

impl Resources for Beside<'_> {
    fn read(&mut self, url: &str, _base: &str) -> Option<Resource> {
        if !url.starts_with('_') || url.contains(['/', '\\']) {
            return None;
        }
        let bytes = std::fs::read(self.0.join(url)).ok()?;
        Some(Resource {
            resolved: url.to_owned(),
            bytes,
        })
    }
}

const TEST: &str = r###"
import QtQuick
import QtTest

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "ObjectFold"
    when: windowShown

    function layers(item, found) {
        if (item.isGradient === true)
            found.push(item)
        for (const child of item.children)
            layers(child, found)
    }

    function shown(item) {
        for (; item; item = item.parent) {
            if (!item.visible || item.opacity === 0)
                return false
        }
        return true
    }

    function shownText(item, found) {
        if (!item.visible || item.opacity === 0)
            return
        if (typeof item.text === "string" && item.text.indexOf("FALLBACK") >= 0)
            found.push(item)
        for (const child of item.children)
            shownText(child, found)
    }

    function test_a_loaded_object_draws_its_border_and_not_what_it_holds_data() {
        return CASES
    }
    function test_a_loaded_object_draws_its_border_and_not_what_it_holds(data) {
        const component = Qt.createComponent(data.tag + "/Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 800, height: 600 })
        verify(page !== null, "no page")
        waitForRendering(page)
        // Shown 300ms in; then the load and its fold have run.
        wait(1000)
        waitForRendering(page)
        const image = grabImage(page)
        const near = (pixel, r, g, b) => Math.abs(pixel.r * 255 - r) < 30
            && Math.abs(pixel.g * 255 - g) < 30 && Math.abs(pixel.b * 255 - b) < 30
        verify(near(image.pixel(5, 50), 0, 0, 200), "left border at 5,50: " + image.pixel(5, 50))
        const top = data.mixed ? [0, 200, 0] : [0, 0, 200]
        verify(near(image.pixel(100, 5), top[0], top[1], top[2]), "top border at 100,5: " + image.pixel(100, 5))
        if (data.layer) {
            const found = []
            layers(page, found)
            compare(found.length, 1, "gradient layers")
            verify(shown(found[0]), "gradient layer hidden")
        }
        const found = []
        shownText(page, found)
        compare(found.length, 0, "fallback text shown")
    }
}
}
"###;

#[test]
fn a_loaded_object_draws_its_border_and_not_what_it_holds() {
    if support::no_qt() {
        return;
    }
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/dom_api");
    let dir = std::env::temp_dir().join(format!("eldur-object-fold-{}", std::process::id()));
    let mut cases = String::from("[");
    for (kind, hidden, show) in [
        ("shown", "", ""),
        ("none", "display:none", "h.style.display = 'block'"),
    ] {
        for (built, mixed, clipped) in [
            (false, true, false),
            (false, false, false),
            (false, true, true),
            (true, true, false),
            (true, false, false),
        ] {
            let top = if mixed {
                "border-top-color:rgb(0,200,0);"
            } else {
                ""
            };
            // A box that clips and casts a shadow is an item for the shadow
            // around the one that clips, which holds the border.
            let clip = if clipped {
                "overflow:hidden;box-shadow:0 0 4px black;"
            } else {
                ""
            };
            let layer = if built {
                ""
            } else {
                "background-image:linear-gradient(rgb(200,0,0),rgb(200,0,0))"
            };
            let object = format!(
                "display:block;width:200px;height:100px;border:10px solid rgb(0,0,200);{top}{clip}{layer}"
            );
            let made = if built {
                format!(
                    "var o = document.createElement('object'); o.setAttribute('style', '{object}'); \
                     o.data = '_frame_loads.html'; o.appendChild(document.createTextNode('FALLBACK FALLBACK')); \
                     h.appendChild(o);"
                )
            } else {
                String::new()
            };
            let markup = if built {
                String::new()
            } else {
                format!(
                    "<object data=\"_frame_loads.html\" style=\"{object}\">FALLBACK FALLBACK</object>"
                )
            };
            let html = format!(
                "<!DOCTYPE html><html><body style=\"margin:0;font:20px/20px sans-serif\">\
                 <div id=\"h\" style=\"{hidden}\">{markup}</div>\
                 <script>var h = document.getElementById('h'); {made} \
                 setTimeout(function () {{ {show}; }}, 300);</script></body></html>"
            );
            let out = eldur_convert::convert(
                &Input {
                    html,
                    url: "index.html".to_owned(),
                },
                &Options {
                    root: RootKind::Item,
                    ..Options::default()
                },
                &mut Beside(&here),
            );
            let name = format!(
                "{kind}-{}-{}{}",
                if built { "built" } else { "markup" },
                if mixed { "mixed" } else { "uniform" },
                if clipped { "-clipped" } else { "" }
            );
            let case = dir.join(&name);
            std::fs::create_dir_all(&case).expect("temp dir");
            for file in &out.files {
                let path = case.join(&file.path);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).expect("output dir");
                }
                std::fs::write(path, &file.contents).expect("write output");
            }
            cases.push_str(&format!(
                "{{ tag: \"{name}\", layer: {}, mixed: {mixed} }}, ",
                !built
            ));
        }
    }
    cases.push(']');
    let test = TEST.replace("return CASES", &format!("return {cases}"));
    std::fs::write(dir.join("tst_object_fold.qml"), test).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_object_fold.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    assert!(output.status.success(), "{text}");
    assert!(!text.contains("eldur:"), "{text}");
}
