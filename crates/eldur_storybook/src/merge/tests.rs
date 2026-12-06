use super::*;
use crate::{Action, ArgType};
use serde_json::json;

/// A rendering from QML text. Provenance comes from `node="…"` in the
/// comment before each child, and `// node: …` in the header for the root.
fn rendering(args: serde_json::Value, qml: &str) -> Rendering {
    let document = crate::qml_read::parse(qml).expect("test QML parses");
    let mut provenance = Vec::new();
    if let Some(node) = document
        .header
        .iter()
        .find_map(|h| h.strip_prefix("node: "))
    {
        provenance.push((Vec::new(), node.to_owned()));
    }
    fn walk(obj: &Object, path: &[usize], out: &mut Vec<(Vec<usize>, String)>) {
        let mut pending: Option<String> = None;
        let mut index = 0;
        for m in &obj.members {
            match m {
                Member::Comment(c) => {
                    pending = c
                        .split_once("node=\"")
                        .and_then(|(_, rest)| rest.split('"').next())
                        .map(str::to_owned);
                }
                Member::Child(child) => {
                    let mut p = path.to_vec();
                    p.push(index);
                    if let Some(node) = pending.take() {
                        out.push((p.clone(), node));
                    }
                    walk(child, &p, out);
                    index += 1;
                }
                _ => {}
            }
        }
    }
    walk(&document.root, &[], &mut provenance);
    let args = args
        .as_object()
        .expect("args are an object")
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Rendering {
        args,
        varied: None,
        document,
        provenance,
    }
}

fn varied(mut r: Rendering, arg: &str) -> Rendering {
    r.varied = Some(arg.to_owned());
    r
}

fn spec(name: &str, args: &[(&str, ArgType)], actions: &[(&str, &str, &str)]) -> ComponentSpec {
    ComponentSpec {
        name: name.to_owned(),
        arg_types: args
            .iter()
            .map(|(n, t)| ((*n).to_owned(), t.clone()))
            .collect(),
        actions: actions
            .iter()
            .map(|(arg, event, node)| Action {
                arg: (*arg).to_owned(),
                event: (*event).to_owned(),
                node: (*node).to_owned(),
            })
            .collect(),
    }
}

fn boolean() -> ArgType {
    ArgType::new(ArgKind::Boolean)
}

fn string() -> ArgType {
    ArgType::new(ArgKind::String)
}

fn number() -> ArgType {
    ArgType::new(ArgKind::Number)
}

fn options(values: &[&str]) -> ArgType {
    let mut t = ArgType::new(ArgKind::Enum);
    t.options = Some(values.iter().map(|v| json!(v)).collect());
    t
}

fn qml(body: &str) -> String {
    format!("import QtQuick\n\n{body}")
}

fn messages(m: &Merged) -> Vec<String> {
    m.diagnostics.iter().map(ToString::to_string).collect()
}

fn has(m: &Merged, needle: &str) -> bool {
    m.diagnostics.iter().any(|d| d.to_string().contains(needle))
}

#[test]
fn ids_of_a_sample_are_renamed_to_the_base_ones() {
    let s = spec("Card", &[("wide", boolean())], &[]);
    let base = rendering(
        json!({"wide": false}),
        &qml(
            "Rectangle {\n    id: card\n    width: 10\n\n    // <span class=\"title\">\n    Text {\n        id: title\n        width: card.width\n    }\n}\n",
        ),
    );
    let wide = rendering(
        json!({"wide": true}),
        &qml(
            "Rectangle {\n    id: card2\n    width: 20\n\n    // <span class=\"title\">\n    Text {\n        id: title3\n        width: card2.width - title3.x\n    }\n}\n",
        ),
    );
    let m = merge(&s, &base, &[wide]);
    let root = &m.document.root;
    assert_eq!(root.id.as_deref(), Some("card"));
    let title = root.children().next().expect("the title");
    assert_eq!(title.id.as_deref(), Some("title"));
    // `title3.x` is the base's `title`, so only the arithmetic differs.
    assert_eq!(
        title.get("width"),
        Some(&Value::expr(
            "card.wide ? card.width - title.x : card.width"
        )),
        "{}",
        m.document.to_qml()
    );
    assert_eq!(root.get("width"), Some(&Value::expr("card.wide ? 20 : 10")));
}

#[test]
fn an_element_inserted_in_the_middle_is_visible_only_where_it_is() {
    let s = spec("Alert", &[("icon", boolean())], &[]);
    let base = rendering(
        json!({"icon": false}),
        &qml(
            "Row {\n    id: root\n\n    // <span class=\"a\">\n    Text {\n        text: \"a\"\n    }\n\n    // <span class=\"c\">\n    Text {\n        text: \"c\"\n    }\n}\n",
        ),
    );
    let with = rendering(
        json!({"icon": true}),
        &qml(
            "Row {\n    id: root\n\n    // <span class=\"a\">\n    Text {\n        text: \"a\"\n    }\n\n    // <svg class=\"icon\">\n    Image {\n        source: \"i.svg\"\n    }\n\n    // <span class=\"c\">\n    Text {\n        text: \"c\"\n    }\n}\n",
        ),
    );
    let m = merge(&s, &base, &[with]);
    let kids: Vec<&Object> = m.document.root.children().collect();
    let types: Vec<&str> = kids.iter().map(|k| k.type_name.as_str()).collect();
    assert_eq!(types, ["Text", "Image", "Text"]);
    assert_eq!(kids[1].get("visible"), Some(&Value::expr("root.icon")));
    assert_eq!(kids[0].get("visible"), None);
    assert_eq!(kids[2].get("visible"), None);
}

