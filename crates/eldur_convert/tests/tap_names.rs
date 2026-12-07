//! What reacts to a tap is something an assistive technology meets: the
//! item a `TapHandler` is in says what it is called, as Chromium names the
//! element (WAI-ARIA AccName 1.2, the names below are Chromium's,
//! `Accessible.getPartialAXTree`), or is out of the accessibility tree where
//! Chromium leaves it nameless. Ljós's `a11y-unnamed-interactive` lint
//! checks the same of a `TapHandler`'s item.

use eldur_convert::{
    Input, NoResources, Options, Output, RootKind, convert_component, convert_str,
};

const PAGE: &str = r#"<!doctype html><html><head><style>
.i:focus { background: #def }
label { display: block }
</style></head><body>
<div class=i id=plain tabindex=0>Save</div>
<div class=i id=labelled tabindex=0 aria-label="Close dialog"><span aria-hidden=true>x</span></div>
<div class=i id=titled tabindex=-1 title="Menu"><span aria-hidden=true>=</span></div>
<div class=i id=tabbed role=tab tabindex=0>First</div>
<div class=i id=fallback role="bogus button" tabindex=0 title="Go"><span aria-hidden=true>&gt;</span></div>
<div class=i id=quiet tabindex=0 aria-hidden=true>Hidden</div>
<label id=lbl for=field>Full name</label><input id=field>
<label id=agree>Agree <input type=checkbox></label>
<div id=clicky>Clicky</div>
<div id=named-click aria-label="Open">+</div>
<script>
document.getElementById('clicky').addEventListener('click', function () {});
document.getElementById('named-click').addEventListener('click', function () {});
</script>
</body></html>"#;

/// Every `TapHandler` that reacts to taps is in an item with
/// `Accessible.name` or `Accessible.ignored: true`, or in a `Text` (whose
/// text names it) or a control (which names itself).
fn assert_described(file: &str, qml: &str) {
    for frame in frames(qml) {
        if frame.ty != "TapHandler" || !frame.lines.iter().any(|l| l.starts_with("onTapped")) {
            continue;
        }
        let parent = &frame.parent;
        let named = parent.lines.iter().any(|l| {
            l.starts_with("Accessible.name:") || l.starts_with("Accessible.ignored: true")
        });
        let exempt = matches!(
            parent.ty.as_str(),
            "Text" | "Button" | "CheckBox" | "RadioButton" | "Switch"
        );
        assert!(
            named || exempt,
            "{file}:{}: a TapHandler in `{}` with no Accessible.name\n{qml}",
            frame.line,
            parent.ty
        );
    }
}

#[test]
fn tapped_items_are_named_as_chromium_names_them() {
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(PAGE, &options);
    for f in &out.files {
        if f.path.extension().is_some_and(|e| e == "qml") {
            assert_described(
                &f.path.display().to_string(),
                &String::from_utf8_lossy(&f.contents),
            );
        }
    }
    let qml = out.main_qml().unwrap_or_default();
    let of = |id: &str| member_lines(qml, id);
    assert!(has(&of("plain"), "Accessible.ignored: true"), "{qml}");
    assert!(
        has(&of("labelled"), "Accessible.name: \"Close dialog\""),
        "{qml}"
    );
    assert!(has(&of("titled"), "Accessible.name: \"Menu\""), "{qml}");
    // `tabindex="-1"`: no tab stop, as in Chromium, with the one handler
    // that takes the focus on a tap.
    assert!(!has(&of("titled"), "activeFocusOnTab: true"), "{qml}");
    let titled = frames(qml)
        .into_iter()
        .position(|f| f.lines.iter().any(|l| l == "id: titled"))
        .expect("titled");
    let handlers = frames(qml)
        .iter()
        .filter(|f| f.ty == "TapHandler" && f.parent_index == Some(titled))
        .count();
    assert_eq!(handlers, 1, "{qml}");
    assert!(has(&of("tabbed"), "Accessible.name: \"First\""), "{qml}");
    assert!(
        has(&of("tabbed"), "Accessible.role: Accessible.PageTab"),
        "{qml}"
    );
    assert!(has(&of("fallback"), "Accessible.name: \"Go\""), "{qml}");
    assert!(
        has(&of("fallback"), "Accessible.role: Accessible.Button"),
        "{qml}"
    );
    assert!(has(&of("quiet"), "Accessible.ignored: true"), "{qml}");
    // A label that is only text is read as text; one around its control
    // is out of the tree, its text and control in it.
    assert!(!has(&of("lbl"), "Accessible.ignored: true"), "{qml}");
    assert!(has(&of("agree"), "Accessible.ignored: true"), "{qml}");
    assert!(has(&of("clicky"), "Accessible.ignored: true"), "{qml}");
    assert!(has(&of("namedClick"), "Accessible.name: \"Open\""), "{qml}");
    nameless_reported(&out, &["plain", "clicky"]);
}

/// The page's own defect, at its line: Chromium has no name for these
/// either.
fn nameless_reported(out: &Output, ids: &[&str]) {
    let said: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("has no accessible name"))
        .collect();
    for id in ids {
        assert!(
            said.iter()
                .any(|d| d.message.contains(&format!("id=\"{id}\"")) && d.line.is_some()),
            "{id}: {:?}",
            out.diagnostics
        );
    }
    assert_eq!(said.len(), ids.len(), "{:?}", out.diagnostics);
}

