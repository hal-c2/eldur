//! Form controls → Qt Quick Controls (html-elements.md, Forms).
//!
//! The Basic style's own look is replaced by the element's CSS: its
//! `background`, padding and font. What CSS cannot reach in a browser either
//! (the check mark, the slider's handle) is drawn like Chromium draws it.

use std::collections::BTreeMap;

use eldur_css::{
    BorderSide, BorderStyle, BoxSizing, ComputedStyle, Display, Length, Rgba, Size, StyleMap,
    TextAlign, TextDecorationLine, WhiteSpace,
};
use eldur_dom::{Document, NodeId};
use eldur_js::TargetKind;
use eldur_qml::{Member, Object, Value};

use super::accessible::{self, Reading};
use super::flow::{Emitted, MarginSet};

use super::units::{color, number, qml_color, round};
use super::{Emitter, Target};
use crate::boxes::{Content, Inline, LayoutBox, describe};

/// Chromium's accent for `accent-color: auto`.
const ACCENT: Rgba = Rgba::new(0x00, 0x75, 0xff, 0xff);
/// The border of Chromium's native progress and meter tracks.
const PROGRESS_BORDER: Rgba = Rgba::new(0xb2, 0xb2, 0xb2, 0xff);
const METER_BORDER: Rgba = Rgba::new(0xcb, 0xcb, 0xcb, 0xff);
/// The UA's `::placeholder` colour, which eldur_css's UA sheet does not set.
const PLACEHOLDER: Rgba = Rgba::new(0x75, 0x75, 0x75, 0xff);
const NATIVE_BORDER: Rgba = Rgba::new(0x76, 0x76, 0x76, 0xff);
const TRACK: Rgba = Rgba::new(0xef, 0xef, 0xef, 0xff);
/// A file input's selector button: 1px padding and a 2px border on each
/// side, and its `margin-inline-end` before the names (Chromium's UA sheet).
const FILE_BUTTON_ROOM: f32 = 6.0;
const FILE_BUTTON_SIDES: f64 = 16.0;
const FILE_BUTTON_GAP: f64 = 4.0;
/// The size a file input's zero is measured at (see `file_input`).
const FILE_MEASURE: f64 = 1000.0;
/// Chromium's disabled selector button, read from its pixels.
const FILE_DISABLED_FILL: Rgba = Rgba::new(0xee, 0xee, 0xee, 0xff);
const FILE_DISABLED_BORDER: Rgba = Rgba::new(0xd0, 0xd0, 0xd0, 0xff);
const FILE_DISABLED_TEXT: &str = "#ababab";
/// Scrollbar room a `<textarea>` keeps beside its `cols`.
const TEXTAREA_SCROLLBAR: f32 = 15.0;
/// Room for the drop-down arrow, which CSS padding does not include.
const ARROW_ROOM: f32 = 18.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Control {
    Text,
    TextArea,
    Number,
    Range,
    CheckBox,
    Radio,
    Button {
        submit: bool,
        reset: bool,
    },
    /// `<input type=file>`: a button that opens a `FileDialog`.
    File,
    Select,
    Progress,
    Meter,
}

impl Control {
    fn target_kind(self) -> TargetKind {
        match self {
            Self::Text => TargetKind::TextField,
            Self::TextArea => TargetKind::TextArea,
            Self::Number | Self::Range => TargetKind::Range,
            Self::CheckBox => TargetKind::CheckBox,
            Self::Radio => TargetKind::RadioButton,
            Self::Button { .. } => TargetKind::Button,
            Self::File => TargetKind::File,
            Self::Select => TargetKind::ComboBox,
            Self::Progress | Self::Meter => TargetKind::Progress,
        }
    }

    fn is_toggle(self) -> bool {
        matches!(self, Self::CheckBox | Self::Radio)
    }

    fn is_clickable(self) -> bool {
        self.is_toggle() || matches!(self, Self::Button { .. } | Self::File)
    }
}

pub(crate) fn classify(doc: &Document, node: NodeId) -> Option<Control> {
    let element = doc.element(node)?;
    if !element.is_html() {
        return None;
    }
    match element.local_name() {
        "input" => {
            let ty = element.attr("type").unwrap_or("text").to_ascii_lowercase();
            Some(match ty.as_str() {
                "number" => Control::Number,
                "range" => Control::Range,
                "checkbox" => Control::CheckBox,
                "radio" => Control::Radio,
                "submit" | "image" => Control::Button {
                    submit: true,
                    reset: false,
                },
                "reset" => Control::Button {
                    submit: false,
                    reset: true,
                },
                "button" => Control::Button {
                    submit: false,
                    reset: false,
                },
                "file" => Control::File,
                _ => Control::Text,
            })
        }
        "button" => {
            let ty = element
                .attr("type")
                .unwrap_or("submit")
                .to_ascii_lowercase();
            Some(Control::Button {
                submit: ty != "button" && ty != "reset",
                reset: ty == "reset",
            })
        }
        "textarea" => Some(Control::TextArea),
        "select" => Some(Control::Select),
        "progress" => Some(Control::Progress),
        "meter" => Some(Control::Meter),
        _ => None,
    }
}

/// What a `<form>` needs once all its controls are emitted.
#[derive(Debug, Default)]
pub(crate) struct Form {
    /// Text fields (`onAccepted`) that submit it implicitly.
    pub accepting: Vec<String>,
    /// Submit buttons (`onClicked`).
    pub submitters: Vec<String>,
    pub reset_buttons: Vec<String>,
    /// Statements restoring each control's initial state.
    pub reset: Vec<String>,
}

/// The form owning `node`: its `form` attribute, else its nearest ancestor.
fn form_owner(doc: &Document, node: NodeId) -> Option<NodeId> {
    if let Some(id) = doc.element(node).and_then(|e| e.attr("form")) {
        return doc.element_by_id(id);
    }
    doc.ancestors(node)
        .find(|&a| doc.element(a).is_some_and(|e| e.local_name() == "form"))
}

/// The control a `<label>` is for (HTML §4.10.4): its `for` target, else
/// its first labelable descendant.
pub(crate) fn labeled_control(doc: &Document, label: NodeId) -> Option<NodeId> {
    let element = doc.element(label)?;
    if !element.is_html() || element.local_name() != "label" {
        return None;
    }
    match element.attr("for") {
        Some(id) => doc.element_by_id(id).filter(|&n| labelable(doc, n)),
        None => doc
            .descendants(label)
            .find(|&n| n != label && labelable(doc, n)),
    }
}

/// A hidden input is a control here but no labelable element (HTML
/// §4.10.2), so it is no label's control.
fn labelable(doc: &Document, node: NodeId) -> bool {
    classify(doc, node).is_some()
        && !doc.element(node).is_some_and(|e| {
            e.local_name() == "input"
                && e.attr("type")
                    .is_some_and(|t| t.eq_ignore_ascii_case("hidden"))
        })
}

/// Text in `obj` drawn in the button's own colour follows the palette, which
/// scripts and hover states change.
fn recolor(obj: &mut Object, own: &Value, to: &Value) {
    for member in &mut obj.members {
        if let Member::Child(child) = member {
            if child.type_name == "Text" && child.get("color") == Some(own) {
                child.set("color", to.clone());
            }
            recolor(child, own, to);
        }
    }
}

/// `control`'s `Accessible.name` from ARIA, then its `<label>`s
/// ([`accessible::label_name`]).
fn label_text(doc: &Document, styles: &StyleMap, control: NodeId) -> Option<String> {
    accessible::aria_name(doc, styles, control)
        .or_else(|| accessible::label_name(doc, styles, control, false))
}

fn attr_f64(doc: &Document, node: NodeId, name: &str) -> Option<f64> {
    doc.element(node)?
        .attr(name)?
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
}

pub(super) fn line_box(style: &ComputedStyle) -> Option<f32> {
    match style.line_height {
        eldur_css::LineHeight::Normal => None,
        eldur_css::LineHeight::Number(n) => Some(n * style.font_size),
        eldur_css::LineHeight::Px(px) => Some(px),
    }
}

/// A family's numbers for sizing a control, in em, measured in Chromium: what each
/// `size` or `cols` counts, what a font's widest glyph adds once, and the line
/// gap `line-height: normal` rounds in. Hinted advances run wider below
/// [`SMALL_FONT`], which is where the UA's 13.33px sits. Right where the page
/// reaches the faces it was measured on (layout.md §1.3).
struct ControlFont {
    names: &'static [&'static str],
    small: (f32, f32),
    large: (f32, f32),
    gap: f32,
}

const SMALL_FONT: f32 = 14.5;

/// The last entry is for any other name.
const CONTROL_FONTS: &[ControlFont] = &[
    ControlFont {
        names: &[
            "serif",
            "Times",
            "Times New Roman",
            "Georgia",
            "Liberation Serif",
        ],
        small: (0.555, 1.2),
        large: (0.555, 1.28),
        gap: 0.042,
    },
    ControlFont {
        names: &["monospace"],
        small: (0.6, 2.4),
        large: (0.6, 2.5),
        gap: 0.0,
    },
    ControlFont {
        names: &["Helvetica"],
        small: (0.555, 0.075),
        large: (0.555, 0.03),
        gap: 0.033,
    },
    ControlFont {
        names: &[],
        small: (0.6, 1.275),
        large: (0.582, 1.28),
        gap: 0.033,
    },
];

/// The name `CONTROL_FONTS` goes by: Chromium sizes a control by how the page
/// spells the font, not only by the face it reaches.
fn named_family(families: &[String]) -> String {
    for family in families {
        let generic = match family.as_str() {
            "-apple-system" | "BlinkMacSystemFont" => continue,
            "system-ui" | "ui-sans-serif" | "ui-rounded" => "sans-serif",
            "ui-serif" => "serif",
            "ui-monospace" => "monospace",
            other => other,
        };
        return generic.to_owned();
    }
    "serif".to_owned()
}

fn control_font(style: &ComputedStyle) -> (f32, f32, f32) {
    let family = named_family(&style.font_family);
    let font = CONTROL_FONTS
        .iter()
        .find(|f| f.names.contains(&family.as_str()) || f.names.is_empty())
        .expect("the last entry takes any name");
    let (avg, extra) = if style.font_size < SMALL_FONT {
        font.small
    } else {
        font.large
    };
    (avg, extra, font.gap)
}

/// `CONTROL_FONTS` for the runtime's created controls, so there is one table.
pub(crate) fn control_fonts_json() -> String {
    let rows: Vec<String> = CONTROL_FONTS
        .iter()
        .map(|f| {
            let names: Vec<String> = f.names.iter().map(|n| js_string(n)).collect();
            format!(
                "{{\"names\":[{}],\"small\":[{},{}],\"large\":[{},{}],\"gap\":{}}}",
                names.join(","),
                f.small.0,
                f.small.1,
                f.large.0,
                f.large.1,
                f.gap
            )
        })
        .collect();
    format!("[{}]", rows.join(","))
}

/// A control's line at `line-height: normal`: Chromium rounds ascent, descent
/// and line gap each.
pub(super) fn normal_line(style: &ComputedStyle) -> f32 {
    super::fonts::normal_line(style)
}

/// The `<input>` content width: `size` average glyphs and the widest one's excess.
fn input_width(style: &ComputedStyle, size: f32) -> f32 {
    let (avg, extra, _) = control_font(style);
    (size * avg + extra) * style.font_size
}

/// How much wider Chromium's text runs than Qt's whole-pixel font of the same size.
pub(super) fn text_scale(style: &ComputedStyle) -> f32 {
    style.font_size / style.font_size.round().max(1.0)
}