#[test]
fn literals_are_factored_out_of_the_same_expression() {
    let s = spec("Tag", &[("size", options(&["small", "medium"]))], &[]);
    let base = rendering(
        json!({"size": "medium"}),
        &qml("Item {\n    id: root\n    implicitWidth: Math.min(implicitHeight, 120)\n}\n"),
    );
    let small = rendering(
        json!({"size": "small"}),
        &qml("Item {\n    id: root\n    implicitWidth: Math.min(implicitHeight, 96)\n}\n"),
    );
    let m = merge(&s, &base, &[small]);
    assert_eq!(
        m.document.root.get("implicitWidth"),
        Some(&Value::expr(
            "Math.min(implicitHeight, (root.tagSize === \"small\" ? 96 : 120))"
        ))
    );
    // `size` is taken: the property is prefixed, with a note.
    assert!(has(&m, "is the property tagSize"), "{:?}", messages(&m));
}

#[test]
fn probe_text_becomes_the_arg() {
    let s = spec("Badge", &[("label", string())], &[]);
    let base = rendering(
        json!({"label": "New"}),
        &qml(
            "Rectangle {\n    id: root\n\n    // <span class=\"label\">\n    Text {\n        text: \"New!\"\n    }\n}\n",
        ),
    );
    let probe = rendering(
        json!({"label": crate::bind::probe_text("label")}),
        &qml(&format!(
            "Rectangle {{\n    id: root\n\n    // <span class=\"label\">\n    Text {{\n        text: \"{}!\"\n    }}\n}}\n",
            crate::bind::probe_text("label")
        )),
    );
    let m = merge(&s, &base, &[varied(probe, "label")]);
    let text = m.document.root.children().next().expect("text");
    assert_eq!(text.get("text"), Some(&Value::expr("root.label + \"!\"")));
    let decl = m.document.root.members.iter().find_map(|m| match m {
        Member::PropertyDecl {
            ty, name, value, ..
        } if name == "label" => Some((ty.clone(), value.clone())),
        _ => None,
    });
    assert_eq!(
        decl,
        Some(("string".to_owned(), Some(Value::String("New".to_owned()))))
    );
}

#[test]
fn numbers_fit_a_line_or_fall_back_to_a_lookup() {
    let s = spec("Meter", &[("count", number())], &[]);
    let make = |count: f64, width: f64, height: f64| {
        rendering(
            json!({ "count": count }),
            &qml(&format!(
                "Rectangle {{\n    id: root\n    width: {width}\n    height: {height}\n}}\n"
            )),
        )
    };
    let base = make(1.0, 14.0, 10.0);
    let samples = [make(2.0, 18.0, 11.0), make(5.0, 30.0, 40.0)];
    let m = merge(&s, &base, &samples);
    assert_eq!(
        m.document.root.get("width"),
        Some(&Value::expr("4 * root.count + 10"))
    );
    assert_eq!(
        m.document.root.get("height"),
        Some(&Value::expr("({ \"2\": 11, \"5\": 40 })[root.count] ?? 10"))
    );
    assert!(
        has(&m, "Meter.height is not linear in count"),
        "{:?}",
        messages(&m)
    );
}

#[test]
fn interacting_args_warn_and_ask_for_the_pair() {
    let s = spec(
        "Button",
        &[
            ("primary", boolean()),
            ("size", options(&["small", "medium"])),
        ],
        &[],
    );
    let make = |args: serde_json::Value, color: &str| {
        rendering(
            args,
            &qml(&format!(
                "Rectangle {{\n    id: root\n    color: \"{color}\"\n}}\n"
            )),
        )
    };
    let base = make(json!({"primary": false, "size": "medium"}), "#ffffff");
    let primary = make(json!({"primary": true, "size": "medium"}), "#1ea7fd");
    let small = make(json!({"primary": false, "size": "small"}), "#eeeeee");
    let m = merge(&s, &base, &[primary, small]);
    assert_eq!(
        m.document.root.get("color"),
        Some(&Value::expr(
            "root.buttonSize === \"small\" ? \"#eeeeee\" : (root.primary ? \"#1ea7fd\" : \"#ffffff\")"
        ))
    );
    assert!(
        has(&m, "Button.color depends on primary and size"),
        "{:?}",
        messages(&m)
    );
    assert_eq!(
        m.capture_requests,
        [CaptureRequest {
            component: "Button".to_owned(),
            args: ["primary".to_owned(), "size".to_owned()],
            properties: vec!["Button.color".to_owned()],
        }]
    );
}

#[test]
fn a_button_root_keeps_its_own_clicked_and_text() {
    let s = spec(
        "Button",
        &[
            ("children", string()),
            ("disabled", boolean()),
            ("onClick", ArgType::new(ArgKind::Action)),
        ],
        &[("onClick", "click", "n1")],
    );
    let make = |args: serde_json::Value, text: &str| {
        rendering(
            args,
            &format!(
                "// node: n1\n\nimport QtQuick\nimport QtQuick.Controls.Basic\n\nButton {{\n    id: root\n    text: \"{text}\"\n}}\n"
            ),
        )
    };
    let probe = crate::bind::probe_text("children");
    let base = make(json!({"children": "Go", "disabled": false}), "Go");
    let label = make(json!({"children": probe, "disabled": false}), &probe);
    let m = merge(&s, &base, &[label]);
    let text = m.document.to_qml();
    // `children` is `text`, which a Button has: the arg is the Button's own.
    assert!(text.contains("    text: \"Go\"\n"), "{text}");
    assert!(!text.contains("buttonText"), "{text}");
    assert!(!text.contains("signal"), "{text}");
    assert!(text.contains("enabled: !root.disabled"), "{text}");
    assert!(
        has(&m, "is the root Button's own text"),
        "{:?}",
        messages(&m)
    );
    assert!(
        has(&m, "is the root Button's own signal clicked"),
        "{:?}",
        messages(&m)
    );
}

