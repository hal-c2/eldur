//! `RootKind::Component` (`docs/design/storybook.md` §4.1): one element of a
//! page as the root of a QML file, styled by the whole page but with nothing
//! around it. Each case in `tests/component/` is snapshotted with its
//! provenance and diagnostics; the sizes the snapshots hold are Chromium's
//! (`tools/visual/geometry.mjs`, 1280×800), noted on each test.

use std::fs;
use std::path::Path;

use eldur_convert::{ComponentOutput, Input, NoResources, Options, RootKind, Severity};

fn case(name: &str) -> ComponentOutput {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/component")
        .join(format!("{name}.html"));
    let html = fs::read_to_string(&path).expect("the case is readable");
    eldur_convert::convert_component(
        &Input {
            html,
            url: format!("{name}.html"),
        },
        &Options::default(),
        &mut NoResources,
    )
}

/// The snapshots, and what holds for every component: no window around it,
/// `id: root` on its root object, and nothing of the `data-eldur-*`
/// attributes or the provenance comments in the QML.
fn snapshot(name: &str, out: &ComponentOutput) -> String {
    let qml = out.document.to_qml();
    for scaffolding in [
        "ApplicationWindow",
        "Flickable",
        "ScrollBar",
        "EldurScrollInput",
        "initialContainingBlock",
    ] {
        assert!(!qml.contains(scaffolding), "{name}: {scaffolding}\n{qml}");
    }
    assert!(!qml.contains("data-eldur"), "{name}\n{qml}");
    assert!(!qml.contains("provenance"), "{name}\n{qml}");
    assert!(!qml.contains('\u{1}'), "{name}\n{qml}");
    assert_eq!(
        out.document.root.id.as_deref(),
        Some("root"),
        "{name}\n{qml}"
    );
    assert!(
        out.files.iter().all(|f| !f.path.ends_with("Main.qml")),
        "{name}: the component's own QML is the document, not a file"
    );
    insta::assert_snapshot!(format!("{name}-qml"), qml);
    let provenance: Vec<String> = out
        .provenance
        .iter()
        .map(|(path, node)| format!("{path:?} {node}"))
        .collect();
    insta::assert_snapshot!(format!("{name}-provenance"), provenance.join("\n"));
    let diagnostics: Vec<String> = out.diagnostics.iter().map(ToString::to_string).collect();
    insta::assert_snapshot!(format!("{name}-diagnostics"), diagnostics.join("\n"));
    qml
}

fn number(qml: &str, property: &str) -> Option<f64> {
    let prefix = format!("    {property}: ");
    qml.lines()
        .find_map(|l| l.strip_prefix(&prefix))
        .and_then(|v| v.parse().ok())
}

/// Chromium: the button is 156.078×41 inside three decorator divs. Inline
/// level, so it fits its content: no width of its own. Its colour and font
/// are the decorators', inherited.
#[test]
fn an_inline_level_root_fits_its_content_and_inherits_from_its_ancestors() {
    let out = case("button");
    let qml = snapshot("button", &out);
    assert!(qml.contains("\nButton {\n    id: root\n"), "{qml}");
    assert_eq!(number(&qml, "implicitWidth"), None, "{qml}");
    assert_eq!(number(&qml, "implicitHeight"), Some(41.0), "{qml}");
    assert!(qml.contains("palette.buttonText: \"#343a40\""), "{qml}");
    assert!(qml.contains("font.pixelSize: 18"), "{qml}");
    // `--brand` is the theme div's, and `:hover` follows the root itself.
    assert!(
        qml.contains("color: root.hovered ? \"#ffffff\" : \"#7048e8\""),
        "{qml}"
    );
    for decorator in ["theme", "decorator", "inner", "storybook"] {
        assert!(!qml.contains(decorator), "{decorator}\n{qml}");
    }
    assert_eq!(out.provenance, [(vec![], "n1".to_owned())]);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
}