/// What Chromium's theme paints while the page leaves a control's border and
/// background to the UA sheet (a browser's `appearance: auto`): a one-pixel
/// rounded line along the border box, whatever `2px outset` the sheet computes
/// to. The rest of the border's width stays as room, so the box keeps its size.
fn with_native_box(style: &ComputedStyle, control: Control) -> Option<ComputedStyle> {
    if style.author_background || style.author_border {
        return None;
    }
    let (extra, background) = match control {
        Control::Button { .. } => (true, style.background_color),
        Control::Text | Control::Number | Control::TextArea => (true, style.background_color),
        // Its own text box carries its vertical room, with two pixels aside.
        Control::Select => (false, Rgba::WHITE),
        _ => return None,
    };
    let mut native = style.clone();
    native.background_color = background;
    let room = |side: &BorderSide| side.width.max(1.0) - 1.0;
    let grow = |l: &Length, by: f32| Length::px(l.as_px().unwrap_or(0.0) + by);
    if extra {
        native.padding.top = grow(&style.padding.top, room(&style.border.top));
        native.padding.bottom = grow(&style.padding.bottom, room(&style.border.bottom));
        native.padding.left = grow(&style.padding.left, room(&style.border.left));
        native.padding.right = grow(&style.padding.right, room(&style.border.right));
    } else {
        native.padding.left = grow(&style.padding.left, 2.0);
        native.padding.right = grow(&style.padding.right, 2.0);
    }
    let side = BorderSide {
        width: 1.0,
        style: BorderStyle::Solid,
        color: NATIVE_BORDER,
        explicit_color: Some(NATIVE_BORDER),
        explicit_width: Some(1.0),
    };
    native.border.top = side;
    native.border.right = side;
    native.border.bottom = side;
    native.border.left = side;
    // Chromium's theme rounds a button more than a field: its corner's grey
    // is Qt's at radius 3 (button_corner_e2e), a field's at radius 2.
    let radius = eldur_css::LengthPercentage::px(match control {
        Control::Button { .. } => 3.0,
        _ => 2.0,
    });
    native.border_radius = eldur_css::Corners {
        top_left: radius,
        top_right: radius,
        bottom_right: radius,
        bottom_left: radius,
    };
    Some(native)
}

/// Whole pixels: a fractional `font.pointSize` is rounded to one when the font
/// is loaded, and `font.pixelSize` is an int, so Qt has no 13.33px glyphs.
fn set_font(obj: &mut Object, style: &ComputedStyle) {
    obj.set("font.family", super::fonts::family_value(style));
    obj.set(
        "font.pixelSize",
        Value::Number(f64::from(style.font_size).round().max(1.0)),
    );
    if style.font_weight != 400 {
        obj.set("font.weight", Value::Number(f64::from(style.font_weight)));
    }
    if style.font_style != eldur_css::FontStyle::Normal {
        obj.set("font.italic", true);
    }
}

/// The colour of a checked or filled control.
fn accent(style: &ComputedStyle) -> Rgba {
    style.accent_color.resolve(style.color).unwrap_or(ACCENT)
}

fn object_value(obj: Object) -> Value {
    Value::Object(Box::new(obj))
}

impl Emitter<'_, '_> {
    /// Every control has an id: labels, radio groups and form resets refer
    /// to it, possibly before it is emitted.
    pub(super) fn control_id(&mut self, node: NodeId) -> String {
        if let Some(id) = self.control_ids.get(&node) {
            return id.clone();
        }
        let base = self
            .doc
            .element(node)
            .and_then(|e| e.id().or(e.attr("name")).map(str::to_owned))
            .or_else(|| {
                self.doc
                    .element(node)
                    .map(|e| format!("{} control", e.local_name()))
            })
            .unwrap_or_else(|| "control".to_owned());
        let id = self.ids.claim(&base);
        self.control_ids.insert(node, id.clone());
        id
    }

    pub(super) fn has_tapped_label(&self, label: NodeId) -> bool {
        self.tapped_labels.contains(&label)
    }

    /// A `<label>` focuses or toggles its control when tapped. A tap on the
    /// control itself never reaches this handler: the control takes the
    /// press, and `TapHandler` gives up when another item grabs the point.
    pub(super) fn label_tap(&mut self, obj: &mut Object, node: Option<NodeId>) {
        let Some(label) = node else { return };
        let Some(control) = labeled_control(self.doc, label) else {
            return;
        };
        let Some(kind) = classify(self.doc, control) else {
            return;
        };
        self.tapped_labels.insert(label);
        let id = self.control_id(control);
        let action = if kind.is_clickable() {
            format!("{id}.click();")
        } else {
            format!("{id}.forceActiveFocus();")
        };
        // The label's own click comes first, and can keep the control's away.
        let body = if self.by_path {
            format!(
                "if ({id}.enabled) Eldur.afterTap(eventPoint, function () {{ Eldur.labelled({id}); }});"
            )
        } else {
            format!("if ({id}.enabled) {{ {action} }}")
        };
        let mut tap = Object::new("TapHandler");
        tap.members.push(Member::Handler {
            name: "onTapped".to_owned(),
            params: vec!["eventPoint".to_owned(), "button".to_owned()],
            body: vec![body],
        });
        obj.push_child(tap);
        // Chromium has a label no name of its own, or leaves it out of the
        // tree: it names its control, which is what is met. A label that is
        // one `Text` is read as its text.
        if obj.get("text").is_none()
            && !obj.members.iter().any(
                |m| matches!(m, Member::Property { name, .. } if name.starts_with("Accessible.")),
            )
        {
            obj.set("Accessible.ignored", true);
        }
    }

    /// Labels that became part of a paragraph's `Text` have no object to
    /// handle a tap.
    pub(super) fn report_inline_labels(&mut self) {
        let labels: Vec<NodeId> = self
            .doc
            .descendants(self.doc.root())
            .filter(|&n| labeled_control(self.doc, n).is_some())
            .filter(|n| !self.tapped_labels.contains(n))
            .collect();
        for label in labels {
            let line = crate::boxes::node_line(self.doc, label);
            self.diags.info(
                "html",
                line,
                format!(
                    "{} is inline, part of its paragraph's text: tapping it does not reach its control",
                    describe(self.doc, label)
                ),
            );
        }
    }

    /// Reset buttons, added once every control of their form has said how
    /// to restore itself: the button may come first.
    pub(super) fn finish_resets(&mut self, root: &mut Object) {
        for form in self.forms.values() {
            for button in &form.reset_buttons {
                if let Some(obj) = crate::scripts::find_mut(root, button) {
                    crate::scripts::add_handler(obj, "onClicked", &[], form.reset.clone());
                }
            }
        }
    }

    pub(super) fn control(
        &mut self,
        b: &LayoutBox<'_>,
        node: NodeId,
        control: Control,
        line: Option<u32>,
    ) -> Emitted {
        self.plain_control = self.plain_edges.contains(&node);
        let native = with_native_box(&b.style, control);
        let style = native.as_ref().unwrap_or(&*b.style);
        let id = self.control_id(node);
        let reset = form_owner(self.doc, node);
        self.force_paint = self.sticky.contains(&node);
        let mut obj = match control {
            Control::Text => self.text_field(node, style, &id, reset, line),
            Control::TextArea => self.text_area(node, style, &id, reset, line),
            Control::Number => self.spin_box(node, style, &id, reset, line),
            Control::Range => self.slider(node, &id, reset),
            Control::CheckBox | Control::Radio => self.toggle(node, style, control, &id, reset),
            Control::Button { .. } => {
                // Positioned, it is the containing block of what it holds
                // out of flow (CSS 2 §10.1), which then follows it.
                let outer = crate::boxes::is_containing_block(&b.style).then(|| {
                    let mut own = super::lists::ContainingBlock::of(Some(node), &b.style);
                    own.clipped = self.clipped;
                    let hideable = std::mem::replace(&mut self.hideable_ancestor, false);
                    (std::mem::replace(&mut self.abs_block, own), hideable)
                });
                let outer_button = std::mem::replace(
                    &mut self.button_block,
                    outer.is_some().then_some((node, None)),
                );
                let drawn = !matches!(b.content, Content::Empty);
                let mut button = self.button(node, style, &id, drawn, line);
                match &b.content {
                    Content::Inline(items) => {
                        // A height counted from the label's lines
                        // (`label_lines`) names a label that is gone: it
                        // follows the line that takes its place.
                        let counted = match button.get("contentItem") {
                            Some(Value::Object(label)) => label.id.clone(),
                            _ => None,
                        };
                        let label = self.button_lines(b, items, &id, line);
                        button.set("contentItem", object_value(label));
                        if let Some(label_id) = counted
                            && matches!(button.get("implicitHeight"),
                                Some(Value::Expr(e)) if e.contains(&format!("{label_id}.lineCount")))
                        {
                            button.set(
                                "implicitHeight",
                                Value::expr(
                                    "contentItem.implicitHeight + topPadding + bottomPadding",
                                ),
                            );
                        }
                    }
                    Content::Blocks(inside) => {
                        let label = self.button_inside(inside, &id);
                        button.set("contentItem", object_value(label));
                        // Its boxes are as big as they are, not one line of its
                        // font (whose text scale is for its own label); a set
                        // height still wins.
                        button.set(
                            "implicitWidth",
                            Value::expr("contentItem.implicitWidth + leftPadding + rightPadding"),
                        );
                        let fixed = matches!(&style.height, Size::Length(h) if h.as_px().is_some());
                        if !fixed {
                            button.set(
                                "implicitHeight",
                                Value::expr(
                                    "contentItem.implicitHeight + topPadding + bottomPadding",
                                ),
                            );
                        }
                    }
                    Content::Empty => {}
                }
                // The button holds its overlays, so it is what they lift.
                self.whole_inside = std::mem::replace(&mut self.button_block, outer_button)
                    .and_then(|(_, lift)| lift);
                if let Some((outer, hideable)) = outer {
                    let own = std::mem::replace(&mut self.abs_block, outer);
                    self.hideable_ancestor = hideable;
                    super::push_overlays(&mut button, own.overlays);
                }
                button
            }
            Control::Select => self.combo_box(node, style, &id, reset, line),
            Control::File => self.file_input(node, style, &id, reset, line),
            Control::Progress | Control::Meter => self.progress(node, style, control, &id, line),
        };
        self.force_paint = false;
        if let Control::Button {
            submit,
            reset: is_reset,
        } = control
            && let Some(form) = reset
        {
            let entry = self.forms.entry(form).or_default();
            if submit {
                entry.submitters.push(id.clone());
            }
            if is_reset {
                entry.reset_buttons.push(id.clone());
            }
        }
        let element = self.doc.element(node);
        if element.is_some_and(|e| e.has_attr("disabled")) || self.in_disabled_fieldset(node) {
            obj.set("enabled", false);
        }
        if let Some(name) = element.and_then(|e| e.attr("name")) {
            obj.members.push(Member::PropertyDecl {
                ty: "string".to_owned(),
                name: "name".to_owned(),
                value: Some(Value::string(name)),
                readonly: false,
                required: false,
            });
        }
        if let Some(text) = label_text(self.doc, self.styles, node) {
            obj.set("Accessible.name", Value::String(text));
        }

        // The TextArea scrolls inside a ScrollView that takes the layout
        // position; everything above belongs to the TextArea itself.
        let wanted = self.wanted.contains(&node);
        let mut outer = if control == Control::TextArea && !wanted {
            self.scrolling(obj, node, style)
        } else {
            obj
        };
        if outer.id.is_none() {
            outer.id = Some(id.clone());
        }
        if let Some(html_id) = element.and_then(|e| e.id()) {
            self.fragment_target(html_id, &id);
        }
        if wanted {
            if let Some(html_id) = element.and_then(|e| e.id()) {
                outer.set("objectName", Value::string(html_id));
            }
            self.targets.insert(
                node,
                Target {
                    qml_id: id,
                    kind: control.target_kind(),
                },
            );
        }
        self.visibility(&mut outer, &b.style);
        let mt = self.vertical_margin(&style.margin.top, line);
        let mb = self.vertical_margin(&style.margin.bottom, line);
        Emitted {
            obj: outer,
            top: MarginSet::of(mt),
            bottom: MarginSet::of(mb),
            collapse_through: false,
            top_cases: None,
            bottom_cases: None,
        }
    }

    /// The element's box as the control's `background` (and the control's
    /// padding from its insets), so the Basic style's look never shows.
    fn apply_box(&mut self, obj: &mut Object, style: &ComputedStyle, line: Option<u32>) -> f32 {
        let mut deco = self.decoration(style, true, line);
        deco.plain_edges = self.plain_control;
        let insets = deco.insets;
        let mut background = self.wrap(style, &deco, true, None, false, line);
        // The control sizes its background; the insets are its padding.
        background.members.retain(
            |m| !matches!(m, Member::Property { name, .. } if name.starts_with("implicit")),
        );
        obj.set("background", object_value(background));
        obj.set("topPadding", number(insets.top));
        obj.set("rightPadding", number(insets.right));
        obj.set("bottomPadding", number(insets.bottom));
        obj.set("leftPadding", number(insets.left));
        insets.vertical()
    }

