//! Accessible names (WAI-ARIA Accessible Name and Description Computation
//! 1.2, §4.3.2): what a screen reader says for an element, which is not
//! always what it shows. `aria-labelledby` wins over `aria-label`, which wins
//! over a native label or the element's own content; hidden content is no
//! part of a name, and content marked `aria-hidden` is drawn but not read.

use eldur_css::{BorderStyle, Display, StyleMap, Visibility, WhiteSpace};
use eldur_dom::{Document, NodeData, NodeId, collapse_whitespace};
use eldur_qml::{Member, Object, Value};

use super::controls::labeled_control;
use crate::boxes::{describe, node_line};
use crate::diag::Diagnostics;

/// Which content counts.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reading {
    /// What is drawn: everything but `display: none` and the elements that
    /// never render. A control's text is this.
    Drawn,
    /// [`Reading::Drawn`] by a control that keeps its spaces: those of a node
    /// whose own `white-space` collapses them are marked [`COLLAPSIBLE`].
    DrawnKept,
    /// What is read out: also without `aria-hidden="true"` and
    /// `visibility: hidden`, as AccName step 2A skips hidden nodes.
    Read,
    /// Everything but the elements that never render: a hidden element that
    /// `aria-labelledby` names is read whole, hidden parts and all (step 2A).
    Referenced,
}

/// A space that collapses in a [`Reading::DrawnKept`] text. The tokenizer
/// leaves no NUL in a document's text.
const COLLAPSIBLE: char = '\0';

/// `node`'s text as `reading` sees it, with `skip`'s subtree left out (the
/// control a label names is not part of its own name), whitespace collapsed.
pub(crate) fn content_text(
    doc: &Document,
    styles: &StyleMap,
    node: NodeId,
    skip: Option<NodeId>,
    reading: Reading,
) -> String {
    text_of(doc, styles, node, skip, reading, false)
}

/// Whether a box with `white` draws every space it holds: `pre-line` keeps
/// only its line breaks.
pub(crate) fn keeps_spaces(white: WhiteSpace) -> bool {
    matches!(
        white,
        WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::BreakSpaces
    )
}

/// `text` as a box with `white` draws it: every space kept, `pre-line`'s line
/// breaks kept with the spaces around them gone and the rest collapsed, or
/// each run of spaces one and none at the ends.
pub(crate) fn collapse_as(white: WhiteSpace, text: &str) -> String {
    if keeps_spaces(white) {
        text.to_owned()
    } else if white == WhiteSpace::PreLine {
        text.split('\n')
            .map(collapse_whitespace)
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        collapse_whitespace(text)
    }
}

/// What `node`, a control whose own text is drawn, draws: its content as
/// [`Reading::Drawn`] sees it, collapsed as its `white-space` says. Where it
/// keeps its spaces, a span in it that does not collapses its own.
pub(crate) fn drawn_text(
    doc: &Document,
    styles: &StyleMap,
    node: NodeId,
    white: WhiteSpace,
) -> String {
    let mut out = String::new();
    if keeps_spaces(white) {
        collect(doc, styles, node, None, Reading::DrawnKept, false, &mut out);
        return collapse_marked(&out);
    }
    collect(doc, styles, node, None, Reading::Drawn, false, &mut out);
    collapse_as(white, &out)
}

/// `text` with each stretch of [`COLLAPSIBLE`] spaces one space, and none at
/// either end of a line.
fn collapse_marked(text: &str) -> String {
    let mut out = String::new();
    let (mut space, mut line_start) = (false, true);
    for c in text.chars() {
        if c == COLLAPSIBLE {
            space = !line_start;
            continue;
        }
        if std::mem::take(&mut space) && c != '\n' {
            out.push(' ');
        }
        out.push(c);
        line_start = c == '\n';
    }
    out
}