/// Chromium: the card is 1248 wide (the body's 1280 less its 16px padding
/// each side); its margins place it in the page and are not the
/// component's.
#[test]
fn a_block_level_root_is_as_wide_as_it_was_in_the_page() {
    let out = case("card");
    let qml = snapshot("card", &out);
    assert_eq!(number(&qml, "implicitWidth"), Some(1248.0), "{qml}");
    assert!(!qml.contains("\n    width:"), "{qml}");
    assert!(
        !qml.contains("\n    x:") && !qml.contains("\n    y:"),
        "{qml}"
    );
}

/// Each marked element's outermost object, by its path of child indices.
#[test]
fn provenance_paths_follow_the_nested_tree() {
    let out = case("card");
    let nodes: Vec<&str> = out.provenance.iter().map(|(_, n)| n.as_str()).collect();
    // `<strong>` (n4) is a run of the paragraph's text, not an object.
    assert_eq!(nodes, ["n1", "n2", "n3", "n5", "n6", "n7"]);
    let root = &out.document.root;
    for (path, node) in &out.provenance {
        let mut obj = root;
        for &i in path {
            obj = obj
                .children()
                .nth(i)
                .unwrap_or_else(|| panic!("{node}: {path:?} leaves the tree"));
        }
        let actions = out.provenance.iter().find(|(_, n)| n == "n5").expect("n5");
        if node == "n6" || node == "n7" {
            assert_eq!(path[..path.len() - 1], actions.0[..], "{node} in .actions");
            assert_eq!(obj.type_name, "Button", "{node}");
        }
    }
    let paths: Vec<usize> = out.provenance.iter().map(|(p, _)| p.len()).collect();
    assert_eq!(paths[0], 0, "the root's path is empty");
    assert!(
        paths[4] > paths[3],
        "the buttons are inside .actions: {paths:?}"
    );
}

/// Chromium: the tags are 56.92, 48.92 and 72.91 wide; the first is the
/// component, fitting its content.
#[test]
fn without_a_marked_root_the_first_storybook_child_is_the_component() {
    let out = case("fallback-children");
    let qml = snapshot("fallback-children", &out);
    assert_eq!(number(&qml, "implicitWidth"), None, "{qml}");
    let warnings: Vec<String> = out
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Warning)
        .map(ToString::to_string)
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("#storybook-root"), "{warnings:?}");
    assert!(
        warnings[0].contains("2 elements after it left out"),
        "{warnings:?}"
    );
    assert_eq!(out.provenance, [(vec![], "n1".to_owned())]);
}

/// Chromium: the notice is 1264 wide (1280 less the body's 8px margins).
/// The script and the hidden div are not candidates, and the scripts are
/// left out with a warning.
#[test]
fn without_a_storybook_root_the_first_body_child_is_the_component() {
    let out = case("fallback-body");
    let qml = snapshot("fallback-body", &out);
    assert_eq!(number(&qml, "implicitWidth"), Some(1264.0), "{qml}");
    let text: Vec<String> = out.diagnostics.iter().map(ToString::to_string).collect();
    assert!(text.iter().any(|d| d.contains("<body>")), "{text:?}");
    assert!(
        text.iter().any(|d| d.contains("without its scripts")),
        "{text:?}"
    );
    assert!(!qml.contains("onClicked"), "{qml}");
}

#[test]
fn an_empty_storybook_root_is_an_error_and_an_empty_component() {
    let out = case("missing");
    let qml = snapshot("missing", &out);
    assert!(qml.contains("\nItem {\n    id: root\n}\n"), "{qml}");
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error && d.message.contains("#storybook-root")),
        "{:?}",
        out.diagnostics
    );
    assert!(out.provenance.is_empty());
}

/// `data-eldur-root="fullscreen"` (Storybook's `layout: 'fullscreen'`)
/// fills the width it is given even for an inline-level root: Chromium's
/// 160.08 is its inline width, 1280 the page's.
#[test]
fn a_fullscreen_root_fills_the_conversion_width() {
    let out = case("fullscreen");
    let qml = snapshot("fullscreen", &out);
    assert_eq!(number(&qml, "implicitWidth"), Some(1280.0), "{qml}");
}