    /// `line-height` has no equivalent on text controls, so it decides the
    /// control's height instead, as it decides a browser's.
    fn line_height_implicit(&mut self, obj: &mut Object, style: &ComputedStyle, vertical: f32) {
        // A template has no layout slot to say a fixed height: only this does.
        if let Size::Length(height) = &style.height
            && let Some(height) = height.as_px()
        {
            let extra = match style.box_sizing {
                BoxSizing::BorderBox => 0.0,
                BoxSizing::ContentBox => vertical,
            };
            obj.set("implicitHeight", Value::Number(round(height + extra)));
            return;
        }
        let lh = line_box(style).unwrap_or_else(|| normal_line(style));
        obj.set("implicitHeight", Value::Number(round(lh + vertical)));
    }

    fn text_align(obj: &mut Object, style: &ComputedStyle) {
        let align = match style.text_align {
            TextAlign::Right | TextAlign::End => Some("Text.AlignRight"),
            TextAlign::Center => Some("Text.AlignHCenter"),
            _ => None,
        };
        if let Some(a) = align {
            obj.set("horizontalAlignment", Value::expr(a));
        }
    }

    fn placeholder(&mut self, obj: &mut Object, node: NodeId) {
        let Some(element) = self.doc.element(node) else {
            return;
        };
        let Some(text) = element.attr("placeholder") else {
            return;
        };
        obj.set("placeholderText", Value::string(text));
        let styled = self
            .styles
            .computed(node)
            .and_then(|s| s.placeholder.as_deref());
        obj.set(
            "placeholderTextColor",
            color(styled.map_or(PLACEHOLDER, |s| s.color)),
        );
    }

    fn text_field(
        &mut self,
        node: NodeId,
        style: &ComputedStyle,
        id: &str,
        form: Option<NodeId>,
        line: Option<u32>,
    ) -> Object {
        let element = self.doc.element(node);
        let ty = element
            .and_then(|e| e.attr("type"))
            .unwrap_or("text")
            .to_ascii_lowercase();
        let mut obj = Object::new("TextField");
        let value = element.and_then(|e| e.attr("value")).unwrap_or("");
        if !value.is_empty() {
            obj.set("text", Value::string(value));
        }
        obj.set("color", color(style.color));
        set_font(&mut obj, style);
        Self::text_align(&mut obj, style);
        obj.set("verticalAlignment", Value::expr("TextInput.AlignVCenter"));
        let vertical = self.apply_box(&mut obj, style, line);
        self.line_height_implicit(&mut obj, style, vertical);
        let insets = self.insets(style, line);
        let size = attr_f64(self.doc, node, "size")
            .filter(|s| *s > 0.0)
            .unwrap_or(20.0);
        obj.set(
            "implicitWidth",
            Value::Number(round(input_width(style, size as f32) + insets.horizontal())),
        );
        self.placeholder(&mut obj, node);
        match ty.as_str() {
            "password" => {
                obj.set("echoMode", Value::expr("TextInput.Password"));
            }
            "email" => {
                obj.set("inputMethodHints", Value::expr("Qt.ImhEmailCharactersOnly"));
            }
            "tel" => {
                obj.set(
                    "inputMethodHints",
                    Value::expr("Qt.ImhDialableCharactersOnly"),
                );
            }
            "url" => {
                obj.set("inputMethodHints", Value::expr("Qt.ImhUrlCharactersOnly"));
            }
            "text" | "search" | "hidden" => {}
            other => self.diags.warning(
                "html",
                line,
                format!("`<input type={other}>` has no picker yet; it is a plain text field"),
            ),
        }
        if element.is_some_and(|e| e.has_attr("readonly")) {
            obj.set("readOnly", true);
        }
        if let Some(max) = attr_f64(self.doc, node, "maxlength").filter(|m| *m >= 0.0) {
            obj.set("maximumLength", Value::Number(max.trunc()));
        }
        if let Some(form) = form {
            let entry = self.forms.entry(form).or_default();
            entry.accepting.push(id.to_owned());
            entry
                .reset
                .push(format!("{id}.text = {};", js_string(value)));
        }
        obj
    }

    fn text_area(
        &mut self,
        node: NodeId,
        style: &ComputedStyle,
        id: &str,
        form: Option<NodeId>,
        line: Option<u32>,
    ) -> Object {
        let mut obj = Object::new("TextArea");
        // The first newline right after the start tag is not content
        // (HTML §13.2.6.4.7), and html5ever already dropped it.
        let value = self.doc.text_content(node);
        if !value.is_empty() {
            obj.set("text", Value::string(value.as_str()));
        }
        obj.set("color", color(style.color));
        set_font(&mut obj, style);
        Self::text_align(&mut obj, style);
        obj.set("wrapMode", Value::expr("TextEdit.Wrap"));
        self.apply_box(&mut obj, style, line);
        self.placeholder(&mut obj, node);
        let element = self.doc.element(node);
        if element.is_some_and(|e| e.has_attr("readonly")) {
            obj.set("readOnly", true);
        }
        if element.is_some_and(|e| e.has_attr("maxlength")) {
            self.diags.warning(
                "html",
                line,
                "`maxlength` on `<textarea>` is not enforced: TextArea has no such limit"
                    .to_owned(),
            );
        }
        if self.wanted.contains(&node) {
            // Scripts address the object that is laid out, so this one cannot
            // sit in a ScrollView: the runtime scrolls its text under the clip.
            obj.set("clip", true);
            crate::scripts::add_handler(
                &mut obj,
                "Component.onCompleted",
                &[],
                vec![format!("Eldur.scrollArea({id});")],
            );
            let (w, h) = self.text_area_size(node, style, line);
            obj.set("implicitWidth", number(w));
            obj.set("implicitHeight", number(h));
        }
        if let Some(form) = form {
            // Unless scripts want it, the TextArea sits in a ScrollView that
            // takes `id`; a reset writes the TextArea's own text.
            let target = if self.wanted.contains(&node) {
                id.to_owned()
            } else {
                let inner = self.ids.claim(&format!("{id} area"));
                obj.id = Some(inner.clone());
                inner
            };
            self.forms
                .entry(form)
                .or_default()
                .reset
                .push(format!("{target}.text = {};", js_string(&value)));
        }
        obj
    }

    fn text_area_size(
        &mut self,
        node: NodeId,
        style: &ComputedStyle,
        line: Option<u32>,
    ) -> (f32, f32) {
        let insets = self.insets(style, line);
        let rows = attr_f64(self.doc, node, "rows")
            .filter(|r| *r > 0.0)
            .unwrap_or(2.0);
        let cols = attr_f64(self.doc, node, "cols")
            .filter(|c| *c > 0.0)
            .unwrap_or(20.0);
        let lh = line_box(style).unwrap_or_else(|| normal_line(style));
        let (avg, _, _) = control_font(style);
        (
            cols as f32 * avg * style.font_size + TEXTAREA_SCROLLBAR + insets.horizontal(),
            rows as f32 * lh + insets.vertical(),
        )
    }

    fn scrolling(&mut self, area: Object, node: NodeId, style: &ComputedStyle) -> Object {
        let mut view = Object::new("ScrollView");
        let (w, h) = self.text_area_size(node, style, None);
        view.set("implicitWidth", number(w));
        view.set("implicitHeight", number(h));
        view.push_child(area);
        view
    }

    fn spin_box(
        &mut self,
        node: NodeId,
        style: &ComputedStyle,
        id: &str,
        form: Option<NodeId>,
        line: Option<u32>,
    ) -> Object {
        let mut obj = Object::new("SpinBox");
        let number_attr = |name| attr_f64(self.doc, node, name);
        let (min, max, step, value) = (
            number_attr("min"),
            number_attr("max"),
            number_attr("step"),
            number_attr("value"),
        );
        if [min, max, step, value]
            .iter()
            .flatten()
            .any(|v| v.fract() != 0.0)
        {
            self.diags.warning(
                "html",
                line,
                format!(
                    "{} has fractional values; SpinBox holds integers, so they are rounded",
                    describe(self.doc, node)
                ),
            );
        }
        // Without limits a number input takes any value; SpinBox's default
        // is 0–99.
        let from = min.map_or(-2_147_483_648.0, f64::round);
        let to = max.map_or(2_147_483_647.0, f64::round);
        let initial = value.map_or(from.max(0.0).min(to), f64::round);
        obj.set("from", Value::Number(from));
        obj.set("to", Value::Number(to));
        if let Some(step) = step.filter(|s| *s >= 1.0) {
            obj.set("stepSize", Value::Number(step.round()));
        }
        obj.set("value", Value::Number(initial));
        obj.set("editable", true);
        set_font(&mut obj, style);
        let vertical = self.apply_box(&mut obj, style, line);
        self.line_height_implicit(&mut obj, style, vertical);
        let insets = self.insets(style, line);
        obj.set(
            "implicitWidth",
            Value::Number(round(input_width(style, 20.0) + insets.horizontal())),
        );
        // The Basic style's +/- buttons take the field's space; a browser
        // shows only small spinners on hover, and arrow keys step here too.
        // They are hidden in place: replacing the deferred indicators (even
        // with null) while `value` is set leaves Qt 6.11's defaults
        // incubating at engine destruction, which it warns about. SpinBox
        // hit-tests indicators whether visible or enabled, so they also get
        // no size; otherwise a click at the field's edge steps the value.
        for indicator in ["up", "down"] {
            obj.set(
                &format!("{indicator}.indicator.visible"),
                Value::Bool(false),
            );
            obj.set(&format!("{indicator}.indicator.width"), Value::Number(0.0));
            obj.set(&format!("{indicator}.indicator.height"), Value::Number(0.0));
        }
        let mut input = Object::new("TextInput");
        input.set("text", Value::expr(format!("{id}.displayText")));
        input.set("font", Value::expr(format!("{id}.font")));
        input.set("color", color(style.color));
        input.set("verticalAlignment", Value::expr("Qt.AlignVCenter"));
        input.set("readOnly", Value::expr(format!("!{id}.editable")));
        input.set("validator", Value::expr(format!("{id}.validator")));
        input.set(
            "inputMethodHints",
            Value::expr("Qt.ImhFormattedNumbersOnly"),
        );
        obj.set("contentItem", object_value(input));
        if let Some(form) = form {
            self.forms
                .entry(form)
                .or_default()
                .reset
                .push(format!("{id}.value = {initial};"));
        }
        obj
    }

    fn slider(&mut self, node: NodeId, id: &str, form: Option<NodeId>) -> Object {
        let mut obj = Object::new("Slider");
        let from = attr_f64(self.doc, node, "min").unwrap_or(0.0);
        let to = attr_f64(self.doc, node, "max").unwrap_or(100.0);
        // HTML's default value is the midpoint.
        let initial = attr_f64(self.doc, node, "value").unwrap_or(from + (to - from) / 2.0);
        obj.set("from", Value::Number(from));
        obj.set("to", Value::Number(to));
        obj.set(
            "stepSize",
            Value::Number(attr_f64(self.doc, node, "step").unwrap_or(1.0)),
        );
        obj.set("snapMode", Value::expr("Slider.SnapAlways"));
        obj.set("value", Value::Number(initial));
        obj.set("implicitWidth", Value::Number(129.0));
        obj.set("implicitHeight", Value::Number(16.0));
        obj.set("padding", Value::Number(0.0));
        let mut track = Object::new("Rectangle");
        track.set("y", Value::expr(format!("({id}.height - height) / 2")));
        track.set("width", Value::expr(format!("{id}.width")));
        track.set("height", Value::Number(8.0));
        track.set("radius", Value::Number(4.0));
        track.set("color", color(TRACK));
        track.set("border.color", color(NATIVE_BORDER));
        track.push_child({
            let mut fill = Object::new("Rectangle");
            fill.set(
                "width",
                Value::expr(format!("{id}.visualPosition * parent.width")),
            );
            fill.set("height", Value::expr("parent.height"));
            fill.set("radius", Value::Number(4.0));
            fill.set("color", color(ACCENT));
            fill
        });
        obj.set("background", object_value(track));
        let mut handle = Object::new("Rectangle");
        handle.set(
            "x",
            Value::expr(format!("{id}.visualPosition * ({id}.width - width)")),
        );
        handle.set("y", Value::expr(format!("({id}.height - height) / 2")));
        handle.set("width", Value::Number(16.0));
        handle.set("height", Value::Number(16.0));
        handle.set("radius", Value::Number(8.0));
        handle.set("color", color(ACCENT));
        obj.set("handle", object_value(handle));
        if let Some(form) = form {
            self.forms
                .entry(form)
                .or_default()
                .reset
                .push(format!("{id}.value = {initial};"));
        }
        obj
    }

