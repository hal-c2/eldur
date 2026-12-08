//! Hanging list markers and absolutely positioned children: both are drawn
//! on a box's wrapper, outside the `ColumnLayout` that holds its in-flow
//! content.

use std::borrow::Cow;

use eldur_css::{
    Align, BorderSide, BoxSizing, ComputedStyle, LengthAuto, LineHeight, Position, Sides, Size,
    TextDecorationLine, WhiteSpace,
};
use eldur_dom::NodeId;
use eldur_qml::{Member, Object, Value};

use super::decoration::border_width;
use super::units::{ROOT_ID, color, fmt_number, length_expr, number, round};
use super::{Emitter, FLICKABLE_ID, Level, hint, level_value};
use crate::boxes::{
    self, BoxKind, Content, Inline, LayoutBox, Marker, MarkerKind, describe, is_out_of_flow,
    node_line,
};

/// Measured in Chromium (10px image, 16px font): an image's right edge is
/// 7px from the box, regardless of the image.
const IMAGE_MARKER_GAP: f32 = 7.0;

/// On an out-of-flow box of a page the runtime drives: what stands for it in
/// its DOM parent, and on that item, the box.
pub(super) const SLOT_PROPERTY: &str = "eldurSlot";
pub(super) const BOX_PROPERTY: &str = "eldurBox";
/// Marks the frame an overlay that went to its stop's column is in.
pub(super) const HOISTED_PROPERTY: &str = "eldurHoisted";
/// On the slot a raised block leaves in the flow, which holds its room.
pub(super) const RISEN_PROPERTY: &str = "eldurRisen";

/// A bullet's side, in px. Chromium draws it about 0.3em across at any font
/// size (measured at 12, 16, 24 and 40px).
pub(crate) fn bullet_size(font_size: f32) -> f32 {
    (0.3 * font_size).round().max(1.0)
}

/// From the bullet's right edge to the box's border edge, fitted to the same
/// measurements (10, 11, 14 and 19px).
pub(crate) fn bullet_gap(font_size: f32) -> f32 {
    (0.3 * font_size + 6.5).round()
}

/// A bullet's top within a line of height `line_height`: nearly centred, and
/// lower with the font (+0.05em fits the measurements).
pub(crate) fn bullet_top(line_height: f32, size: f32, font_size: f32) -> f32 {
    ((line_height - size) / 2.0 + 0.05 * font_size).round()
}

fn line_height_px(style: &ComputedStyle) -> f32 {
    match style.line_height {
        LineHeight::Normal => super::fonts::normal_line(style),
        LineHeight::Number(n) => n * style.font_size,
        LineHeight::Px(px) => px,
    }
}

pub(crate) const ELDUR_DISCLOSURE_QML: &str = include_str!("EldurDisclosure.qml");

/// A summary's triangle, without its place.
fn disclosure(open: bool, style: &ComputedStyle) -> Object {
    let mut obj = Object::new("EldurDisclosure");
    if open {
        obj.set("open", true);
    }
    obj.set("em", number(style.font_size));
    obj
}

/// An `inside` triangle goes in the first line of what holds the text: in a
/// `Text` it moves that line along and sits on its baseline, and among the pieces
/// of an `EldurLines` it is the first. It takes the colour the line has now,
/// whatever a script or a state does to it, unless `::marker` has its own.
pub(super) fn disclosure_in_line(obj: &mut Object, marker: &Marker<'_>, own_colour: bool) {
    let MarkerKind::Disclosure { open } = marker.kind else {
        return;
    };
    let mut triangle = disclosure(open, marker.style);
    if own_colour {
        triangle.set("color", color(marker.style.color));
    } else {
        triangle.set("color", Value::expr("parent.color"));
    }
    if obj.type_name == "EldurLines" {
        let first = obj
            .members
            .iter()
            .position(|m| matches!(m, Member::Child(_)))
            .unwrap_or(obj.members.len());
        obj.members.insert(first, Member::Child(triangle));
    } else {
        // Chromium rounds a font's ascent.
        triangle.set(
            "y",
            Value::expr("Math.round(parent.baselineOffset) - height"),
        );
        // Under this handler Qt puts a line at the bottom of a fixed height rather
        // than at its top, where the block's half-leading is worked out from.
        let row = if obj.get("lineHeight").is_some() {
            "line.y = line.number * lineHeight; "
        } else {
            ""
        };
        let indent = format!(
            "(line) => {{ {row}if (line.number === 0) {{ line.x += {0}; line.width -= {0}; }} }}",
            fmt_number(round(1.05859 * marker.style.font_size))
        );
        // Lines floats cut have a handler already: the marker's goes first in it.
        let cut = obj.members.iter_mut().find_map(|m| match m {
            Member::Handler { name, body, .. } if name == "onLineLaidOut" => Some(body),
            _ => None,
        });
        match cut {
            Some(body) => body.insert(0, format!("({indent})(line);")),
            None => {
                obj.set("onLineLaidOut", Value::expr(indent));
            }
        }
        obj.push_child(triangle);
    }
}

impl Emitter<'_, '_> {
    /// What a box whose containing block is the initial one is placed in:
    /// the page's scrolled content, or a component's root, which stands for
    /// the initial containing block in a component.
    fn page_content(&self) -> String {
        if self.component_node.is_some() {
            ROOT_ID.to_owned()
        } else {
            format!("{FLICKABLE_ID}.contentItem")
        }
    }

    /// The first line's distance from `b`'s top, and its height. The marker
    /// follows the first line, through the padding and borders on the way.
    fn first_line(&mut self, b: &LayoutBox<'_>) -> (f32, f32) {
        let mut offset = 0.0;
        let mut current = b;
        loop {
            let line = current.node.and_then(|n| node_line(self.doc, n));
            offset += self.insets(&current.style, line).top;
            let Content::Blocks(children) = &current.content else {
                return (offset, line_height_px(&current.style));
            };
            let in_flow = children
                .iter()
                .find(|c| !matches!(c.style.position, Position::Absolute | Position::Fixed));
            let Some(child) = in_flow.filter(|c| c.kind == BoxKind::Block) else {
                return (offset, line_height_px(&current.style));
            };
            // With nothing above it, a child's margin escaped past the list
            // item, so the marker's line is the item's top too.
            if offset > 0.0 {
                offset += self.vertical_margin(&child.style.margin.top, line);
            }
            current = child;
        }
    }

