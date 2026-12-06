//! `RootKind::Component` (`docs/design/storybook.md` §4.1): which element
//! is the component, how wide it is, and which object came from which
//! marked element.

use eldur_css::{
    BorderStyle, BoxSizing, ComputedStyle, Display, Float, Length, LengthAuto, Position, Size,
    StyleMap, Viewport,
};
use eldur_dom::{Document, NodeId};
use eldur_qml::{Member, Object};

use crate::boxes::{describe, node_line};
use crate::diag::Diagnostics;
use crate::emit::component::{PROVENANCE, Root};
use crate::emit::qt_members::MODULE_EXPORTS;

/// Marks the component's root element. Its value `fullscreen` makes the
/// root fill the width it is given, as Storybook's `layout: 'fullscreen'`.
pub(crate) const ROOT_ATTR: &str = "data-eldur-root";
/// Names an element for the provenance of the objects made from it.
pub(crate) const NODE_ATTR: &str = "data-eldur-node";
/// The `<body>` class Storybook sets for `layout: 'fullscreen'`.
const FULLSCREEN_CLASS: &str = "sb-main-fullscreen";

/// The component root of `doc`, and how it is sized. `None`, with an
/// error, when the page has no element to be it.
pub(crate) fn root(
    doc: &Document,
    styles: &StyleMap,
    viewport: &Viewport,
    diags: &mut Diagnostics,
) -> Option<Root> {
    let node = find(doc, styles, diags)?;
    let style = styles.style(node)?;
    let element = doc.element(node)?;
    let fullscreen = element
        .attr(ROOT_ATTR)
        .is_some_and(|v| v.split_ascii_whitespace().any(|t| t == "fullscreen"))
        || doc
            .body()
            .and_then(|b| doc.element(b))
            .is_some_and(|b| b.has_class(FULLSCREEN_CLASS));
    // An out-of-flow root is blockified (CSS Display 3 §2.7), but fits its
    // content all the same.
    let in_flow = style.float == Float::None
        && !matches!(style.position, Position::Absolute | Position::Fixed);
    // A button's `auto` width is fit-content whatever its display (HTML
    // Rendering, "The button element"), and an intrinsic keyword sizes any
    // box to its content (CSS Sizing 3 §3.2): neither fills the line.
    let fits = match style.width {
        Size::Auto => element.local_name() == "button",
        Size::MinContent | Size::MaxContent | Size::FitContent => true,
        Size::None | Size::Length(_) => false,
    };
    let block_level = in_flow && !fits && crate::boxes::is_block_level(style.display);
    let width = (block_level || fullscreen).then(|| {
        let at = available_width(doc, styles, node, viewport, diags);
        if block_level {
            border_box_width(style, at, viewport).unwrap_or(at)
        } else {
            at
        }
    });
    Some(Root { node, width })
}

/// The element marked [`ROOT_ATTR`]; else the first element child of
/// `#storybook-root` that generates a box, or of `<body>` on a page
/// without one.
fn find(doc: &Document, styles: &StyleMap, diags: &mut Diagnostics) -> Option<NodeId> {
    let all = || {
        doc.descendants(doc.root())
            .filter(|&n| doc.element(n).is_some())
    };
    let mut marked = all().filter(|&n| doc.element(n).is_some_and(|e| e.has_attr(ROOT_ATTR)));
    if let Some(node) = marked.next() {
        if let Some(other) = marked.next() {
            diags.warning(
                "convert",
                node_line(doc, other),
                format!(
                    "more than one element is marked {ROOT_ATTR}; the first, {}, is the component",
                    describe(doc, node)
                ),
            );
        }
        if !renders(styles, node) {
            diags.error(
                "convert",
                node_line(doc, node),
                format!(
                    "the component root {} generates no box (display: none); the component is empty",
                    describe(doc, node)
                ),
            );
            return None;
        }
        return Some(node);
    }
    // A Storybook page with nothing in its root rendered nothing: the
    // root itself is not the component.
    let storybook = all().find(|&n| doc.element(n).and_then(|e| e.id()) == Some("storybook-root"));
    let (parent, name) = match storybook {
        Some(root) => (Some(root), "#storybook-root"),
        None => (doc.body(), "<body>"),
    };
    if let Some(parent) = parent {
        let mut children = doc.element_children(parent).filter(|&c| renders(styles, c));
        if let Some(first) = children.next() {
            let left_out = children.count();
            let mut message = format!(
                "no element is marked {ROOT_ATTR}; the first element of {name}, {}, is the component",
                describe(doc, first)
            );
            if left_out > 0 {
                message.push_str(&format!(
                    " ({left_out} element{} after it left out)",
                    if left_out == 1 { "" } else { "s" }
                ));
            }
            diags.warning("convert", node_line(doc, first), message);
            return Some(first);
        }
    }
    diags.error(
        "convert",
        parent.and_then(|p| node_line(doc, p)),
        format!(
            "no element is marked {ROOT_ATTR}, and {name} has no element that generates a box; \
             the component is empty"
        ),
    );
    None
}