    fn toggle(
        &mut self,
        node: NodeId,
        style: &ComputedStyle,
        control: Control,
        id: &str,
        form: Option<NodeId>,
    ) -> Object {
        let radio = control == Control::Radio;
        let mut obj = Object::new(if radio { "RadioButton" } else { "CheckBox" });
        let element = self.doc.element(node);
        let checked = element.is_some_and(|e| e.has_attr("checked"));
        if checked {
            obj.set("checked", true);
        }
        obj.members.push(Member::PropertyDecl {
            ty: "string".to_owned(),
            name: "value".to_owned(),
            value: Some(Value::string(
                element.and_then(|e| e.attr("value")).unwrap_or("on"),
            )),
            readonly: false,
            required: false,
        });
        obj.set("implicitWidth", Value::Number(13.0));
        obj.set("implicitHeight", Value::Number(13.0));
        obj.set("padding", Value::Number(0.0));
        obj.set("spacing", Value::Number(0.0));
        obj.set("contentItem", object_value(Object::new("Item")));
        let background = if style.background_color.is_transparent() {
            Rgba::WHITE
        } else {
            style.background_color
        };
        let mut indicator = Object::new("Rectangle");
        indicator.set("width", Value::expr(format!("{id}.width")));
        indicator.set("height", Value::expr(format!("{id}.height")));
        indicator.set("border.width", Value::Number(1.0));
        if radio {
            indicator.set("radius", Value::expr("width / 2"));
            indicator.set("color", color(background));
            indicator.set(
                "border.color",
                Value::expr(format!(
                    "{id}.checked ? {} : {}",
                    color_literal(accent(style)),
                    color_literal(NATIVE_BORDER)
                )),
            );
            let mut dot = Object::new("Rectangle");
            dot.set("anchors.centerIn", Value::expr("parent"));
            dot.set("width", Value::expr("parent.width * 0.6"));
            dot.set("height", Value::expr("width"));
            dot.set("radius", Value::expr("width / 2"));
            dot.set("color", color(accent(style)));
            dot.set("visible", Value::expr(format!("{id}.checked")));
            indicator.push_child(dot);
        } else {
            indicator.set("radius", Value::Number(2.0));
            indicator.set(
                "color",
                Value::expr(format!(
                    "{id}.checked ? {} : {}",
                    color_literal(accent(style)),
                    color_literal(background)
                )),
            );
            indicator.set(
                "border.color",
                Value::expr(format!(
                    "{id}.checked ? {} : {}",
                    color_literal(accent(style)),
                    color_literal(NATIVE_BORDER)
                )),
            );
            let mut mark = Object::new("Text");
            mark.set("anchors.centerIn", Value::expr("parent"));
            mark.set("text", Value::string("\u{2713}"));
            mark.set("color", color(Rgba::WHITE));
            mark.set(
                "font.pixelSize",
                Value::expr(format!("Math.max(1, {id}.height - 2)")),
            );
            mark.set("visible", Value::expr(format!("{id}.checked")));
            indicator.push_child(mark);
        }
        obj.set("indicator", object_value(indicator));
        if radio {
            let name = element.and_then(|e| e.attr("name")).unwrap_or("");
            if name.is_empty() {
                // Radio buttons in one parent would otherwise exclude each
                // other; unnamed ones do not in HTML.
                obj.set("autoExclusive", false);
            } else {
                let group = self.radio_group(form, name);
                obj.set("ButtonGroup.group", Value::expr(group));
            }
        }
        if let Some(form) = form {
            self.forms
                .entry(form)
                .or_default()
                .reset
                .push(format!("{id}.checked = {checked};"));
        }
        obj
    }

    /// Radios of one name in one form exclude each other (HTML §4.10.5.1.15).
    fn radio_group(&mut self, form: Option<NodeId>, name: &str) -> String {
        let key = (form, name.to_owned());
        if let Some(id) = self.radio_groups.get(&key) {
            return id.clone();
        }
        let id = self.ids.claim(&format!("{name} group"));
        self.radio_groups.insert(key, id.clone());
        id
    }