/// A button's text nodes as its `textContent` holds them, split where what
/// is drawn meets what is not: `[hidden, drawn, hidden, …, drawn, hidden]`,
/// whitespace collapsed as each reading collapses it, unless the button keeps
/// its spaces (`white`), when each run is its nodes' text whole. The runtime makes a
/// Text node of each drawn run and keeps each hidden one between them, so it
/// never has to find the split by matching strings. `None` when the drawn
/// runs, collapsed, do not join to `drawn` or the whole to `dom` (a box that stands
/// apart adds a space only the drawn text has).
pub(crate) fn drawn_runs(
    doc: &Document,
    styles: &StyleMap,
    node: NodeId,
    drawn: &str,
    dom: &str,
    white: WhiteSpace,
) -> Option<Vec<String>> {
    let mut raw: Vec<(bool, String)> = Vec::new();
    runs_of(doc, styles, node, &mut raw);
    // `[hidden, drawn, hidden, …]`, so run `i` is hidden when `i` is even.
    let mut runs = vec![String::new()];
    for (hidden, text) in raw {
        if hidden != (runs.len() % 2 == 1) {
            runs.push(String::new());
        }
        runs.last_mut().expect("one run").push_str(&text);
    }
    if runs.len() % 2 == 0 {
        runs.push(String::new());
    }
    if keeps_spaces(white) {
        // The label may collapse a span's spaces, so `drawn` is not the runs'
        // text: they fit while no box apart adds to what is drawn.
        let shown: String = runs.iter().skip(1).step_by(2).map(String::as_str).collect();
        let mut kept = String::new();
        collect(doc, styles, node, None, Reading::Drawn, false, &mut kept);
        return (kept == shown && runs.concat() == dom).then_some(runs);
    }
    if white == WhiteSpace::PreLine {
        let shown: String = runs.iter().skip(1).step_by(2).map(String::as_str).collect();
        return (collapse_as(white, &shown) == drawn && runs.concat() == dom).then_some(runs);
    }
    // Each node keeps its spaces, as in the DOM (`Save <kbd hidden>K</kbd>
    // now` gives "Save " and " now"); the label collapses the two as it draws
    // them, so the drawn runs join to the label once collapsed.
    let fits = |split: &Vec<String>| {
        let shown: String = split
            .iter()
            .skip(1)
            .step_by(2)
            .map(String::as_str)
            .collect();
        let shown = shown.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
        shown == drawn && split.concat() == dom
    };
    // A space is the run's its first whitespace is in, unless that leaves the
    // label without one it draws: `A<kbd hidden>K </kbd> B` draws "A B", so
    // there the space is " B"'s.
    Some(collapsed_runs(&runs, false))
        .filter(fits)
        .or_else(|| Some(collapsed_runs(&runs, true)).filter(fits))
}

/// `runs` collapsed as one text. The space of a stretch of whitespace goes to
/// the run the stretch starts in or, `to_drawn`, to the first drawn (odd) run
/// it is in.
fn collapsed_runs(runs: &[String], to_drawn: bool) -> Vec<String> {
    let mut out = vec![String::new(); runs.len()];
    let mut space: Option<usize> = None;
    let mut begun = false;
    for (i, run) in runs.iter().enumerate() {
        for c in run.chars() {
            if c.is_ascii_whitespace() {
                if space.is_none_or(|at| to_drawn && at % 2 == 0 && i % 2 == 1) {
                    space = Some(i);
                }
            } else {
                if let Some(at) = space.take()
                    && begun
                {
                    out[at].push(' ');
                }
                out[i].push(c);
                begun = true;
            }
        }
    }
    out
}

/// `node`'s text, each piece marked hidden (`display: none`) or drawn.
fn runs_of(doc: &Document, styles: &StyleMap, node: NodeId, out: &mut Vec<(bool, String)>) {
    for child in doc.children(node) {
        match &doc.node(child).data {
            NodeData::Text(t) => out.push((false, t.clone())),
            NodeData::Element(e) => {
                let never = matches!(
                    e.local_name(),
                    "script" | "style" | "template" | "noscript" | "head" | "title"
                );
                let none = styles
                    .computed(child)
                    .is_some_and(|c| c.style.display == Display::None);
                if never || none {
                    out.push((true, doc.text_content(child)));
                } else {
                    runs_of(doc, styles, child, out);
                }
            }
            _ => {}
        }
    }
}