#[test]
fn an_arg_the_root_does_not_have_is_declared() {
    let s = spec("Button", &[("label", string())], &[]);
    let make = |args: serde_json::Value, text: &str| {
        rendering(
            args,
            &format!(
                "import QtQuick.Controls.Basic\n\nButton {{\n    id: root\n    text: \"{text}\"\n}}\n"
            ),
        )
    };
    let probe = crate::bind::probe_text("label");
    let base = make(json!({"label": "Go"}), "Go");
    let label = make(json!({"label": probe}), &probe);
    let m = merge(&s, &base, &[label]);
    let text = m.document.to_qml();
    assert!(text.contains("property string label: \"Go\""), "{text}");
    assert!(text.contains("text: root.label"), "{text}");
}

#[test]
fn actions_are_wired_to_their_node_or_reported() {
    let s = spec(
        "Chip",
        &[
            ("onClick", ArgType::new(ArgKind::Action)),
            ("onDismiss", ArgType::new(ArgKind::Action)),
            ("onHover", ArgType::new(ArgKind::Action)),
        ],
        &[("onClick", "click", "n1"), ("onDismiss", "click", "n3")],
    );
    let base = rendering(
        json!({}),
        "// node: n1\n\nimport QtQuick\n\nRectangle {\n    id: root\n\n    // <span class=\"label\" node=\"n2\">\n    Text {\n        text: \"x\"\n    }\n\n    // <button class=\"close\" node=\"n3\">\n    MouseArea {\n        width: 8\n    }\n}\n",
    );
    let m = merge(&s, &base, &[]);
    let text = m.document.to_qml();
    assert!(text.contains("signal clicked()"), "{text}");
    assert!(text.contains("signal dismissed()"), "{text}");
    assert!(text.contains("signal hover()"), "{text}");
    // A Rectangle has no click of its own: a TapHandler gives it one.
    assert!(
        text.contains("TapHandler {\n        onTapped: root.clicked()"),
        "{text}"
    );
    assert!(text.contains("onClicked: root.dismissed()"), "{text}");
    assert!(
        has(
            &m,
            "Chip.onHover was never seen to fire; signal hover is declared but not connected"
        ),
        "{:?}",
        messages(&m)
    );
}

#[test]
fn a_child_whose_type_changes_is_loaded() {
    let s = spec("Field", &[("multiline", boolean())], &[]);
    let base = rendering(
        json!({"multiline": false}),
        &qml(
            "ColumnLayout {\n    id: root\n\n    // <input class=\"field\">\n    TextField {\n        id: input\n        Layout.fillWidth: true\n        placeholderText: \"Name\"\n    }\n}\n",
        ),
    );
    let multi = rendering(
        json!({"multiline": true}),
        &qml(
            "ColumnLayout {\n    id: root\n\n    // <textarea class=\"field\">\n    TextArea {\n        id: area\n        Layout.fillWidth: true\n        placeholderText: \"Name\"\n    }\n}\n",
        ),
    );
    let m = merge(&s, &base, &[multi]);
    let text = m.document.to_qml();
    let loader = m
        .document
        .root
        .children()
        .find(|c| c.type_name == "Loader")
        .unwrap_or_else(|| panic!("a Loader: {text}"));
    assert_eq!(loader.get("Layout.fillWidth"), Some(&Value::Bool(true)));
    assert_eq!(
        loader.get("sourceComponent"),
        Some(&Value::expr(
            "root.multiline ? textAreaComponent : textFieldComponent"
        )),
        "{text}"
    );
    // Declared in the Loader, the Components see the ids around it.
    let components: Vec<&Object> = loader
        .children()
        .filter(|c| c.type_name == "Component")
        .collect();
    assert_eq!(components.len(), 2, "{text}");
    assert!(
        !m.document
            .root
            .children()
            .any(|c| c.type_name == "Component"),
        "{text}"
    );
    assert!(
        !text.contains("Layout.fillWidth: true\n            placeholderText"),
        "{text}"
    );
    assert!(
        has(&m, "is a TextField or a TextArea depending on its args"),
        "{:?}",
        messages(&m)
    );
}

#[test]
fn a_root_whose_type_changes_is_an_item_with_a_loader() {
    let s = spec("Link", &[("href", boolean())], &[]);
    let base = rendering(
        json!({"href": false}),
        &qml("Text {\n    id: root\n    text: \"Go\"\n}\n"),
    );
    let with = rendering(
        json!({"href": true}),
        &qml("Button {\n    id: root\n    text: \"Go\"\n}\n"),
    );
    let m = merge(&s, &base, &[with]);
    let text = m.document.to_qml();
    assert_eq!(m.document.root.type_name, "Item", "{text}");
    assert!(
        text.contains("sourceComponent: root.href ? buttonComponent : textComponent"),
        "{text}"
    );
    assert!(text.contains("id: textShape"), "{text}");
    assert!(text.contains("id: buttonShape"), "{text}");
}

#[test]
fn a_known_default_fills_a_property_set_in_some_renderings_only() {
    let s = spec("Text", &[("strong", boolean())], &[]);
    let base = rendering(json!({"strong": false}), &qml("Text {\n    id: root\n}\n"));
    let strong = rendering(
        json!({"strong": true}),
        &qml("Text {\n    id: root\n    font.bold: true\n    lineHeight: 2\n}\n"),
    );
    let m = merge(&s, &base, &[strong]);
    assert_eq!(
        m.document.root.get("font.bold"),
        Some(&Value::expr("root.strong"))
    );
    // Qt knows `lineHeight`'s default where the merge does not: a `Binding`
    // sets it while it is set, and gives Qt's back otherwise.
    let text = m.document.to_qml();
    assert_eq!(m.document.root.get("lineHeight"), None, "{text}");
    assert_eq!(
        bindings(&m.document.root),
        vec![("root".to_owned(), "lineHeight".to_owned(), "2".to_owned())],
        "{text}"
    );
    let binding = m
        .document
        .root
        .children()
        .find(|c| c.type_name == "Binding");
    assert_eq!(
        binding.and_then(|b| b.get("when")),
        Some(&Value::expr("root.strong")),
        "{text}"
    );
    assert!(
        !has(&m, "is set in some renderings only"),
        "{:?}",
        messages(&m)
    );
}