    /// A `<button>` whose children are boxes: they lay out in the content box
    /// the Button's padding leaves, as the anonymous box `inside` arranges
    /// them, centred like the button's own line.
    fn button_inside(&mut self, inside: &[LayoutBox<'_>], id: &str) -> Object {
        let mut holder = Object::new("Item");
        for b in inside {
            let mut obj = self.item(b, TextDecorationLine::default()).obj;
            let item_id = self.item_id(&mut obj);
            let own = color(b.style.color);
            recolor(
                &mut obj,
                &own,
                &Value::expr(format!("{id}.palette.buttonText")),
            );
            // A flex or grid box shares out the size the button has, set or
            // stretched (its anonymous content box fills the content box, as
            // Chromium lays it out); for an auto-sized button that is its own
            // implicit size. Anything else is centred, as a line is.
            if matches!(b.style.display, Display::Flex | Display::Grid) {
                obj.set("width", Value::expr("parent.width"));
                obj.set("height", Value::expr("parent.height"));
            } else {
                obj.set("x", Value::expr("Math.round((parent.width - width) / 2)"));
                obj.set("y", Value::expr("Math.round((parent.height - height) / 2)"));
            }
            holder.set(
                "implicitWidth",
                Value::expr(format!("Math.ceil({item_id}.implicitWidth)")),
            );
            holder.set(
                "implicitHeight",
                Value::expr(format!("{item_id}.implicitHeight")),
            );
            // Over the button's own out-of-flow boxes, as high as its highest
            // child stacks: one holder can't sit between two of them.
            if let Some(z) = obj.get("z") {
                let z = match (holder.get("z"), z) {
                    (Some(Value::Number(a)), Value::Number(b)) => Value::Number(a.max(*b)),
                    (_, z) => z.clone(),
                };
                holder.set("z", z);
            }
            holder.push_child(obj);
        }
        holder
    }

    /// A button's content when it holds more than text: its lines, centred as a
    /// button centres what it holds.
    fn button_lines(
        &mut self,
        b: &LayoutBox<'_>,
        items: &[Inline<'_>],
        id: &str,
        line: Option<u32>,
    ) -> Object {
        let mut flow = self.inline_flow(b, TextDecorationLine::default(), items, line);
        let color_expr = Value::expr(format!("{id}.palette.buttonText"));
        // Scripts and hover states change the colour through the palette.
        let own = color(b.style.color);
        for member in &mut flow.members {
            if let Member::Child(run) = member
                && run.type_name == "Text"
                && run.get("color") == Some(&own)
            {
                run.set("color", color_expr.clone());
            }
        }
        let flow_id = flow.id.clone().unwrap_or_default();
        flow.set("width", Value::expr("parent.width"));
        flow.set("y", Value::expr("Math.round((parent.height - height) / 2)"));
        let mut holder = Object::new("Item");
        // Whole pixels, or the line would wrap at the width it asked for.
        holder.set(
            "implicitWidth",
            Value::expr(format!("Math.ceil({flow_id}.implicitWidth)")),
        );
        holder.set(
            "implicitHeight",
            Value::expr(format!("{flow_id}.implicitHeight")),
        );
        holder.push_child(flow);
        holder
    }

    fn button(
        &mut self,
        node: NodeId,
        style: &ComputedStyle,
        id: &str,
        drawn_content: bool,
        line: Option<u32>,
    ) -> Object {
        let element = self.doc.element(node);
        let mut obj = Object::new("Button");
        let is_input = element.is_some_and(|e| e.local_name() == "input");
        let text = if is_input {
            let ty = element
                .and_then(|e| e.attr("type"))
                .unwrap_or("")
                .to_ascii_lowercase();
            let fallback = match ty.as_str() {
                "submit" => "Submit",
                "reset" => "Reset",
                _ => "",
            };
            element
                .and_then(|e| e.attr("value"))
                .unwrap_or(fallback)
                .to_owned()
        } else {
            if !drawn_content && self.doc.element_children(node).next().is_some() {
                self.diags.info(
                    "html",
                    line,
                    format!(
                        "{} has element children; the Button shows only their text",
                        describe(self.doc, node)
                    ),
                );
            }
            // The label draws its spaces as the button's `white-space` says;
            // a name read from it is collapsed whatever it draws.
            let white = style.white_space;
            let drawn = accessible::drawn_text(self.doc, self.styles, node, white);
            let read = accessible::content_text(self.doc, self.styles, node, None, Reading::Read);
            // A name read from content follows it: the runtime reads it again
            // when a script changes what the button holds. A button ARIA or a
            // label names keeps that name, so it has none to follow.
            if read != drawn && label_text(self.doc, self.styles, node).is_none() {
                obj.members.push(Member::PropertyDecl {
                    ty: "string".to_owned(),
                    name: "eldurContentName".to_owned(),
                    value: Some(Value::String(read)),
                    readonly: false,
                    required: false,
                });
                obj.set("Accessible.name", Value::expr("eldurContentName"));
            }
            // A script's `textContent` is every text node, hidden or apart,
            // which `text` no longer is (the runtime reads this instead). One
            // that draws its spaces reads them all, as in the DOM.
            let whole = self.doc.text_content(node);
            let dom = if white == WhiteSpace::Normal || white == WhiteSpace::NoWrap {
                eldur_dom::collapse_whitespace(&whole)
            } else {
                whole
            };
            if white != WhiteSpace::Normal {
                // On a page without a cascade the runtime has only this to
                // draw its nodes by, and to lay out a line it is given.
                obj.members.push(Member::PropertyDecl {
                    ty: "string".to_owned(),
                    name: "eldurWhiteSpace".to_owned(),
                    value: Some(Value::string(match white {
                        WhiteSpace::NoWrap => "nowrap",
                        WhiteSpace::Pre => "pre",
                        WhiteSpace::PreWrap => "pre-wrap",
                        WhiteSpace::PreLine => "pre-line",
                        _ => "break-spaces",
                    })),
                    readonly: false,
                    required: false,
                });
            }
            if dom != drawn {
                obj.members.push(Member::PropertyDecl {
                    ty: "string".to_owned(),
                    name: "eldurDomText".to_owned(),
                    value: Some(Value::string(&dom)),
                    readonly: false,
                    required: false,
                });
                if let Some(runs) =
                    accessible::drawn_runs(self.doc, self.styles, node, &drawn, &dom, white)
                {
                    obj.members.push(Member::PropertyDecl {
                        ty: "var".to_owned(),
                        name: "eldurDomRuns".to_owned(),
                        value: Some(Value::List(runs.into_iter().map(Value::String).collect())),
                        readonly: false,
                        required: false,
                    });
                }
            }
            drawn
        };
        let beyond_latin = text.chars().any(|c| u32::from(c) >= 0x100);
        obj.set("text", Value::String(text));
        // Scripts and hover states change the colour through the palette.
        obj.set("palette.buttonText", color(style.color));
        set_font(&mut obj, style);
        let vertical = self.apply_box(&mut obj, style, line);
        self.line_height_implicit(&mut obj, style, vertical);
        // A glyph from a fallback font makes the line taller, here as in Chromium,
        // and only the laid-out text knows by how much.
        if beyond_latin && line_box(style).is_none() {
            let base = round(normal_line(style));
            obj.set(
                "implicitHeight",
                Value::expr(format!(
                    "Math.max({base}, contentItem.implicitHeight) + {}",
                    round(vertical)
                )),
            );
        }
        // The Basic style's IconLabel has no renderType to ask for (paint.rs).
        let mut label = Object::new("Text");
        label.set("text", Value::expr(format!("{id}.text")));
        label.set("font", Value::expr(format!("{id}.font")));
        label.set("color", Value::expr(format!("{id}.palette.buttonText")));
        label.set("horizontalAlignment", Value::expr("Text.AlignHCenter"));
        label.set("verticalAlignment", Value::expr("Text.AlignVCenter"));
        obj.set("contentItem", object_value(label));
        // A label that draws its line breaks makes the button as tall as
        // its lines; one that may also wrap is sized where it wraps.
        if !is_input && !matches!(style.white_space, WhiteSpace::Normal | WhiteSpace::NoWrap) {
            self.label_lines(&mut obj, style, id, false);
        }
        let scale = text_scale(style);
        if (scale - 1.0).abs() > 0.001 {
            obj.set(
                "implicitWidth",
                Value::expr(format!(
                    "contentItem.implicitWidth * {scale} + leftPadding + rightPadding"
                )),
            );
        }
        obj
    }

    /// `<input type=file>`: the `::file-selector-button` and the names chosen
    /// beside it, in a `Button` that opens a `FileDialog`. Its
    /// `eldurChoose(urls)` is what the dialog's `onAccepted` calls; a headless
    /// test calls it with the files it chooses.
    fn file_input(
        &mut self,
        node: NodeId,
        style: &ComputedStyle,
        id: &str,
        form: Option<NodeId>,
        line: Option<u32>,
    ) -> Object {
        let element = self.doc.element(node);
        let multiple = element.is_some_and(|e| e.has_attr("multiple"));
        self.imports.insert("QtQuick.Dialogs");
        let mut obj = Object::new("Button");
        obj.members.push(Member::PropertyDecl {
            ty: "var".to_owned(),
            name: "eldurChosen".to_owned(),
            value: Some(Value::expr("[]")),
            readonly: false,
            required: false,
        });
        // A test finds it by its id, on a page with no script to want it too.
        if let Some(html_id) = element.and_then(|e| e.id()) {
            obj.set("objectName", Value::string(html_id));
        }
        obj.set(
            "text",
            Value::string(if multiple {
                "Choose Files"
            } else {
                "Choose File"
            }),
        );
        obj.set("palette.buttonText", color(style.color));
        set_font(&mut obj, style);
        let vertical = self.apply_box(&mut obj, style, line);
        // The selector button's 1px padding and 2px border above and below
        // its line; a set height is the content box's, which holds them.
        let fixed = matches!(&style.height, Size::Length(h) if h.as_px().is_some());
        let room = if fixed { 0.0 } else { FILE_BUTTON_ROOM };
        self.line_height_implicit(&mut obj, style, vertical + room);
        // Chromium's is 34 zeros wide, at the CSS size. Qt keeps an advance
        // to 1/64 px at the size it draws, which at 13px is a pixel short over
        // 34 of them: measured at a size that large, the error is gone.
        let zero = self.ids.claim(&format!("{id} zero"));
        let mut measure = Object::new("FontMetrics").with_id(zero.clone());
        measure.set("font.family", Value::expr(format!("{id}.font.family")));
        measure.set("font.weight", Value::expr(format!("{id}.font.weight")));
        measure.set("font.italic", Value::expr(format!("{id}.font.italic")));
        measure.set("font.pixelSize", Value::Number(FILE_MEASURE));
        obj.push_child(measure);
        obj.set(
            "implicitWidth",
            Value::expr(format!(
                "Math.ceil({}) + leftPadding + rightPadding",
                super::measured(
                    &zero,
                    &format!(
                        "34 * {zero}.advanceWidth(\"0\") * {} / {FILE_MEASURE}",
                        style.font_size
                    )
                )
            )),
        );

        let picker_id = self.ids.claim(&format!("{id} picker"));
        let label_id = self.ids.claim(&format!("{id} picker label"));
        let mut label = Object::new("Text").with_id(label_id.clone());
        label.set("anchors.centerIn", Value::expr("parent"));
        label.set("text", Value::expr(format!("{id}.text")));
        label.set("font", Value::expr(format!("{id}.font")));
        label.set(
            "color",
            Value::expr(format!(
                "{id}.enabled ? {id}.palette.buttonText : \"{FILE_DISABLED_TEXT}\""
            )),
        );
        let scale = text_scale(style);
        // Chromium's theme draws the selector's border box a pixel in from
        // the input's top and bottom (its 2px border is a 1px line).
        let mut picker = Object::new("Rectangle").with_id(picker_id.clone());
        picker.set("y", Value::Number(1.0));
        picker.set(
            "width",
            Value::expr(format!(
                "Math.round({label_id}.implicitWidth * {scale}) + {FILE_BUTTON_SIDES}"
            )),
        );
        picker.set("height", Value::expr("parent.height - 2"));
        picker.set("radius", Value::Number(3.0));
        picker.set("border.width", Value::Number(1.0));
        picker.set(
            "color",
            Value::expr(format!(
                "{id}.enabled ? \"{}\" : \"{}\"",
                qml_color(TRACK).to_qml_string(),
                qml_color(FILE_DISABLED_FILL).to_qml_string()
            )),
        );
        picker.set(
            "border.color",
            Value::expr(format!(
                "{id}.enabled ? \"{}\" : \"{}\"",
                qml_color(NATIVE_BORDER).to_qml_string(),
                qml_color(FILE_DISABLED_BORDER).to_qml_string()
            )),
        );
        picker.push_child(label);

        let mut names = Object::new("Text");
        names.set(
            "x",
            Value::expr(format!("{picker_id}.width + {FILE_BUTTON_GAP}")),
        );
        names.set(
            "width",
            Value::expr("Math.max(0, parent.width - x)".to_string()),
        );
        names.set("height", Value::expr("parent.height"));
        names.set("verticalAlignment", Value::expr("Text.AlignVCenter"));
        names.set("elide", Value::expr("Text.ElideRight"));
        names.set("font", Value::expr(format!("{id}.font")));
        names.set("color", Value::expr(format!("{id}.palette.buttonText")));
        names.set(
            "text",
            Value::expr(format!(
                "{id}.eldurChosen.length === 0 ? \"No file chosen\" : {id}.eldurChosen.length === 1 ? {id}.eldurChosen[0] : {id}.eldurChosen.length + \" files\""
            )),
        );
        let mut content = Object::new("Item");
        content.push_child(picker);
        content.push_child(names);
        obj.set("contentItem", object_value(content));

        let chooser = self.ids.claim(&format!("{id} chooser"));
        let mut dialog = Object::new("FileDialog").with_id(chooser.clone());
        dialog.set(
            "fileMode",
            Value::expr(if multiple {
                "FileDialog.OpenFiles"
            } else {
                "FileDialog.OpenFile"
            }),
        );
        if let Some(filters) = self.file_filters(node, line) {
            dialog.set(
                "nameFilters",
                Value::List(filters.into_iter().map(Value::String).collect()),
            );
        }
        dialog.members.push(Member::Handler {
            name: "onAccepted".to_owned(),
            params: Vec::new(),
            body: vec![format!("{id}.eldurChoose({chooser}.selectedFiles);")],
        });
        obj.push_child(dialog);
        if self.scripted {
            // A listener may cancel the click, which then opens nothing: the
            // runtime dispatches it, and opens the dialog only if it was not.
            obj.members.push(Member::Function {
                name: "eldurOpen".to_owned(),
                params: Vec::new(),
                body: vec![format!("{chooser}.open();")],
            });
            crate::scripts::add_handler(
                &mut obj,
                "Component.onCompleted",
                &[],
                vec![format!("Eldur.opensOnClick({id});")],
            );
        } else {
            crate::scripts::add_handler(
                &mut obj,
                "onClicked",
                &[],
                vec![format!("{chooser}.open();")],
            );
        }
        // A page's script reads the files themselves: the runtime reads them
        // and then shows their names. Without one, the names are all there is.
        let choose = if self.wanted.contains(&node) {
            // A file's time to the millisecond, as a browser gives it: Qt's
            // XHR says it only to the second.
            self.imports.insert("Qt.labs.folderlistmodel");
            let mut folder = Object::new("FolderListModel");
            folder.set("showDirs", Value::Bool(false));
            folder.set("showHidden", Value::Bool(true));
            let mut maker = Object::new("Component");
            maker.push_child(folder);
            obj.members.push(Member::PropertyDecl {
                ty: "Component".to_owned(),
                name: "eldurFolder".to_owned(),
                value: Some(object_value(maker)),
                readonly: false,
                required: false,
            });
            format!("Eldur.chooseFiles({id}, urls);")
        } else {
            format!(
                "{id}.eldurChosen = Array.prototype.map.call(urls, function(u) {{ const s = String(u); return decodeURIComponent(s.slice(s.lastIndexOf(\"/\") + 1)); }});"
            )
        };
        obj.members.push(Member::Function {
            name: "eldurChoose".to_owned(),
            params: vec!["urls".to_owned()],
            body: vec![choose],
        });
        // A reset says nothing a script hears. On a page with scripts the
        // runtime empties the input, the FileList a script kept with it,
        // which a write to `eldurChosen` does not reach until `files` is read.
        if let Some(form) = form {
            let reset = if self.scripted {
                format!("Eldur.resetFiles({id});")
            } else {
                format!("{id}.eldurChosen = [];")
            };
            self.forms.entry(form).or_default().reset.push(reset);
        }
        obj
    }

    /// `accept`'s extensions as the dialog's filter, and every file besides,
    /// as a browser's chooser offers. A MIME type is not something the
    /// dialog filters by.
    fn file_filters(&mut self, node: NodeId, line: Option<u32>) -> Option<Vec<String>> {
        let accept = self.doc.element(node)?.attr("accept")?;
        let mut patterns = Vec::new();
        for entry in accept.split(',').map(str::trim).filter(|e| !e.is_empty()) {
            if let Some(ext) = entry.strip_prefix('.') {
                patterns.push(format!("*.{ext}"));
            } else {
                self.diags.info(
                    "html",
                    line,
                    format!("`accept=\"{entry}\"`: the file chooser filters only by extension, so it offers every file for it"),
                );
            }
        }
        if patterns.is_empty() {
            return None;
        }
        Some(vec![
            format!("Accepted files ({})", patterns.join(" ")),
            "All files (*)".to_owned(),
        ])
    }

    fn combo_box(
        &mut self,
        node: NodeId,
        style: &ComputedStyle,
        id: &str,
        form: Option<NodeId>,
        line: Option<u32>,
    ) -> Object {
        let mut options = Vec::new();
        let mut selected = None;
        let mut flattened = false;
        for option in self.doc.descendants(node) {
            let Some(e) = self.doc.element(option) else {
                continue;
            };
            flattened |= e.local_name() == "optgroup";
            if e.local_name() != "option" {
                continue;
            }
            let text = eldur_dom::collapse_whitespace(
                e.attr("label")
                    .map(str::to_owned)
                    .unwrap_or_else(|| self.doc.text_content(option))
                    .as_str(),
            );
            let value = e.attr("value").map_or_else(|| text.clone(), str::to_owned);
            if e.has_attr("selected") {
                selected = Some(options.len());
            }
            options.push(format!(
                "{{ text: {}, value: {} }}",
                js_string(&text),
                js_string(&value)
            ));
        }
        let element = self.doc.element(node);
        if element.is_some_and(|e| e.has_attr("multiple") || e.has_attr("size")) {
            self.diags.warning(
                "html",
                line,
                format!(
                    "{} is a list box in a browser; it is a single-choice ComboBox here",
                    describe(self.doc, node)
                ),
            );
        }
        if flattened {
            self.diags.info(
                "html",
                line,
                "`<optgroup>` headings are dropped: ComboBox has flat options".to_owned(),
            );
        }
        let mut obj = Object::new("ComboBox");
        self.declare_select_model(&mut obj, node);
        obj.set("model", Value::expr(format!("[{}]", options.join(", "))));
        obj.set("textRole", Value::string("text"));
        obj.set("valueRole", Value::string("value"));
        let index = selected.unwrap_or(0);
        if index != 0 {
            obj.set("currentIndex", Value::Number(index as f64));
        }
        set_font(&mut obj, style);
        let vertical = self.apply_box(&mut obj, style, line);
        // A browser's select ignores line-height: its text box is the
        // font's rounded ascent and descent plus a pixel above and below
        // (Liberation Sans: 0.905 and 0.212 of the size).
        let fs = style.font_size;
        let text = (0.905 * fs).round() + (0.212 * fs).round() + 2.0;
        obj.set("implicitHeight", Value::Number(round(text + vertical)));
        let insets = self.insets(style, line);
        obj.set("rightPadding", number(insets.right + ARROW_ROOM));
        // The Basic style's contentItem is a read-only TextField with its own
        // padding, which clips the text in a box of CSS height.
        let mut content = Object::new("Text");
        content.set("text", Value::expr(format!("{id}.displayText")));
        content.set("font", Value::expr(format!("{id}.font")));
        content.set("color", color(style.color));
        content.set("verticalAlignment", Value::expr("Text.AlignVCenter"));
        content.set("elide", Value::expr("Text.ElideRight"));
        obj.set("contentItem", object_value(content));
        let mut arrow = Object::new("Text");
        arrow.set(
            "x",
            Value::expr(format!("{id}.width - width - {}", insets.right.max(4.0))),
        );
        arrow.set("y", Value::expr(format!("({id}.height - height) / 2")));
        arrow.set("text", Value::string("\u{25be}"));
        arrow.set("color", color(style.color));
        arrow.set("font.pixelSize", Value::Number(12.0));
        obj.set("indicator", object_value(arrow));
        // A browser's select is as wide as its widest option, whichever is
        // current, and its frame around the text is 22 with the arrow.
        // `WidestText` measures only a TextInput content item, and this is a Text.
        let metrics = self.ids.claim(&format!("{id} metrics"));
        let mut measure = Object::new("FontMetrics").with_id(metrics.clone());
        measure.set("font", Value::expr(format!("{id}.font")));
        obj.push_child(measure);
        obj.set(
            "implicitWidth",
            Value::expr(format!(
                "Math.ceil({} * {}) + leftPadding + rightPadding - 2",
                super::measured(
                    &metrics,
                    &format!(
                        "model.reduce((w, o) => Math.max(w, {metrics}.advanceWidth(o.text)), 0)"
                    )
                ),
                text_scale(style)
            )),
        );
        if let Some(form) = form {
            self.forms
                .entry(form)
                .or_default()
                .reset
                .push(format!("{id}.currentIndex = {index};"));
        }
        obj
    }

    fn progress(
        &mut self,
        node: NodeId,
        style: &ComputedStyle,
        control: Control,
        id: &str,
        line: Option<u32>,
    ) -> Object {
        let mut obj = Object::new("ProgressBar");
        let meter = control == Control::Meter;
        let from = if meter {
            attr_f64(self.doc, node, "min").unwrap_or(0.0)
        } else {
            0.0
        };
        let to = attr_f64(self.doc, node, "max")
            .filter(|m| *m > from)
            .unwrap_or(1.0);
        obj.set("from", Value::Number(from));
        obj.set("to", Value::Number(to));
        match attr_f64(self.doc, node, "value") {
            Some(v) => {
                obj.set("value", Value::Number(v));
            }
            None if meter => {
                obj.set("value", Value::Number(from));
            }
            None => {
                obj.set("indeterminate", true);
                self.diags.info(
                    "html",
                    line,
                    "indeterminate `<progress>` shows an empty track, without a browser's animation"
                        .to_owned(),
                );
            }
        }
        // The UA sheet sizes both in em; this is for a `width: auto` an
        // author set back.
        let px = |size: &Size| match size {
            Size::Length(l) => l.as_px(),
            _ => None,
        };
        let em = if meter { 5.0 } else { 10.0 };
        if px(&style.width).is_none() {
            obj.set("implicitWidth", number(em * style.font_size));
        }
        obj.set(
            "implicitHeight",
            number(px(&style.height).unwrap_or(style.font_size)),
        );
        let bar = if meter {
            self.meter_color(node, id, from, to)
        } else {
            color(accent(style))
        };
        // An author background or border turns the native look off.
        let native = style.background_color.is_transparent()
            && style.background_layers.is_empty()
            && [
                &style.border.top,
                &style.border.right,
                &style.border.bottom,
                &style.border.left,
            ]
            .iter()
            .all(|b| b.width == 0.0 || matches!(b.style, BorderStyle::None | BorderStyle::Hidden));
        if native {
            // Chromium draws a pill half as tall as the box, centred in it.
            let pill = |obj: &mut Object| {
                obj.set("y", Value::expr("parent.height / 4"));
                obj.set("height", Value::expr("parent.height / 2"));
                obj.set("radius", Value::expr("height / 2"));
            };
            let border = if meter { METER_BORDER } else { PROGRESS_BORDER };
            let mut track = Object::new("Rectangle");
            track.set("width", Value::expr("parent.width"));
            pill(&mut track);
            track.set("color", color(TRACK));
            track.set("border.color", color(border));
            obj.set("background", object_value(Object::new("Item").child(track)));
            let mut fill = Object::new("Rectangle");
            fill.set(
                "width",
                Value::expr(format!("{id}.visualPosition * parent.width")),
            );
            pill(&mut fill);
            fill.set("color", bar);
            let mut item = Object::new("Item");
            item.push_child(fill);
            if meter {
                // A meter's border is drawn over its value too.
                let mut edge = Object::new("Rectangle");
                edge.set("width", Value::expr("parent.width"));
                pill(&mut edge);
                edge.set("color", Value::string("transparent"));
                edge.set("border.color", color(border));
                item.push_child(edge);
            }
            obj.set("contentItem", object_value(item));
            return obj;
        }
        let mut track = Object::new("Rectangle");
        let background = if style.background_color.is_transparent() {
            TRACK
        } else {
            style.background_color
        };
        track.set("color", color(background));
        track.set("radius", Value::Number(3.0));
        obj.set("background", object_value(track));
        let mut fill = Object::new("Rectangle");
        fill.set(
            "width",
            Value::expr(format!("{id}.visualPosition * parent.width")),
        );
        fill.set("height", Value::expr("parent.height"));
        fill.set("radius", Value::Number(3.0));
        fill.set("color", bar);
        obj.set(
            "contentItem",
            object_value({
                let mut item = Object::new("Item");
                item.push_child(fill);
                item
            }),
        );
        obj
    }

    /// The regions of HTML §4.10.14: the bar is green where `value` is on
    /// `optimum`'s side, yellow one region away, red two away. A binding,
    /// because scripts set `value`.
    fn meter_color(&self, node: NodeId, id: &str, from: f64, to: f64) -> Value {
        let low = attr_f64(self.doc, node, "low").unwrap_or(from);
        let high = attr_f64(self.doc, node, "high").unwrap_or(to);
        let optimum = attr_f64(self.doc, node, "optimum").unwrap_or((from + to) / 2.0);
        let (good, ok, bad) = (
            color_literal(Rgba::new(0x10, 0x7c, 0x10, 0xff)),
            color_literal(Rgba::new(0xff, 0xb9, 0x00, 0xff)),
            color_literal(Rgba::new(0xd1, 0x34, 0x38, 0xff)),
        );
        let (below, middle, above) = if optimum < low {
            (&good, &ok, &bad)
        } else if optimum > high {
            (&bad, &ok, &good)
        } else {
            (&ok, &good, &ok)
        };
        Value::expr(format!(
            "{id}.value < {low} ? {below} : ({id}.value > {high} ? {above} : {middle})"
        ))
    }

    /// Inside a disabled `<fieldset>` other than through its first `<legend>`.
    fn in_disabled_fieldset(&self, node: NodeId) -> bool {
        let mut from = node;
        for at in self.doc.ancestors(node) {
            if self
                .doc
                .element(at)
                .is_some_and(|e| e.local_name() == "fieldset" && e.has_attr("disabled"))
            {
                let first_legend = self.doc.element_children(at).find(|&k| {
                    self.doc
                        .element(k)
                        .is_some_and(|e| e.local_name() == "legend")
                });
                if first_legend != Some(from) {
                    return true;
                }
            }
            from = at;
        }
        false
    }

    /// A legend's border-box width as a binding, its percentages of the
    /// fieldset's content width.
    fn legend_width(&mut self, legend: &LayoutBox<'_>, fieldset: &str) -> Value {
        let style = &*legend.style;
        let line = legend
            .node
            .and_then(|n| crate::boxes::node_line(self.doc, n));
        let extra = match style.box_sizing {
            BoxSizing::ContentBox => self.insets(style, line).horizontal(),
            BoxSizing::BorderBox => 0.0,
        };
        let room = format!("{fieldset}.availableWidth");
        let px = |l: &Length| match l.as_px() {
            Some(px) => super::units::fmt_number(round(px + extra)),
            None => format!(
                "({} + {})",
                super::units::length_expr(l, &room),
                super::units::fmt_number(round(extra))
            ),
        };
        // As CSS bounds any width: `max-width` caps it, and `min-width` wins
        // over both. Only the shrink-to-fit width is held to the fieldset.
        let bound = super::units::bound;
        let mut width = match &style.width {
            Size::Length(w) => px(w),
            _ => format!("Math.min(implicitWidth, {room})"),
        };
        if let Size::Length(max) = &style.max_width {
            width = bound("min", width, px(max));
        }
        if let Size::Length(min) = &style.min_width
            && min.as_px() != Some(0.0)
        {
            width = bound("max", px(min), width);
        }
        Value::expr(width)
    }

    /// `<fieldset>` with a `<legend>`: a GroupBox, whose label sits on the
    /// top border and whose content starts below the taller of the two.
    pub(super) fn fieldset(
        &mut self,
        b: &LayoutBox<'_>,
        node: NodeId,
        legend: &LayoutBox<'_>,
        rest: &[LayoutBox<'_>],
        decoration: eldur_css::TextDecorationLine,
        line: Option<u32>,
    ) -> Emitted {
        self.plain_control = self.plain_edges.contains(&node);
        let style = &*b.style;
        let html_id = self
            .doc
            .element(node)
            .and_then(|e| e.id())
            .map(str::to_owned);
        let id = match html_id.as_deref() {
            Some(html_id) => self.claim_html_id(html_id),
            None => self.ids.claim("fieldset"),
        };
        let mut obj = Object::new("GroupBox").with_id(id.clone());
        let mut deco = self.decoration(style, true, line);
        deco.plain_edges = self.plain_control;
        let insets = deco.insets;
        let border_top = super::decoration::border_width(&style.border.top);
        let mut background = self.wrap(style, &deco, true, None, false, line);
        background.members.retain(
            |m| !matches!(m, Member::Property { name, .. } if name.starts_with("implicit")),
        );
        // The border runs through the middle of the legend.
        background.set(
            "y",
            Value::expr(format!(
                "Math.max(0, ({id}.implicitLabelHeight - {}) / 2)",
                units_fmt(border_top)
            )),
        );
        background.set("height", Value::expr(format!("{id}.height - y")));
        obj.set("background", object_value(background));
        let mut label = self.item(legend, decoration).obj;
        label.set("x", number(insets.left));
        // A control never sizes the label it is given, so the legend's width is
        // set here: its own `width`, else shrink-to-fit within the fieldset's
        // content box (where a long one wraps), at most its `max-width` and at
        // least its `min-width`.
        if label.get("width").is_none() {
            let width = self.legend_width(legend, &id);
            label.set("width", width);
        }
        obj.set("label", object_value(label));
        obj.set(
            "topPadding",
            Value::expr(format!(
                "Math.max({id}.implicitLabelHeight, {}) + {}",
                units_fmt(border_top),
                units_fmt(insets.top - border_top)
            )),
        );
        obj.set("rightPadding", number(insets.right));
        obj.set("bottomPadding", number(insets.bottom));
        obj.set("leftPadding", number(insets.left));
        if let Some(mut column) = self.column(rest, decoration, false, false).obj {
            column.set("anchors.left", Value::expr("parent.left"));
            column.set("anchors.right", Value::expr("parent.right"));
            obj.push_child(column);
        }
        // Item.enabled is inherited by every control inside, and the legend's are
        // not disabled: then each of the others says so for itself.
        let legend_controls = legend.node.is_some_and(|n| {
            self.doc.descendants(n).any(|d| {
                self.doc.element(d).is_some_and(|e| {
                    matches!(e.local_name(), "button" | "input" | "select" | "textarea")
                })
            })
        });
        if !legend_controls
            && self
                .doc
                .element(node)
                .is_some_and(|e| e.has_attr("disabled"))
        {
            obj.set("enabled", false);
        }
        if self.wanted.contains(&node) {
            if let Some(html_id) = html_id {
                obj.set("objectName", Value::String(html_id));
            }
            self.targets.insert(
                node,
                Target {
                    qml_id: id,
                    kind: TargetKind::Box,
                },
            );
        }
        self.visibility(&mut obj, style);
        let mt = self.vertical_margin(&style.margin.top, line);
        let mb = self.vertical_margin(&style.margin.bottom, line);
        Emitted {
            obj,
            top: MarginSet::of(mt),
            bottom: MarginSet::of(mb),
            collapse_through: false,
            top_cases: None,
            bottom_cases: None,
        }
    }
}

fn units_fmt(v: f32) -> String {
    super::units::fmt_number(round(v))
}

fn color_literal(c: Rgba) -> String {
    match color(c) {
        Value::Color(c) => format!("\"{}\"", c.to_qml_string()),
        other => format!("{other:?}"),
    }
}

/// A JavaScript string literal; JSON's escapes are a subset of it.
pub(crate) fn js_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Keeps `Map`'s type out of the `Emitter` field list.
pub(crate) type RadioGroups = BTreeMap<(Option<NodeId>, String), String>;

#[cfg(test)]
mod tests {
    use crate::{Options, convert_str};

    fn qml(body: &str) -> (String, Vec<String>) {
        let html = format!("<!doctype html><html><body>{body}</body></html>");
        let out = convert_str(&html, &Options::default());
        (
            out.main_qml().expect("Main.qml").to_owned(),
            out.diagnostics.iter().map(ToString::to_string).collect(),
        )
    }

    /// Whether `q` names something `want`: a fixed name, or one read from
    /// content, which follows it.
    fn named(q: &str, want: &str) -> bool {
        q.contains(&format!("Accessible.name: \"{want}\""))
            || q.contains(&format!("property string eldurContentName: \"{want}\""))
    }

    #[test]
    fn a_name_from_content_follows_it_and_aria_keeps_its_own() {
        let (q, _) = qml(r#"<button>Open<span aria-hidden="true"> ⌘O</span></button>
               <button aria-label="Close">x<span aria-hidden="true"> Esc</span></button>"#);
        assert!(
            q.contains("property string eldurContentName: \"Open\""),
            "{q}"
        );
        assert_eq!(
            q.matches("Accessible.name: eldurContentName").count(),
            1,
            "{q}"
        );
        assert!(q.contains("Accessible.name: \"Close\""), "{q}");
        // A name ARIA gives has no content name beside it to read again.
        assert_eq!(
            q.matches("property string eldurContentName").count(),
            1,
            "{q}"
        );
    }

    #[test]
    fn a_referenced_control_names_by_its_label_before_its_content() {
        // Chromium: "Archive" for both buttons.
        let (q, _) = qml(r#"<label for="a">Archive</label><button id="a">Run</button>
               <button aria-labelledby="a">Fallback</button>"#);
        assert_eq!(q.matches("Accessible.name: \"Archive\"").count(), 2, "{q}");
    }

    #[test]
    fn a_node_read_in_content_is_read_again_through_a_reference() {
        // Chromium names this "Save Save": the image follows its own
        // `aria-labelledby` (step 2B) whatever the walk read before.
        let (q, _) = qml(
            r#"<button><span id="save">Save</span> <img src="icon.png" aria-labelledby="save"></button>"#,
        );
        assert!(named(&q, "Save Save"), "{q}");
    }

    #[test]
    fn a_label_names_its_control_without_the_controls_text() {
        let (q, _) = qml(
            r#"<label>Select theme<select><option>Dark</option><option>Light</option></select></label>"#,
        );
        assert!(named(&q, "Select theme"), "{q}");
    }

    #[test]
    fn aria_labelledby_wins_over_aria_label_which_wins_over_content() {
        let (q, _) = qml(r#"<span id=a>Hi</span><span id=b>there</span>
               <button aria-labelledby="a b" aria-label="no">x</button>
               <button aria-label=" Close  menu ">X</button>
               <label>Name <input aria-label="Full name"></label>"#);
        assert!(named(&q, "Hi there"), "{q}");
        assert!(named(&q, "Close menu"), "{q}");
        assert!(named(&q, "Full name"), "{q}");
        assert!(!named(&q, "no"), "{q}");
    }

    #[test]
    fn a_referenced_element_names_by_its_own_label_alt_or_hidden_text() {
        let (q, _) = qml(
            r#"<span id=n aria-label="Delete"></span><button aria-labelledby="n"></button>
               <img id=i alt="Logo" src="x.png"><button aria-labelledby="i">x</button>
               <span id=h style="display:none">Secret <b style="display:none">code</b></span>
               <button aria-labelledby="h">y</button>
               <span id=v>Shown<b style="display:none"> gone</b></span><button aria-labelledby="v">z</button>
               <span id=c aria-labelledby="v">Loop</span><button aria-labelledby="c">w</button>"#,
        );
        for want in ["Delete", "Logo", "Secret code", "Shown", "Loop"] {
            assert!(named(&q, want), "no {want} in\n{q}");
        }
        assert!(!q.contains("gone\""), "{q}");
    }

    #[test]
    fn an_image_names_by_its_aria_label_and_only_when_shown() {
        let (q, _) = qml(
            r#"<button><img src="x.png" alt="Trash can" aria-label="Delete"></button>
               <span id=m>Search<img src="x.png" alt="Gone" style="visibility:hidden"></span>
               <button aria-labelledby="m">q</button>"#,
        );
        assert!(named(&q, "Delete"), "{q}");
        assert!(!q.contains("Trash can"), "{q}");
        assert!(named(&q, "Search"), "{q}");
        assert!(!q.contains("Gone"), "{q}");
    }

    #[test]
    fn every_label_of_a_control_names_it() {
        let (q, _) = qml(
            r#"<label for=q><span style="display:none">hidden</span></label>
               <label for=q>Search</label><input id=q>"#,
        );
        assert!(named(&q, "Search"), "{q}");
    }

    #[test]
    fn a_node_in_a_name_follows_its_own_labelledby_first() {
        let (q, _) = qml(r#"<span id=name>Archive</span>
               <button><img src="icon.png" aria-labelledby="name" aria-label="Delete" alt=""></button>"#);
        assert!(named(&q, "Archive"), "{q}");
        assert!(!q.contains("Delete"), "{q}");
    }

    #[test]
    fn a_hidden_label_still_names_its_control() {
        let (q, _) = qml(
            r#"<label for=q hidden><span aria-hidden="true">Search</span></label><input id=q>"#,
        );
        assert!(named(&q, "Search"), "{q}");
    }

    #[test]
    fn a_buttons_dom_text_is_kept_when_it_draws_less() {
        let (q, _) = qml(
            r#"<button>Save<kbd style="display:none">Ctrl S</kbd></button><button>Plain</button>"#,
        );
        assert!(
            q.contains("property string eldurDomText: \"SaveCtrl S\""),
            "{q}"
        );
        assert_eq!(q.matches("eldurDomText").count(), 1, "{q}");
        assert!(
            q.contains(r#"property var eldurDomRuns: ["", "Save", "Ctrl S"]"#),
            "{q}"
        );
    }

    #[test]
    fn a_button_is_as_tall_as_the_lines_its_label_draws() {
        // Chromium's `pre` button draws "A" and "B" on two lines; a
        // fixed-width `pre-wrap` one wraps at its spaces and a `pre` one
        // does not.
        let (q, _) = qml(r#"<p><button id=p style="white-space:pre">A
B</button>
               <button id=w style="white-space:pre-wrap;width:40px">Aa    Bb</button>
               <button id=n style="white-space:pre;width:40px">Aa    Bb</button></p>"#);
        // Each button's members run from its id to the next button's.
        let at = |id: &str| {
            q.find(&format!("id: {id}\n"))
                .unwrap_or_else(|| panic!("{id}: {q}"))
        };
        let (p, w, n) = (at("p"), at("w"), at("n"));
        let part = |id: &str| match id {
            "p" => &q[p..w],
            "w" => &q[w..n],
            _ => &q[n..],
        };
        assert!(part("p").contains("Math.max(1, pLabel.lineCount)"), "{q}");
        assert!(!part("p").contains("Text.WordWrap"), "{q}");
        assert!(part("w").contains("Text.WordWrap"), "{q}");
        assert!(part("w").contains("Math.max(1, wLabel.lineCount)"), "{q}");
        assert!(!part("n").contains("Text.WordWrap"), "{q}");
    }

    #[test]
    fn a_button_that_keeps_its_spaces_draws_and_splits_them() {
        // Chromium draws "Save " and " now" as "Save  now" under `pre`; a
        // `pre-line` button keeps only its line break.
        let (q, _) = qml(
            r#"<style>.p{white-space:pre}.l{white-space:pre-line}</style>
               <button class=p>Save <kbd style="display:none">K</kbd> now</button>
               <button class=l>A  B
  C</button>"#,
        );
        assert!(q.contains(r#"text: "Save  now""#), "{q}");
        assert!(
            q.contains(r#"property var eldurDomRuns: ["", "Save ", "K", " now", ""]"#),
            "{q}"
        );
        assert!(
            q.contains(r#"property string eldurWhiteSpace: "pre""#),
            "{q}"
        );
        assert!(q.contains(r#"text: "A B\nC""#), "{q}");
        assert!(
            q.contains(r#"property string eldurDomText: "A  B\n  C""#),
            "{q}"
        );
        assert!(
            q.contains(r#"property string eldurWhiteSpace: "pre-line""#),
            "{q}"
        );
    }

    #[test]
    fn a_label_collapses_a_spans_own_spaces_and_stays_one_text() {
        // A line of runs in the label's place has no Text nodes for a script.
        let (q, _) = qml(
            r#"<style>.p{white-space:pre}.n{white-space:normal}.nw{white-space:nowrap}</style>
               <button class=p>A   B<span class=n>x   y</span></button>
               <button class=p>C <span class=n> z
 w </span></button>
               <button><span class=nw>Save</span></button>"#,
        );
        assert!(!q.contains("contentItem: Item"), "{q}");
        assert!(q.contains(r#"text: "A   Bx y""#), "{q}");
        assert!(
            q.contains(r#"property var eldurDomRuns: ["", "A   Bx   y", ""]"#),
            "{q}"
        );
        assert!(q.contains(r#"text: "C  z w""#), "{q}");
        assert!(q.contains(r#"text: "Save""#), "{q}");
    }

    #[test]
    fn a_buttons_runs_split_where_its_nodes_do() {
        // String matching would split "ABB" as "AB" + "B" and "Saave" as
        // "Sa" + "a" + "ve". A node keeps the space before it (" B"), as in
        // Chromium, though the label draws one.
        let (q, _) = qml(r#"<button>A<kbd style="display:none">B</kbd>B</button>
               <button>S<kbd style="display:none">a</kbd>ave</button>
               <button><kbd style="display:none">Go</kbd>Go</button>
               <button>A <kbd style="display:none">K</kbd> B</button>
               <button>C<kbd style="display:none">K </kbd> D</button>
               <button>E <kbd style="display:none">L </kbd> F</button>"#);
        for runs in [
            r#"["", "A", "B", "B", ""]"#,
            r#"["", "S", "a", "ave", ""]"#,
            r#"["Go", "Go", ""]"#,
            r#"["", "A ", "K", " B", ""]"#,
            r#"["", "C", "K", " D", ""]"#,
            r#"["", "E ", "L ", "F", ""]"#,
        ] {
            assert!(
                q.contains(&format!("property var eldurDomRuns: {runs}")),
                "{runs}\n{q}"
            );
        }
    }

    #[test]
    fn hidden_text_is_neither_drawn_nor_read_and_aria_hidden_is_only_drawn() {
        let (q, _) = qml(
            r#"<button>Save<kbd style="display:none">Ctrl S</kbd></button>
               <button>Open<span aria-hidden="true"> ⌘O</span></button>"#,
        );
        assert!(q.contains("text: \"Save\""), "{q}");
        assert!(!q.contains("text: \"Save Ctrl S\""), "{q}");
        assert!(q.contains("text: \"Open ⌘O\""), "{q}");
        assert!(named(&q, "Open"), "{q}");
    }

    #[test]
    fn a_flex_button_lays_out_its_children_in_its_box() {
        let (q, diags) = qml(
            r#"<button style="display:inline-flex;align-items:center;gap:8px;padding:8px 16px">
                 <span>Go</span>
                 <span style="width:12px;height:12px;background:#ffd400"></span>
                 <b>bold</b>
               </button>"#,
        );
        for want in [
            "Button {",
            "RowLayout {",
            "Layout.leftMargin: 8",
            "\"#ffd400\"",
            "text: \"Go bold\"",
        ] {
            assert!(q.contains(want), "no `{want}` in\n{q}");
        }
        assert!(
            !diags.iter().any(|d| d.contains("has element children")),
            "{diags:?}"
        );
    }

    #[test]
    fn text_input_carries_its_attributes() {
        let (q, _) = qml(
            r#"<input type=password id=p name=pw value="v" placeholder="ph" maxlength=8 readonly disabled>"#,
        );
        for want in [
            "TextField {",
            "id: p",
            "text: \"v\"",
            "placeholderText: \"ph\"",
            "echoMode: TextInput.Password",
            "maximumLength: 8",
            "readOnly: true",
            "enabled: false",
            "property string name: \"pw\"",
        ] {
            assert!(q.contains(want), "no `{want}` in\n{q}");
        }
        assert!(!q.contains("not converted"));
    }

    #[test]
    fn input_types_choose_the_control_and_hints() {
        let (q, _) = qml(
            "<input type=email><input type=tel><input type=url><input type=search>\
             <input type=number min=1 max=9 value=3 step=2><input type=range min=0 max=10 value=4 step=2>\
             <input type=checkbox checked><input type=submit value=Go><input type=reset><input type=button value=B>",
        );
        for want in [
            "Qt.ImhEmailCharactersOnly",
            "Qt.ImhDialableCharactersOnly",
            "Qt.ImhUrlCharactersOnly",
            "SpinBox {",
            "from: 1",
            "to: 9",
            "stepSize: 2",
            "Slider {",
            "CheckBox {",
            "checked: true",
            "text: \"Go\"",
            "text: \"Reset\"",
            "text: \"B\"",
        ] {
            assert!(q.contains(want), "no `{want}` in\n{q}");
        }
    }

    #[test]
    fn hidden_inputs_generate_nothing_unless_a_script_wants_them() {
        let (q, _) = qml("<input type=hidden name=csrf value=x><p>p</p>");
        assert!(!q.contains("TextField"), "{q}");
        assert!(!q.contains("csrf"), "{q}");
    }

    #[test]
    fn css_styles_the_control_not_the_basic_style() {
        let html = "<!doctype html><style>input{padding:9px 12px;border:1px solid #cfd6e4;\
            border-radius:8px;background:#fff;color:#123456;font-size:15px;line-height:20px}\
            input::placeholder{color:#abcdef}</style><input placeholder=p>";
        let out = convert_str(html, &Options::default());
        let q = out.main_qml().expect("Main.qml");
        for want in [
            "topPadding: 10",
            "leftPadding: 13",
            "border.width: 1",
            "border.color: \"#cfd6e4\"",
            "radius: 8",
            "color: \"#123456\"",
            "font.pixelSize: 15",
            "implicitHeight: 40",
            "placeholderTextColor: \"#abcdef\"",
        ] {
            assert!(q.contains(want), "no `{want}` in\n{q}");
        }
    }

    #[test]
    fn a_bare_control_gets_the_native_box() {
        let (q, _) = qml("<button>Go</button>");
        assert!(q.contains("Button {"), "{q}");
        assert!(q.contains("text: \"Go\""), "{q}");
        assert!(q.contains("border.color: \"#767676\""), "{q}");
    }

    #[test]
    fn select_keeps_values_and_the_selected_option() {
        let (q, _) = qml(
            r#"<select name=s><option value=a>Alpha</option><option selected>Beta</option></select>"#,
        );
        assert!(q.contains(r#"{ text: "Alpha", value: "a" }"#), "{q}");
        assert!(q.contains(r#"{ text: "Beta", value: "Beta" }"#), "{q}");
        assert!(q.contains("currentIndex: 1"), "{q}");
        assert!(q.contains("valueRole: \"value\""), "{q}");
    }

    #[test]
    fn radios_group_by_name_within_a_form() {
        let (q, _) = qml(
            "<form><input type=radio name=a value=1 checked><input type=radio name=a value=2>\
             <input type=radio name=b></form><input type=radio name=a><input type=radio>",
        );
        assert_eq!(q.matches("ButtonGroup {").count(), 3, "{q}");
        assert_eq!(q.matches("ButtonGroup.group:").count(), 4, "{q}");
        assert!(q.contains("autoExclusive: false"), "{q}");
        assert!(q.contains("property string value: \"2\""), "{q}");
    }

    #[test]
    fn labels_focus_or_toggle_their_control() {
        let (q, _) = qml(
            "<div style='display:flex'><label for=t>Name</label><input id=t></div>\
             <div style='display:flex'><label style='display:flex'><input type=checkbox id=c>Terms</label></div>",
        );
        assert!(q.contains("t.forceActiveFocus();"), "{q}");
        assert!(q.contains("c.click();"), "{q}");
        assert!(named(&q, "Name"), "{q}");
        assert!(named(&q, "Terms"), "{q}");
    }

    #[test]
    fn an_inline_label_is_reported() {
        let (_, d) = qml("<p><label for=t>Name</label></p><input id=t>");
        assert!(d.iter().any(|m| m.contains("is inline")), "{d:?}");
    }

    #[test]
    fn fieldset_with_legend_is_a_group_box() {
        let (q, _) = qml("<fieldset disabled><legend>Plan</legend><p>x</p></fieldset>");
        assert!(q.contains("GroupBox {"), "{q}");
        assert!(q.contains("label: "), "{q}");
        assert!(q.contains("text: \"Plan\""), "{q}");
        assert!(q.contains("enabled: false"), "{q}");
    }

    // Chromium wraps a long legend at the fieldset's content width.
    #[test]
    fn a_legend_is_no_wider_than_its_fieldset_gives_it() {
        let (q, _) = qml("<fieldset id=f><legend>Plan</legend><p>x</p></fieldset>");
        assert!(
            q.contains("width: Math.min(implicitWidth, f.availableWidth)"),
            "{q}"
        );
    }

    // Chromium keeps a legend's own width, max-width and min-width in a
    // narrower fieldset (legend_sizes in inline_dom), padding included.
    #[test]
    fn a_legend_keeps_its_own_width_bounds() {
        let (q, _) = qml(
            "<fieldset id=a><legend style=width:300px>A</legend></fieldset>\
             <fieldset id=b><legend style=min-width:300px>B</legend></fieldset>\
             <fieldset id=c><legend style=max-width:50px>C</legend></fieldset>\
             <fieldset id=d><legend style=width:300px;max-width:50px>D</legend></fieldset>",
        );
        assert!(q.contains("width: 304\n"), "{q}");
        assert!(
            q.contains("width: Math.max(304, Math.min(implicitWidth, b.availableWidth))"),
            "{q}"
        );
        assert!(
            q.contains("width: Math.min(Math.min(implicitWidth, c.availableWidth), 54)"),
            "{q}"
        );
        assert!(q.contains("width: 54\n"), "{q}");
    }

    #[test]
    fn with_no_runtime_a_tabindex_takes_the_focus() {
        let (q, _) = qml("<div tabindex=0>a</div>");
        assert!(q.contains("activeFocusOnTab: true"), "{q}");
        assert!(q.contains("TapHandler"), "{q}");
    }

    #[test]
    fn an_out_of_flow_legend_is_no_label() {
        let (q, _) =
            qml("<fieldset><legend style='position:absolute'>Plan</legend><p>x</p></fieldset>");
        assert!(!q.contains("GroupBox {"), "{q}");
    }

    #[test]
    fn a_disabled_fieldset_holds_its_controls_and_not_its_legends() {
        let (q, _) = qml(
            "<fieldset disabled><legend><button id=l>l</button></legend><button id=o>o</button></fieldset>",
        );
        let (legend, rest) = q.split_once("id: blockFlow").expect("the content");
        assert!(!legend.contains("enabled: false"), "{q}");
        assert!(rest.contains("enabled: false"), "{q}");
    }

    #[test]
    fn textarea_sizes_from_rows_and_scrolls() {
        let (q, _) = qml("<textarea rows=4 cols=10>hi</textarea>");
        assert!(q.contains("ScrollView {"), "{q}");
        assert!(q.contains("TextArea {"), "{q}");
        assert!(q.contains("text: \"hi\""), "{q}");
    }

    #[test]
    fn select_height_ignores_line_height() {
        // Chromium: a select's text box is round(ascent) + round(descent)
        // + 2 whatever its line-height: 39, 35 and 21 here.
        for (css, height) in [
            (
                "font:15px/1.4 sans-serif;padding:9px 12px;border:1px solid #ccc",
                39,
            ),
            (
                "font:30px/1.4 sans-serif;padding:0;border:0;background:#fff",
                35,
            ),
            ("font:15px sans-serif", 21),
        ] {
            let (q, _) = qml(&format!(
                "<select style='{css}'><option>A</option></select>"
            ));
            let combo = q.split("ComboBox {").nth(1).unwrap_or_default();
            let combo = combo.split("contentItem").next().unwrap_or_default();
            assert!(
                combo.contains(&format!("implicitHeight: {height}\n")),
                "{css}\n{q}"
            );
        }
    }

    #[test]
    fn textarea_is_as_tall_as_its_rows() {
        // Chromium: 83px, 3 rows of 21px plus 9px padding and a 1px border
        // each side; `min-height: 76px` does not bind.
        let (q, _) = qml("<style>textarea{font:15px/1.4 sans-serif;padding:9px 12px;\
             border:1px solid #ccc;box-sizing:border-box;width:100%;min-height:76px}</style>\
             <textarea rows=3></textarea>");
        let view = q.split("ScrollView {").nth(1).unwrap_or_default();
        let view = view.split("TextArea {").next().unwrap_or_default();
        assert!(view.contains("implicitHeight: 83"), "{q}");
    }

    #[test]
    fn progress_and_meter_map_to_a_bar() {
        let (q, _) = qml("<progress value=3 max=10></progress><progress></progress>\
             <meter min=0 max=10 low=2 high=8 optimum=9 value=5></meter>");
        assert_eq!(q.matches("ProgressBar {").count(), 3, "{q}");
        assert!(q.contains("indeterminate: true"), "{q}");
        assert!(q.contains("value < 2"), "{q}");
    }

    #[test]
    fn progress_is_drawn_like_chromium() {
        // Chromium draws the native bar half as tall as the box and centred
        // in it (a 10px box: rows 2.5–7.5), a pill with a 1px #b2b2b2
        // track border, filled with `accent-color`; its default size is
        // 10em × 1em.
        let (q, _) = qml("<div style='accent-color:#4f46e5;font-size:14px'>\
             <progress value=7 max=50 style='width:300px;height:10px'></progress>\
             <progress value=1></progress></div>");
        let bars: Vec<&str> = q.split("ProgressBar {").skip(1).collect();
        assert_eq!(bars.len(), 2, "{q}");
        assert!(bars[0].contains("y: parent.height / 4"), "{q}");
        assert!(bars[0].contains("height: parent.height / 2"), "{q}");
        assert!(bars[0].contains("radius: height / 2"), "{q}");
        assert!(bars[0].contains("border.color: \"#b2b2b2\""), "{q}");
        assert!(bars[0].contains("color: \"#4f46e5\""), "{q}");
        assert!(!bars[0].contains("#0075ff"), "{q}");
        assert!(bars[1].contains("implicitWidth: 140\n"), "{q}");
        assert!(bars[1].contains("implicitHeight: 14\n"), "{q}");
    }

    #[test]
    fn checked_controls_use_accent_color() {
        let (q, _) = qml("<input type=checkbox checked style='accent-color:#4f46e5'>");
        assert!(q.contains("#4f46e5"), "{q}");
        assert!(!q.contains("#0075ff"), "{q}");
    }

    #[test]
    fn reset_buttons_restore_initial_state() {
        let (q, _) = qml(
            "<form><input id=t value=v><input type=checkbox id=c checked>\
             <button type=reset id=r>R</button></form>",
        );
        let at = q.find("id: r").expect("reset button");
        let rest = &q[at..];
        assert!(rest.contains("t.text = \"v\";"), "{q}");
        assert!(rest.contains("c.checked = true;"), "{q}");
    }
}