    /// An `outside` marker: a child of `b`'s wrapper that hangs left of its
    /// border box, where CSS puts it. It takes no room in any layout.
    pub(super) fn marker(&mut self, b: &LayoutBox<'_>, marker: &Marker<'_>) -> Object {
        let line = b.node.and_then(|n| node_line(self.doc, n));
        let (offset, line_height) = self.first_line(b);
        let style = marker.style;
        let bullet = |shape: &MarkerKind| {
            let size = bullet_size(style.font_size);
            let mut obj = Object::new("Rectangle");
            obj.set("x", number(-(bullet_gap(style.font_size) + size)));
            obj.set(
                "y",
                number(offset + bullet_top(line_height, size, style.font_size)),
            );
            obj.set("width", number(size));
            obj.set("height", number(size));
            match shape {
                MarkerKind::Circle => {
                    obj.set("color", Value::String("transparent".to_owned()));
                    obj.set("border.width", Value::Number(1.0));
                    obj.set("border.color", color(style.color));
                    obj.set("radius", number(size / 2.0));
                }
                MarkerKind::Square => {
                    obj.set("color", color(style.color));
                }
                _ => {
                    obj.set("color", color(style.color));
                    obj.set("radius", number(size / 2.0));
                }
            }
            obj
        };
        match &marker.kind {
            shape @ (MarkerKind::Disc | MarkerKind::Circle | MarkerKind::Square) => bullet(shape),
            MarkerKind::Disclosure { open } => {
                // Measured at 16 and 32px: 19 and 29px left of the box, which is
                // what is left of an `outside` marker's gap at any size.
                let mut obj = disclosure(*open, style);
                obj.set("x", number(-(9.0 + 0.625 * style.font_size)));
                let baseline = super::text::whole_baseline(style, line_height);
                obj.set(
                    "y",
                    // A little above an inside one's, measured at 16px.
                    Value::expr(format!(
                        "{} - height",
                        fmt_number(round(offset + baseline - 0.25))
                    )),
                );
                obj.set("color", color(style.color));
                obj
            }
            MarkerKind::Text(text) => {
                let mut obj = Object::new("Text");
                obj.set("text", Value::String(text.clone()));
                obj.set("textFormat", Value::expr("Text.PlainText"));
                self.font(&mut obj, style, TextDecorationLine::default(), line);
                obj.set("wrapMode", Value::expr("Text.NoWrap"));
                obj.set("anchors.right", Value::expr("parent.left"));
                let shift = (line_height - line_height_px(style)) / 2.0;
                if offset + shift != 0.0 {
                    obj.set("y", number(offset + shift));
                }
                obj
            }
            MarkerKind::Image(url) => {
                let Some(source) = self.background_images.get(url).cloned() else {
                    if self.unserved_backgrounds.contains(url) {
                        return bullet(&MarkerKind::Disc);
                    }
                    self.diags.warning(
                        "css",
                        line,
                        format!(
                            "`list-style-image` `{}` was not found; a disc is drawn",
                            eldur_css::quoted_reference(url)
                        ),
                    );
                    return bullet(&MarkerKind::Disc);
                };
                let mut obj = Object::new("Image");
                obj.set("source", Value::String(source));
                obj.set("anchors.right", Value::expr("parent.left"));
                obj.set("anchors.rightMargin", number(IMAGE_MARKER_GAP));
                obj.set(
                    "y",
                    Value::expr(format!(
                        "{} + ({} - height) / 2",
                        fmt_number(round(offset)),
                        fmt_number(round(line_height))
                    )),
                );
                obj
            }
        }
    }