#[test]
fn a_plain_item_has_no_implicit_size_where_it_sets_none() {
    // An `Item` computes no implicit size of its own: where a rendering sets
    // none, it is 0, not the other renderings' (a spinner's width taken by
    // the blank cell before a button's label).
    let s = spec("Button", &[("loading", boolean())], &[]);
    let page = |extra: &str| {
        qml(&format!(
            "Item {{\n    id: root\n\n    Item {{\n        id: cell\n{extra}    }}\n}}\n"
        ))
    };
    let base = rendering(json!({"loading": false}), &page(""));
    let loading = rendering(
        json!({"loading": true}),
        &page(
            "        implicitWidth: 40\n        Layout.minimumWidth: 40\n        Layout.preferredWidth: 40\n        Layout.maximumWidth: 40\n",
        ),
    );
    let m = merge(&s, &base, &[loading]);
    let text = m.document.to_qml();
    let cell = find_id(&m.document.root, "cell").unwrap_or_else(|| panic!("{text}"));
    assert_eq!(
        cell.get("implicitWidth"),
        Some(&Value::expr("root.loading ? 40 : 0")),
        "{text}"
    );
    assert_eq!(
        cell.get("Layout.minimumWidth"),
        Some(&Value::expr("root.loading ? 40 : 0")),
        "{text}"
    );
    assert_eq!(
        cell.get("Layout.preferredWidth"),
        Some(&Value::expr("root.loading ? 40 : -1")),
        "{text}"
    );
    assert_eq!(
        cell.get("Layout.maximumWidth"),
        Some(&Value::expr("root.loading ? 40 : Number.POSITIVE_INFINITY")),
        "{text}"
    );
    assert!(
        !has(&m, "is set in some renderings only"),
        "{:?}",
        messages(&m)
    );
}

#[test]
fn a_binding_reads_the_target_s_own_properties_through_its_id() {
    // Inside a `Binding`, a bare name is the Binding's or the component
    // root's, not the target's: `topPadding` must become `label.topPadding`.
    // An object with no id is given one to be the target.
    let s = spec("Field", &[("dense", boolean())], &[]);
    let page = |extra: &str| {
        qml(&format!(
            "Item {{\n    id: root\n\n    // <span class=\"label\">\n    Text {{\n        text: \"x\"\n{extra}    }}\n}}\n"
        ))
    };
    let base = rendering(json!({"dense": false}), &page(""));
    let dense = rendering(
        json!({"dense": true}),
        &page("        implicitWidth: contentWidth + topPadding + Math.max(root.width, 2)\n"),
    );
    let m = merge(&s, &base, &[dense]);
    let text = m.document.to_qml();
    let label = m
        .document
        .root
        .children()
        .find(|c| c.type_name == "Text")
        .unwrap_or_else(|| panic!("{text}"));
    let id = label.id.clone().unwrap_or_else(|| panic!("an id: {text}"));
    assert_eq!(label.get("implicitWidth"), None, "{text}");
    assert_eq!(
        bindings(label),
        vec![(
            id.clone(),
            "implicitWidth".to_owned(),
            format!("{id}.contentWidth + {id}.topPadding + Math.max(root.width, 2)")
        )],
        "{text}"
    );
}

#[test]
fn an_anchor_margin_set_in_some_renderings_only_falls_back_to_the_margins() {
    // Qt's `anchors.topMargin` is `anchors.margins` until it is set.
    let s = spec("Label", &[("wrap", boolean())], &[]);
    let page = |margins: &str| {
        qml(&format!(
            "Item {{\n    id: root\n\n    // <span class=\"inner\">\n    Item {{\n        id: inner\n        anchors.fill: parent\n{margins}    }}\n}}\n"
        ))
    };
    let base = rendering(json!({"wrap": false}), &page(""));
    let wrap = rendering(
        json!({"wrap": true}),
        &page("        anchors.topMargin: 4\n        anchors.verticalCenterOffset: 2\n"),
    );
    let m = merge(&s, &base, &[wrap]);
    let text = m.document.to_qml();
    let inner = find_id(&m.document.root, "inner").unwrap_or_else(|| panic!("{text}"));
    assert_eq!(
        inner.get("anchors.topMargin"),
        Some(&Value::expr("root.wrap ? 4 : anchors.margins")),
        "{text}"
    );
    assert_eq!(
        inner.get("anchors.verticalCenterOffset"),
        Some(&Value::expr("root.wrap ? 2 : 0")),
        "{text}"
    );
    assert!(
        !has(&m, "is set in some renderings only"),
        "{:?}",
        messages(&m)
    );
}

#[test]
fn unsampled_and_unsupported_args_are_reported() {
    let s = spec(
        "Box",
        &[
            ("flat", boolean()),
            ("style", ArgType::new(ArgKind::Unsupported)),
        ],
        &[],
    );
    let base = rendering(json!({"flat": false}), &qml("Item {\n    id: root\n}\n"));
    let m = merge(&s, &base, &[]);
    let text = m.document.to_qml();
    assert!(text.contains("property bool flat: false"), "{text}");
    assert!(!text.contains("style"), "{text}");
    assert!(has(&m, "Box.flat was not sampled"), "{:?}", messages(&m));
    assert!(has(&m, "Box.style is of a kind"), "{:?}", messages(&m));
}

