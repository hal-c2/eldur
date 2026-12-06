//! A page imports `QtQuick.Shapes` only when its own QML draws a `Shape`:
//! an image background is an `EldurBackgroundLayer`, which imports Shapes in
//! its own file, and an unused import is a word from `qmllint`
//! (AGENTS.md rule 6).

use eldur_convert::{Input, Options, Resource, Resources};

const DOT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="red"/></svg>"#;

struct Files;

impl Resources for Files {
    fn read(&mut self, url: &str, _base: &str) -> Option<Resource> {
        (url == "dot.svg").then(|| Resource {
            resolved: "/page/dot.svg".to_owned(),
            bytes: DOT.as_bytes().to_vec(),
        })
    }
}

fn main_qml(background: &str) -> String {
    let html = format!(
        "<!doctype html><html><head><style>body{{margin:0}} \
         .b{{width:120px;height:30px;border:1px solid #888;background:{background}}}\
         </style></head><body><div class=b>Hello</div></body></html>"
    );
    let out = eldur_convert::convert(
        &Input {
            html,
            url: "/page/index.html".to_owned(),
        },
        &Options::default(),
        &mut Files,
    );
    out.main_qml().expect("Main.qml").to_owned()
}

#[test]
fn an_image_background_does_not_import_shapes() {
    let qml = main_qml("url(dot.svg) right center no-repeat white");
    assert!(qml.contains("EldurBackgroundLayer {"), "{qml}");
    assert!(!qml.contains("Shape {"), "{qml}");
    assert!(!qml.contains("import QtQuick.Shapes"), "{qml}");
}

#[test]
fn a_gradient_background_imports_shapes() {
    for background in [
        "linear-gradient(90deg, red, blue)",
        "repeating-linear-gradient(90deg, red 0 10px, blue 10px 20px) 0 0 / 40px 40px",
    ] {
        let qml = main_qml(background);
        assert!(qml.contains("Shape {"), "{background}: {qml}");
        assert!(qml.contains("import QtQuick.Shapes"), "{background}: {qml}");
    }
}