/// `convert` with `RootKind::Component` writes the component as `Main.qml`
/// with the files it uses.
#[test]
fn convert_writes_a_component_as_main_qml() {
    let html =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/component/card.html"))
            .expect("the case is readable");
    let input = Input {
        html,
        url: "card.html".to_owned(),
    };
    let options = Options {
        root: RootKind::Component,
        ..Options::default()
    };
    let output = eldur_convert::convert(&input, &options, &mut NoResources);
    let component = eldur_convert::convert_component(&input, &Options::default(), &mut NoResources);
    assert_eq!(
        output.main_qml(),
        Some(component.document.to_qml().as_str())
    );
    let mut files: Vec<_> = output.files.iter().map(|f| f.path.clone()).collect();
    files.retain(|p| !p.ends_with("Main.qml"));
    let others: Vec<_> = component.files.iter().map(|f| f.path.clone()).collect();
    assert_eq!(files, others);
    assert_eq!(output.diagnostics, component.diagnostics);
}

fn inline_case(body: &str) -> ComponentOutput {
    let html = format!(
        "<!doctype html><html><head><style>body{{margin:0;padding:16px}}</style></head>\
         <body><div id=\"storybook-root\">{body}</div></body></html>"
    );
    eldur_convert::convert_component(
        &Input {
            html,
            url: "inline.html".to_owned(),
        },
        &Options::default(),
        &mut NoResources,
    )
}

/// A `Flow` computes its implicit size, which is read-only on it:
/// `Flow { implicitWidth: 1248 }` does not load, so an item around it
/// carries the width, as around a layout.
/// Chromium: the wrapping row is 1248 wide (1280 less the body's padding).
#[test]
fn a_block_level_flow_root_is_wrapped_to_carry_its_width() {
    let out = inline_case(
        "<div data-eldur-root style=\"display:flex;flex-wrap:wrap;gap:16px\">\
         <button>One</button><button>Two</button><button>Three</button></div>",
    );
    let qml = out.document.to_qml();
    let root = &out.document.root;
    assert_eq!(root.type_name, "Item", "{qml}");
    assert_eq!(number(&qml, "implicitWidth"), Some(1248.0), "{qml}");
    let inner = root.children().next().expect("the Flow");
    assert_eq!(inner.type_name, "Flow", "{qml}");
    assert!(inner.get("implicitWidth").is_none(), "{qml}");
    assert_eq!(root.id.as_deref(), Some("root"), "{qml}");
}

/// A box whose containing block is the initial one is placed against the
/// component (`a_block_level_root…`'s fixed-position warning says so), and
/// its static position too: a component has no page `flickable` to read it
/// from. Primer's buttons hold such a visually hidden span.
#[test]
fn a_static_position_is_read_against_the_component_not_a_page() {
    let out = inline_case(
        "<div data-eldur-root style=\"padding:4px\">Save\
         <span style=\"position:absolute;width:1px;height:1px;overflow:hidden\">busy</span></div>",
    );
    let qml = out.document.to_qml();
    assert!(qml.contains("root.staticY("), "{qml}");
    assert!(!qml.contains("flickable"), "{qml}");
}

/// A button's `auto` width is fit-content whatever its display (HTML
/// Rendering, "The button element"): Primer's Button is `display: flex` and
/// Chromium draws it 71px wide, not as wide as the line. A set width holds.
#[test]
fn a_block_level_button_root_fits_its_content() {
    for display in ["block", "flex", "inline-flex"] {
        let out = inline_case(&format!(
            "<button data-eldur-root style=\"display:{display}\">Default</button>"
        ));
        let qml = out.document.to_qml();
        assert_eq!(number(&qml, "implicitWidth"), None, "{display}: {qml}");
    }
    let out =
        inline_case("<button data-eldur-root style=\"display:block;width:200px\">Go</button>");
    let qml = out.document.to_qml();
    assert!(!qml.contains("implicitWidth: 1248"), "{qml}");
}