#[test]
fn a_combination_of_more_than_two_args_is_left_out_with_a_note() {
    let s = spec(
        "Box",
        &[("a", boolean()), ("b", boolean()), ("c", boolean())],
        &[],
    );
    let base = rendering(
        json!({"a": false, "b": false, "c": false}),
        &qml("Item {\n    id: root\n}\n"),
    );
    let all = rendering(
        json!({"a": true, "b": true, "c": true}),
        &qml("Item {\n    id: root\n    x: 1\n}\n"),
    );
    let m = merge(&s, &base, &[all]);
    assert!(has(&m, "combines a, b and c"), "{:?}", messages(&m));
    assert_eq!(m.document.root.get("x"), None);
}

#[test]
fn a_pair_sample_alone_binds_both_args() {
    let s = spec("Box", &[("a", boolean()), ("b", boolean())], &[]);
    let base = rendering(
        json!({"a": false, "b": false}),
        &qml("Item {\n    id: root\n}\n"),
    );
    let both = rendering(
        json!({"a": true, "b": true}),
        &qml("Item {\n    id: root\n    x: 1\n}\n"),
    );
    let m = merge(&s, &base, &[both]);
    assert_eq!(
        m.document.root.get("x"),
        Some(&Value::expr("(root.a && root.b) ? 1 : 0"))
    );
    assert!(!has(&m, "combines"), "{:?}", messages(&m));
}

#[test]
fn a_sampled_pair_decides_where_both_args_are_set() {
    let s = spec(
        "Button",
        &[
            ("primary", boolean()),
            ("size", options(&["small", "medium"])),
        ],
        &[],
    );
    let make = |args: serde_json::Value, color: &str| {
        rendering(
            args,
            &qml(&format!(
                "Rectangle {{\n    id: root\n    color: \"{color}\"\n}}\n"
            )),
        )
    };
    let base = make(json!({"primary": false, "size": "medium"}), "#ffffff");
    let primary = make(json!({"primary": true, "size": "medium"}), "#1ea7fd");
    let small = make(json!({"primary": false, "size": "small"}), "#eeeeee");
    // The pair samples, the combinations at a base included, as the
    // capture's --pairs writes them.
    let both = make(json!({"primary": true, "size": "small"}), "#0b5394");
    let again = make(json!({"primary": true, "size": "medium"}), "#1ea7fd");
    let m = merge(&s, &base, &[primary, small, both, again]);
    assert_eq!(
        m.document.root.get("color"),
        Some(&Value::expr(
            "(root.primary && root.buttonSize === \"small\") ? \"#0b5394\" : \
             (root.buttonSize === \"small\" ? \"#eeeeee\" : (root.primary ? \"#1ea7fd\" : \"#ffffff\"))"
        ))
    );
    assert!(
        !has(&m, "combination was not sampled"),
        "{:?}",
        messages(&m)
    );
    assert!(m.capture_requests.is_empty(), "{:?}", m.capture_requests);
}

#[test]
fn a_rendering_with_the_args_of_an_earlier_one_is_merged_once() {
    // Primer's pair samples repeat `count=1` with the other arg at its
    // base; aligned again, its counter can land in the slot another
    // rendering made, and both slots then show it.
    let s = spec("Button", &[("count", number()), ("wrap", boolean())], &[]);
    let make = |args: serde_json::Value, children: &str| {
        rendering(args, &qml(&format!("Row {{\n    id: root\n{children}}}\n")))
    };
    let label = "\n    // <span class=\"label\">\n    Text {\n        text: \"Button\"\n    }\n";
    let counter = "\n    // <span class=\"counter\">\n    Rectangle {\n        width: 20\n    }\n";
    let base = make(json!({"count": 0, "wrap": false}), label);
    let count = make(
        json!({"count": 1, "wrap": false}),
        &format!("{label}{counter}"),
    );
    let wrapped = make(
        json!({"count": 1, "wrap": true}),
        &format!("{counter}{label}"),
    );
    let once = merge(&s, &base, &[count.clone(), wrapped.clone()]);
    let twice = merge(&s, &base, &[count.clone(), wrapped, count]);
    assert_eq!(twice.document.to_qml(), once.document.to_qml());
    assert!(
        has(&twice, "Button sample 3 has the args of sample 1; left out"),
        "{:?}",
        messages(&twice)
    );
}

#[test]
fn an_enum_the_args_story_leaves_unset_is_null_not_its_first_option() {
    // Carbon's `renderIcon` (options Add, None; no default): Default's args
    // leave it out, so the story renders without an icon, and the sample
    // that sets the first option draws one.
    let s = spec("Button", &[("renderIcon", options(&["Add", "None"]))], &[]);
    let label = "\n    // <span class=\"label\">\n    Text {\n        text: \"Button\"\n    }\n";
    let icon = "\n    // <svg class=\"icon\">\n    Rectangle {\n        width: 16\n    }\n";
    let base = rendering(
        json!({}),
        &qml(&format!("Row {{\n    id: root\n{label}}}\n")),
    );
    let add = varied(
        rendering(
            json!({"renderIcon": "Add"}),
            &qml(&format!("Row {{\n    id: root\n{label}{icon}}}\n")),
        ),
        "renderIcon",
    );
    let merged = merge(&s, &base, &[add]);
    let text = merged.document.to_qml();
    assert!(
        !messages(&merged).iter().any(|m| m.contains("left out")),
        "{:?}",
        messages(&merged)
    );
    assert!(text.contains("2 renderings merged"), "{text}");
    assert!(text.contains("property var renderIcon: null"), "{text}");
    assert!(
        text.contains("visible: root.renderIcon === \"Add\""),
        "{text}"
    );
}