    /// An out-of-flow box goes to its containing block, leaving behind the
    /// slot its static position and visibility are read from, when it needs
    /// them. `margin` is what separates the slot from that static position
    /// on the y axis.
    pub(super) fn out_of_flow_box(&mut self, b: &LayoutBox<'_>, margin: f32) -> Option<Object> {
        let style = &*b.style;
        let fixed = style.position == Position::Fixed;
        // With no transformed ancestor, a fixed box is placed against the
        // viewport, but it is a positioned box of the stacking context it is
        // in like any other (CSS 2.2 §9.9, Appendix E): it goes where an
        // absolute box in its place would, in a frame that keeps it at the
        // viewport (`viewport_frame`). Where an item that clips holds that
        // place, it goes over the window instead, out of its stacking
        // context: overflow clips no box whose containing block is outside
        // it (CSS Overflow 3 §3).
        let escapes = fixed && self.fixed_block.is_none() && self.abs_block.clipped;
        // A component has no viewport: its fixed boxes are placed against
        // it, as `component` warns.
        let viewport =
            fixed && self.fixed_block.is_none() && !escapes && self.component_node.is_none();
        let auto = |s: &LengthAuto, e: &LengthAuto| {
            matches!(s, LengthAuto::Auto) && matches!(e, LengthAuto::Auto)
        };
        let placed_by_slot = auto(&style.left, &style.right) || auto(&style.top, &style.bottom);
        let hideable = if fixed {
            self.hideable_fixed_ancestor
        } else {
            self.hideable_ancestor
        };
        // A script reads and moves the box where it is in the DOM, and hides
        // it with any ancestor, so a page with one keeps every box's place.
        let scripted = self.runtime_dom;
        let slot = (placed_by_slot || hideable || scripted)
            .then(|| self.ids.claim(&format!("{} slot", hint(self.doc, b))));
        let block = if fixed && !viewport {
            self.fixed_block.as_ref()
        } else {
            Some(&self.abs_block)
        };
        let (node, border) = block.map_or_else(
            || (None, ComputedStyle::default().border),
            |c| (c.node, c.border.clone()),
        );
        // The viewport has no border.
        let border = if viewport {
            ComputedStyle::default().border
        } else {
            border
        };
        self.report_crossed_ancestors(b, node, fixed, viewport);
        self.report_place_in_line(b);
        // One under its block, at a negative `z-index`, stays in it, under
        // what the block holds: its stop's column would put it over that.
        let into = if node.is_none() {
            self.icb_hoist_into
        } else {
            self.hoist_into
        };
        let hoist = into.filter(|stop| {
            (!fixed || viewport)
                && !self.no_carry
                && style.z_index.is_none_or(|z| z >= 0)
                && (node.is_none() || self.abs_block.hoist.as_ref().is_some_and(|h| h.0 == *stop))
        });
        let block_id = hoist
            .and(node)
            .filter(|_| !viewport)
            .map(|_| self.containing_block_id());
        let static_place = slot.as_ref().filter(|_| placed_by_slot).map(|slot| {
            self.static_places = true;
            StaticPlace {
                slot: slot.clone(),
                // Only a containing block in the page is an ancestor of the slot.
                // A fixed box's is where its slot is in the page unscrolled.
                from: match (&block_id, node) {
                    (Some(id), _) => id.clone(),
                    (None, Some(_)) if !viewport => "parent".to_owned(),
                    _ => self.page_content(),
                },
                margin,
            }
        });
        // A fixed box picks `hideable` from its own flag; the boxes after
        // it in this container still read theirs.
        let entry_hideable = std::mem::replace(&mut self.hideable_ancestor, false);
        let mut box_id = None;
        let mut obj = self.overlay(&border, b, static_place.as_ref());
        self.hideable_ancestor = entry_hideable;
        if let Some(slot) = slot.as_ref().filter(|_| scripted) {
            let id = match &obj.id {
                Some(id) => id.clone(),
                None => {
                    let id = self.ids.claim(&hint(self.doc, b));
                    obj.id = Some(id.clone());
                    id
                }
            };
            box_id = Some(id);
            let own = match obj.get("visible") {
                Some(Value::Expr(e)) => Some(e.clone()),
                // Hidden until a script's class shows it.
                Some(Value::Bool(false)) => Some("false".to_owned()),
                _ => None,
            };
            // The slot's parent, as the slot itself is hidden when it does
            // not hold a place the layout should count.
            let shown = format!("{slot}.parent ? {slot}.parent.visible : false");
            obj.set(
                "visible",
                Value::expr(match own {
                    Some(own) => format!("({shown}) && ({own})"),
                    None => shown,
                }),
            );
            obj.members.insert(
                0,
                Member::PropertyDecl {
                    ty: "Item".to_owned(),
                    name: SLOT_PROPERTY.to_owned(),
                    value: Some(Value::expr(slot.clone())),
                    readonly: false,
                    required: false,
                },
            );
        } else if let Some(slot) = slot.as_ref().filter(|_| hideable)
            && obj.get("visible").is_none()
        {
            obj.set("visible", Value::expr(format!("{slot}.visible")));
        }
        if let (Some(_), Some(z)) = (node, style.z_index) {
            self.nested_z = Some(self.nested_z.map_or(z, |n| n.max(z)));
        }
        // Inside the page, it has to get out from under what follows.
        // At `auto`, by what it holds too, as nothing in it makes a context
        // to keep that in.
        let inside = self.overlay_inside.take();
        let lift = style.z_index.map_or_else(
            || {
                inside
                    .filter(|_| !boxes::is_context_at_auto(style))
                    .unwrap_or(1)
                    .max(1)
            },
            |z| Level::from(z.max(0)) + 1,
        );
        match &mut self.button_block {
            Some((button, own)) if node == Some(*button) && hoist.is_none() => {
                *own = Some(own.map_or(lift, |n| n.max(lift)));
            }
            _ if node.is_some() && hoist.is_none() => {
                self.above_flow = Some(self.above_flow.map_or(lift, |n| n.max(lift)));
            }
            _ => {}
        }
        let comment = b
            .node
            .filter(|_| self.options.source_comments)
            .map(|n| describe(self.doc, n));
        if let Some(stop) = hoist {
            // Out in its stop's column its host is a level of its own.
            let frame = match (viewport, block_id.as_deref()) {
                (true, _) => Frame::Viewport,
                (false, Some(block)) => Frame::Block(block),
                (false, None) => Frame::Initial,
            };
            let host = self.hoisted_host(b, obj, frame, level_value(lift));
            self.hoisted.push((stop, host));
        } else if viewport {
            let frame = self.viewport_frame(b, obj, node.is_none());
            self.abs_block.overlays.push((comment, frame));
        } else {
            match (fixed, self.fixed_block.as_mut()) {
                (false, _) => self.abs_block.overlays.push((comment, obj)),
                (true, Some(block)) => block.overlays.push((comment, obj)),
                (true, None) => self.fixed.push((comment, obj)),
            }
        }
        slot.map(|id| {
            let mut item = Object::new("Item").with_id(id);
            if let Some(owner) = box_id {
                item.members.insert(
                    0,
                    Member::PropertyDecl {
                        ty: "Item".to_owned(),
                        name: BOX_PROPERTY.to_owned(),
                        value: Some(Value::expr(owner)),
                        readonly: false,
                        required: false,
                    },
                );
                if !placed_by_slot {
                    // Nothing reads where it is, and a layout's gap would.
                    item.set("visible", false);
                }
            }
            item
        })
    }

    /// The id of the containing block being filled, claimed the first time
    /// an overlay places itself by it.
    fn containing_block_id(&mut self) -> String {
        if let Some(id) = &self.abs_block.id {
            return id.clone();
        }
        let (html_id, hint) = self
            .abs_block
            .hoist
            .as_ref()
            .map(|(_, html_id, hint)| (html_id.clone(), hint.clone()))
            .unwrap_or_default();
        let id = match html_id {
            Some(html_id) => self.claim_html_id(&html_id),
            None => self.ids.claim(&hint),
        };
        self.abs_block.id = Some(id.clone());
        id
    }