/// Whether QML `body` (without its imports) needs the import `uri`: one of
/// the modules a page always imports, which a component may not use. A
/// name of the module counts as used wherever it appears as a type
/// (`Button {`) or an attached object or enum (`Layout.fillWidth`), even
/// in a string, which at worst keeps an import that was not needed.
pub(crate) fn module_used(uri: &str, body: &str) -> bool {
    let Some((_, names)) = MODULE_EXPORTS.iter().find(|(m, _)| *m == uri) else {
        return true;
    };
    names.iter().any(|name| {
        body.match_indices(name).any(|(at, _)| {
            let before = body[..at].chars().next_back();
            let after = body[at + name.len()..].chars().next();
            !before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.')
                && matches!(after, Some(' ' | '.' | '{'))
        })
    })
}

/// Whether `node` generates a box: `<script>`, `<style>` and hidden
/// elements are not a component.
fn renders(styles: &StyleMap, node: NodeId) -> bool {
    styles
        .style(node)
        .is_some_and(|s| s.display != Display::None)
}

/// The width of the content box `node` is laid out in at `viewport`,
/// through its ancestors' widths, margins, borders and padding. An
/// ancestor whose children's widths come from a layout this does not
/// follow (flex, grid, table, inline, a float) ends the walk with its own
/// width, with a note.
fn available_width(
    doc: &Document,
    styles: &StyleMap,
    node: NodeId,
    viewport: &Viewport,
    diags: &mut Diagnostics,
) -> f32 {
    let mut chain: Vec<NodeId> = doc
        .ancestors(node)
        .filter(|&a| doc.element(a).is_some())
        .collect();
    chain.reverse();
    let mut width = viewport.width;
    for (i, &a) in chain.iter().enumerate() {
        let Some(style) = styles.style(a) else {
            continue;
        };
        let child = chain.get(i + 1).copied().unwrap_or(node);
        // A block inside an inline box is laid out in the inline's
        // containing block (CSS 2.2 §9.2.1.1).
        if matches!(style.display, Display::Inline | Display::Contents) {
            continue;
        }
        let Some(border_box) = border_box_width(style, width, viewport) else {
            note_width(doc, diags, node, a, "its width is not a length");
            return width;
        };
        width = (border_box - horizontal_insets(style, width, viewport)).max(0.0);
        let lays_out = match style.display {
            Display::Block | Display::FlowRoot | Display::ListItem => None,
            Display::Flex | Display::InlineFlex => Some("a flex container"),
            Display::Grid | Display::InlineGrid => Some("a grid container"),
            _ => Some("not a block container"),
        };
        if let Some(why) = lays_out {
            note_width(doc, diags, node, a, why);
            return width;
        }
        if styles.style(child).is_some_and(|s| s.float != Float::None) {
            note_width(doc, diags, node, child, "it floats");
            return width;
        }
    }
    width
}

fn note_width(doc: &Document, diags: &mut Diagnostics, root: NodeId, at: NodeId, why: &str) {
    diags.info(
        "convert",
        node_line(doc, root),
        format!(
            "the component's width is taken from {} ({why}): it may differ from the width it had in the page",
            describe(doc, at)
        ),
    );
}

/// The border-box width a block-level box with `style` has in a containing
/// block `cb` wide: `width`, else the containing block less the margins,
/// within `min-width` and `max-width`. `None` when a size is not a length.
fn border_box_width(style: &ComputedStyle, cb: f32, viewport: &Viewport) -> Option<f32> {
    let insets = horizontal_insets(style, cb, viewport);
    let border_box = |size: &Size| -> Option<Option<f32>> {
        match size {
            Size::Auto | Size::None => Some(None),
            Size::Length(l) => {
                let w = resolve(l, cb, viewport)?;
                Some(Some(match style.box_sizing {
                    BoxSizing::ContentBox => w + insets,
                    BoxSizing::BorderBox => w.max(insets),
                }))
            }
            _ => None,
        }
    };
    let margin = |m: &LengthAuto| match m {
        LengthAuto::Auto => Some(0.0),
        LengthAuto::Length(l) => resolve(l, cb, viewport),
    };
    let mut width = match border_box(&style.width)? {
        Some(w) => w,
        None => cb - margin(&style.margin.left)? - margin(&style.margin.right)?,
    };
    if let Some(max) = border_box(&style.max_width)? {
        width = width.min(max);
    }
    if let Some(min) = border_box(&style.min_width)? {
        width = width.max(min);
    }
    Some(width.max(insets))
}