#[test]
fn the_merged_component_says_which_property_and_signal_each_arg_is() {
    let s = spec(
        "Button",
        &[
            ("children", string()),
            ("width", number()),
            ("size", options(&["small", "large"])),
            ("disabled", boolean()),
            ("style", ArgType::new(ArgKind::Unsupported)),
            ("onClick", ArgType::new(ArgKind::Action)),
            ("onFocus", ArgType::new(ArgKind::Action)),
        ],
        &[("onClick", "click", "n1")],
    );
    let make = |args: serde_json::Value, text: &str| {
        rendering(
            args,
            &format!(
                "// node: n1\n\nimport QtQuick\nimport QtQuick.Controls.Basic\n\nButton {{\n    id: root\n    text: \"{text}\"\n}}\n"
            ),
        )
    };
    let probe = crate::bind::probe_text("children");
    let base = make(json!({"children": "Go", "size": "small"}), "Go");
    let label = make(json!({"children": probe, "size": "small"}), &probe);
    let m = merge(&s, &base, &[label]);
    let props: Vec<(&str, &str, &str)> = m
        .properties
        .iter()
        .map(|p| (p.arg.as_str(), p.property.as_str(), p.ty.as_str()))
        .collect();
    // `children` is the Button's own `text`; `width` and `size` are taken
    // on a Button, so they are prefixed, as the document declares them.
    assert_eq!(
        props,
        [
            ("children", "text", "string"),
            ("width", "buttonWidth", "real"),
            ("size", "buttonSize", "string"),
            ("disabled", "disabled", "bool"),
        ],
        "{}",
        m.document.to_qml()
    );
    let signals: Vec<(&str, &str)> = m
        .signals
        .iter()
        .map(|s| (s.arg.as_str(), s.signal.as_str()))
        .collect();
    assert_eq!(signals, [("onClick", "clicked"), ("onFocus", "focused")]);
    let text = m.document.to_qml();
    for p in &m.properties[1..] {
        assert!(
            text.contains(&format!("property {} {}:", p.ty, p.property)),
            "{text}"
        );
    }
    assert!(text.contains("signal focused()"), "{text}");
}

#[test]
fn an_arg_whose_story_value_is_null_is_a_var() {
    // Primer's Button: `leadingVisual` picks among icon names and is `null`
    // in the args story. `property string leadingVisual: null` does not load.
    let s = spec(
        "Button",
        &[
            ("leadingVisual", options(&["SearchIcon", "XIcon"])),
            ("count", number()),
        ],
        &[],
    );
    let base = rendering(
        json!({"leadingVisual": null, "count": null}),
        &qml("Item {\n    id: root\n}\n"),
    );
    let m = merge(&s, &base, &[]);
    let text = m.document.to_qml();
    assert!(text.contains("property var leadingVisual: null"), "{text}");
    assert!(text.contains("property var count: null"), "{text}");
    let types: Vec<(&str, &str)> = m
        .properties
        .iter()
        .map(|p| (p.property.as_str(), p.ty.as_str()))
        .collect();
    assert_eq!(types, [("leadingVisual", "var"), ("count", "var")]);
}

#[test]
fn a_handler_present_in_some_renderings_only_is_enabled_by_the_arg() {
    // Primer's Button: an inactive button has no PointHandler. A pointer
    // handler is no Item and has no `visible`; Qt refuses to load
    // `PointHandler { visible: … }`.
    let s = spec("Button", &[("inactive", boolean())], &[]);
    let base = rendering(
        json!({"inactive": false}),
        &qml("Rectangle {\n    id: root\n\n    PointHandler {\n        id: press\n    }\n}\n"),
    );
    let inactive = rendering(
        json!({"inactive": true}),
        &qml("Rectangle {\n    id: root\n}\n"),
    );
    let m = merge(&s, &base, &[varied(inactive, "inactive")]);
    let kids: Vec<&Object> = m.document.root.children().collect();
    assert_eq!(kids.len(), 1, "{}", m.document.to_qml());
    assert_eq!(kids[0].get("visible"), None, "{}", m.document.to_qml());
    assert_eq!(
        kids[0].get("enabled"),
        Some(&Value::expr("!root.inactive")),
        "{}",
        m.document.to_qml()
    );
}

/// Every object with `type_name` in the tree, values included.
fn find_all<'o>(obj: &'o Object, type_name: &str, out: &mut Vec<&'o Object>) {
    if obj.type_name == type_name {
        out.push(obj);
    }
    for m in &obj.members {
        match m {
            Member::Child(c) => find_all(c, type_name, out),
            Member::Property {
                value: Value::Object(o),
                ..
            } => find_all(o, type_name, out),
            _ => {}
        }
    }
}

fn find_id<'o>(obj: &'o Object, id: &str) -> Option<&'o Object> {
    if obj.id.as_deref() == Some(id) {
        return Some(obj);
    }
    obj.members.iter().find_map(|m| match m {
        Member::Child(c) => find_id(c, id),
        Member::Property {
            value: Value::Object(o),
            ..
        } => find_id(o, id),
        _ => None,
    })
}

fn decl_type<'o>(obj: &'o Object, name: &str) -> Option<&'o str> {
    obj.members.iter().find_map(|m| match m {
        Member::PropertyDecl { ty, name: n, .. } if n == name => Some(ty.as_str()),
        _ => None,
    })
}

/// The `Binding` objects of `obj` itself, as (target, property, value).
fn bindings(obj: &Object) -> Vec<(String, String, String)> {
    obj.children()
        .filter(|c| c.type_name == "Binding")
        .map(|b| {
            let text = |n: &str| match b.get(n) {
                Some(Value::Expr(e)) => e.clone(),
                Some(Value::String(s)) => s.clone(),
                Some(v @ (Value::Number(_) | Value::Bool(_))) => value_js(v),
                other => format!("{other:?}"),
            };
            (text("target"), text("property"), text("value"))
        })
        .collect()
}