    /// An overlay whose containing block makes no stacking context, in the
    /// item that takes it to its stop's column: a CSS box paints over or
    /// under the boxes of the stacking context it is in, and a QML item only
    /// over or under its siblings, so one that stayed in its block would lift
    /// the block, and all the block holds, over what follows it. The frame
    /// lies where the block is, at its size, so the overlay is placed as
    /// before.
    fn hoisted_host(
        &mut self,
        b: &LayoutBox<'_>,
        mut obj: Object,
        block: Frame<'_>,
        lift: Value,
    ) -> Object {
        self.static_places = true;
        self.hoisted_frames = true;
        let host = self.ids.claim(&format!("{} host", hint(self.doc, b)));
        let mut frame = Object::new("Item");
        frame.members.push(Member::PropertyDecl {
            ty: "bool".to_owned(),
            name: HOISTED_PROPERTY.to_owned(),
            value: Some(Value::Bool(true)),
            readonly: true,
            required: false,
        });
        match block {
            Frame::Block(block) => {
                for (axis, function, shift) in
                    [("x", "staticX", "shiftX"), ("y", "staticY", "shiftY")]
                {
                    frame.set(
                        axis,
                        Value::expr(format!(
                            "{ROOT_ID}.{function}({block}, {host}.parent) + {ROOT_ID}.{shift}({block}, {host}.parent) - {ROOT_ID}.{function}({host}, {host}.parent)"
                        )),
                    );
                }
                frame.set("width", Value::expr(format!("{block}.width")));
                frame.set("height", Value::expr(format!("{block}.height")));
                frame.set("visible", Value::expr(format!("{block}.visible")));
            }
            Frame::Viewport => {
                for (axis, function, shift, scroll) in [
                    ("x", "staticX", "shiftX", "contentX"),
                    ("y", "staticY", "shiftY", "contentY"),
                ] {
                    frame.set(
                        axis,
                        Value::expr(viewport_offset(scroll, function, shift, &host)),
                    );
                }
                frame.set("width", Value::expr(format!("{FLICKABLE_ID}.width")));
                frame.set("height", Value::expr(format!("{FLICKABLE_ID}.height")));
            }
            Frame::Initial => {
                let content = self.page_content();
                let view = if self.component_node.is_some() {
                    ROOT_ID
                } else {
                    FLICKABLE_ID
                };
                for (axis, function) in [("x", "staticX"), ("y", "staticY")] {
                    frame.set(
                        axis,
                        Value::expr(format!("-{ROOT_ID}.{function}({host}, {content})")),
                    );
                }
                frame.set("width", Value::expr(format!("{view}.width")));
                frame.set("height", Value::expr(format!("{view}.height")));
                // What it covers still counts for how far the page scrolls.
                let id = match &obj.id {
                    Some(id) => id.clone(),
                    None => {
                        let id = self.ids.claim(&hint(self.doc, b));
                        obj.id = Some(id.clone());
                        id
                    }
                };
                let mut extent = Object::new("Item");
                for p in ["x", "y", "width", "height"] {
                    extent.set(p, Value::expr(format!("{id}.{p}")));
                }
                self.abs_block.overlays.push((None, extent));
            }
        }
        frame.push_child(obj);
        let mut item = Object::new("Item").with_id(host);
        // Not one of the page's elements.
        item.members.push(Member::PropertyDecl {
            ty: "Item".to_owned(),
            name: SLOT_PROPERTY.to_owned(),
            value: Some(Value::expr("null")),
            readonly: false,
            required: false,
        });
        item.set("z", lift);
        item.push_child(frame);
        item
    }

    /// A fixed box in the containing block an absolute box in its place
    /// would be in, where it stacks, held at the viewport as the page
    /// scrolls. The frame that moves it is a point, so it adds nothing to
    /// what its block's or the page's extent reads from `childrenRect`, and
    /// takes the box's level among its block's overlays; the item in it is
    /// the viewport, which the box is placed and sized against.
    fn viewport_frame(&mut self, b: &LayoutBox<'_>, mut obj: Object, initial: bool) -> Object {
        let mut frame = Object::new("Item");
        let mut shift = Object::new("Translate");
        if initial {
            // The initial block is at the page's origin.
            shift.set("x", Value::expr(format!("{FLICKABLE_ID}.contentX")));
            shift.set("y", Value::expr(format!("{FLICKABLE_ID}.contentY")));
        } else {
            self.static_places = true;
            self.hoisted_frames = true;
            let id = self.ids.claim(&format!("{} viewport", hint(self.doc, b)));
            let block = format!("{id}.parent");
            shift.set(
                "x",
                Value::expr(viewport_offset("contentX", "staticX", "shiftX", &block)),
            );
            shift.set(
                "y",
                Value::expr(viewport_offset("contentY", "staticY", "shiftY", &block)),
            );
            frame.id = Some(id);
        }
        // The box's level, which a class or script may change, is the
        // frame's among its block's overlays.
        if let (Some(Value::Number(z)), false) = (obj.get("z"), self.writes_z_index) {
            // A number, which the initial block reads to put the box under
            // the page or over it.
            frame.set("z", Value::Number(*z));
        } else if obj.get("z").is_some() || self.writes_z_index {
            let id = match &obj.id {
                Some(id) => id.clone(),
                None => {
                    let id = self.ids.claim(&hint(self.doc, b));
                    obj.id = Some(id.clone());
                    id
                }
            };
            frame.set("z", Value::expr(format!("{id}.z")));
        }
        frame.set("transform", Value::Object(Box::new(shift)));
        // Marked as a hoisting frame is: it lies over the page and paints
        // nothing, so the runtime's hit test looks through it, and it stands
        // the box at its lift (`_zHost`), with a fixed box lifting nothing.
        let mut view = Object::new("Item");
        view.members.push(Member::PropertyDecl {
            ty: "bool".to_owned(),
            name: HOISTED_PROPERTY.to_owned(),
            value: Some(Value::Bool(true)),
            readonly: true,
            required: false,
        });
        view.set("width", Value::expr(format!("{FLICKABLE_ID}.width")));
        view.set("height", Value::expr(format!("{FLICKABLE_ID}.height")));
        view.push_child(obj);
        frame.push_child(view);
        frame
    }