/// The same, `traversal` when it is the content of an element
/// `aria-labelledby` points at: a node in it does not follow its own
/// `aria-labelledby` (step 2B), so a traversal never loops.
fn text_of(
    doc: &Document,
    styles: &StyleMap,
    node: NodeId,
    skip: Option<NodeId>,
    reading: Reading,
    traversal: bool,
) -> String {
    let mut out = String::new();
    collect(doc, styles, node, skip, reading, traversal, &mut out);
    collapse_whitespace(&out)
}

fn collect(
    doc: &Document,
    styles: &StyleMap,
    node: NodeId,
    skip: Option<NodeId>,
    reading: Reading,
    traversal: bool,
    out: &mut String,
) {
    for child in doc.children(node) {
        if Some(child) == skip {
            continue;
        }
        match &doc.node(child).data {
            NodeData::Text(t) => {
                let shown = reading != Reading::Read
                    || styles
                        .computed(node)
                        .is_none_or(|c| c.style.visibility == Visibility::Visible);
                if !shown {
                    continue;
                }
                let white = styles
                    .computed(node)
                    .map(|c| c.style.white_space)
                    .filter(|w| reading == Reading::DrawnKept && !keeps_spaces(*w));
                match white {
                    Some(white) => out.extend(t.chars().map(|c| match c {
                        '\n' if white == WhiteSpace::PreLine => c,
                        c if c.is_ascii_whitespace() => COLLAPSIBLE,
                        c => c,
                    })),
                    None => out.push_str(t),
                }
            }
            NodeData::Element(e) => {
                if matches!(
                    e.local_name(),
                    "script" | "style" | "template" | "noscript" | "head" | "title"
                ) {
                    continue;
                }
                let style = styles.computed(child).map(|c| &c.style);
                if reading != Reading::Referenced
                    && style.is_some_and(|s| s.display == Display::None)
                {
                    continue;
                }
                if reading == Reading::Read && e.attr("aria-hidden") == Some("true") {
                    continue;
                }
                // A block-level box, a flex or grid item, or a line break
                // stands apart from its neighbours: "Go" and "bold" in
                // their own boxes read as "Go bold".
                let apart = e.local_name() == "br"
                    || style
                        .is_some_and(|s| !matches!(s.display, Display::Inline | Display::Contents))
                    || styles.computed(node).is_some_and(|c| {
                        matches!(
                            c.style.display,
                            Display::Flex
                                | Display::InlineFlex
                                | Display::Grid
                                | Display::InlineGrid
                        )
                    });
                if apart {
                    out.push(' ');
                }
                // What a node in a name says for itself: what its own
                // `aria-labelledby` points at, outside a traversal (step 2B),
                // its `aria-label` (2C), an image's `alt` (2D); one that is
                // not shown says nothing, unless it is read because it is
                // referenced.
                let own = (!matches!(reading, Reading::Drawn | Reading::DrawnKept))
                    .then(|| {
                        (!traversal)
                            .then(|| labelledby(doc, styles, child))
                            .flatten()
                            .or_else(|| {
                                e.attr("aria-label")
                                    .map(collapse_whitespace)
                                    .filter(|t| !t.is_empty())
                            })
                            .or_else(|| {
                                (e.local_name() == "img")
                                    .then(|| e.attr("alt").unwrap_or_default().to_owned())
                            })
                    })
                    .flatten();
                if let Some(own) = own {
                    let shown = reading != Reading::Read
                        || style.is_none_or(|s| s.visibility == Visibility::Visible);
                    if shown {
                        out.push_str(&own);
                    }
                } else {
                    collect(doc, styles, child, skip, reading, traversal, out);
                }
                if apart {
                    out.push(' ');
                }
            }
            _ => {}
        }
    }
}

/// The name `aria-labelledby` or `aria-label` gives `node`, before any native
/// label or content (AccName steps 2B and 2C).
pub(crate) fn aria_name(doc: &Document, styles: &StyleMap, node: NodeId) -> Option<String> {
    let element = doc.element(node)?;
    labelledby(doc, styles, node).or_else(|| {
        element
            .attr("aria-label")
            .map(collapse_whitespace)
            .filter(|t| !t.is_empty())
    })
}

