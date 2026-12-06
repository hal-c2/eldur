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
            let mut obj = emitted.obj;
            // The sizes its own CSS gives it are set where a parent's flow
            // places it, as `Layout.*`.
            self.flow_item(&mut obj, b);
            obj
        };
        // Without a parent they are its implicit size. Only lengths: a
        // percentage or a ratio is of a parent it no longer has.
        let own = OwnSize::of(&obj);
        // The parent's flow placed it; whoever uses the component does now.
        obj.members.retain(|m| {
            !matches!(m, Member::Property { name, .. }
                if name == "x" || name == "y" || name.starts_with("anchors.") || name.starts_with("Layout."))
        });
        // A layout computes its own implicit size, so a set one would not
        // hold, and a Flow's is read-only, so it would not load: an item
        // around it carries the size.
        if (root.width.is_some() || !own.is_empty())
            && matches!(
                obj.type_name.as_str(),
                "ColumnLayout" | "RowLayout" | "GridLayout" | "Flow"
            )
        {
            let mut inner = obj;
            inner.set("anchors.fill", Value::expr("parent"));
            let mut item = Object::new("Item");
            let id = match &inner.id {
                Some(id) => id.clone(),
                None => {
                    let id = self.ids.claim("content");
                    inner.id = Some(id.clone());
                    id
                }
            };
            item.set(
                "implicitHeight",
                Value::expr(format!("{id}.implicitHeight")),
            );
            if root.width.is_none() {
                item.set("implicitWidth", Value::expr(format!("{id}.implicitWidth")));
            }
            item.push_child(inner);
            obj = item;
        }
        if let Some(width) = root.width
            && obj.get("width").is_none()
        {
            obj.set("implicitWidth", number(width));
        } else if root.width.is_none() && obj.get("width").is_none() {
            own.apply(&mut obj, "implicitWidth", Axis::Width);
        }
        if obj.get("height").is_none() {
            own.apply(&mut obj, "implicitHeight", Axis::Height);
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

#[derive(Clone, Copy)]
enum Axis {
    Width,
    Height,
}

/// The lengths the root's `Layout.*` sizes held, border box, in px.
#[derive(Default)]
struct OwnSize {
    preferred: [Option<f64>; 2],
    minimum: [Option<f64>; 2],
    maximum: [Option<f64>; 2],
}

impl OwnSize {
    fn of(obj: &Object) -> Self {
        let px = |name: &str| match obj.get(name) {
            Some(Value::Number(n)) if n.is_finite() => Some(*n),
            _ => None,
        };
        Self {
            preferred: [px("Layout.preferredWidth"), px("Layout.preferredHeight")],
            minimum: [px("Layout.minimumWidth"), px("Layout.minimumHeight")],
            maximum: [px("Layout.maximumWidth"), px("Layout.maximumHeight")],
        }
    }

    fn is_empty(&self) -> bool {
        [self.preferred, self.minimum, self.maximum]
            .iter()
            .flatten()
            .all(Option::is_none)
    }

    /// `name` (an implicit size) clamped as CSS clamps a size (CSS 2.2
    /// §10.4, §10.7): the preferred length, else the content's, no larger
    /// than the maximum and no smaller than the minimum, which wins.
    fn apply(&self, obj: &mut Object, name: &str, axis: Axis) {
        let i = axis as usize;
        let (preferred, min, max) = (self.preferred[i], self.minimum[i], self.maximum[i]);
        if preferred.is_none() && min.is_none() && max.is_none() {
            return;
        }
        let base = match preferred {
            Some(n) => Value::Number(n),
            None => match obj.get(name) {
                Some(set) => set.clone(),
                None => match unset_size(&obj.type_name, axis) {
                    Some(own) => own,
                    None => return,
                },
            },
        };
        let value = match base {
            Value::Number(n) => {
                let n = max.map_or(n, |m| n.min(m));
                Value::Number(min.map_or(n, |m| n.max(m)))
            }
            Value::Expr(mut e) => {
                if let Some(m) = max {
                    e = format!("Math.min({}, {e})", super::units::fmt_number(m));
                }
                if let Some(m) = min {
                    e = format!("Math.max({}, {e})", super::units::fmt_number(m));
                }
                Value::Expr(e)
            }
            other => other,
        };
        obj.set(name, value);
    }
}

/// A type's implicit size when nothing sets it, written without reading it:
/// a binding on `implicitWidth` that reads `implicitWidth` loops.
fn unset_size(type_name: &str, axis: Axis) -> Option<Value> {
    match (type_name, axis) {
        // Nothing in them sizes them.
        ("Item" | "Rectangle", _) => Some(Value::Number(0.0)),
        // A control in the Basic style (doc.qt.io, "Customizing Qt Quick
        // Controls"): its background's size or its content's with the
        // padding, whichever is larger.
        ("Button", Axis::Width) => Some(Value::expr(
            "Math.max(implicitBackgroundWidth + leftInset + rightInset, \
             implicitContentWidth + leftPadding + rightPadding)",
        )),
        ("Button", Axis::Height) => Some(Value::expr(
            "Math.max(implicitBackgroundHeight + topInset + bottomInset, \
             implicitContentHeight + topPadding + bottomPadding)",
        )),
        // Any other type sizes itself, and a bound on that size would read it.
        _ => None,
    }
}