    /// A block of a column that makes no stacking context, raised over what
    /// follows that column's block, in the item that takes it to its stop's
    /// column (`hoisted_host`), and the slot it leaves in the flow: the slot
    /// is laid out as the block was, and the block is placed and sized by it.
    pub(super) fn risen_host(&mut self, b: &LayoutBox<'_>, mut obj: Object) -> (Object, Object) {
        let id = match &obj.id {
            Some(id) => id.clone(),
            None => {
                let id = self.ids.claim(&hint(self.doc, b));
                obj.id = Some(id.clone());
                id
            }
        };
        let slot_id = self.ids.claim(&format!("{} slot", hint(self.doc, b)));
        let mut slot = Object::new("Item").with_id(slot_id.clone());
        let mut kept = Vec::with_capacity(obj.members.len());
        for member in std::mem::take(&mut obj.members) {
            match member {
                Member::Property { name, value }
                    if name.starts_with("Layout.") || name == "visible" =>
                {
                    slot.members.push(Member::Property { name, value });
                }
                other => kept.push(other),
            }
        }
        obj.members = kept;
        for (size, implicit) in [("width", "implicitWidth"), ("height", "implicitHeight")] {
            slot.set(implicit, Value::expr(format!("{id}.{implicit}")));
            if obj.get(size).is_none() {
                obj.set(size, Value::expr(format!("parent.{size}")));
            }
        }
        // In the DOM it is still where its slot is (`_gSlotted`), and goes
        // with what that slot is in.
        slot.members.push(Member::PropertyDecl {
            ty: "Item".to_owned(),
            name: BOX_PROPERTY.to_owned(),
            value: Some(Value::expr(id.clone())),
            readonly: false,
            required: false,
        });
        slot.members.push(Member::PropertyDecl {
            ty: "bool".to_owned(),
            name: RISEN_PROPERTY.to_owned(),
            value: Some(Value::Bool(true)),
            readonly: true,
            required: false,
        });
        obj.members.insert(
            0,
            Member::PropertyDecl {
                ty: "Item".to_owned(),
                name: SLOT_PROPERTY.to_owned(),
                value: Some(Value::expr(slot_id.clone())),
                readonly: false,
                required: false,
            },
        );
        obj.set(
            "visible",
            Value::expr(format!(
                "{slot_id}.parent ? {slot_id}.parent.visible : false"
            )),
        );
        // A level a class or state changes is over 0 in every combination
        // (`restacks`), and the host follows it.
        let lift = match obj.get("z") {
            Some(Value::Number(z)) => Value::Number(*z),
            Some(Value::Expr(_)) => Value::expr(format!("{id}.z")),
            _ => Value::Number(1.0),
        };
        let host = self.hoisted_host(b, obj, Frame::Block(&slot_id), lift);
        (slot, host)
    }

    /// A slot goes before the line, whose start it knows and whose text it
    /// does not: a static `x` is where the text before the box ends in CSS.
    fn report_place_in_line(&mut self, b: &LayoutBox<'_>) {
        let style = &*b.style;
        let Some(node) = b.node.filter(|_| {
            style.blockified_inline
                && matches!(style.left, LengthAuto::Auto)
                && matches!(style.right, LengthAuto::Auto)
        }) else {
            return;
        };
        let siblings: Vec<_> = self.doc.prev_siblings(node).collect();
        for sibling in siblings {
            let in_line = match self.doc.text(sibling) {
                Some(text) => !text.trim().is_empty(),
                None => self.styles.computed(sibling).is_some_and(|s| {
                    !is_out_of_flow(&s.style) && s.style.display != eldur_css::Display::None
                }),
            };
            if in_line {
                self.diags.warning(
                    "css",
                    node_line(self.doc, node),
                    format!(
                        "{} has no `left` or `right`, so the text before it would place it; it sits at the start of its line",
                        describe(self.doc, node)
                    ),
                );
                return;
            }
        }
    }

    /// What hoisting a box cannot carry with it, or a containing block no
    /// emitter gives a place to.
    /// A fixed box placed against the viewport (`viewport`) is in the item
    /// of the block an absolute box would be in, so only what is between
    /// them is left out, and no block it is placed against is skipped.
    fn report_crossed_ancestors(
        &mut self,
        b: &LayoutBox<'_>,
        block: Option<NodeId>,
        fixed: bool,
        viewport: bool,
    ) {
        let Some(node) = b.node else {
            return;
        };
        let line = node_line(self.doc, node);
        let what = describe(self.doc, node);
        let mut current = self.doc.parent(node);
        while let Some(ancestor) = current {
            current = self.doc.parent(ancestor);
            let Some(style) = self.styles.computed(ancestor).map(|s| &s.style) else {
                continue;
            };
            let holds = if fixed && !viewport {
                boxes::is_fixed_containing_block(style)
            } else {
                boxes::is_containing_block(style)
            };
            if holds {
                if block != Some(ancestor) && !viewport {
                    self.diags.warning(
                        "css",
                        line,
                        format!(
                            "{} cannot hold out-of-flow boxes yet, so {what} is placed against the next containing block out (a table, row or fieldset)",
                            describe(self.doc, ancestor)
                        ),
                    );
                }
                return;
            }
            if style.opacity < 1.0 {
                self.diags.warning(
                    "css",
                    line,
                    format!(
                        "{what} is painted without the `opacity` of {}: it leaves that box for its containing block",
                        describe(self.doc, ancestor)
                    ),
                );
            }
        }
    }

    /// A slot is a corner of its flex or grid container, where a lone item
    /// that starts the container goes; alignment moves the item in CSS.
    pub(super) fn report_aligned_static_place(
        &mut self,
        parent: &LayoutBox<'_>,
        b: &LayoutBox<'_>,
        line: Option<u32>,
    ) {
        let start = |a: Align| {
            matches!(
                a,
                Align::Normal | Align::Start | Align::FlexStart | Align::Stretch | Align::Auto
            )
        };
        let aligned = !start(parent.style.justify_content)
            || !start(parent.style.align_items)
            || !start(b.style.align_self);
        if aligned {
            let what = b
                .node
                .map_or_else(|| "a generated box".to_owned(), |n| describe(self.doc, n));
            self.diags.warning(
                "css",
                line,
                format!(
                    "{what} has no offsets on an axis, so its flex or grid container's alignment would place it; it sits at the container's start"
                ),
            );
        }
    }

    /// Overlays inside the page stay in the page's stacking order, under
    /// the initial containing block's, whatever their `z-index`.
    pub(super) fn report_z_above_initial(&mut self, initial: &[(Option<String>, Object)]) {
        let Some(nested) = self.nested_z else {
            return;
        };
        let under = initial.iter().any(|(_, o)| match o.get("z") {
            Some(Value::Number(z)) => *z < f64::from(nested),
            _ => true,
        });
        if under {
            self.diags.warning(
                "css",
                None,
                format!(
                    "a box with `z-index: {nested}` inside a positioned element paints under the absolutely positioned boxes that have no positioned ancestor, whatever their `z-index`"
                ),
            );
        }
    }