/// A tap on nothing takes the focus away; that is no control, so its
/// handler is in an item out of the accessibility tree.
#[test]
fn a_tap_on_nothing_is_out_of_the_accessibility_tree() {
    let html = r#"<!doctype html><html><head><style>
.i:focus { background: #def }
.w { padding: 8px }
</style></head><body><div class=w data-eldur-root><div class=i tabindex=0 aria-label="Pick">x</div></div></body></html>"#;
    let out = convert_component(
        &Input {
            html: html.to_owned(),
            url: "tap.html".to_owned(),
        },
        &Options::default(),
        &mut NoResources,
    );
    let qml = out.document.to_qml();
    assert_described("component", &qml);

    let window = convert_str(html, &Options::default());
    for f in &window.files {
        if f.path.extension().is_some_and(|e| e == "qml") {
            assert_described(
                &f.path.display().to_string(),
                &String::from_utf8_lossy(&f.contents),
            );
        }
    }
}

fn has(lines: &[String], want: &str) -> bool {
    lines.iter().any(|l| l == want)
}

/// The member lines of the object with `id: <id>`.
fn member_lines(qml: &str, id: &str) -> Vec<String> {
    let want = format!("id: {id}");
    frames(qml)
        .into_iter()
        .find(|f| f.lines.contains(&want))
        .map(|f| f.lines)
        .unwrap_or_default()
}

struct Frame {
    ty: String,
    line: usize,
    indent: usize,
    /// Its own member lines, trimmed, without its children's.
    lines: Vec<String>,
    parent: Option<usize>,
}

/// The parent's type and member lines.
struct Parent {
    ty: String,
    lines: Vec<String>,
}

/// The objects of a QML file as generated: an object opens with a line
/// `Type {` and closes with a line `}` at its indent; members are indented
/// four more.
fn frames(qml: &str) -> Vec<Framed> {
    let mut all: Vec<Frame> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    for (n, raw) in qml.lines().enumerate() {
        let indent = raw.len() - raw.trim_start().len();
        let line = raw.trim();
        let head = line.strip_suffix(" {").unwrap_or_default();
        if head.starts_with(|c: char| c.is_ascii_uppercase()) && !head.contains([' ', ':', '(']) {
            all.push(Frame {
                ty: head.to_owned(),
                line: n + 1,
                indent,
                lines: Vec::new(),
                parent: open.last().copied(),
            });
            open.push(all.len() - 1);
        } else if line == "}" && open.last().is_some_and(|&o| all[o].indent == indent) {
            open.pop();
        } else if let Some(&top) = open.last()
            && indent == all[top].indent + 4
        {
            all[top].lines.push(line.to_owned());
        }
    }
    all.iter()
        .map(|f| Framed {
            ty: f.ty.clone(),
            line: f.line,
            lines: f.lines.clone(),
            parent_index: f.parent,
            parent: f.parent.map_or(
                Parent {
                    ty: String::new(),
                    lines: Vec::new(),
                },
                |p| Parent {
                    ty: all[p].ty.clone(),
                    lines: all[p].lines.clone(),
                },
            ),
        })
        .collect()
}

/// An object with its parent's members.
struct Framed {
    ty: String,
    line: usize,
    lines: Vec<String>,
    parent_index: Option<usize>,
    parent: Parent,
}

/// A page whose taps reach their element along the DOM path (one of its
/// listeners is on an inline element, so the runtime finds what was tapped by
/// walking up from it) names every tapped element as one with a handler of
/// its own is named: the path is how a tap is routed, not whether the element
/// is in the accessibility tree. What a `tabindex` made focusable is the
/// runtime's to focus on such a page, hearing the press and reading the
/// `tabindex` off the item, so Qt is left neither a tab stop nor a handler
/// for it.
#[test]
fn a_tap_that_reaches_its_element_by_path_still_says_what_it_is() {
    let html = r#"<!doctype html><html><head><style>
.i:focus { background: #def }
</style></head><body>
<div id=plainblock>Tap me</div>
<div id=namedblock aria-label="Open">+</div>
<div class=i id=held tabindex=-1 title="Menu">=</div>
<button type=button id=btn>Add</button>
<p>Text <span id=sp>inline</span></p>
<script>
function f() {}
document.getElementById('plainblock').addEventListener('click', f);
document.getElementById('namedblock').addEventListener('click', f);
document.getElementById('btn').addEventListener('click', f);
document.getElementById('sp').addEventListener('click', f);
</script>
</body></html>"#;
    let out = convert_str(html, &Options::default());
    let qml = out.main_qml().unwrap_or_default();
    for f in &out.files {
        if f.path.extension().is_some_and(|e| e == "qml") {
            assert_described(
                &f.path.display().to_string(),
                &String::from_utf8_lossy(&f.contents),
            );
        }
    }
    let of = |id: &str| member_lines(qml, id);
    // As Chromium names them: a `<div>` that only hears clicks has no name
    // there either, and `aria-label` is one.
    assert!(has(&of("plainblock"), "Accessible.ignored: true"), "{qml}");
    assert!(has(&of("namedblock"), "Accessible.name: \"Open\""), "{qml}");
    // A control answers the click itself and names itself with its text,
    // as it does in Chromium: it is not spoken for.
    assert!(!has(&of("btn"), "Accessible.ignored: true"), "{qml}");
    assert!(
        !of("btn").iter().any(|l| l.starts_with("Accessible.")),
        "{qml}"
    );
    // `tabindex="-1"`: the runtime hears the press along the path and reads
    // the `tabindex` from the item, so it takes the focus itself. Qt is left
    // neither a tab stop -- a negative `tabindex` is none -- nor a handler
    // that would take the focus a second time.
    assert!(has(&of("held"), "Accessible.name: \"Menu\""), "{qml}");
    assert!(
        of("held")
            .iter()
            .any(|l| l.contains("eldurAttrs") && l.contains("\"tabindex\"")),
        "{qml}"
    );
    assert!(!has(&of("held"), "activeFocusOnTab: true"), "{qml}");
    let held = frames(qml)
        .into_iter()
        .position(|f| f.lines.iter().any(|l| l == "id: held"))
        .expect("held");
    let takes_focus = frames(qml)
        .iter()
        .filter(|f| f.parent_index == Some(held) && f.ty == "TapHandler")
        .count();
    assert_eq!(takes_focus, 0, "{qml}");
    nameless_reported(&out, &["plainblock"]);
}

/// What an element is without a `role` is what it is in Chromium too: a
/// table's header cell says whose header it is, a data table's cell is a
/// cell, a heading is a heading, and each is named by its content. The names
/// and roles are Chromium's (`Accessible.getPartialAXTree`), the page's
/// listeners on each element.
#[test]
fn a_tapped_cell_or_heading_is_what_its_element_is() {
    let html = r#"<!doctype html><html><head><style>
td.lined { border: 1px solid #ddd }
</style></head><body>
<table>
  <thead><tr><th id=th-col>Name</th><th id=th-scoped scope=col>City</th></tr></thead>
  <tbody>
    <tr><th id=th-row>Ada</th><td id=td-data>London</td></tr>
    <tr><td>x</td><th id=th-after-cell>mid</th></tr>
  </tbody>
</table>
<table><tr><th id=th-alone>Solo</th></tr></table>
<table role=grid><tr><th id=th-grid>G</th></tr><tr><td id=td-grid>Grid cell</td></tr></table>
<table role=presentation><tr><th id=th-pres>P</th></tr></table>
<table border=1><tr><td id=td-bordered>Bordered</td><td>b</td></tr></table>
<table><tr><td id=td-lined class=lined>Lined</td><td>b</td></tr></table>
<table><tr><th id=th-bogus role=bogus>Odd</th></tr></table>
<h3 id=h3>Section</h3>
<script>
for (const e of document.querySelectorAll('[id]')) e.addEventListener('click', function () {});
</script>
</body></html>"#;
    let out = convert_str(html, &Options::default());
    let qml = out.main_qml().unwrap_or_default();
    for f in &out.files {
        if f.path.extension().is_some_and(|e| e == "qml") {
            assert_described(
                &f.path.display().to_string(),
                &String::from_utf8_lossy(&f.contents),
            );
        }
    }
    let of = |id: &str| member_lines(qml, id);
    let is = |id: &str, role: &str, name: &str| {
        let lines = of(id);
        assert!(
            has(&lines, &format!("Accessible.role: Accessible.{role}")),
            "{id}: {lines:?}\n{qml}"
        );
        assert!(
            has(&lines, &format!("Accessible.name: \"{name}\"")),
            "{id}: {lines:?}\n{qml}"
        );
    };
    is("thCol", "ColumnHeader", "Name");
    is("thScoped", "ColumnHeader", "City");
    // A header in a row of data heads that row.
    is("thRow", "RowHeader", "Ada");
    is("thAfterCell", "RowHeader", "mid");
    is("thAlone", "ColumnHeader", "Solo");
    is("thGrid", "ColumnHeader", "G");
    // An unknown role is no role: the element's own is used.
    is("thBogus", "ColumnHeader", "Odd");
    // A table with a header, a border or ruled cells holds data.
    is("tdData", "Cell", "London");
    is("tdGrid", "Cell", "Grid cell");
    is("tdBordered", "Cell", "Bordered");
    is("tdLined", "Cell", "Lined");
    is("h3", "Heading", "Section");
    // A table laid out for presentation has no header cells: Chromium's
    // `th` there is generic, and nameless.
    assert!(has(&of("thPres"), "Accessible.ignored: true"), "{qml}");
    nameless_reported(&out, &["th-pres"]);
}
