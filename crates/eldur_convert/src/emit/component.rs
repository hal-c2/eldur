//! `RootKind::Component`: the root element's own object is the root of the
//! QML, with no window, scrolling surface or canvas around it
//! (`docs/design/storybook.md` §4.1).

use std::collections::HashMap;

use eldur_css::TextDecorationLine;
use eldur_qml::{Member, Object, Value};

use super::units::{ROOT_ID, number};
use super::{Emitter, ICB_ID, push_overlays, templates};
use crate::boxes::{LayoutBox, node_line};

/// The comment an element's outermost object carries in a component, with
/// the element's `data-eldur-node`; [`crate::component::provenance`] reads
/// and strips it. It starts with neither the dynamic merge's marker nor the
/// carry's comments, which are stripped before it is read.
pub(crate) const PROVENANCE: &str = "\u{1}provenance:";

/// What the pipeline knows about the component root before emitting it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Root {
    pub node: eldur_dom::NodeId,
    /// `implicitWidth` the root gets: the width it had at the conversion
    /// viewport, for a block-level or fullscreen root. `None` sizes it to
    /// its content.
    pub width: Option<f32>,
}

impl Emitter<'_, '_> {
    /// The root object of a component: the box of `root`, without the
    /// margins that place it in its parent's flow, with `id: root`.
    pub(crate) fn component(&mut self, tree: Option<&LayoutBox<'_>>, root: Root) -> Object {
        // There is no viewport to fill and nothing known to paint under it.
        self.percent_of_vh = None;
        self.backdrop = None;
        let Some(b) = tree else {
            return Object::new("Item").with_id(ROOT_ID);
        };
        self.component_node = b.node;
        // Text decorations propagate to descendants without being
        // inherited (CSS Text Decoration 3 §2.1): the ancestors' still
        // reach the component's text.
        let mut decoration = TextDecorationLine::default();
        for a in self.doc.ancestors(root.node) {
            if let Some(s) = self.styles.style(a) {
                decoration.underline |= s.text_decoration_line.underline;
                decoration.overline |= s.text_decoration_line.overline;
                decoration.line_through |= s.text_decoration_line.line_through;
            }
        }
        let emitted = self.block(b, decoration);
        let mut obj = if emitted.collapse_through {
            Object::new("Item")
        } else {
            emitted.obj
        };
        // The parent's flow placed it; whoever uses the component does now.
        obj.members.retain(|m| {
            !matches!(m, Member::Property { name, .. }
                if name == "x" || name == "y" || name.starts_with("anchors.") || name.starts_with("Layout."))
        });
        // A layout computes its own implicit size, so a set one would not
        // hold, and a Flow's is read-only, so it would not load: an item
        // around it carries the width.
        if root.width.is_some()
            && matches!(
                obj.type_name.as_str(),
                "ColumnLayout" | "RowLayout" | "GridLayout" | "Flow"
            )
        {
            let mut inner = obj;
            inner.set("anchors.fill", Value::expr("parent"));
            let mut item = Object::new("Item");
            if let Some(id) = &inner.id {
                item.set(
                    "implicitHeight",
                    Value::expr(format!("{id}.implicitHeight")),
                );
            } else {
                inner.id = Some(self.ids.claim("content"));
                let id = inner.id.as_deref().unwrap_or_default();
                item.set(
                    "implicitHeight",
                    Value::expr(format!("{id}.implicitHeight")),
                );
            }
            item.push_child(inner);
            obj = item;
        }
        if let Some(width) = root.width
            && obj.get("width").is_none()
        {
            obj.set("implicitWidth", number(width));
        }

        let overlays = std::mem::take(&mut self.abs_block.overlays);
        let fixed = std::mem::take(&mut self.fixed);
        if !overlays.is_empty() || !fixed.is_empty() {
            let line = node_line(self.doc, root.node);
            if !fixed.is_empty() {
                self.diags.warning(
                    "convert",
                    line,
                    "fixed-position boxes in a component are placed against the component, not the window"
                        .to_owned(),
                );
            }
            // The initial containing block is the window's; the component
            // is the nearest thing to it there is.
            let mut block = Object::new("Item").with_id(ICB_ID);
            block.set("width", Value::expr(format!("{ROOT_ID}.width")));
            block.set("height", Value::expr(format!("{ROOT_ID}.height")));
            block.set("z", Value::Number(1.0));
            push_overlays(&mut block, overlays);
            push_overlays(&mut block, fixed);
            obj.push_child(block);
        }
        for group in self.radio_groups.values() {
            obj.push_child(Object::new("ButtonGroup").with_id(group.clone()));
        }
        if self.has_table {
            Self::table_solver(&mut obj);
        }
        if self.static_places {
            super::lists::static_place_functions(&mut obj, self.hoisted_frames);
        }
        if self.fragment_links {
            // There is no page to scroll: whoever uses the component does.
            obj.members.insert(
                0,
                Member::Signal {
                    name: "fragmentRequested".to_owned(),
                    params: vec![("string".to_owned(), "link".to_owned())],
                },
            );
            obj.members.push(Member::Function {
                name: "scrollToFragment".to_owned(),
                params: vec!["eldurLink".to_owned()],
                body: vec![format!("{ROOT_ID}.fragmentRequested(eldurLink);")],
            });
        }
        self.finish_resets(&mut obj);
        self.report_inline_labels();
        super::fonts::fallback_lines(&mut obj, &mut self.ids);
        super::carry::strip_hints(&mut obj);
        super::keyframes::bind_layout_motion(&mut obj);
        super::paint::snap_rounded_boxes(&mut obj, false);
        super::paint::native_text(&mut obj, false);
        self.name_root(&mut obj, root);
        obj
    }

    /// `id: root` on the component's root object. An id it already has (the
    /// element's own, or one a state binding needed) is renamed, with every
    /// reference to it: ids are unique within the file, and `root` is
    /// reserved, so no other object has it.
    fn name_root(&mut self, obj: &mut Object, root: Root) {
        if let Some(old) = obj.id.clone()
            && old != ROOT_ID
        {
            let names = HashMap::from([(old.clone(), ROOT_ID.to_owned())]);
            templates::rename(obj, &names);
            for target in self.targets.values_mut() {
                if target.qml_id == old {
                    ROOT_ID.clone_into(&mut target.qml_id);
                }
            }
            for qml in self.fragments.values_mut() {
                if *qml == old {
                    ROOT_ID.clone_into(qml);
                }
            }
        }
        obj.id = Some(ROOT_ID.to_owned());
        if let Some(target) = self.targets.get_mut(&root.node) {
            ROOT_ID.clone_into(&mut target.qml_id);
        }
    }
}