/// An intrinsic width keyword sizes a box to its content (CSS Sizing 3
/// §3.2), so a block-level root with one does not fill the line: Carbon's
/// `.cds--btn` sets `inline-size: max-content`.
#[test]
fn a_root_with_an_intrinsic_width_fits_its_content() {
    for width in ["max-content", "min-content", "fit-content"] {
        for tag in ["div", "button"] {
            let out = inline_case(&format!(
                "<{tag} data-eldur-root style=\"display:block;width:{width}\">Go</{tag}>"
            ));
            let qml = out.document.to_qml();
            assert_eq!(number(&qml, "implicitWidth"), None, "{tag} {width}: {qml}");
        }
    }
}

/// An empty root sized only by its CSS keeps that size: the sizes that
/// placed it in its parent's layout are dropped with the placement, so its
/// own width, height and minimums become its implicit size. Carbon's
/// Skeleton button is an empty `inline-flex` box with `inline-size` and
/// `min-block-size`. Chromium (1280×800): 150×48, 158×48 (padding 4px),
/// 150×48, 1248×30 (border-box), 106×26 (minimums and padding 3px), 100×30.
#[test]
fn an_empty_root_takes_its_size_from_its_css() {
    for (style, width, height) in [
        (
            "display:inline-flex;inline-size:9.375rem;min-block-size:3rem",
            150.0,
            48.0,
        ),
        (
            "display:inline-block;width:150px;height:40px;padding:4px",
            158.0,
            48.0,
        ),
        ("display:block;width:150px;min-height:48px", 150.0, 48.0),
        (
            "display:flex;height:30px;padding:2px;box-sizing:border-box",
            1248.0,
            30.0,
        ),
        (
            "display:inline-flex;min-width:100px;min-height:20px;padding:3px",
            106.0,
            26.0,
        ),
        (
            "display:inline-block;width:100px;height:100px;max-height:30px",
            100.0,
            30.0,
        ),
    ] {
        let out = inline_case(&format!(
            "<div data-eldur-root style=\"{style};background:#e8e8e8\"></div>"
        ));
        let qml = out.document.to_qml();
        let size = qml_size(&qml);
        assert_eq!(size, (width, height), "{style}: {qml}");
    }
}

/// An empty root's `implicitWidth` and `implicitHeight`, which nothing in it
/// can change. `component_e2e` checks the size Qt gives a root with content.
fn qml_size(qml: &str) -> (f64, f64) {
    let num = |p: &str| number(qml, p).unwrap_or_else(|| panic!("{p} is not a number:\n{qml}"));
    (num("implicitWidth"), num("implicitHeight"))
}

/// Chromium: the placeholder is 150×48, from `inline-size` and
/// `min-block-size` alone; `component_e2e` checks Qt lays it out so.
#[test]
fn an_empty_inline_flex_root_with_an_overlay_keeps_its_css_size() {
    let out = case("skeleton");
    let qml = snapshot("skeleton", &out);
    assert_eq!(number(&qml, "implicitWidth"), Some(150.0), "{qml}");
}

/// A maximum is no size: a control root with `max-inline-size` and no
/// width is as wide as its label and padding (Chromium: 114.7×48, which
/// `component_e2e` checks), not capped down from nothing.
#[test]
fn a_maximum_alone_leaves_a_control_its_own_size() {
    let out = case("capped-button");
    let qml = out.document.to_qml();
    assert_ne!(number(&qml, "implicitWidth"), Some(0.0), "{qml}");
    assert_eq!(number(&qml, "implicitHeight"), Some(48.0), "{qml}");
}

/// A fixed box in a page stacks where an absolute box in its place would,
/// held at the viewport by the page's `flickable`; a component has neither,
/// so its fixed box is placed against the component, with the warning.
#[test]
fn a_fixed_box_in_a_component_is_placed_against_it_not_a_viewport() {
    let out = inline_case(
        "<div data-eldur-root style=\"position:relative;padding:4px\">Save\
         <span style=\"position:fixed;top:0;left:0;width:10px;height:10px\">!</span></div>",
    );
    let qml = out.document.to_qml();
    assert!(!qml.contains("flickable"), "{qml}");
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.message.contains("placed against the component")),
        "{:?}",
        out.diagnostics
    );
}