    /// An out-of-flow box as an overlay of its containing block, whose
    /// border is `parent_border`. CSS offsets are from the padding box.
    pub(super) fn overlay(
        &mut self,
        parent_border: &Sides<BorderSide>,
        b: &LayoutBox<'_>,
        static_place: Option<&StaticPlace>,
    ) -> Object {
        let decoration = TextDecorationLine::default();
        self.positioned_child = true;
        self.overlay_inside = None;
        let emitted = self.item(b, decoration);
        self.positioned_child = false;
        let mut obj = emitted.obj;
        let style = &*b.style;
        // Overlays stack by their `z-index`, and one at `auto` is at 0 with
        // what it holds over it: a kid's level is its `z-index` plus one.
        // A stacking context at `auto` keeps that in, at 0.
        let context = boxes::is_context_at_auto(style);
        let z = style.z_index.map(Level::from).or_else(|| {
            self.overlay_inside
                .map(|n| n - 1)
                .filter(|&n| n > 0 && !context)
        });
        if let Some(z) = z {
            obj.set("z", level_value(z));
        }
        let line = b.node.and_then(|n| node_line(self.doc, n));
        let insets = self.insets(style, line);
        let (extra_w, extra_h) = match style.box_sizing {
            BoxSizing::ContentBox => (insets.horizontal(), insets.vertical()),
            BoxSizing::BorderBox => (0.0, 0.0),
        };
        let (left_border, right_border) = (
            border_width(&parent_border.left),
            border_width(&parent_border.right),
        );
        let (top_border, bottom_border) = (
            border_width(&parent_border.top),
            border_width(&parent_border.bottom),
        );
        // Percentages are of the padding box; `parent` is the border box.
        let base = |size: &str, borders: f32| {
            if borders == 0.0 {
                format!("parent.{size}")
            } else {
                format!("(parent.{size} - {})", fmt_number(round(borders)))
            }
        };
        let width_base = base("width", left_border + right_border);
        let height_base = base("height", top_border + bottom_border);
        if let Size::Length(w) = &style.width {
            obj.set(
                "width",
                clamped_size(
                    w,
                    (&style.min_width, &style.max_width),
                    extra_w,
                    &width_base,
                ),
            );
        }
        if let Size::Length(h) = &style.height {
            obj.set(
                "height",
                clamped_size(
                    h,
                    (&style.min_height, &style.max_height),
                    extra_h,
                    &height_base,
                ),
            );
        }
        let both_sides =
            !matches!(style.left, LengthAuto::Auto) && !matches!(style.right, LengthAuto::Auto);
        if !matches!(style.width, Size::Length(_)) && !both_sides {
            // Shrink-to-fit: no wider than what the containing block has
            // left (CSS 2.2 §10.3.7).
            let mut width = "implicitWidth".to_owned();
            let mut limited = false;
            if let Size::Length(max) = &style.max_width
                && let Some(px) = max.as_px()
            {
                width = format!("Math.min({width}, {})", fmt_number(round(px + extra_w)));
                limited = true;
            } else if has_text(b) {
                let taken = if matches!(style.left, LengthAuto::Auto)
                    && !matches!(style.right, LengthAuto::Auto)
                {
                    "anchors.rightMargin".to_owned()
                } else {
                    let right = margin_px(&style.margin.right) + right_border;
                    if right == 0.0 {
                        "x".to_owned()
                    } else {
                        format!("x - {}", fmt_number(round(right)))
                    }
                };
                width = format!("Math.min({width}, parent.width - {taken})");
                limited = true;
            }
            if limited {
                obj.set("width", Value::expr(width));
            }
        }
        place(
            &mut obj,
            ("x", "left", "right", "width", &width_base),
            (&style.left, &style.right),
            (&style.margin.left, &style.margin.right),
            (left_border, right_border),
            matches!(style.width, Size::Length(_)),
            static_place.map(|s| (s, 0.0)),
        );
        place(
            &mut obj,
            ("y", "top", "bottom", "height", &height_base),
            (&style.top, &style.bottom),
            (&style.margin.top, &style.margin.bottom),
            (top_border, bottom_border),
            matches!(style.height, Size::Length(_)),
            static_place.map(|s| (s, s.margin)),
        );
        obj
    }
}

/// What the frame of a hoisted overlay lies over.
#[derive(Clone, Copy)]
enum Frame<'a> {
    /// The block with this id.
    Block(&'a str),
    /// The initial containing block, which scrolls with the page.
    Initial,
    /// The viewport, which does not.
    Viewport,
}

/// How far the viewport is from `item` on one axis: where the page is
/// scrolled to, less where the item is painted in the page.
fn viewport_offset(scroll: &str, function: &str, shift: &str, item: &str) -> String {
    let page = format!("{FLICKABLE_ID}.contentItem");
    format!(
        "{FLICKABLE_ID}.{scroll} - {ROOT_ID}.{function}({item}, {page}) - {ROOT_ID}.{shift}({item}, {page})"
    )
}

/// Where to read a box's static position from.
pub(super) struct StaticPlace {
    slot: String,
    /// The item the position is relative to.
    from: String,
    margin: f32,
}

/// The item [`Emitter::hoisted_host`] puts an overlay in.
pub(super) fn is_host(o: &Object) -> bool {
    o.members.iter().any(|m| {
        matches!(m, Member::Child(frame) if frame.members.iter().any(|m| {
            matches!(m, Member::PropertyDecl { name, .. } if name == HOISTED_PROPERTY)
        }))
    })
}

/// Whether a box paints in its stacking context's positioned layer, over
/// the flow before it, by its own style.
pub(super) fn rises(style: &ComputedStyle) -> bool {
    style.position != Position::Static
        || style.z_index.is_some()
        || !style.transform.is_empty()
        || style.filter.is_some()
        || style.opacity < 1.0
}

/// Whether a block in flow can rise out of its block to its stop's column
/// (`risen_host`) when an overlay before it went there: relative, at
/// `auto` or a level not under 0. A sticky box sticks within its own block,
/// which a frame as tall as the box would leave no room for.
pub(super) fn rises_in_flow(style: &ComputedStyle) -> bool {
    style.position == Position::Relative && style.z_index.is_none_or(|z| z >= 0)
}