/// What `node`'s `aria-labelledby` names it, when it names anything.
fn labelledby(doc: &Document, styles: &StyleMap, node: NodeId) -> Option<String> {
    let ids = doc.element(node)?.attr("aria-labelledby")?;
    let parts: Vec<String> = ids
        .split_ascii_whitespace()
        .filter_map(|id| doc.element_by_id(id))
        .map(|by| referenced_name(doc, styles, by))
        .filter(|t| !t.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// The name `control`'s `<label>`s give it (AccName step 2D, HTML-AAM): what
/// they read in document order, joined, without the control itself (a
/// `<select>` inside its label would otherwise lend it every option's text).
/// A label that reads nothing gives way to the next (HTML-AAM). A hidden label
/// still names its control, read whole as a referenced node is; a shown one
/// leaves out what it hides inside. `traversal` as for [`text_of`].
pub(crate) fn label_name(
    doc: &Document,
    styles: &StyleMap,
    control: NodeId,
    traversal: bool,
) -> Option<String> {
    let parts: Vec<String> = doc
        .descendants(doc.root())
        .filter(|&n| labeled_control(doc, n) == Some(control))
        .map(|label| {
            let reading = if hidden(doc, styles, label) {
                Reading::Referenced
            } else {
                Reading::Read
            };
            text_of(doc, styles, label, Some(control), reading, traversal)
        })
        .filter(|t| !t.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// The name of an element `aria-labelledby` points at: its own `aria-label`
/// or `alt` first, then a control's `<label>`, then its content (steps 2C to
/// 2F). Its own
/// `aria-labelledby` is not followed, so a traversal never loops (step 2B).
/// A hidden one still names, with what it hides inside; a shown one leaves
/// its hidden parts out.
fn referenced_name(doc: &Document, styles: &StyleMap, by: NodeId) -> String {
    let element = doc.element(by);
    let own = element
        .and_then(|e| {
            e.attr("aria-label")
                .filter(|t| !t.trim().is_empty())
                .or_else(|| (e.local_name() == "img").then(|| e.attr("alt")).flatten())
        })
        .map(collapse_whitespace);
    if let Some(own) = own.or_else(|| label_name(doc, styles, by, true)) {
        return own;
    }
    let reading = if hidden(doc, styles, by) {
        Reading::Referenced
    } else {
        Reading::Read
    };
    text_of(doc, styles, by, None, reading, true)
}

/// Whether `node` is out of the accessibility tree: not displayed, invisible,
/// or under `aria-hidden`, itself or through an ancestor.
pub(crate) fn hidden(doc: &Document, styles: &StyleMap, node: NodeId) -> bool {
    if styles
        .computed(node)
        .is_some_and(|c| c.style.visibility != Visibility::Visible)
    {
        return true;
    }
    std::iter::once(node).chain(doc.ancestors(node)).any(|n| {
        styles
            .computed(n)
            .is_some_and(|c| c.style.display == Display::None)
            || doc
                .element(n)
                .is_some_and(|e| e.attr("aria-hidden") == Some("true"))
    })
}

/// The ARIA roles an element can name itself with whose name comes from
/// their content (WAI-ARIA 1.2 §5.2.8.6), and the Qt role each is, written
/// whole: a bare `Switch` or `Row` reads as the Qt type of that name.
const FROM_CONTENT: &[(&str, &str)] = &[
    ("button", "Accessible.Button"),
    ("cell", "Accessible.Cell"),
    ("checkbox", "Accessible.CheckBox"),
    ("columnheader", "Accessible.ColumnHeader"),
    ("gridcell", "Accessible.Cell"),
    ("heading", "Accessible.Heading"),
    ("link", "Accessible.Link"),
    ("menuitem", "Accessible.MenuItem"),
    ("menuitemcheckbox", "Accessible.MenuItem"),
    ("menuitemradio", "Accessible.MenuItem"),
    ("option", "Accessible.ListItem"),
    ("radio", "Accessible.RadioButton"),
    ("row", "Accessible.Row"),
    ("rowheader", "Accessible.RowHeader"),
    ("switch", "Accessible.Switch"),
    ("tab", "Accessible.PageTab"),
    ("tooltip", "Accessible.ToolTip"),
    ("treeitem", "Accessible.TreeItem"),
];

/// Gives the object of `node`, an element that reacts to a tap or takes the
/// focus, what an assistive technology meets, as Chromium has it: its ARIA
/// name; else, with a `role` named from its content, that content; else,
/// with such a role or a `tabindex`, its `title`. Chromium leaves any other
/// element nameless, and generic: a Qt item is no node of the accessibility
/// tree without an `Accessible` role either, so it is said outright, and the
/// page's want of a name reported at its line. An object that already says
/// what it is (a link, an image, a control) is left as it is.
pub(crate) fn describe_interactive(
    obj: &mut Object,
    doc: &Document,
    styles: &StyleMap,
    node: NodeId,
    diags: &mut Diagnostics,
) {
    if obj
        .members
        .iter()
        .any(|m| matches!(m, Member::Property { name, .. } if name.starts_with("Accessible.")))
    {
        return;
    }
    let Some(element) = doc.element(node) else {
        return;
    };
    if hidden(doc, styles, node) {
        obj.set("Accessible.ignored", true);
        return;
    }
    // The first role the page names that is known (WAI-ARIA 1.2 §7.1); with
    // none, the element's own.
    let role = match explicit_role(doc, node) {
        Some(aria) => FROM_CONTENT
            .iter()
            .find(|(known, _)| aria.eq_ignore_ascii_case(known))
            .map(|&(_, qt)| qt),
        None => implicit_role(doc, styles, node),
    };
    let focusable = element
        .attr("tabindex")
        .is_some_and(|t| t.trim().parse::<i32>().is_ok());
    let name = aria_name(doc, styles, node)
        .or_else(|| {
            role.map(|_| content_text(doc, styles, node, None, Reading::Read))
                .filter(|t| !t.is_empty())
        })
        .or_else(|| {
            (role.is_some() || focusable)
                .then(|| element.attr("title").map(collapse_whitespace))
                .flatten()
                .filter(|t| !t.is_empty())
        });
    if let Some(role) = role {
        obj.set("Accessible.role", Value::expr(role));
    }
    match name {
        Some(name) => {
            obj.set("Accessible.name", Value::string(name));
        }
        None => {
            if role.is_none() {
                obj.set("Accessible.ignored", true);
            }
            diags.warning(
                "html",
                node_line(doc, node),
                format!(
                    "{} reacts to taps or takes the focus but has no accessible name, nor has it in Chromium: give it `aria-label`, or a `role` named by its content",
                    describe(doc, node)
                ),
            );
        }
    }
}

/// The roles of WAI-ARIA 1.2 (§5.4) an element can take: a `role` token
/// that is none of these, nor a DPUB or graphics module role, is no role,
/// and the next token, or the element's own role, is used instead.
const ARIA_ROLES: &[&str] = &[
    "alert",
    "alertdialog",
    "application",
    "article",
    "banner",
    "blockquote",
    "button",
    "caption",
    "cell",
    "checkbox",
    "code",
    "columnheader",
    "combobox",
    "complementary",
    "contentinfo",
    "definition",
    "deletion",
    "dialog",
    "directory",
    "document",
    "emphasis",
    "feed",
    "figure",
    "form",
    "generic",
    "grid",
    "gridcell",
    "group",
    "heading",
    "img",
    "insertion",
    "link",
    "list",
    "listbox",
    "listitem",
    "log",
    "main",
    "marquee",
    "math",
    "meter",
    "menu",
    "menubar",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "navigation",
    "none",
    "note",
    "option",
    "paragraph",
    "presentation",
    "progressbar",
    "radio",
    "radiogroup",
    "region",
    "row",
    "rowgroup",
    "rowheader",
    "scrollbar",
    "search",
    "searchbox",
    "separator",
    "slider",
    "spinbutton",
    "status",
    "strong",
    "subscript",
    "superscript",
    "switch",
    "tab",
    "table",
    "tablist",
    "tabpanel",
    "term",
    "textbox",
    "time",
    "timer",
    "toolbar",
    "tooltip",
    "tree",
    "treegrid",
    "treeitem",
];

/// The first known role `node`'s `role` attribute names.
fn explicit_role(doc: &Document, node: NodeId) -> Option<&str> {
    doc.element(node)?
        .attr("role")?
        .split_ascii_whitespace()
        .find(|r| {
            let r = r.to_ascii_lowercase();
            ARIA_ROLES.contains(&r.as_str()) || r.starts_with("doc-") || r.starts_with("graphics-")
        })
}

/// The role an element has of itself (HTML-AAM), among those named by
/// their content, as Chromium gives it: a heading; a table's header cell,
/// heading its row when the row holds data or its `scope` says so, else its
/// column; a cell of a table that holds data. A table laid out for
/// presentation has neither.
fn implicit_role(doc: &Document, styles: &StyleMap, node: NodeId) -> Option<&'static str> {
    let element = doc.element(node)?;
    let name = element.local_name();
    if matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6") {
        return Some("Accessible.Heading");
    }
    if !matches!(name, "th" | "td") {
        return None;
    }
    let table = doc
        .ancestors(node)
        .find(|&a| doc.element(a).is_some_and(|e| e.local_name() == "table"))?;
    let table_role = explicit_role(doc, table).map(str::to_ascii_lowercase);
    match table_role.as_deref() {
        Some("presentation" | "none") => return None,
        Some("grid" | "treegrid") if name == "td" => return Some("Accessible.Cell"),
        _ => {}
    }
    if name == "th" {
        let scope = element.attr("scope").map(str::to_ascii_lowercase);
        let heads_row = match scope.as_deref() {
            Some("row" | "rowgroup") => true,
            Some("col" | "colgroup") => false,
            _ => {
                !matches!(table_role.as_deref(), Some("grid" | "treegrid"))
                    && doc.parent(node).is_some_and(|row| {
                        doc.element_children(row)
                            .any(|c| doc.element(c).is_some_and(|e| e.local_name() == "td"))
                    })
            }
        };
        return Some(if heads_row {
            "Accessible.RowHeader"
        } else {
            "Accessible.ColumnHeader"
        });
    }
    holds_data(doc, styles, table, table_role.as_deref(), node).then_some("Accessible.Cell")
}

/// Whether `table` holds data rather than lays a page out, by the signs
/// Chromium reads from its markup: a table role, a header cell of its own, a
/// caption, header or footer rows, column groups, a `summary` or `rules`, a
/// border, or a border around `cell`. Chromium also counts rows and compares
/// the cells' backgrounds; a table only those would mark holds no data here.
fn holds_data(
    doc: &Document,
    styles: &StyleMap,
    table: NodeId,
    role: Option<&str>,
    cell: NodeId,
) -> bool {
    let Some(element) = doc.element(table) else {
        return false;
    };
    if role == Some("table")
        || element.attr("summary").is_some()
        || element.attr("rules").is_some()
        || element.attr("border").is_some_and(|b| b.trim() != "0")
    {
        return true;
    }
    if doc.element_children(table).any(|c| {
        doc.element(c)
            .is_some_and(|e| matches!(e.local_name(), "caption" | "thead" | "tfoot" | "colgroup"))
    }) {
        return true;
    }
    if own_header(doc, table) {
        return true;
    }
    styles.computed(cell).is_some_and(|c| {
        let b = &c.style.border;
        [&b.top, &b.right, &b.bottom, &b.left]
            .iter()
            .any(|s| s.width > 0.0 && !matches!(s.style, BorderStyle::None | BorderStyle::Hidden))
    })
}

/// Whether there is a `th` under `node` that is not in a table inside it.
fn own_header(doc: &Document, node: NodeId) -> bool {
    doc.element_children(node)
        .any(|c| match doc.element(c).map(|e| e.local_name()) {
            Some("th") => true,
            Some("table") => false,
            Some(_) => own_header(doc, c),
            None => false,
        })
}