#[test]
fn a_loader_takes_the_size_its_shapes_took_from_their_parent() {
    // A `contentItem` the converter sized from its parent: the Loader is what
    // sits in that parent now, and the shape it loads fills the Loader.
    let s = spec("Chip", &[("outlined", boolean())], &[]);
    let base = rendering(
        json!({"outlined": false}),
        &qml(
            "Button {\n    id: control\n    contentItem: Item {\n        implicitWidth: Math.ceil(face.implicitWidth)\n\n        // <span node=\"n3\">\n        Rectangle {\n            id: face\n            width: parent.width\n            height: parent.height\n            implicitWidth: 80\n            color: control.hovered ? \"#cccccc\" : \"#bbbbbb\"\n        }\n    }\n}\n",
        ),
    );
    let outlined = rendering(
        json!({"outlined": true}),
        &qml(
            "Button {\n    id: control\n    contentItem: Item {\n        implicitWidth: Math.ceil(face.implicitWidth)\n\n        // <span node=\"n3\">\n        RowLayout {\n            id: face\n            width: parent.width\n            height: parent.height\n            spacing: 2\n        }\n    }\n}\n",
        ),
    );
    let m = merge(&s, &base, &[outlined]);
    let text = m.document.to_qml();
    let loader = find_id(&m.document.root, "face").unwrap_or_else(|| panic!("{text}"));
    assert_eq!(loader.type_name, "Loader", "{text}");
    assert_eq!(
        loader.get("width"),
        Some(&Value::expr("parent.width")),
        "{text}"
    );
    assert_eq!(
        loader.get("height"),
        Some(&Value::expr("parent.height")),
        "{text}"
    );
    for id in ["faceRectangle", "faceRowLayout"] {
        let shape = find_id(&m.document.root, id).unwrap_or_else(|| panic!("{id}: {text}"));
        assert_eq!(shape.get("width"), None, "{text}");
        assert_eq!(shape.get("height"), None, "{text}");
    }
    // The shapes read `control`, which only a Component declared inside the
    // Button can see.
    let components: Vec<&Object> = loader
        .children()
        .filter(|c| c.type_name == "Component")
        .collect();
    assert_eq!(components.len(), 2, "{text}");
}

#[test]
fn where_shapes_sit_differently_the_loader_asks_which_one_it_loaded() {
    let s = spec("Chip", &[("outlined", boolean())], &[]);
    let base = rendering(
        json!({"outlined": false}),
        &qml(
            "ColumnLayout {\n    id: root\n\n    // <p node=\"n5\">\n    Text {\n        text: \"Chip\"\n        Layout.fillWidth: true\n    }\n\n    // <ul node=\"n6\">\n    Flow {\n        Layout.fillWidth: true\n\n        // <li node=\"n7\">\n        Rectangle {\n            width: 30\n            height: 12\n        }\n    }\n}\n",
        ),
    );
    let outlined = rendering(
        json!({"outlined": true}),
        &qml(
            "ColumnLayout {\n    id: root\n\n    // <p node=\"n5\">\n    Rectangle {\n        Layout.fillWidth: true\n        Layout.preferredHeight: 6\n    }\n\n    // <ul node=\"n6\">\n    Flow {\n        Layout.fillWidth: true\n\n        // <li node=\"n7\">\n        Text {\n            text: \"tag\"\n        }\n    }\n}\n",
        ),
    );
    let m = merge(&s, &base, &[outlined]);
    let text = m.document.to_qml();
    let mut loaders = Vec::new();
    find_all(&m.document.root, "Loader", &mut loaders);
    assert_eq!(loaders.len(), 2, "{text}");
    let (note, tag) = (loaders[0], loaders[1]);
    // The same in both shapes, so as it is; set in one only, so the other's
    // default where that one is not loaded.
    assert_eq!(
        note.get("Layout.fillWidth"),
        Some(&Value::Bool(true)),
        "{text}"
    );
    assert_eq!(
        note.get("Layout.preferredHeight"),
        Some(&Value::expr(
            "sourceComponent === rectangleComponent ? 6 : -1"
        )),
        "{text}"
    );
    // In a Flow, which does not size its children, a shape without a size
    // has the Loader take its implicit one.
    assert_eq!(
        tag.get("width"),
        Some(&Value::expr(
            "sourceComponent === rectangleComponent2 ? 30 : implicitWidth"
        )),
        "{text}"
    );
    assert_eq!(
        tag.get("height"),
        Some(&Value::expr(
            "sourceComponent === rectangleComponent2 ? 12 : implicitHeight"
        )),
        "{text}"
    );
    let mut shapes = Vec::new();
    find_all(&m.document.root, "Component", &mut shapes);
    for c in shapes {
        let shape = c.children().next().unwrap_or_else(|| panic!("{text}"));
        for name in [
            "width",
            "height",
            "Layout.fillWidth",
            "Layout.preferredHeight",
        ] {
            assert_eq!(shape.get(name), None, "{name}: {text}");
        }
    }
}