/// Whether a box at `auto` holds a box with a level of its own, through
/// boxes that make no stacking context. Such a box can't rise in flow as
/// one host: CSS paints the held box at its level and the rest of the box
/// in the positioned layer, and one host has one level.
pub(super) fn holds_level(b: &LayoutBox<'_>) -> bool {
    fn inline(i: &Inline<'_>) -> bool {
        match i {
            Inline::Span(s) => {
                s.style.z_index.is_some()
                    || (!boxes::is_context_at_auto(s.style) && s.children.iter().any(inline))
            }
            Inline::Atomic(b) => b.style.z_index.is_some() || holds_level(b),
            Inline::Text(_) | Inline::LineBreak | Inline::FloatAnchor(_) => false,
        }
    }
    if boxes::is_context_at_auto(&b.style) {
        return false;
    }
    match &b.content {
        Content::Blocks(kids) => kids
            .iter()
            .any(|k| k.style.z_index.is_some() || holds_level(k)),
        Content::Inline(items) => items.iter().any(inline),
        Content::Empty => false,
    }
}

/// Whether a box holds an element a script could give a level: a block, a
/// span or an atomic inline. Text alone holds none.
pub(super) fn holds_element(b: &LayoutBox<'_>) -> bool {
    match &b.content {
        Content::Blocks(kids) => !kids.is_empty(),
        Content::Inline(items) => items
            .iter()
            .any(|i| matches!(i, Inline::Span(_) | Inline::Atomic(_))),
        Content::Empty => false,
    }
}

/// Whether a box paints in its stop's positioned layer, or a column would
/// send something it holds there: an overlay, or a block that rises in
/// flow, through blocks that are no stop and clip nothing (`enter_stop`).
/// Chromium paints those over the flow of every block before them, so an
/// overlay before has to leave its block too, else that block's lift puts
/// it over them.
pub(super) fn paints_later(b: &LayoutBox<'_>) -> bool {
    rises(&b.style) || holds_layer(b)
}

fn holds_layer(b: &LayoutBox<'_>) -> bool {
    let style = &*b.style;
    let keeps = b.kind == BoxKind::Block
        && style.position == Position::Static
        && style.z_index.is_none()
        && !boxes::is_context_at_auto(style)
        && style.overflow_x == eldur_css::Overflow::Visible
        && style.overflow_y == eldur_css::Overflow::Visible;
    keeps
        && matches!(&b.content, Content::Blocks(kids) if kids.iter().any(|k| {
            is_out_of_flow(&k.style) || rises_in_flow(&k.style) || holds_layer(k)
        }))
}

/// The box a `position: absolute` or `fixed` descendant is placed against.
pub(super) struct ContainingBlock {
    node: Option<NodeId>,
    border: Sides<BorderSide>,
    /// Each overlay and its source comment, in document order.
    pub overlays: Vec<(Option<String>, Object)>,
    /// The stop its overlays may go to, and its HTML id and hint, to claim
    /// the id they place themselves by when one does.
    pub hoist: Option<(usize, Option<String>, String)>,
    /// The id claimed for it.
    pub id: Option<String>,
    /// It or an item around it clips, and so clips its overlays.
    pub clipped: bool,
}

impl ContainingBlock {
    pub(super) fn initial() -> Self {
        Self {
            node: None,
            // The viewport has no border, so the initial style stands in.
            border: ComputedStyle::default().border,
            overlays: Vec::new(),
            hoist: None,
            id: None,
            clipped: false,
        }
    }

    pub(super) fn of(node: Option<NodeId>, style: &ComputedStyle) -> Self {
        Self {
            node,
            border: style.border.clone(),
            overlays: Vec::new(),
            hoist: None,
            id: None,
            clipped: false,
        }
    }
}

/// The in-flow children of a flex or grid container and the out-of-flow
/// ones, which its layouts must not see. A block container's stay in order:
/// [`Emitter::column`] leaves a slot where each one was.
pub(super) fn split_out_of_flow<'c, 'l>(
    b: &'c LayoutBox<'l>,
) -> (Cow<'c, [LayoutBox<'l>]>, Vec<&'c LayoutBox<'l>>) {
    let Content::Blocks(children) = &b.content else {
        return (Cow::Borrowed(&[]), Vec::new());
    };
    let is_container = matches!(b.kind, BoxKind::Flex | BoxKind::Grid);
    if !is_container || !children.iter().any(|c| is_out_of_flow(&c.style)) {
        return (Cow::Borrowed(children), Vec::new());
    }
    (
        Cow::Owned(
            children
                .iter()
                .filter(|c| !is_out_of_flow(&c.style))
                .cloned()
                .collect(),
        ),
        children
            .iter()
            .filter(|c| is_out_of_flow(&c.style))
            .collect(),
    )
}

/// How far a slot is from the item a box's static position is relative to.
/// Reads every `x` or `y` on the way, so the binding follows layout.
pub(super) fn static_place_functions(root: &mut Object, hoisted: bool) {
    for (name, axis) in [("staticX", "x"), ("staticY", "y")] {
        root.members.push(Member::Function {
            name: name.to_owned(),
            params: vec!["item".to_owned(), "block".to_owned()],
            body: vec![
                "let at = 0".to_owned(),
                format!("for (; item && item !== block; item = item.parent) at += item.{axis}"),
                "return at".to_owned(),
            ],
        });
    }
    if !hoisted {
        return;
    }
    // A hoisted overlay's frame lies where its block is painted, so it adds
    // the relative offsets on the way: the converter's, which an item names
    // (`eldurShift`), and those the runtime's rules add, which it lists.
    root.members.push(Member::PropertyDecl {
        ty: "var".to_owned(),
        name: SHIFTS_PROPERTY.to_owned(),
        value: Some(Value::expr("[]")),
        readonly: false,
        required: false,
    });
    let shift = super::transform::SHIFT_NAME;
    for (name, axis) in [("shiftX", "x"), ("shiftY", "y")] {
        root.members.push(Member::Function {
            name: name.to_owned(),
            params: vec!["item".to_owned(), "block".to_owned()],
            body: vec![
                "let at = 0".to_owned(),
                format!("const added = {ROOT_ID}.{SHIFTS_PROPERTY}"),
                format!(
                    "for (; item && item !== block; item = item.parent) {{ if (item.{shift}) at += item.{shift}.{axis}; else for (let i = 0; i < added.length; ++i) if (added[i][0] === item) at += added[i][1].{axis} }}"
                ),
                "return at".to_owned(),
            ],
        });
    }
}

