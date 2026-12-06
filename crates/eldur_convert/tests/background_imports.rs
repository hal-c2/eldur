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

/// An inset shadow a state rule gives a button is drawn by no `Shape` in the
/// output, so nothing is imported for it, in a page or in a component.
#[test]
fn a_shape_the_output_does_not_keep_is_not_imported() {
    let html = "<!doctype html><html><head><style>\
         button{background:#0f62fe;color:white;border:1px solid transparent;padding:15px 64px 15px 16px}\
         button:focus{box-shadow:inset 0 0 0 1px #0f62fe,inset 0 0 0 2px #fff}\
         </style></head><body><div id=storybook-root><button data-eldur-root>Button</button></div></body></html>";
    let input = Input {
        html: html.to_owned(),
        url: "/page/index.html".to_owned(),
    };
    let page = eldur_convert::convert(&input, &Options::default(), &mut Files);
    let page = page.main_qml().expect("Main.qml").to_owned();
    let component = eldur_convert::convert_component(&input, &Options::default(), &mut Files)
        .document
        .to_qml();
    for qml in [page, component] {
        assert!(!qml.contains("Shape {"), "{qml}");
        assert!(!qml.contains("import QtQuick.Shapes"), "{qml}");
    }
}