/// Left and right borders and padding.
fn horizontal_insets(style: &ComputedStyle, cb: f32, viewport: &Viewport) -> f32 {
    let border = |side: &eldur_css::BorderSide| {
        if matches!(side.style, BorderStyle::None | BorderStyle::Hidden) {
            0.0
        } else {
            side.width
        }
    };
    let padding = |l: &Length| resolve(l, cb, viewport).unwrap_or(0.0);
    border(&style.border.left)
        + border(&style.border.right)
        + padding(&style.padding.left)
        + padding(&style.padding.right)
}

fn resolve(l: &Length, cb: f32, viewport: &Viewport) -> Option<f32> {
    match l {
        Length::Linear(l) => Some(
            l.px + l.percent * cb / 100.0
                + l.vw * viewport.width / 100.0
                + l.vh * viewport.height / 100.0,
        ),
        Length::Calc(_) => None,
    }
}

/// The provenance of each object under `root` that carries a
/// [`PROVENANCE`] comment, by path of child indices, in document order of
/// the objects; the comments are removed.
pub(crate) fn provenance(root: &mut Object) -> Vec<(Vec<usize>, String)> {
    let mut out = Vec::new();
    walk(root, &mut Vec::new(), &mut out);
    out
}

fn walk(obj: &mut Object, path: &mut Vec<usize>, out: &mut Vec<(Vec<usize>, String)>) {
    let mut own = None;
    obj.members.retain(|m| match m {
        Member::Comment(c) => match c.strip_prefix(PROVENANCE) {
            Some(value) => {
                // The element's outermost object is the one it made; an
                // inner object never carries a second.
                own.get_or_insert_with(|| value.to_owned());
                false
            }
            None => true,
        },
        _ => true,
    });
    if let Some(value) = own {
        out.push((path.clone(), value));
    }
    let mut index = 0;
    for m in &mut obj.members {
        if let Member::Child(c) = m {
            path.push(index);
            walk(c, path, out);
            path.pop();
            index += 1;
        }
    }
    // Objects held by properties (`background: Rectangle {}`) are not
    // children; what an element makes is always a child.
}

#[cfg(test)]
mod tests {
    use super::*;
    use eldur_qml::Value;

    fn marked(value: &str) -> Member {
        Member::Comment(format!("{PROVENANCE}{value}"))
    }

    #[test]
    fn a_module_is_used_by_its_types_and_attached_objects_only() {
        let layouts = "QtQuick.Layouts";
        let controls = "QtQuick.Controls.Basic";
        assert!(module_used(layouts, "Item {\n    RowLayout {\n    }\n}"));
        assert!(module_used(
            layouts,
            "Text {\n    Layout.fillWidth: true\n}"
        ));
        assert!(!module_used(layouts, "Item {\n    id: rowLayout\n}"));
        assert!(module_used(controls, "Button {\n}"));
        assert!(module_used(
            controls,
            "Flickable {\n    ScrollBar.vertical: bar\n}"
        ));
        // A name inside another, or a member of an object, is not the type.
        assert!(!module_used(controls, "RadioButtonish {\n}"));
        assert!(!module_used(controls, "Item {\n    x: page.Button.y\n}"));
        assert!(!module_used(controls, "Rectangle {\n    color: \"red\"\n}"));
        assert!(module_used("QtQuick", ""));
    }

    #[test]
    fn paths_count_children_only_and_strip_the_comments() {
        let mut leaf = Object::new("Text");
        leaf.members.push(marked("n3"));
        let mut row = Object::new("Flow");
        row.set("spacing", Value::Number(4.0));
        row.members.push(Member::Comment("a comment".to_owned()));
        row.push_child(Object::new("Item"));
        row.push_child(leaf);
        row.members.push(marked("n2"));
        let mut root = Object::new("Rectangle");
        root.members.push(marked("n1"));
        root.set("color", Value::String("red".to_owned()));
        root.push_child(Object::new("Item"));
        root.push_child(row);
        assert_eq!(
            provenance(&mut root),
            [
                (vec![], "n1".to_owned()),
                (vec![1], "n2".to_owned()),
                (vec![1, 1], "n3".to_owned()),
            ]
        );
        let text = format!("{root:?}");
        assert!(!text.contains(PROVENANCE), "{text}");
        assert!(text.contains("a comment"), "{text}");
    }
}