/// The relative offsets the runtime's rules add, as `[item, Translate]`.
const SHIFTS_PROPERTY: &str = "eldurShifts";

/// Whether a box has text somewhere in flow that wraps at the width it gets.
fn has_text(b: &LayoutBox<'_>) -> bool {
    match &b.content {
        Content::Inline(_) => matches!(
            b.style.white_space,
            WhiteSpace::Normal | WhiteSpace::PreWrap | WhiteSpace::PreLine
        ),
        Content::Blocks(children) => children
            .iter()
            .any(|c| !is_out_of_flow(&c.style) && has_text(c)),
        Content::Empty => false,
    }
}

/// A `width` or `height` against the containing block's padding box.
fn overlay_size(l: &eldur_css::Length, extra: f32, base: &str) -> Value {
    match l.as_px() {
        Some(px) => number(px + extra),
        None if extra == 0.0 => Value::Expr(length_expr(l, base)),
        None => Value::Expr(format!(
            "{} + {}",
            length_expr(l, base),
            fmt_number(round(extra))
        )),
    }
}

/// A set `width` or `height` held between its `min-` and `max-`, the
/// minimum winning over the maximum (CSS 2.2 §10.4, §10.7).
fn clamped_size(
    l: &eldur_css::Length,
    (min, max): (&Size, &Size),
    extra: f32,
    base: &str,
) -> Value {
    fn bound(s: &Size) -> Option<&eldur_css::Length> {
        match s {
            Size::Length(b) => Some(b),
            _ => None,
        }
    }
    let (min, max) = (bound(min).filter(|b| b.as_px() != Some(0.0)), bound(max));
    if min.is_none() && max.is_none() {
        return overlay_size(l, extra, base);
    }
    let px = |b: Option<&eldur_css::Length>| b.map_or(Some(None), |b| b.as_px().map(Some));
    if let (Some(size), Some(max), Some(min)) = (l.as_px(), px(max), px(min)) {
        let size = max.map_or(size, |max| size.min(max));
        return number(min.map_or(size, |min| size.max(min)) + extra);
    }
    let expr = |b: &eldur_css::Length| match b.as_px() {
        Some(px) => fmt_number(round(px + extra)),
        None if extra == 0.0 => length_expr(b, base),
        None => format!("{} + {}", length_expr(b, base), fmt_number(round(extra))),
    };
    let mut size = expr(l);
    if let Some(max) = max {
        size = format!("Math.min({size}, {})", expr(max));
    }
    if let Some(min) = min {
        size = format!("Math.max({size}, {})", expr(min));
    }
    Value::Expr(size)
}

fn margin_px(margin: &LengthAuto) -> f32 {
    match margin {
        LengthAuto::Length(l) => l.as_px().unwrap_or(0.0),
        LengthAuto::Auto => 0.0,
    }
}

/// Offsets on one axis: `start` is `left`/`top`, `end` is `right`/`bottom`.
/// `base` is the padding box's length on the axis.
#[allow(clippy::too_many_arguments)]
fn place(
    obj: &mut Object,
    (coordinate, start_name, end_name, size, base): (&str, &str, &str, &str, &str),
    (start, end): (&LengthAuto, &LengthAuto),
    (start_margin, end_margin): (&LengthAuto, &LengthAuto),
    (start_border, end_border): (f32, f32),
    definite: bool,
    static_place: Option<(&StaticPlace, f32)>,
) {
    let (start_extra, end_extra) = (
        margin_px(start_margin) + start_border,
        margin_px(end_margin) + end_border,
    );
    let with_extra = |l: &eldur_css::Length, extra: f32| match l.as_px() {
        Some(px) => number(px + extra),
        None if extra == 0.0 => Value::Expr(length_expr(l, base)),
        None => Value::Expr(format!(
            "{} + {}",
            length_expr(l, base),
            fmt_number(round(extra))
        )),
    };
    let is_auto = |m: &LengthAuto| matches!(m, LengthAuto::Auto);
    match (start, end) {
        // Both offsets, a size and `auto` margins: centred between them
        // (CSS 2.2 §10.3.7).
        (LengthAuto::Length(s), LengthAuto::Length(e))
            if definite && is_auto(start_margin) && is_auto(end_margin) =>
        {
            let offset = |l: &eldur_css::Length| match l.as_px() {
                Some(px) => fmt_number(round(px)),
                None => length_expr(l, base),
            };
            obj.set(
                coordinate,
                Value::expr(format!(
                    "{start_border} + ({base} - {size} + {} - {}) / 2",
                    offset(s),
                    offset(e)
                )),
            );
        }
        (LengthAuto::Length(s), LengthAuto::Length(e)) if !definite => {
            obj.set(
                &format!("anchors.{start_name}"),
                Value::expr(format!("parent.{start_name}")),
            );
            obj.set(
                &format!("anchors.{end_name}"),
                Value::expr(format!("parent.{end_name}")),
            );
            obj.set(
                &format!("anchors.{start_name}Margin"),
                with_extra(s, start_extra),
            );
            obj.set(
                &format!("anchors.{end_name}Margin"),
                with_extra(e, end_extra),
            );
        }
        (LengthAuto::Length(s), _) => {
            obj.set(coordinate, with_extra(s, start_extra));
        }
        (LengthAuto::Auto, LengthAuto::Length(e)) => {
            obj.set(
                &format!("anchors.{end_name}"),
                Value::expr(format!("parent.{end_name}")),
            );
            obj.set(
                &format!("anchors.{end_name}Margin"),
                with_extra(e, end_extra),
            );
        }
        // Its static position: where its slot is, as if it were in flow.
        (LengthAuto::Auto, LengthAuto::Auto) => {
            if let Some((place, flow_margin)) = static_place {
                let function = if coordinate == "x" {
                    "staticX"
                } else {
                    "staticY"
                };
                let read = format!("{ROOT_ID}.{function}({}, {})", place.slot, place.from);
                let margin = flow_margin + margin_px(start_margin);
                obj.set(
                    coordinate,
                    Value::expr(if margin == 0.0 {
                        read
                    } else {
                        format!("{read} + {}", fmt_number(round(margin)))
                    }),
                );
            }
        }
    }
}