#[test]
fn an_id_inside_a_shape_is_read_through_its_loader() {
    // The base positions a text from a mark inside the slot; an id inside a
    // Component cannot be seen from outside it, so the Loader passes it on.
    let s = spec("Chip", &[("outlined", boolean())], &[]);
    let base = rendering(
        json!({"outlined": false}),
        &qml(
            "ColumnLayout {\n    id: root\n\n    // <span node=\"n3\">\n    Rectangle {\n        id: face\n\n        // <i node=\"n4\">\n        Item {\n            id: mark\n            x: 4\n        }\n    }\n\n    // <p node=\"n8\">\n    Text {\n        text: \"at \" + mark.x\n        visible: mark.visible\n        property Item target: mark\n    }\n}\n",
        ),
    );
    let outlined = rendering(
        json!({"outlined": true}),
        &qml(
            "ColumnLayout {\n    id: root\n\n    // <span node=\"n3\">\n    RowLayout {\n        id: face\n    }\n}\n",
        ),
    );
    let m = merge(&s, &base, &[outlined]);
    let text = m.document.to_qml();
    let loader = find_id(&m.document.root, "face").unwrap_or_else(|| panic!("{text}"));
    assert_eq!(decl_type(loader, "mark"), Some("Item"), "{text}");
    let shape = find_id(&m.document.root, "faceRectangle").unwrap_or_else(|| panic!("{text}"));
    assert_eq!(
        bindings(shape),
        vec![("face".to_owned(), "mark".to_owned(), "mark".to_owned())],
        "{text}"
    );
    let label = m
        .document
        .root
        .children()
        .find(|c| c.type_name == "Text")
        .unwrap_or_else(|| panic!("{text}"));
    // Before the Loader has loaded, or with the other shape, there is no
    // mark: reads of its members are optional, and give the member's
    // default rather than `undefined`, which a typed property refuses.
    assert_eq!(
        label.get("text"),
        Some(&Value::expr("\"at \" + (face.mark?.x ?? 0)")),
        "{text}"
    );
    assert!(
        matches!(label.get("visible"), Some(Value::Expr(e)) if e.contains("(face.mark?.visible ?? true)")),
        "{text}"
    );
    assert!(text.contains("property Item target: face.mark\n"), "{text}");
}

#[test]
fn an_id_two_loaders_deep_is_passed_up_through_both() {
    let s = spec("Chip", &[("outer", boolean()), ("inner", boolean())], &[]);
    let page = |outer: &str, inner: &str, label: &str| {
        qml(&format!(
            "ColumnLayout {{\n    id: root\n\n    // <div node=\"n2\">\n    {outer} {{\n        id: box\n\n        // <span node=\"n3\">\n        {inner} {{\n            id: face\n\n            // <i node=\"n4\">\n            Item {{\n                id: deep\n            }}\n        }}\n    }}\n{label}}}\n"
        ))
    };
    let label = "\n    // <p node=\"n8\">\n    Text {\n        text: \"at \" + deep.x\n    }\n";
    let base = rendering(
        json!({"outer": false, "inner": false}),
        &page("Rectangle", "Rectangle", label),
    );
    let outer = rendering(
        json!({"outer": true, "inner": false}),
        &page("RowLayout", "Rectangle", ""),
    );
    let inner = rendering(
        json!({"outer": false, "inner": true}),
        &page("Rectangle", "RowLayout", ""),
    );
    let m = merge(&s, &base, &[outer, inner]);
    let text = m.document.to_qml();
    assert!(
        text.contains("text: \"at \" + (box.deep?.x ?? 0)"),
        "{text}"
    );
    let outer_loader = find_id(&m.document.root, "box").unwrap_or_else(|| panic!("{text}"));
    let inner_loader = find_id(&m.document.root, "face").unwrap_or_else(|| panic!("{text}"));
    assert_eq!(outer_loader.type_name, "Loader", "{text}");
    assert_eq!(inner_loader.type_name, "Loader", "{text}");
    assert_eq!(decl_type(outer_loader, "deep"), Some("Item"), "{text}");
    assert_eq!(decl_type(inner_loader, "deep"), Some("Item"), "{text}");
    let outer_shape = find_id(&m.document.root, "boxRectangle").unwrap_or_else(|| panic!("{text}"));
    assert_eq!(
        bindings(outer_shape),
        vec![("box".to_owned(), "deep".to_owned(), "face.deep".to_owned())],
        "{text}"
    );
    let inner_shape =
        find_id(&m.document.root, "faceRectangle").unwrap_or_else(|| panic!("{text}"));
    assert_eq!(
        bindings(inner_shape),
        vec![("face".to_owned(), "deep".to_owned(), "deep".to_owned())],
        "{text}"
    );
}

/// Two copies of one subtree, from different renderings, each with an id in
/// a `transform:` list: the second copy's id is renamed, its references with
/// it, as a child's would be.
#[test]
fn an_id_inside_a_list_value_is_made_unique() {
    let s = spec("Box", &[("busy", boolean())], &[]);
    let spinner = |tag: &str, node: &str, id: &str| {
        format!(
            "\n    // <{tag} class=\"spin-{id}\" node=\"{node}\">\n    Rectangle {{\n        id: {id}\n        \
             transform: [\n            Rotation {{\n                id: turn\n                angle: 0\n            \
             }}\n        ]\n        rotation: turn.angle\n    }}\n"
        )
    };
    let base = rendering(
        json!({"busy": false}),
        &qml(&format!(
            "Item {{\n    id: root\n{}}}\n",
            spinner("span", "n2", "a")
        )),
    );
    let busy = rendering(
        json!({"busy": true}),
        &qml(&format!(
            "Item {{\n    id: root\n{}}}\n",
            spinner("em", "n3", "b")
        )),
    );
    let m = merge(&s, &base, &[busy]);
    let text = m.document.to_qml();
    assert_eq!(text.matches("id: turn\n").count(), 1, "{text}");
    assert_eq!(text.matches("id: turn2\n").count(), 1, "{text}");
    let b = find_id(&m.document.root, "b").expect("the second copy");
    assert_eq!(
        b.get("rotation"),
        Some(&Value::expr("turn2.angle")),
        "{text}"
    );
    let a = find_id(&m.document.root, "a").expect("the first copy");
    assert_eq!(
        a.get("rotation"),
        Some(&Value::expr("turn.angle")),
        "{text}"
    );
}
