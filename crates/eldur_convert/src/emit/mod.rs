//! Step 5: the QML tree. Each box picks its QML form (`docs/spec/layout.md`).
//!
//! [`Emitter::block`] dispatches on [`BoxKind`]; each layout kind has its
//! own submodule.

mod accessible;
pub(crate) mod background;
mod carry;
pub(crate) mod component;
mod controls;
pub(crate) use controls::control_fonts_json;
mod components;
mod decoration;
pub(crate) mod dynamic;
mod flex;
mod flow;
mod fonts;
mod grid;
mod ids;
mod image;
mod inline;
pub(crate) mod qt_members;
use background::ELDUR_BACKGROUND_LAYER_QML;
pub(crate) use components::components;
use decoration::{
    ELDUR_BORDER_QML, ELDUR_ROUND_CLIP_QML, ELDUR_SCROLL_INPUT_QML, ELDUR_SCROLLER_QML,
    ELDUR_STICKY_QML,
};
use lists::ELDUR_DISCLOSURE_QML;
use text::ELDUR_TEXT_LINES_QML;
const ELDUR_FILTER_QML: &str = include_str!("EldurFilter.qml");
const ELDUR_FILTER_QSB: &[u8] = include_bytes!("eldur_filter.frag.qsb");
const ELDUR_FILTER_FRAG: &str = include_str!("eldur_filter.frag");
const ELDUR_TEXT_SHADOW_QML: &str = include_str!("EldurTextShadow.qml");
use inline::{ELDUR_INLINE_BOX_QML, ELDUR_LINES_QML, ELDUR_RUN_QML};
pub(crate) use inline::{has_atomic, name_runs, needs_lines_for_boxes};

/// Whether `items`, in a block styled `style`, are laid out as a line of
/// boxes (`inline_flow`) rather than as one `Text`.
pub(crate) fn needs_inline_flow(style: &ComputedStyle, items: &[crate::boxes::Inline<'_>]) -> bool {
    inline::has_atomic(items)
        || inline::needs_lines_for_runs(style, items)
        || inline::needs_lines_for_boxes(items)
}
mod inline_model;
mod keyframes;
mod links;
mod lists;
mod media;
mod paint;
pub(crate) mod shadow;
mod table;
pub(crate) mod templates;
mod text;
pub(crate) mod transform;
pub(crate) mod units;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod world_work;

use std::collections::{BTreeMap, HashMap, HashSet};

use eldur_css::{
    Align, BoxSizing, ComputedStyle, Direction, Display, FlexDirection, Float, LengthAuto,
    Overflow, Position, Size, StyleMap, TextDecorationLine, Visibility,
};
use eldur_dom::{Document, NodeId};
use eldur_js::TargetKind;
use eldur_qml::{Member, Object, Value};

use crate::boxes::{self, BoxKind, Content, Inline, LayoutBox, describe, display_name, node_line};
use crate::diag::Diagnostics;
use crate::{Options, RootKind};
use flow::{Emitted, Escape, MarginSet, has_height};
use ids::Ids;
use units::{ROOT_ID, color, fmt_number, number};

const FLICKABLE_ID: &str = "flickable";
const PAGE_ID: &str = "page";
/// The initial containing block (CSS 2.2 §10.1), when a box has it.
const ICB_ID: &str = "initialContainingBlock";

pub(crate) use accessible::describe_interactive;
pub(crate) use controls::Form;

/// A converted element scripts can address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub qml_id: String,
    pub kind: TargetKind,
}

pub(crate) struct Emitter<'a, 'd> {
    /// What a percentage height of the current block is of, as a percentage of
    /// the viewport: `html`'s containing block is the viewport, and `height:
    /// 100%` passes that on as far as it goes.
    percent_of_vh: Option<f32>,
    /// A percentage height of the current block is of its layout's height: it
    /// is stretched to a definite height, which only the run time knows.
    percent_of_parent: bool,
    /// Those items add up to the parent's height or more, with a sibling.
    percent_fills: bool,
    doc: &'a Document,
    styles: &'a StyleMap,
    options: &'a Options,
    diags: &'d mut Diagnostics,
    ids: Ids,
    /// Elements scripts refer to: they get ids and keep a `Text` to write to.
    wanted: &'a HashSet<NodeId>,
    pub targets: BTreeMap<NodeId, Target>,
    /// Forms with controls, by `<form>` node.
    pub forms: BTreeMap<NodeId, controls::Form>,
    control_ids: BTreeMap<NodeId, String>,
    radio_groups: controls::RadioGroups,
    tapped_labels: HashSet<NodeId>,
    /// The element whose background became the window's (CSS Backgrounds 3
    /// §2.11.2); it is not painted again.
    canvas_node: Option<NodeId>,
    root_node: Option<NodeId>,
    /// The component's root element (`RootKind::Component`): like the
    /// root element, it holds its floats, margins and overlays, but its
    /// overflow is its own, not a viewport's.
    component_node: Option<NodeId>,
    /// The `overflow` the root element or the body hands to the viewport.
    viewport_overflow: (Overflow, Overflow),
    /// The page has a table, so the root needs the table solver.
    has_table: bool,
    /// The box being emitted is an overlay of its containing block, so its
    /// `position` is handled.
    positioned_child: bool,
    /// The box being emitted is a flex or grid item, whose `z-index` applies
    /// though it is not positioned (CSS Flexbox 1 §4.3, CSS Grid 2 §9.5).
    layout_item: bool,
    /// Where `position: absolute` boxes go. At the top it is the initial
    /// containing block.
    abs_block: lists::ContainingBlock,
    /// Where `position: fixed` boxes go, when a transformed ancestor takes
    /// them from the window.
    fixed_block: Option<lists::ContainingBlock>,
    /// An element between the box being emitted and its containing block
    /// can be hidden while the box, which is not its child in QML, cannot.
    hideable_ancestor: bool,
    /// The same for a `position: fixed` box, whose containing block is
    /// further out: a positioned element between them is not its parent.
    hideable_fixed_ancestor: bool,
    /// An item that clips (`overflow` other than `visible`) holds what is
    /// being emitted.
    clipped: bool,
    /// Some overlay reads where its slot is, through the root's functions.
    static_places: bool,
    /// Some overlay was taken out of its block into a frame where the block
    /// is, which reads the block's relative offsets too.
    hoisted_frames: bool,
    /// The highest `z-index` of an overlay inside the page, which cannot
    /// reach above the initial containing block's.
    nested_z: Option<i32>,
    /// The `z` the box being emitted needs for something inside it to paint
    /// over its later siblings: every QML item is a stacking context, where
    /// CSS lets a positioned box paint over the page outside its parent.
    above_flow: Option<Level>,
    /// What the out-of-flow box just emitted holds, as `above_flow` has it:
    /// at `z-index: auto` it makes no stacking context, so that is its level
    /// among the boxes of its block and over what follows it.
    overlay_inside: Option<Level>,
    /// A positioned button whose content is being emitted, and the lift its
    /// own overlays need: they are the button's children beside its content
    /// item, so their lift is the button's and not the content item's.
    button_block: Option<(NodeId, Option<Level>)>,
    /// What a box its own path emits whole (a positioned button) holds over
    /// the flow, for `stacked_whole` to level it by as `above_flow` would.
    whole_inside: Option<Level>,
    /// The stop whose column an overlay emitted here goes to when its
    /// containing block makes no stacking context (`hoisted_host`):
    /// every box between is a block of a column that makes none and clips
    /// nothing, so in CSS it paints among that column's boxes.
    hoist_into: Option<usize>,
    /// The stop whose column an overlay of the initial containing block
    /// emitted here goes to: as `hoist_into`, but when any other box of
    /// that column rises, before it or after.
    icb_hoist_into: Option<usize>,
    /// The box being emitted is a block of a column.
    column_child: bool,
    /// The box whose column is about to be filled is a stop, by this number.
    column_stop: Option<usize>,
    stops: usize,
    /// Overlays on their way to their stop's column, with the stop.
    hoisted: Vec<(usize, Object)>,
    /// The block about to be emitted goes to its stop's column too, leaving
    /// a slot in the flow (`risen_host`): it is raised over what follows its
    /// block, and the rest of its block is not.
    rise_out: bool,
    /// The block being emitted is one that goes out, so its level lifts no
    /// ancestor.
    rising: bool,
    /// The content height in px of the block whose children are being
    /// laid out, when it is definite: their percentage heights resolve
    /// against it (CSS 2.2 §10.5).
    percent_height_base: Option<f32>,
    /// Whether the column being filled has a width its items cannot change,
    /// so one of them may be told to overflow it.
    column_fills: bool,
    /// `position: fixed` boxes whose stacking context's item clips, over the
    /// window outside the `Flickable`, where no clip reaches them.
    fixed: Vec<(Option<String>, Object)>,
    /// The plain colour painted behind the box being emitted, when it is
    /// one (a gradient or image makes it unknown).
    backdrop: Option<eldur_css::Rgba>,
    /// The QML id of each element with an HTML id, for fragment links.
    fragments: BTreeMap<String, String>,
    /// A link on the page goes to a fragment (`href="#…"`).
    fragment_links: bool,
    /// The fragment of the document's URL, which the page opens at.
    start_fragment: Option<String>,
    /// The box being emitted is one of a run of floats that share a line.
    in_float_run: bool,
    /// The block whose column is emitted next holds only floats, which
    /// overflow it: a block after it clears them (`flow.rs`).
    floats_overflow: bool,
    /// The id of the row of floats that overflowed the block just emitted.
    overflowed_floats: Option<String>,
    /// The floats whose lines the block formatting context being emitted
    /// cuts.
    wrap: Option<flow::Wrap>,
    /// The `Text` just emitted ends where floats were among its paragraph's
    /// text ([`crate::boxes::Inline::FloatAnchor`]): its id.
    anchor_end: Option<String>,
    /// The `Text` the next one that starts at floats' anchor continues the
    /// last line of, and that one's id once emitted.
    continue_from: Option<String>,
    continued: Option<String>,
    /// QML modules the emitted objects need beyond the default imports.
    pub imports: std::collections::BTreeSet<&'static str>,
    /// The file each `<img>` shows.
    pub images: BTreeMap<NodeId, crate::images::ImageAsset>,
    pub background_images: BTreeMap<String, String>,
    /// The background images already reported as not found, which an
    /// element using one does not report again.
    pub unserved_backgrounds: std::collections::BTreeSet<String>,
    /// The `MediaPlayer.source` of each `<video>` and `<audio>` with one.
    pub media: BTreeMap<NodeId, String>,
    /// The files inline `<svg>` elements are written to, by path: one for
    /// each colour `currentColor` takes.
    pub svgs: BTreeMap<String, Vec<u8>>,
    /// The page has scripts, whose listeners may cancel what a control does.
    pub scripted: bool,
    /// Scripts reach elements at run time, so every element object says
    /// what it is (`eldurTag`, `eldurClasses`).
    pub runtime_dom: bool,
    /// The runtime resolves some element from the page's rules, and reads what
    /// each element's markup says about itself.
    pub open_elements: bool,
    /// A script writes inline styles or `hidden`, so any item can leave its layout.
    pub hides_items: bool,
    /// A script writes an inline `z-index` (`Analysis::writes_z_index`).
    pub writes_z_index: bool,
    /// Blocks a script hides or shows by `style.display` or `hidden`: the
    /// margins either side of them collapse for both states (#51).
    pub script_hides: HashSet<NodeId>,
    /// The ids of emitted blocks a script hides by their display, shown or
    /// not as loaded: an item holding only these has content while one shows.
    pub hideable_ids: HashSet<String>,
    /// What an author rule still hides once a script clears the element's
    /// own `display` or `hidden` (`Scripts::rules_hide`).
    pub rules_hide: HashSet<NodeId>,
    /// Boxes a class or state may re-level or make a stacking context, and
    /// what they hold: they stay in their block, as a block raised out in
    /// one world and not in another leaves the worlds no common shape.
    restacks: HashSet<NodeId>,
    /// What the stylesheets declare on the elements whose `var()` display a
    /// script may write and their ancestors (`Scripts::sheet_vars`).
    pub sheet_vars: HashMap<NodeId, BTreeMap<String, Option<String>>>,
    /// Of those, the elements a class or state may make a stacking context
    /// or not.
    restack_contexts: HashSet<NodeId>,
    /// Inline elements with no item of their own whose classes bind on a
    /// box they hold (`dynamic::carried_marker`).
    carried: HashSet<NodeId>,
    /// The page holds the rule table: the runtime computes styles of its own.
    pub cascade_rules: bool,
    /// The boxes a script may put block children in.
    gains: HashSet<NodeId>,
    /// See `scripts::live_tables`.
    live_tables: HashSet<NodeId>,
    /// Tables a script creates, probed for their templates: live, and with
    /// columns only from what the script's rows bring at run time.
    made_tables: HashSet<NodeId>,
    /// A script inserts into something found at run time: any empty box.
    gains_any_empty: bool,
    /// `text-align` of the box whose lines are being laid out: what places
    /// an inline-level child, which has its own for its content.
    line_align: eldur_css::TextAlign,
    /// Events run one dispatch over the path from the target.
    pub by_path: bool,
    /// The elements a script hears taps on (`Scripts::tap_heard`): under
    /// [`Self::by_path`] none of them has a handler of its own, so this is
    /// what reacts to a tap.
    pub tap_heard: HashSet<NodeId>,
    /// Scripts read attributes, so elements carry `eldurAttrs`.
    pub script_attrs: bool,
    /// Each element's outermost object carries a marker comment naming its
    /// node, so [`dynamic`] can tell whose properties differ.
    markers: bool,
    /// Who gives the next independent item its height ([`Given`]); its parent
    /// says just before emitting it.
    child_given: Given,
    /// The same for the box being emitted.
    own_given: Given,
    /// Set for the templates' probe document: a template's ids are its
    /// own, so it cannot read a sibling's carry (`carry`).
    no_carry: bool,
    /// Each carried column's last rounding, by the key in its comment
    /// (`carry`).
    excess: HashMap<usize, carry::Excess>,
    /// Elements some condition gives paint, padding or a shadow: they keep
    /// a painting wrapper in every combination, so the forms agree.
    sticky: HashSet<NodeId>,
    /// Elements whose border form differs between combinations: they draw
    /// strips on the sides visible in any of them, in every combination.
    strips: HashMap<NodeId, [bool; 4]>,
    /// Boxes whose border or outline changes form under a state.
    plain_edges: HashSet<NodeId>,
    /// Elements some combination gives a share of their grid area
    /// (`grid::is_share`): their grid keeps a keeper for them in every
    /// combination, so the forms agree.
    shares: HashSet<NodeId>,
    /// Whether the control being emitted is in `plain_edges`.
    plain_control: bool,
    /// Elements `display: none` in the combination being emitted, laid out
    /// as shown and hidden with `visible`.
    collapsed: HashSet<NodeId>,
    /// Elements `display: none` in some combination: each has an id in
    /// every one, so the margins after it can follow its `visible`.
    hideable: HashSet<NodeId>,
    /// The control being emitted is sticky.
    force_paint: bool,
    /// The run being written has its elements' boxes painted by `EldurInlineBox`.
    boxes_drawn: bool,
    /// Created inline elements laid out as items of their own in their
    /// line (`boxes::build_with`).
    inline_items: HashSet<NodeId>,
    /// Inline elements and options a script reaches through `eldurInline`.
    pub inline_covered: std::collections::BTreeSet<NodeId>,
    /// Inline elements the current flow's runs cut into pieces.
    cut_nodes: HashSet<NodeId>,
}

impl<'a, 'd> Emitter<'a, 'd> {
    pub(crate) fn new(
        doc: &'a Document,
        styles: &'a StyleMap,
        options: &'a Options,
        diags: &'d mut Diagnostics,
        wanted: &'a HashSet<NodeId>,
    ) -> Self {
        let mut ids = Ids::default();
        for id in [ROOT_ID, FLICKABLE_ID, PAGE_ID, ICB_ID] {
            ids.reserve(id);
        }
        // `Diagnostics` names the document by its URL.
        let start_fragment = diags
            .document
            .split_once('#')
            .map(|(_, fragment)| fragment.to_owned());
        Self {
            doc,
            styles,
            options,
            diags,
            ids,
            wanted,
            targets: BTreeMap::new(),
            forms: BTreeMap::new(),
            control_ids: BTreeMap::new(),
            radio_groups: BTreeMap::new(),
            tapped_labels: HashSet::new(),
            canvas_node: None,
            root_node: None,
            component_node: None,
            viewport_overflow: (Overflow::Visible, Overflow::Visible),
            has_table: false,
            positioned_child: false,
            layout_item: false,
            abs_block: lists::ContainingBlock::initial(),
            fixed_block: None,
            hideable_ancestor: false,
            hideable_fixed_ancestor: false,
            clipped: false,
            static_places: false,
            hoisted_frames: false,
            nested_z: None,
            above_flow: None,
            overlay_inside: None,
            button_block: None,
            whole_inside: None,
            hoist_into: None,
            icb_hoist_into: None,
            column_child: false,
            column_stop: None,
            stops: 0,
            hoisted: Vec::new(),
            rise_out: false,
            rising: false,
            percent_height_base: None,
            column_fills: true,
            fixed: Vec::new(),
            backdrop: None,
            fragments: BTreeMap::new(),
            fragment_links: false,
            start_fragment,
            in_float_run: false,
            floats_overflow: false,
            overflowed_floats: None,
            wrap: None,
            anchor_end: None,
            continue_from: None,
            continued: None,
            imports: std::collections::BTreeSet::new(),
            images: BTreeMap::new(),
            background_images: BTreeMap::new(),
            unserved_backgrounds: std::collections::BTreeSet::new(),
            media: BTreeMap::new(),
            svgs: BTreeMap::new(),
            runtime_dom: false,
            scripted: false,
            open_elements: false,
            hides_items: false,
            writes_z_index: false,
            script_hides: HashSet::new(),
            hideable_ids: HashSet::new(),
            rules_hide: HashSet::new(),
            restacks: HashSet::new(),
            sheet_vars: HashMap::new(),
            restack_contexts: HashSet::new(),
            carried: HashSet::new(),
            cascade_rules: false,
            gains: HashSet::new(),
            live_tables: HashSet::new(),
            made_tables: HashSet::new(),
            gains_any_empty: false,
            line_align: eldur_css::TextAlign::Start,
            by_path: false,
            tap_heard: HashSet::new(),
            script_attrs: false,
            markers: false,
            percent_of_vh: Some(100.0),
            percent_of_parent: false,
            percent_fills: false,
            child_given: Given::Stretched,
            own_given: Given::Content,
            no_carry: false,
            excess: HashMap::new(),
            sticky: HashSet::new(),
            strips: HashMap::new(),
            plain_edges: HashSet::new(),
            shares: HashSet::new(),
            plain_control: false,
            collapsed: HashSet::new(),
            hideable: HashSet::new(),
            force_paint: false,
            boxes_drawn: false,
            inline_items: HashSet::new(),
            inline_covered: std::collections::BTreeSet::new(),
            cut_nodes: HashSet::new(),
        }
    }

    /// The root object of `Main.qml`: the window, its scrolling surface and
    /// the page.
    pub(crate) fn document(
        &mut self,
        tree: Option<&LayoutBox<'_>>,
        body: Option<&ComputedStyle>,
    ) -> Object {
        let viewport = &self.options.viewport;
        // CSS Backgrounds 3 §2.11.2: the root's background, or the body's when
        // the root has none, colour and images, is the canvas's.
        let has_background = |s: &ComputedStyle| {
            !s.background_color.is_transparent()
                || s.background_layers.iter().any(|l| l.image.is_some())
        };
        let canvas_style = match tree {
            Some(html) if has_background(&html.style) => {
                self.canvas_node = html.node;
                Some(html.style.as_ref().clone())
            }
            _ => match (body, self.doc.body()) {
                (Some(style), Some(node)) if has_background(style) => {
                    self.canvas_node = Some(node);
                    Some(style.clone())
                }
                _ => None,
            },
        };
        let canvas = canvas_style
            .as_ref()
            .map(|s| s.background_color)
            .filter(|c| !c.is_transparent())
            .unwrap_or(eldur_css::Rgba::WHITE);

        // Over a canvas image, what is behind a box is no one colour.
        let canvas_images = canvas_style
            .as_ref()
            .is_some_and(|s| s.background_layers.iter().any(|l| l.image.is_some()));
        self.backdrop = (!canvas_images).then_some(canvas);
        let mut root = match self.options.root {
            RootKind::Window => {
                let mut window = Object::new("ApplicationWindow").with_id(ROOT_ID);
                window.set("visible", true);
                // The canvas is the window's content, not only its clear
                // colour: a picture of the content (`grabToImage`, `ljos
                // render`) leaves the colour out, so the background item
                // paints it too. Both read a property of the window's own,
                // which the runtime writes when a script repaints the canvas:
                // ljos reads a window's `color` as transparent.
                window.members.push(Member::PropertyDecl {
                    ty: "color".to_owned(),
                    name: "eldurCanvas".to_owned(),
                    value: Some(color(canvas)),
                    readonly: false,
                    required: false,
                });
                window.set("color", Value::expr("eldurCanvas"));
                window.set(
                    "background",
                    Value::Object(Box::new(
                        Object::new("Rectangle")
                            .prop("color", Value::expr(format!("{ROOT_ID}.eldurCanvas"))),
                    )),
                );
                if let Some(title) = self.doc.title() {
                    let title = eldur_dom::collapse_whitespace(&title);
                    if !title.is_empty() {
                        window.set("title", Value::String(title));
                    }
                }
                window
            }
            // A component is emitted by `Self::component`, never here.
            RootKind::Item | RootKind::Component => {
                let mut item = Object::new("Item").with_id(ROOT_ID);
                // An `Item` has no title of its own: the host shows the page's
                // from here, and `document.title` reads and writes it, so each
                // page keeps its own while another is up.
                let title = self
                    .doc
                    .title()
                    .map(|t| eldur_dom::collapse_whitespace(&t))
                    .unwrap_or_default();
                item.members.push(eldur_qml::Member::PropertyDecl {
                    ty: "string".to_owned(),
                    name: "title".to_owned(),
                    value: Some(Value::String(title)),
                    readonly: false,
                    required: false,
                });
                item.push_child(
                    Object::new("Rectangle")
                        .prop("anchors.fill", Value::expr("parent"))
                        .prop("color", color(canvas)),
                );
                item
            }
        };
        root.set("width", number(viewport.width));
        root.set("height", number(viewport.height));

        let mut flickable = Object::new("Flickable").with_id(FLICKABLE_ID);
        flickable.set("anchors.fill", Value::expr("parent"));
        flickable.set("contentWidth", Value::expr("width"));
        flickable.set("boundsBehavior", Value::expr("Flickable.StopAtBounds"));
        flickable.set(
            "ScrollBar.vertical",
            Value::Object(Box::new(Object::new("ScrollBar"))),
        );
        // The viewport takes it from the root element, never the body (CSSOM View §4).
        if tree
            .and_then(|html| html.node)
            .and_then(|n| self.styles.style(n))
            .is_some_and(|s| s.scroll_smooth)
        {
            flickable.members.insert(
                0,
                eldur_qml::Member::PropertyDecl {
                    ty: "bool".to_owned(),
                    name: "eldurSmooth".to_owned(),
                    value: Some(Value::Bool(true)),
                    readonly: false,
                    required: false,
                },
            );
        }
        let mut scroll_input = Object::new("EldurScrollInput");
        scroll_input.set("scroller", Value::expr(FLICKABLE_ID));
        scroll_input.id = Some(format!("{FLICKABLE_ID}Input"));
        scroll_input.set("keySource", Value::expr(format!("{FLICKABLE_ID}.parent")));
        scroll_input.set("focus", Value::Bool(true));
        flickable.push_child(scroll_input);
        let mut content_height = "0".to_owned();
        if let Some(html) = tree {
            self.root_node = html.node;
            let line = html.node.and_then(|n| node_line(self.doc, n));
            let margin = |m: &LengthAuto| match m {
                LengthAuto::Length(l) => l.as_px().unwrap_or(0.0),
                LengthAuto::Auto => 0.0,
            };
            let (mt, mr, mb, ml) = (
                margin(&html.style.margin.top),
                margin(&html.style.margin.right),
                margin(&html.style.margin.bottom),
                margin(&html.style.margin.left),
            );
            let emitted = self.block(html, TextDecorationLine::default());
            // `hidden` on the viewport stops the user; scripts can still move it.
            if self.viewport_overflow.1 == Overflow::Hidden
                || self.viewport_overflow.1 == Overflow::Clip
            {
                flickable.set("interactive", false);
            }
            if matches!(self.viewport_overflow.0, Overflow::Hidden | Overflow::Clip) {
                flickable.set("flickableDirection", Value::expr("Flickable.VerticalFlick"));
                for input in flickable.children_mut() {
                    if input.type_name == "EldurScrollInput" {
                        input.set("userScrollsX", false);
                    }
                }
            }
            let mut page = if emitted.collapse_through {
                Object::new("Item")
            } else {
                emitted.obj
            };
            if let Some(node) = html.node
                && let Some(target) = self.targets.get_mut(&node)
            {
                target.qml_id = PAGE_ID.to_owned();
            }
            page.id = Some(PAGE_ID.to_owned());
            // Sized as any block against the initial containing block, the
            // window (CSS 2 §10.3.3): its own width, or the window's less its
            // margins.
            let insets = self.insets(&html.style, line);
            let extra = match html.style.box_sizing {
                eldur_css::BoxSizing::ContentBox => insets.horizontal(),
                eldur_css::BoxSizing::BorderBox => 0.0,
            };
            let own = |size: &Size| match size {
                Size::Length(l) => Some(match l.as_px() {
                    Some(px) => units::fmt_number(units::round(px + extra)),
                    None if extra == 0.0 => units::length_expr(l, &format!("{FLICKABLE_ID}.width")),
                    None => format!(
                        "{} + {}",
                        units::length_expr(l, &format!("{FLICKABLE_ID}.width")),
                        units::fmt_number(units::round(extra))
                    ),
                }),
                _ => None,
            };
            let own_width = own(&html.style.width);
            let mut width = own_width.clone().unwrap_or_else(|| {
                let mut width = format!("{FLICKABLE_ID}.width");
                if ml + mr != 0.0 {
                    width = format!("{width} - {}", units::fmt_number(units::round(ml + mr)));
                }
                width
            });
            if let Some(max) = own(&html.style.max_width) {
                width = format!("Math.min({width}, {max})");
            }
            if let Some(min) = own(&html.style.min_width) {
                width = format!("Math.max({width}, {min})");
            }
            // The content box is never narrower than nothing, so the border
            // box never than its padding and borders (§10.3.3). A
            // `content-box` width of its own has them added already.
            let may_undercut = extra == 0.0 || own_width.is_none();
            if insets.horizontal() > 0.0 && may_undercut {
                let floor = units::round(insets.horizontal());
                width = match width.parse::<f64>() {
                    Ok(px) => units::fmt_number(px.max(floor)),
                    Err(_) => format!("Math.max({width}, {})", units::fmt_number(floor)),
                };
            }
            page.set("width", Value::expr(width));
            let auto_left = html.style.margin.left == LengthAuto::Auto;
            let auto_right = html.style.margin.right == LengthAuto::Auto;
            // `auto` margins take what the used width leaves, which a
            // `max-width` narrows as much as a `width` does (§10.4).
            let constrained = own_width.is_some() || own(&html.style.max_width).is_some();
            if constrained && auto_left {
                // Auto margins share what the width leaves of the window, and
                // are zero when it leaves nothing (§10.3.3).
                page.set(
                    "x",
                    Value::expr(if auto_right {
                        format!("Math.max(0, ({FLICKABLE_ID}.width - width) / 2)")
                    } else {
                        format!(
                            "Math.max(0, {FLICKABLE_ID}.width - width - {})",
                            units::fmt_number(units::round(mr))
                        )
                    }),
                );
            } else if ml != 0.0 {
                page.set("x", number(ml));
            }
            if mt != 0.0 {
                page.set("y", number(mt));
            }
            // The page scrolls sideways as far as the root's margin box
            // reaches past the window, as Chromium's `scrollWidth` has it,
            // whatever its `overflow-x`: a script moves it there, and the
            // user does unless `overflow-x` is hidden.
            let mut reach = format!("{PAGE_ID}.x + {PAGE_ID}.width");
            if mr != 0.0 {
                reach = format!("{reach} + {}", units::fmt_number(units::round(mr)));
            }
            flickable.set(
                "contentWidth",
                Value::expr(format!("Math.max(width, {reach})")),
            );
            content_height = format!("{PAGE_ID}.implicitHeight");
            if mt + mb != 0.0 {
                content_height = format!(
                    "{content_height} + {}",
                    units::fmt_number(units::round(mt + mb))
                );
            }
            if !matches!(html.style.width, Size::Auto | Size::Length(_))
                || !matches!(html.style.max_width, Size::None | Size::Length(_))
            {
                self.diags.info(
                    "css",
                    line,
                    "the root element's intrinsic width is taken as the window's".to_owned(),
                );
            }
            let initial = std::mem::take(&mut self.abs_block.overlays);
            let (below, above): (Vec<_>, Vec<_>) = initial
                .into_iter()
                .partition(|(_, o)| matches!(o.get("z"), Some(Value::Number(z)) if *z < 0.0));
            self.report_z_above_initial(&above);
            // Paints over the canvas but under everything in flow.
            if !below.is_empty() {
                let mut block = initial_block();
                block.set("z", Value::Number(-1.0));
                push_overlays(&mut block, below);
                flickable.push_child(block);
            }
            if self.options.source_comments
                && let Some(node) = html.node
            {
                flickable
                    .members
                    .push(Member::Comment(describe(self.doc, node)));
            }
            if let Some(layers) = canvas_style
                .as_ref()
                .and_then(|from| self.canvas_layers(&html.style, from, line))
            {
                flickable.push_child(layers);
            }
            flickable.push_child(page);
            if !above.is_empty() {
                let mut block = initial_block().with_id(ICB_ID);
                push_overlays(&mut block, above);
                flickable.push_child(block);
                content_height = height_with_initial_block(&content_height);
            }
        }
        flickable.set("contentHeight", Value::expr(content_height));
        root.push_child(flickable);
        for (comment, fixed) in std::mem::take(&mut self.fixed) {
            if let Some(comment) = comment {
                root.members.push(Member::Comment(comment));
            }
            root.push_child(fixed);
        }
        for group in self.radio_groups.values() {
            root.push_child(Object::new("ButtonGroup").with_id(group.clone()));
        }
        if self.has_table {
            Self::table_solver(&mut root);
        }
        if self.static_places {
            lists::static_place_functions(&mut root, self.hoisted_frames);
        }
        if self.fragment_links {
            self.scroll_to_fragment(&mut root);
        }
        self.open_at_fragment(&mut root);
        self.finish_resets(&mut root);
        self.report_inline_labels();
        fonts::fallback_lines(&mut root, &mut self.ids);
        carry::strip_hints(&mut root);
        keyframes::bind_layout_motion(&mut root);
        paint::snap_rounded_boxes(&mut root, false);
        paint::native_text(&mut root, false);
        root
    }

    /// A block-level box and its margins, as its parent's flow sees it.
    pub(super) fn block(&mut self, b: &LayoutBox<'_>, inherited: TextDecorationLine) -> Emitted {
        self.block_box(b, inherited, false)
    }

    /// A flex or grid item: it establishes an independent formatting
    /// context (CSS Flexbox 1 §4, CSS Grid 2 §6), so no child margin
    /// escapes it, and its own margins do not collapse.
    pub(super) fn item(&mut self, b: &LayoutBox<'_>, inherited: TextDecorationLine) -> Emitted {
        self.block_box(b, inherited, true)
    }

    /// [`Self::item`] for an item of a flex or grid container.
    pub(super) fn layout_item(
        &mut self,
        b: &LayoutBox<'_>,
        inherited: TextDecorationLine,
    ) -> Emitted {
        self.layout_item = true;
        self.item(b, inherited)
    }

    fn block_box(
        &mut self,
        b: &LayoutBox<'_>,
        inherited: TextDecorationLine,
        independent: bool,
    ) -> Emitted {
        // Its own: the boxes inside it are not the container's items.
        let layout_item = std::mem::take(&mut self.layout_item);
        let given = if independent {
            std::mem::replace(&mut self.child_given, Given::Stretched)
        } else {
            Given::Content
        };
        let outer_given = std::mem::replace(&mut self.own_given, given);
        let outer = std::mem::replace(&mut self.line_align, b.style.text_align);
        // Floats cut every line of their block formatting context, nested
        // blocks' too, and none of another's (CSS 2.2 §9.5).
        let own_context = b.kind != BoxKind::Block
            || independent
            || establishes_bfc(&b.style)
            || self.is_top(b.node);
        let outer_wrap = if own_context { self.wrap.take() } else { None };
        let rising = std::mem::take(&mut self.rise_out);
        let outer_rising = std::mem::replace(&mut self.rising, rising);
        let (outer_hoist, outer_icb_hoist, outer_stop) = self.enter_stop(b, layout_item);
        let e = self.block_box_in_lines(b, inherited, independent, layout_item);
        self.hoist_into = outer_hoist;
        self.icb_hoist_into = outer_icb_hoist;
        self.column_stop = outer_stop;
        self.rising = outer_rising;
        if outer_wrap.is_some() {
            self.wrap = outer_wrap;
        }
        self.line_align = outer;
        self.own_given = outer_given;
        e
    }

    /// Where the overlays inside `b` may go (`hoisted_host`): a box that
    /// is a stacking context, or the page, is a stop its column's blocks go
    /// to; a block of a column that is neither, and clips nothing, keeps its
    /// column's. Returns what to restore.
    fn enter_stop(
        &mut self,
        b: &LayoutBox<'_>,
        layout_item: bool,
    ) -> (Option<usize>, Option<usize>, Option<usize>) {
        let style = &*b.style;
        let column_child = std::mem::take(&mut self.column_child);
        let page = b
            .node
            .is_some_and(|n| Some(n) == self.doc.body() || self.is_top(Some(n)));
        let stop = page
            || ((boxes::is_containing_block(style) || layout_item) && style.z_index.is_some())
            || boxes::is_context_at_auto(style);
        // A block that rises keeps its overlays: they paint over it, and
        // its host goes to the stop's column after theirs.
        let keeps = !stop
            && !self.rising
            && column_child
            && b.kind == BoxKind::Block
            && style.overflow_x == Overflow::Visible
            && style.overflow_y == Overflow::Visible;
        let (inner, inner_icb) = if keeps {
            (self.hoist_into, self.icb_hoist_into)
        } else {
            (None, None)
        };
        let id = stop.then(|| {
            self.stops += 1;
            self.stops
        });
        (
            std::mem::replace(&mut self.hoist_into, inner),
            std::mem::replace(&mut self.icb_hoist_into, inner_icb),
            std::mem::replace(&mut self.column_stop, id),
        )
    }

    fn block_box_in_lines(
        &mut self,
        b: &LayoutBox<'_>,
        inherited: TextDecorationLine,
        independent: bool,
        layout_item: bool,
    ) -> Emitted {
        let style = &*b.style;
        let line = b.node.and_then(|n| node_line(self.doc, n));
        match b.kind {
            BoxKind::Block | BoxKind::Flex | BoxKind::Grid => {}
            BoxKind::Replaced => {
                if let Some(node) = b.node
                    && let Some(control) = controls::classify(self.doc, node)
                {
                    let e = self.control(b, node, control, line);
                    return self.stacked_whole(e, b, line, layout_item);
                }
                if let Some(node) = b.node
                    && self.doc.element(node).is_some_and(|e| {
                        (e.is_html() && e.local_name() == "img")
                            || (e.is_svg() && e.local_name() == "svg")
                            || crate::images::object_image(e).is_some()
                    })
                {
                    let e = self.image(b, node, line);
                    return self.stacked_whole(e, b, line, layout_item);
                }
                if let Some(node) = b.node
                    && self
                        .doc
                        .element(node)
                        .is_some_and(|e| e.is_html() && matches!(e.local_name(), "video" | "audio"))
                {
                    let e = self.media_element(b, node, line);
                    return self.stacked_whole(e, b, line, layout_item);
                }
                let e = self.replaced(b, line);
                return self.stacked_whole(e, b, line, layout_item);
            }
            BoxKind::Table => match style.display {
                Display::Table | Display::InlineTable => {
                    self.has_table = true;
                    self.positioned_child = false;
                    let e = if self.table_to_fill(b) && !self.is_live_table(b) {
                        self.column_to_fill(b, inherited, line)
                    } else {
                        self.table(b, inherited, line)
                    };
                    return self.stacked_whole(e, b, line, layout_item);
                }
                Display::TableCell | Display::TableCaption => {}
                // A section with no rows yet stands as a box of its own for
                // a script to fill.
                _ if b.node.is_some_and(|n| self.gains.contains(&n)) => {}
                _ => self.unsupported_layout(b, line),
            },
        }
        self.out_of_flow(b, line);
        if let Some(node) = b.node
            && let Some((legend, rest)) = fieldset_parts(self.doc, b)
        {
            let e = self.fieldset(b, node, legend, rest, inherited, line);
            return self.transformed(e, b, line);
        }
        let decoration = TextDecorationLine {
            underline: inherited.underline || style.text_decoration_line.underline,
            overline: inherited.overline || style.text_decoration_line.overline,
            line_through: inherited.line_through || style.text_decoration_line.line_through,
        };
        let paint_background = b.node.is_none() || b.node != self.canvas_node;
        let mut deco = self.decoration(style, paint_background, line);
        // CSS Overflow 3 §3.3: the root's overflow, or the body's when the root's
        // is `visible`, is the viewport's and the box itself does not clip.
        let root = b.node.is_some() && b.node == self.root_node;
        let body = b.node.is_some() && b.node == self.doc.body();
        if root || body && self.viewport_overflow == (Overflow::Visible, Overflow::Visible) {
            self.viewport_overflow = (style.overflow_x, style.overflow_y);
            deco.scroll = None;
            deco.clips = false;
        }
        deco.hint = hint(self.doc, b);
        if b.node.is_some_and(|n| self.sticky.contains(&n)) {
            deco.paints = true;
        }
        deco.strips = b.node.and_then(|n| self.strips.get(&n).copied());
        deco.plain_edges = b.node.is_some_and(|n| self.plain_edges.contains(&n));
        let wanted = b.node.is_some_and(|n| self.wanted.contains(&n));
        let mt = self.vertical_margin(&style.margin.top, line);
        let mb = self.vertical_margin(&style.margin.bottom, line);
        // The page's root is the initial containing block's. A component
        // root is the block it was in the page: its first and last
        // children's margins collapse through it as there, outside the box
        // its user places (CSS 2.2 §8.3.1).
        let page_root = b.node.is_some() && b.node == self.root_node;
        let bfc_root = independent || establishes_bfc(style) || page_root;
        let top_open = !bfc_root && deco.insets.top == 0.0;
        let bottom_open = !bfc_root && deco.insets.bottom == 0.0 && !self.has_used_height(style);

        let mut escaped_top = MarginSet::default();
        let mut escaped_cases = None;
        let mut escaped_bottom = MarginSet::default();
        let mut escaped_bottom_cases = None;
        let mut only_slots = false;
        let outer_backdrop = self.backdrop;
        self.backdrop = if deco.gradients {
            None
        } else if paint_background {
            outer_backdrop.map(|under| over(style.background_color, under))
        } else {
            outer_backdrop
        };
        // What it holds out of flow is in the clipping item with its flow.
        let outer_clipped = self.clipped;
        self.clipped = outer_clipped || deco.clips;
        let outer_abs = boxes::is_containing_block(style).then(|| {
            let mut block = lists::ContainingBlock::of(b.node, style);
            block.clipped = self.clipped;
            if let Some(stop) = self.hoist_into {
                let html_id = b
                    .node
                    .and_then(|n| self.doc.element(n))
                    .and_then(|e| e.id())
                    .map(str::to_owned);
                block.hoist = Some((stop, html_id, hint(self.doc, b)));
            }
            std::mem::replace(&mut self.abs_block, block)
        });
        let outer_fixed = boxes::is_fixed_containing_block(style).then(|| {
            self.fixed_block
                .replace(lists::ContainingBlock::of(b.node, style))
        });
        let outer_above_flow = self.above_flow.take();
        let outer_fills = std::mem::replace(&mut self.column_fills, false);
        let outer_hideable = self.hideable_ancestor;
        let outer_hideable_fixed = self.hideable_fixed_ancestor;
        let hideable = style.visibility == eldur_css::Visibility::Collapse
            || b.node
                .is_some_and(|n| self.collapsed.contains(&n) || self.wanted.contains(&n))
            || (self.markers && b.node.is_some());
        self.hideable_ancestor = outer_abs.is_none() && (outer_hideable || hideable);
        self.hideable_fixed_ancestor = outer_fixed.is_none() && (outer_hideable_fixed || hideable);
        let gains = b.node.is_some_and(|n| {
            self.gains.contains(&n) || (self.gains_any_empty && matches!(b.content, Content::Empty))
        });
        let (in_flow, leaving) = lists::split_out_of_flow(b);
        let mut corner_slots = Vec::new();
        for c in leaving {
            if let Some(mut slot) = self.out_of_flow_box(c, 0.0) {
                if deco.insets.left != 0.0 {
                    slot.set("x", number(deco.insets.left));
                }
                if deco.insets.top != 0.0 {
                    slot.set("y", number(deco.insets.top));
                }
                self.report_aligned_static_place(b, c, line);
                // Not among the container's items, so a script's DOM is
                // told where the box goes between them.
                if self.runtime_dom
                    && let Content::Blocks(children) = &b.content
                    && let Some(order) =
                        children.iter().position(|sibling| std::ptr::eq(sibling, c))
                {
                    slot.members.insert(
                        0,
                        eldur_qml::Member::PropertyDecl {
                            ty: "int".to_owned(),
                            name: "eldurOrder".to_owned(),
                            value: Some(Value::Number(order as f64)),
                            readonly: true,
                            required: false,
                        },
                    );
                }
                corner_slots.push(slot);
            }
        }
        // A decorated block whose children's percentages are of its height
        // has its content fill it, inside the insets.
        let mut fill_content = false;
        let mut inner = match &b.content {
            Content::Blocks(_) if b.kind == BoxKind::Flex => {
                Some((self.flex(b, &in_flow, decoration, line), "Content"))
            }
            Content::Blocks(_) if b.kind == BoxKind::Grid => {
                Some((self.grid(b, &in_flow, decoration, line), "Content"))
            }
            Content::Blocks(_) => {
                // Percentages are of the used height, after `min-height`
                // and `max-height` (CSS 2 §10.5, §10.7).
                let base = match &style.height {
                    Size::Length(h) => h.as_px().map(|px| {
                        let used = grid::clamped_px(px, &style.min_height, &style.max_height);
                        match style.box_sizing {
                            BoxSizing::ContentBox => used,
                            BoxSizing::BorderBox => (used - deco.insets.vertical()).max(0.0),
                        }
                    }),
                    _ => None,
                };
                let outer = std::mem::replace(&mut self.percent_height_base, base);
                let vh = match &style.height {
                    Size::Length(eldur_css::Length::Linear(l))
                        if l.px == 0.0 && l.vw == 0.0 && l.vh == 0.0 =>
                    {
                        self.percent_of_vh.map(|v| v * l.percent / 100.0)
                    }
                    Size::Length(eldur_css::Length::Linear(l))
                        if l.px == 0.0 && l.vw == 0.0 && l.percent == 0.0 =>
                    {
                        Some(l.vh)
                    }
                    _ => None,
                };
                let outer_vh = std::mem::replace(&mut self.percent_of_vh, vh);
                // Its content can fill it unless it clips or scrolls, which
                // put the content in a part of their own.
                let fillable =
                    matches!(style.height, Size::Auto) && !deco.clips && deco.scroll.is_none();
                // A row's line is as high as its items with their children's
                // percentages left `auto` (css-flexbox §9.4 step 11). Qt's
                // line is as high as the laid-out items, so a percentage
                // resolves only where it adds nothing to the line: children
                // that would be 0 high.
                let line = self.own_given == Given::Line
                    && !in_flow.is_empty()
                    && in_flow.iter().all(|k| auto_height_is_zero(k));
                // Decorated, the box is as high as its content, so the
                // content fills it only for percentages that need its height
                // and add nothing to the content's own.
                let percent_children = || in_flow.iter().filter(|k| has_percent_height(k));
                let decorated_fills = percent_children().next().is_some()
                    && percent_children().all(|k| auto_height_is_zero(k));
                let of_parent = fillable
                    && (self.own_given == Given::Definite || line)
                    && (!deco.needed() || decorated_fills);
                fill_content = of_parent && deco.needed();
                let outer_of_parent = std::mem::replace(&mut self.percent_of_parent, of_parent);
                let percents: f32 = in_flow
                    .iter()
                    .map(|k| match &k.style.height {
                        Size::Length(eldur_css::Length::Linear(l)) => l.percent,
                        _ => 0.0,
                    })
                    .sum();
                let fills = of_parent && in_flow.len() > 1 && percents >= 100.0;
                let outer_fills_percent = std::mem::replace(&mut self.percent_fills, fills);
                self.column_fills = b.kind == BoxKind::Block
                    && style.display == eldur_css::Display::Block
                    && style.float == eldur_css::Float::None
                    && !matches!(
                        style.position,
                        eldur_css::Position::Absolute | eldur_css::Position::Fixed
                    )
                    && match &style.width {
                        Size::Auto => outer_fills,
                        Size::Length(l) => l.as_px().is_some(),
                        _ => false,
                    };
                let mut column = self.column(&in_flow, decoration, top_open, bottom_open);
                self.column_fills = false;
                self.percent_height_base = outer;
                self.percent_of_vh = outer_vh;
                self.percent_of_parent = outer_of_parent;
                self.percent_fills = outer_fills_percent;
                // Undecorated, the column is the box, and Qt would centre
                // or spread its items in a stretched or grown height.
                let stretched = matches!(style.height, Size::Auto)
                    && !deco.needed()
                    && matches!(self.own_given, Given::Line | Given::Grown);
                if (of_parent || stretched)
                    && !fills
                    && let Some(obj) = &mut column.obj
                {
                    // What is left of its height stays below its items.
                    obj.push_child(Object::new("Item").prop("Layout.fillHeight", true));
                }
                escaped_top = column.escaped_top;
                escaped_cases = column.escaped_cases;
                escaped_bottom = column.escaped_bottom;
                escaped_bottom_cases = column.escaped_bottom_cases;
                only_slots = column.only_slots;
                column.obj.map(|o| (o, "Content"))
            }
            Content::Inline(items)
                if needs_inline_flow(style, items)
                    // RichText has no `lineLaidOut` to make the triangle's room.
                    || (b.marker.as_ref().is_some_and(|m| m.in_line)
                        && text::needs_html(items, &text::font_family(&style.font_family))) =>
            {
                let mut flow = self.inline_flow(b, decoration, items, line);
                if flow.type_name == "EldurLines" {
                    self.wrap_flow(&mut flow);
                }
                Some((flow, "Content"))
            }
            Content::Inline(items) => {
                let continues = matches!(items.first(), Some(Inline::FloatAnchor(_)))
                    .then(|| self.continue_from.take())
                    .flatten();
                // Not continuing a line, the text after floats starts its own,
                // whose first space collapses away when it is collapsible.
                let trimmed;
                let items = match items.as_slice() {
                    [Inline::FloatAnchor(spaces), Inline::Text(t), rest @ ..]
                        if continues.is_none() && spaces.after && t.starts_with(' ') =>
                    {
                        let t = t[1..].to_owned();
                        trimmed = (!t.is_empty())
                            .then_some(Inline::Text(t))
                            .into_iter()
                            .chain(rest.iter().cloned())
                            .collect::<Vec<_>>();
                        &trimmed
                    }
                    _ => items,
                };
                let mut text = self.text(style, decoration, items, line);
                self.wrap_lines(&mut text);
                if let Some(before) = continues {
                    let id = self.claim_text_id(&mut text, "continued text");
                    self.continue_line(&mut text, &before);
                    self.continued = Some(id);
                }
                if matches!(items.last(), Some(Inline::FloatAnchor(_))) && self.wrap.is_none() {
                    self.anchor_end = Some(self.claim_text_id(&mut text, "anchored text"));
                }
                if self.runtime_dom {
                    self.declare_inline_model(&mut text, b, decoration, items);
                }
                if matches!(b.kind, BoxKind::Flex | BoxKind::Grid) {
                    place_anonymous_item(&mut text, style, b.kind, &mut self.ids);
                }
                Some((text, "Text"))
            }
            Content::Empty if gains && b.kind == BoxKind::Flex => {
                Some((self.flex_to_fill(b, decoration, line), "Content"))
            }
            Content::Empty if gains && b.kind == BoxKind::Grid => {
                Some((self.grid_to_fill(b, decoration, line), "Content"))
            }
            Content::Empty => None,
        };
        self.column_fills = outer_fills;
        self.backdrop = outer_backdrop;
        self.hideable_ancestor = outer_hideable;
        self.hideable_fixed_ancestor = outer_hideable_fixed;
        self.clipped = outer_clipped;
        let (overlays, block_id) = match outer_abs {
            Some(outer) => {
                let own = std::mem::replace(&mut self.abs_block, outer);
                (own.overlays, own.id)
            }
            None => (Vec::new(), None),
        };
        let mut overlays = overlays;
        if let Some(outer) = outer_fixed
            && let Some(own) = std::mem::replace(&mut self.fixed_block, outer)
        {
            overlays.extend(own.overlays);
        }
        if inner.is_none() && (wanted || gains || b.marker.is_some()) {
            // Scripts write text into it; a marker still has its line.
            let mut text = self.text(style, decoration, &[], line);
            if self.runtime_dom {
                inline_model::declare_pre(&mut text, style);
            }
            inner = Some((text, "Text"));
        }
        if let Some(marker) = b.marker.as_ref().filter(|m| m.in_line)
            && let Some((obj, _)) = &mut inner
        {
            let own_colour = marker.style.color != style.color;
            lists::disclosure_in_line(obj, marker, own_colour);
        }

        if inner.is_none()
            && top_open
            && bottom_open
            && !wanted
            && overlays.is_empty()
            && block_id.is_none()
            && !self.static_animation(style)
        {
            let mut top = MarginSet::of(mt);
            // With no item, every child margin is in `escaped_top`.
            top.join(escaped_top);
            top.join(MarginSet::of(mb));
            let mut obj = Object::new("Item");
            // It has no height, but its margin box still counts towards a
            // shrink-to-fit width (CSS 2 §10.3.5).
            if !outer_fills {
                let content = match &style.width {
                    Size::Length(l) => l.as_px().map(|px| {
                        let used = grid::clamped_px(px, &style.min_width, &style.max_width);
                        match style.box_sizing {
                            BoxSizing::ContentBox => used + deco.insets.horizontal(),
                            BoxSizing::BorderBox => used.max(deco.insets.horizontal()),
                        }
                    }),
                    _ => None,
                };
                let side = |m: &LengthAuto| match m {
                    LengthAuto::Length(l) => l.as_px().unwrap_or(0.0),
                    LengthAuto::Auto => 0.0,
                };
                let width = side(&style.margin.left)
                    + content.unwrap_or(deco.insets.horizontal())
                    + side(&style.margin.right);
                if units::round(width) > 0.0 {
                    obj.set("implicitWidth", Value::Number(units::round(width)));
                    obj.set("Layout.preferredHeight", Value::Number(0.0));
                }
            }
            return Emitted {
                obj,
                top,
                bottom: MarginSet::default(),
                collapse_through: true,
                top_cases: None,
                bottom_cases: None,
            };
        }
        let mut top = MarginSet::of(mt);
        let mut top_cases = None;
        if top_open {
            top.join(escaped_top);
            top_cases = escaped_cases.map(|e: Escape| e.joined(MarginSet::of(mt)));
        }
        let mut bottom = MarginSet::of(mb);
        let mut bottom_cases = None;
        if bottom_open {
            bottom.join(escaped_bottom);
            bottom_cases = escaped_bottom_cases.map(|e: Escape| e.joined(MarginSet::of(mb)));
        }
        if only_slots && top_open && bottom_open {
            top.join(bottom);
            bottom = MarginSet::default();
            bottom_cases = None;
        }

        let html_id = b
            .node
            .and_then(|n| self.doc.element(n))
            .and_then(|e| e.id())
            .map(str::to_owned);
        let outer_id = match (&html_id, wanted) {
            // Its overlays that went to a stop's column are placed by it.
            _ if block_id.is_some() => block_id,
            (Some(id), _) => Some(self.claim_html_id(id)),
            (None, true) => Some(self.ids.claim(&hint(self.doc, b))),
            (None, false) if b.node.is_some_and(|n| self.hideable.contains(&n)) => {
                Some(self.ids.claim(&hint(self.doc, b)))
            }
            (None, false) => None,
        };
        // A layout whose children refer to it by id keeps that id, so an
        // HTML id goes on a wrapper.
        let inner_has_id = inner.as_ref().is_some_and(|(o, _)| o.id.is_some());
        // Text and the children a script adds stack, in one box.
        let text_then_flow = gains && matches!(&inner, Some((_, "Text")));
        let needs_wrapper = deco.needed()
            || text_then_flow
            || inner.is_none()
            || (has_height(style) && inner.is_some())
            || (inner_has_id && outer_id.is_some())
            || b.marker.as_ref().is_some_and(|m| !m.in_line)
            || !overlays.is_empty()
            || !corner_slots.is_empty()
            || style.display == Display::TableCell;
        let (mut obj, kind) = if needs_wrapper {
            let inner = inner.map(|(mut obj, suffix)| {
                let id = match (&obj.id, &outer_id) {
                    (Some(own), _) => own.clone(),
                    (None, Some(outer)) if self.ids.try_exact(&format!("{outer}{suffix}")) => {
                        format!("{outer}{suffix}")
                    }
                    _ => self.ids.claim(&format!("{} {suffix}", hint(self.doc, b))),
                };
                obj.id = Some(id.clone());
                (obj, id)
            });
            // Flex and grid layouts distribute the box's height (a
            // `height`, `min-height` or a stretching parent) among their
            // items, so they fill it; block flow keeps its content height.
            let fill = matches!(b.kind, BoxKind::Flex | BoxKind::Grid) || fill_content;
            let mut extra = Vec::new();
            if let Some(marker) = b.marker.as_ref().filter(|m| !m.in_line) {
                extra.push(self.marker(b, marker));
            }
            extra.append(&mut corner_slots);
            extra.extend(overlays.into_iter().map(|(_, overlay)| overlay));
            let flow_text = inner
                .as_ref()
                .filter(|_| text_then_flow)
                .map(|(_, id)| id.clone());
            let mut wrapper =
                self.wrap_with(style, &deco, paint_background, inner, extra, fill, line);
            if let Some(text) = flow_text {
                self.add_script_flow(&mut wrapper, &text, &deco, b);
            }
            (wrapper, TargetKind::Box)
        } else {
            let (obj, suffix) = inner.unwrap_or((Object::new("Item"), "Content"));
            let kind = if suffix == "Text" {
                TargetKind::Text
            } else {
                TargetKind::Box
            };
            (obj, kind)
        };
        if let Some(id) = &outer_id {
            obj.id = Some(id.clone());
            if let Some(html_id) = html_id.filter(|_| wanted) {
                // The runtime's `getElementById` finds items by it.
                obj.set("objectName", Value::String(html_id));
            }
            if let Some(node) = b.node
                && wanted
            {
                self.targets.insert(
                    node,
                    Target {
                        qml_id: id.clone(),
                        kind,
                    },
                );
            }
        }
        self.label_tap(&mut obj, b.node);
        self.visibility(&mut obj, style);
        self.stack_above_flow(&mut obj, b, outer_above_flow, layout_item);
        let e = Emitted {
            obj,
            top,
            bottom,
            collapse_through: false,
            top_cases,
            bottom_cases,
        };
        self.transformed(e, b, line)
    }

    /// Makes the box the text and block children of a script's filling: the
    /// text comes first, the column below, and each takes no height while
    /// it is empty. In CSS an empty box is no taller than its insets.
    fn add_script_flow(
        &mut self,
        wrapper: &mut Object,
        text: &str,
        deco: &decoration::Decoration,
        b: &LayoutBox<'_>,
    ) {
        let flow_id = self.ids.claim(&format!("{} flow", hint(self.doc, b)));
        let insets = deco.insets;
        let text_height = format!("({text}.text === \"\" ? 0 : {text}.implicitHeight)");
        wrapper.set(
            "implicitWidth",
            Value::expr(format!(
                "Math.max({text}.implicitWidth, {flow_id}.implicitWidth) + {}",
                insets.horizontal()
            )),
        );
        wrapper.set(
            "implicitHeight",
            Value::expr(format!(
                "{text_height} + {flow_id}.implicitHeight + {}",
                insets.vertical()
            )),
        );
        let mut flow = Object::new("ColumnLayout");
        flow.id = Some(flow_id);
        flow.set("spacing", Value::Number(0.0));
        flow.set("x", Value::Number(f64::from(insets.left)));
        flow.set("y", Value::expr(format!("{text_height} + {}", insets.top)));
        flow.set(
            "width",
            Value::expr(format!("parent.width - {}", insets.horizontal())),
        );
        for member in &mut wrapper.members {
            if let eldur_qml::Member::Child(child) = member
                && child.id.as_deref() == Some(text)
            {
                child.set("visible", Value::expr("text !== \"\""));
            }
        }
        wrapper.push_child(flow);
    }

    /// A box its own path emits whole (replaced, or a table) stacks as any
    /// other does: positioned, or a flex or grid item with a `z-index`, it
    /// is over the flow as the runtime's paint pass puts it.
    fn stacked_whole(
        &mut self,
        e: Emitted,
        b: &LayoutBox<'_>,
        line: Option<u32>,
        layout_item: bool,
    ) -> Emitted {
        let mut e = self.transformed(e, b, line);
        // Its own path gives the level of the boxes inside, if it has one.
        let outer = std::mem::replace(&mut self.above_flow, self.whole_inside.take());
        self.stack_above_flow(&mut e.obj, b, outer, layout_item);
        e
    }

    /// Raises an in-flow box that is positioned, or holds one, over its later
    /// siblings. Of the same `z`, the later is on top, as in CSS. A flex or
    /// grid item with a `z-index` stacks as a positioned box does.
    fn stack_above_flow(
        &mut self,
        obj: &mut Object,
        b: &LayoutBox<'_>,
        outer: Option<Level>,
        layout_item: bool,
    ) {
        let style = &*b.style;
        let page = b
            .node
            .is_some_and(|n| Some(n) == self.doc.body() || self.is_top(Some(n)));
        if boxes::is_out_of_flow(style) {
            // Its block has the overlay's own `z` to see to. Without the
            // rules, the runtime reads that `z` here, to lift its block by
            // when it levels that block again.
            if self.writes_z_index && !page {
                push_z_markers(obj, style.z_index.map(Level::from), 1);
                if boxes::is_context_at_auto(style) {
                    push_context_marker(obj);
                }
            }
            self.overlay_inside = self.above_flow;
            self.above_flow = outer;
            return;
        }
        let holds = boxes::is_containing_block(style);
        let stacks = holds || (layout_item && style.z_index.is_some());
        let inside = self.above_flow;
        // A stacking context at `auto` keeps what it holds in: it is over
        // the flow, as at `z-index: 0`, but no higher for what it holds.
        let context = boxes::is_context_at_auto(style);
        let at_auto = if context {
            (holds || inside.is_some()).then_some(1)
        } else {
            inside.or(holds.then_some(1))
        };
        let own = match style.z_index {
            // `z-index: 0` is still over what is not positioned.
            Some(z) if stacks && z >= 0 => Some(Level::from(z) + 1),
            // Under its parent in Qt, as it is not in CSS: it stays in the flow.
            Some(_) if stacks => Some(0),
            _ => None,
        };
        let level = own.or(at_auto);
        // A script's `style.zIndex` is a level over the flow too, and on a
        // page with no DOM the runtime has no rules to tell it this box is
        // one it applies to, what clearing it goes back to, or the least
        // level it has at `auto`; what it holds it sees itself.
        if (holds || layout_item || context) && self.writes_z_index && !page {
            push_z_markers(obj, own, Level::from(holds));
            if context {
                push_context_marker(obj);
            }
        }
        if own == Some(0) {
            self.above_flow = outer;
            return;
        }
        if let Some(z) = level.filter(|_| !page) {
            obj.set("z", level_value(z));
        }
        // Out in its stop's column, it is over its block's later siblings
        // without its block.
        if self.rising {
            self.above_flow = outer;
            return;
        }
        self.above_flow = match (level, outer) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
    }

    /// `e` with `b`'s `transform`, which every kind of box takes.
    fn transformed(&mut self, mut e: Emitted, b: &LayoutBox<'_>, line: Option<u32>) -> Emitted {
        let what = b
            .node
            .map_or_else(|| "a generated box".to_owned(), |n| describe(self.doc, n));
        let moved = b.node.is_some_and(|node| {
            self.keyframes(&mut e.obj, node, &b.style, &hint(self.doc, b), &what, line)
        });
        if !b.style.transform.is_empty() && !moved {
            self.transform(&mut e.obj, &b.style, &hint(self.doc, b), &what, line);
        }
        self.sticky_transform(&mut e.obj, &b.style, &hint(self.doc, b));
        self.relative_shift(&mut e.obj, &b.style, &hint(self.doc, b));
        // The runtime shows, hides and keeps in place what a class change
        // gives or takes from the element, and a script does not see it.
        if self.runtime_dom
            && let Some(side) = b.pseudo
        {
            e.obj.members.insert(
                0,
                Member::PropertyDecl {
                    ty: "string".to_owned(),
                    name: "eldurPseudo".to_owned(),
                    value: Some(Value::String(side.to_owned())),
                    readonly: true,
                    required: false,
                },
            );
        }
        // Every element box ends here, with its outermost object.
        if self.runtime_dom
            && let Some(node) = b.node
        {
            // An empty block has no line box until a script fills it, but an
            // empty `Text` still sets one.
            if self.wanted.contains(&node)
                && e.obj.type_name == "Text"
                && matches!(e.obj.get("text"), Some(Value::String(t)) if t.is_empty())
            {
                e.obj.set(
                    "Layout.preferredHeight",
                    Value::expr("text === \"\" ? 0 : -1"),
                );
            }
            crate::metadata::tag(&mut e.obj, self.doc, node);
            if b.style.pointer_events == eldur_css::PointerEvents::None {
                crate::metadata::declare_no_hit(&mut e.obj);
            }
            crate::metadata::declare_whitespace(&mut e.obj, self.doc, node, &self.live_tables);
            // A hidden box's `style` attribute may be what hides it.
            // Where a listener can be handed any element, a script can read any element's `style`.
            if self.open_elements
                || self.cascade_rules
                || self.by_path
                || b.style.visibility == eldur_css::Visibility::Collapse
            {
                crate::metadata::declare_style(&mut e.obj, self.doc, node);
            }
            if self.script_attrs || (self.by_path && crate::metadata::acts_on_attrs(self.doc, node))
            {
                crate::metadata::declare_attrs(&mut e.obj, self.doc, node);
            }
        }
        if !self.no_carry && e.obj.id.is_none() && b.node.is_some() {
            e.obj.members.push(carry::hint_comment(&hint(self.doc, b)));
        }
        if let Some(node) = b.node {
            // Only an `<a>` with a box of its own: an inline one is a text run.
            self.block_link(&mut e.obj, node);
            dynamic::takes_focus_by_tabindex(
                &mut e.obj,
                self.doc,
                self.styles,
                node,
                self.diags,
                self.qt_takes_focus(),
            );
            // The tap reaches this element along the DOM path, not by a
            // handler of its own, but it reacts to taps all the same: it
            // says what it is to an assistive technology as one with a
            // handler does. A control answers a click itself and names
            // itself with its content.
            if self.by_path
                && self.tap_heard.contains(&node)
                && crate::scripts::signal_for(&e.obj.type_name, "click").is_none()
            {
                accessible::describe_interactive(
                    &mut e.obj,
                    self.doc,
                    self.styles,
                    node,
                    self.diags,
                );
            }
            let collapsed = self.collapsed.contains(&node);
            if collapsed {
                e.obj.set("visible", false);
            }
            if let Some(vars) = self.sheet_variables(node) {
                crate::metadata::declare_vars(&mut e.obj, &vars);
            }
            // A hidden box's own `style` attribute may be what hides it
            // (a `display: none` one a script reaches is built collapsed):
            // clearing that from a script shows it.
            if collapsed
                || b.style.visibility == eldur_css::Visibility::Collapse
                || self.gives_written_display_variables(node)
            {
                let declared = e.obj.members.iter().any(
                    |m| matches!(m, Member::PropertyDecl { name, .. } if name == "eldurStyle"),
                );
                if !declared {
                    crate::metadata::declare_style(&mut e.obj, self.doc, node);
                }
            }
            let hidden_box = self
                .styles
                .computed(node)
                .filter(|s| s.style.display == Display::None);
            // A rule that hides it still does once a script clears its
            // own `display` or its `hidden` attribute.
            let rules_hide = (collapsed || b.style.visibility == eldur_css::Visibility::Collapse)
                && hidden_box.is_some()
                && self.rules_hide.contains(&node);
            if rules_hide {
                crate::metadata::declare_rules_hide(&mut e.obj);
            }
            // A box a class world shows is bound to its classes instead,
            // and must keep following them.
            if !collapsed
                && !rules_hide
                && b.style.visibility == eldur_css::Visibility::Collapse
                && let Some(s) = hidden_box
            {
                crate::metadata::declare_style_hides(
                    &mut e.obj,
                    self.doc,
                    node,
                    &s.style.custom_properties,
                );
            }
            if self.markers {
                e.obj.members.push(Member::Comment(dynamic::marker(node)));
            }
            if self.component_node.is_some()
                && let Some(value) = self
                    .doc
                    .element(node)
                    .and_then(|el| el.attr(crate::component::NODE_ATTR))
            {
                e.obj
                    .members
                    .push(Member::Comment(format!("{}{value}", component::PROVENANCE)));
            }
        }
        e
    }

    /// Whether `node` is the root of what is emitted: the root element, or
    /// a component's root.
    fn is_top(&self, node: Option<NodeId>) -> bool {
        node.is_some() && (node == self.root_node || node == self.component_node)
    }

    /// Replaced elements and form controls have no emitter yet: an empty
    /// item keeps the space they would take.
    fn replaced(&mut self, b: &LayoutBox<'_>, line: Option<u32>) -> Emitted {
        let style = &*b.style;
        let element = b.node.and_then(|n| self.doc.element(n));
        let what = b.node.map_or_else(String::new, |n| describe(self.doc, n));
        self.diags.warning(
            "html",
            line,
            format!("{what} is not converted yet; an empty placeholder keeps its space"),
        );
        let attr_px = |name: &str| {
            element
                .and_then(|e| e.attr(name))
                .and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok())
        };
        let css_px = |s: &Size| match s {
            Size::Length(l) => l.as_px(),
            _ => None,
        };
        let mut obj = Object::new("Item");
        if let Some(w) = css_px(&style.width).or_else(|| attr_px("width")) {
            obj.set("implicitWidth", number(w));
        }
        if let Some(h) = css_px(&style.height).or_else(|| attr_px("height")) {
            obj.set("implicitHeight", number(h));
        }
        if let Some(id) = element.and_then(|e| e.id()) {
            obj.id = Some(self.claim_html_id(id));
            if b.node.is_some_and(|n| self.wanted.contains(&n)) {
                // Not a script target (it has none of the control's
                // properties), but the runtime's `getElementById` finds it.
                obj.set("objectName", Value::String(id.to_owned()));
            }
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

    fn unsupported_layout(&mut self, b: &LayoutBox<'_>, line: Option<u32>) {
        let display = b.style.display;
        // One diagnostic per table, not per row and cell.
        let report = !matches!(
            display,
            Display::TableRowGroup
                | Display::TableHeaderGroup
                | Display::TableFooterGroup
                | Display::TableRow
                | Display::TableCell
                | Display::TableColumnGroup
                | Display::TableColumn
                | Display::TableCaption
        );
        if report {
            let what = b
                .node
                .map_or_else(|| "a generated box".to_owned(), |n| describe(self.doc, n));
            self.diags.warning(
                "css",
                line,
                format!(
                    "`display: {}` on {what} is laid out as block flow (not implemented yet)",
                    display_name(display)
                ),
            );
        }
    }

    fn out_of_flow(&mut self, b: &LayoutBox<'_>, line: Option<u32>) {
        let style = &*b.style;
        let what = || {
            b.node
                .map_or_else(|| "a generated box".to_owned(), |n| describe(self.doc, n))
        };
        if style.float != Float::None && !self.in_float_run {
            self.diags.warning(
                "css",
                line,
                format!(
                    "`float` on {} is laid out as a block at its side: floats do not share a line with other boxes yet",
                    what()
                ),
            );
        }
        let positioned = std::mem::take(&mut self.positioned_child);
        match style.position {
            Position::Static => {}
            Position::Relative if relative_px(style).is_some() => {}
            Position::Sticky => {}
            Position::Absolute | Position::Fixed if positioned => {}
            Position::Absolute | Position::Fixed => self.diags.warning(
                "css",
                line,
                format!(
                    "`position: {}` on {} is ignored: a table part or a control's content stays in its table or control",
                    format!("{:?}", style.position).to_lowercase(),
                    what()
                ),
            ),
            p => self.diags.warning(
                "css",
                line,
                format!(
                    "`position: {}` on {} is laid out in normal flow (not implemented yet)",
                    format!("{p:?}").to_lowercase(),
                    what()
                ),
            ),
        }
    }

    /// Whether the element's `style` attribute declares custom properties
    /// that a `var()` display a script writes, on it or inside it, reads at
    /// runtime (#51).
    fn gives_written_display_variables(&self, node: NodeId) -> bool {
        !self.script_hides.is_empty()
            && self
                .doc
                .element(node)
                .and_then(|e| e.attr("style"))
                .is_some_and(|s| s.contains("--"))
            && self
                .doc
                .descendants(node)
                .any(|n| self.script_hides.contains(&n))
    }

    /// Whether Qt takes the focus of a press on what a `tabindex` made
    /// focusable. The runtime takes it itself only where it both hears the
    /// press (one dispatch along the path, with no handler on the element
    /// to tell it what was pressed) and can read the element's `tabindex`
    /// from the item (`eldurAttrs`, which [`Self::runtime_dom`] writes).
    /// With nothing of the element to read it is Qt's, as on a page with no
    /// runtime at all.
    pub(crate) fn qt_takes_focus(&self) -> bool {
        !(self.by_path && self.runtime_dom)
    }

    /// The custom properties the stylesheets declare on an element whose
    /// `var()` display a script may write, or on one of its ancestors, and
    /// those of the inline elements between it and its parent's item: what
    /// its computed ones have that that parent's don't, `None` for one it
    /// drops, and those a rule declares on it whatever they inherit. Its own
    /// `style` attribute's go to the runtime, which sees a script change
    /// them, over the rules' (#51).
    fn sheet_variables(&self, node: NodeId) -> Option<BTreeMap<String, Option<String>>> {
        if self.script_hides.is_empty()
            || !self
                .doc
                .descendants(node)
                .any(|n| self.script_hides.contains(&n))
        {
            return None;
        }
        let own = &self.styles.computed(node)?.style.custom_properties;
        let empty = BTreeMap::new();
        // An inline ancestor is a run of text with no item of its own, so
        // what it declares is counted here.
        let mut up = self.doc.parent_element(node);
        while let Some(p) = up
            && self
                .styles
                .computed(p)
                .is_some_and(|s| s.style.display == Display::Inline)
        {
            up = self.doc.parent_element(p);
        }
        let parent = up
            .and_then(|p| self.styles.computed(p))
            .map_or(&empty, |p| &p.style.custom_properties);
        let inline = self
            .doc
            .element(node)
            .and_then(|e| e.attr("style"))
            .map(eldur_css::style_attribute_custom_names)
            .unwrap_or_default();
        let mut vars: BTreeMap<String, Option<String>> = own
            .iter()
            .filter(|(k, v)| parent.get(*k) != Some(*v) && !inline.contains(*k))
            .map(|(k, v)| (k.clone(), Some(v.clone())))
            .collect();
        vars.extend(
            parent
                .keys()
                .filter(|k| !own.contains_key(*k) && !inline.contains(*k))
                .map(|k| (k.clone(), None)),
        );
        // What a rule declares on it holds against an ancestor's later
        // write though it matched the ancestor's value as loaded, and stays
        // under its `style` attribute's for a script's `removeProperty`.
        // In a world a class makes, its rules decide the value: the loaded
        // one stays for a `var()` the runtime resolves and under the
        // attribute, where these styles hold the attribute's.
        if let Some(declared) = self.sheet_vars.get(&node) {
            vars.extend(declared.iter().map(|(k, v)| {
                let held = match v {
                    Some(t) if t.to_ascii_lowercase().contains("var(") => v.clone(),
                    _ if inline.contains(k) => v.clone(),
                    _ => own.get(k).cloned(),
                };
                (k.clone(), held)
            }));
        }
        (!vars.is_empty()).then_some(vars)
    }

    fn visibility(&mut self, obj: &mut Object, style: &ComputedStyle) {
        let mut opacity = style.opacity;
        match style.visibility {
            Visibility::Visible => {}
            // Keeps its space, as in CSS; Layouts skip invisible items.
            Visibility::Hidden => {
                opacity = 0.0;
                obj.set("enabled", false);
            }
            Visibility::Collapse => {
                obj.set("visible", false);
            }
        }
        if opacity < 1.0 {
            obj.set("opacity", number(opacity));
            // QML multiplies the opacity into each thing drawn, so overlaps
            // would show through; CSS fades the group as one picture.
            if paints_count(obj) > 1 {
                obj.set("layer.enabled", true);
            }
        }
        self.filter(obj, style);
    }

    /// `filter` as the effect of a layer.
    fn filter(&mut self, obj: &mut Object, style: &ComputedStyle) {
        let Some(text) = &style.filter else { return };
        let what = hint_text(text);
        let Some(filter) = crate::filter::parse(text, style.font_size, &self.options.viewport)
        else {
            self.diags.warning(
                "css",
                None,
                format!("`filter: {what}` is not drawn: a `url()` reference has no conversion"),
            );
            return;
        };
        if obj.get("layer.effect").is_some() {
            self.diags.warning(
                "css",
                None,
                format!("`filter: {what}` is not drawn: the box already clips to rounded corners"),
            );
            return;
        }
        let mut effect = Object::new("EldurFilter");
        if filter.recolours() {
            let m = filter.matrix;
            let cells: Vec<String> = m.iter().flatten().map(|v| fmt_number(*v)).collect();
            effect.set(
                "colorMatrix",
                Value::expr(format!("Qt.matrix4x4({})", cells.join(", "))),
            );
            let o: Vec<String> = filter.offset.iter().map(|v| fmt_number(*v)).collect();
            effect.set(
                "colorOffset",
                Value::expr(format!("Qt.vector4d({})", o.join(", "))),
            );
        }
        if filter.blur > 0.0 {
            effect.set("blurDeviation", Value::Number(filter.blur));
        }
        if let Some(d) = filter.drop {
            effect.set("hasDrop", true);
            effect.set("dropX", Value::Number(d.x));
            effect.set("dropY", Value::Number(d.y));
            effect.set("dropDeviation", Value::Number(d.deviation));
            effect.set("dropColor", units::color(d.color));
        }
        obj.set("layer.enabled", true);
        obj.set("layer.effect", Value::Object(Box::new(effect)));
    }
}

/// `expr`, which measures text with the `FontMetrics` `metrics`, as a binding
/// that runs again when the font changes. `advanceWidth()` is a method, and a
/// binding that only calls it does not depend on the font: run before the
/// font is set, it would keep the default font's widths. The font, a value
/// type, is always truthy, so `&&` reads it and yields `expr`; a comma
/// expression would do the same, but qmllint rejects those.
fn measured(metrics: &str, expr: &str) -> String {
    format!("({metrics}.font && ({expr}))")
}

/// How many things this object and what it holds draw, as far as two: a group
/// of one needs no layer to fade.
fn paints_count(obj: &Object) -> usize {
    let own = matches!(
        obj.type_name.as_str(),
        "Rectangle" | "Text" | "Image" | "Shape" | "EldurLines" | "EldurBackgroundLayer"
    );
    let mut count = usize::from(own);
    for child in obj.children() {
        if count > 1 {
            break;
        }
        count += paints_count(child);
    }
    count
}

fn hint_text(text: &str) -> String {
    text.chars().take(60).collect()
}

/// An item the size of the initial containing block: the viewport's, at the
/// page's origin, so it scrolls with the page.
fn initial_block() -> Object {
    let mut block = Object::new("Item");
    block.set("width", Value::expr(format!("{FLICKABLE_ID}.width")));
    block.set("height", Value::expr(format!("{FLICKABLE_ID}.height")));
    block
}

/// What overflows the initial containing block can be scrolled to (CSS
/// Overflow 3 §2.2).
fn height_with_initial_block(content_height: &str) -> String {
    format!("Math.max({content_height}, {ICB_ID}.childrenRect.y + {ICB_ID}.childrenRect.height)")
}

/// Gives a page without the initial containing block's item one, for a
/// script's boxes to go to.
/// The block an out-of-flow box the runtime places answers to, by name.
pub(crate) fn declare_initial_block(root: &mut Object) {
    ensure_initial_block(root);
    root.members.insert(
        0,
        Member::PropertyDecl {
            ty: "var".to_owned(),
            name: "eldurInitialBlock".to_owned(),
            value: Some(Value::expr(ICB_ID)),
            readonly: true,
            required: false,
        },
    );
}

fn ensure_initial_block(root: &mut Object) {
    let Some(flickable) = root.members.iter_mut().find_map(|m| match m {
        Member::Child(c) if c.id.as_deref() == Some(FLICKABLE_ID) => Some(c),
        _ => None,
    }) else {
        return;
    };
    let exists = flickable
        .members
        .iter()
        .any(|m| matches!(m, Member::Child(c) if c.id.as_deref() == Some(ICB_ID)));
    if exists {
        return;
    }
    if let Some(Value::Expr(height)) = flickable.get("contentHeight") {
        let height = height_with_initial_block(height);
        flickable.set("contentHeight", Value::expr(height));
    }
    flickable.push_child(initial_block().with_id(ICB_ID));
}

fn push_overlays(parent: &mut Object, overlays: Vec<(Option<String>, Object)>) {
    for (comment, overlay) in overlays {
        if let Some(comment) = comment {
            parent.members.push(Member::Comment(comment));
        }
        parent.push_child(overlay);
    }
}

/// Whether a box establishes a block formatting context, which keeps its
/// children's margins inside (CSS 2.2 §9.4.1, CSS Display 3 §3).
fn establishes_bfc(style: &ComputedStyle) -> bool {
    style.overflow_x != Overflow::Visible
        || style.overflow_y != Overflow::Visible
        || style.float != Float::None
        || matches!(style.position, Position::Absolute | Position::Fixed)
        || !matches!(style.display, Display::Block | Display::ListItem)
}

/// How far `position: relative` moves a box from where the flow has it, when
/// each inset that counts is in pixels: top wins, and left in a left-to-right
/// block, right in a right-to-left one (CSS 2.2 §9.4.3). The box's direction
/// stands in for its containing block's, which it inherits unless it sets its
/// own. A percentage resolves against the containing block, which is not
/// known here.
pub(super) fn relative_px(style: &ComputedStyle) -> Option<(f32, f32)> {
    if style.position != Position::Relative {
        return Some((0.0, 0.0));
    }
    let px = |side: &LengthAuto| match side {
        LengthAuto::Length(l) => l.as_px().map(Some),
        LengthAuto::Auto => Some(None),
    };
    let axis = |near: &LengthAuto, far: &LengthAuto, far_wins: bool| {
        Some(match (px(near)?, px(far)?) {
            (Some(_), Some(f)) if far_wins => -f,
            (Some(n), _) => n,
            (None, Some(f)) => -f,
            (None, None) => 0.0,
        })
    };
    Some((
        axis(&style.left, &style.right, style.direction == Direction::Rtl)?,
        axis(&style.top, &style.bottom, false)?,
    ))
}

/// The first child `<legend>` of a `<fieldset>` and the boxes after it. A
/// legend later in the fieldset is not "the" legend, so it stays a block.
fn fieldset_parts<'b, 'l>(
    doc: &Document,
    b: &'b LayoutBox<'l>,
) -> Option<(&'b LayoutBox<'l>, &'b [LayoutBox<'l>])> {
    let is = |n: Option<NodeId>, name: &str| {
        n.and_then(|n| doc.element(n))
            .is_some_and(|e| e.is_html() && e.local_name() == name)
    };
    if !is(b.node, "fieldset") {
        return None;
    }
    let Content::Blocks(children) = &b.content else {
        return None;
    };
    let (first, rest) = children.split_first()?;
    // Out of flow it is one more box, placed as any other and no fieldset's label.
    (is(first.node, "legend") && !crate::boxes::is_out_of_flow(&first.style))
        .then_some((first, rest))
}

/// A readable base for a generated id: the first class, else the tag.
fn hint(doc: &Document, b: &LayoutBox<'_>) -> String {
    let element = b.node.and_then(|n| doc.element(n));
    element
        .and_then(|e| e.classes().next().map(str::to_owned))
        .or_else(|| element.map(|e| e.local_name().to_owned()))
        .unwrap_or_else(|| "block".to_owned())
}

/// Who gives a box its height, past what its own CSS says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Given {
    /// Nobody: it is as high as its content.
    Content,
    /// A parent stretches it, to a height its content can still raise (an
    /// auto-high flex row, say).
    Stretched,
    /// A parent stretches it to a height its content has no say in.
    Definite,
    /// A flex row stretches it to its line's height, which its content can
    /// still raise; its children's percentages resolve against that height
    /// (css-flexbox §9.4 step 11).
    Line,
    /// A column grows it past its content (`flex-grow`) without a definite
    /// height to grow into: its children's percentages stay `auto`, but they
    /// stay at its top (css-flexbox §9.8).
    Grown,
}

/// Whether a block's height is a percentage alone.
fn has_percent_height(k: &LayoutBox<'_>) -> bool {
    matches!(&k.style.height, Size::Length(eldur_css::Length::Linear(l))
        if l.percent > 0.0 && l.px == 0.0 && l.vw == 0.0 && l.vh == 0.0)
}

/// A block with a percentage height and nothing in or around it: `auto`, it
/// takes no height at all. A margin adds to its resolved height, so a
/// `height: 100%` child with one would outgrow the line it resolves against
/// on every rearrange. A `min-height` only sets a floor, which the line
/// settles at, so it may stay. A replaced element (an `img` or a control)
/// may stay too: its picture or control doesn't feed the line's height in Qt,
/// so resolving it against the line loops no more than an empty box does,
/// and keeps its percentage siblings resolving as in Chromium.
fn auto_height_is_zero(k: &LayoutBox<'_>) -> bool {
    let s = &k.style;
    let no_margin = |m: &eldur_css::LengthAuto| match m {
        eldur_css::LengthAuto::Auto => true,
        eldur_css::LengthAuto::Length(l) => l.as_px() == Some(0.0),
    };
    has_percent_height(k)
        && matches!(k.content, Content::Empty)
        && s.padding.top.as_px() == Some(0.0)
        && s.padding.bottom.as_px() == Some(0.0)
        && decoration::border_width(&s.border.top) == 0.0
        && decoration::border_width(&s.border.bottom) == 0.0
        && no_margin(&s.margin.top)
        && no_margin(&s.margin.bottom)
}

/// Where along one axis a lone item sits in its flex or grid container.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Start,
    Center,
    End,
    /// The item is as long as the container.
    Stretch,
}

/// Text directly in a flex or grid container is one anonymous item
/// (CSS Flexbox 1 §4, CSS Grid 1 §6.1) that the container's alignment
/// places, and the Text fills the container, so the item's place becomes
/// the Text's alignment. A line shorter than the container is the whole
/// item, so `text-align` does not move it; wrapped lines make the item as
/// wide as the container and `text-align` places them.
fn place_anonymous_item(text: &mut Object, style: &ComputedStyle, kind: BoxKind, ids: &mut Ids) {
    let content = |a: Align| match a {
        Align::Center | Align::SpaceAround | Align::SpaceEvenly => Place::Center,
        Align::End | Align::FlexEnd | Align::Right => Place::End,
        _ => Place::Start,
    };
    let item = |a: Align, stretch: Place| match a {
        Align::Center => Place::Center,
        Align::End | Align::FlexEnd | Align::Right => Place::End,
        Align::Normal | Align::Stretch | Align::Auto => stretch,
        _ => Place::Start,
    };
    let (horizontal, vertical) = if kind == BoxKind::Grid {
        // A lone auto track fills the container under `normal` content
        // alignment, and the item then fills the track.
        let track = |a: Align| match a {
            Align::Normal | Align::Stretch => Place::Stretch,
            other => content(other),
        };
        let h = match item(style.justify_items, Place::Stretch) {
            Place::Stretch => track(style.justify_content),
            p => p,
        };
        let v = match item(style.align_items, Place::Stretch) {
            Place::Stretch => track(style.align_content),
            p => p,
        };
        (h, v)
    } else {
        let main = content(style.justify_content);
        let cross = item(style.align_items, Place::Stretch);
        let flip = |p: Place| match p {
            Place::Start => Place::End,
            Place::End => Place::Start,
            p => p,
        };
        match style.flex_direction {
            FlexDirection::Row => (main, cross),
            FlexDirection::RowReverse => (flip(main), cross),
            FlexDirection::Column => (cross, main),
            FlexDirection::ColumnReverse => (cross, flip(main)),
        }
    };
    let rtl = style.direction == Direction::Rtl;
    let single = match horizontal {
        Place::Stretch => None,
        Place::Center => Some("Text.AlignHCenter"),
        Place::Start if rtl => Some("Text.AlignRight"),
        Place::End if !rtl => Some("Text.AlignRight"),
        Place::Start | Place::End => Some("Text.AlignLeft"),
    };
    // When both agree, `text-align` has already set it.
    let wrapped = text::text_align(style).unwrap_or("Text.AlignLeft");
    if let Some(single) = single.filter(|s| *s != wrapped) {
        text.set(
            "horizontalAlignment",
            Value::expr(format!("lineCount > 1 ? {wrapped} : {single}")),
        );
    }
    // Qt centres a fixed line by the font's height, not the line's, where the
    // shift that puts its glyphs on Chromium's row expects the line at the top.
    // The Translate moves it from there: padding would feed `height` back into
    // the implicit height a wrapper takes from it.
    if text.get("lineHeightMode").is_some() {
        let share = match vertical {
            Place::Center => " / 2",
            Place::End => "",
            Place::Start | Place::Stretch => return,
        };
        let id = text.id.get_or_insert_with(|| ids.claim("text")).clone();
        let free = format!("({id}.height - {id}.lineCount * {id}.lineHeight){share}");
        let shift = match text.get("transform") {
            Some(Value::Object(t)) => match t.get("y") {
                Some(Value::Expr(y)) => format!("{y} + "),
                _ => String::new(),
            },
            _ => String::new(),
        };
        text.set(
            "transform",
            Value::Object(Box::new(
                Object::new("Translate").prop("y", Value::expr(format!("{shift}{free}"))),
            )),
        );
        return;
    }
    let flag = match vertical {
        Place::Center => Some("Text.AlignVCenter"),
        Place::End => Some("Text.AlignBottom"),
        Place::Start | Place::Stretch => None,
    };
    if let Some(flag) = flag {
        text.set("verticalAlignment", Value::expr(flag));
    }
}

/// `top` composited over the opaque `under` (source-over, 8-bit as
/// Chromium paints it).
fn over(top: eldur_css::Rgba, under: eldur_css::Rgba) -> eldur_css::Rgba {
    let a = u32::from(top.a);
    let mix = |t: u8, u: u8| ((u32::from(t) * a + u32::from(u) * (255 - a)) / 255) as u8;
    eldur_css::Rgba::new(
        mix(top.r, under.r),
        mix(top.g, under.g),
        mix(top.b, under.b),
        255,
    )
}

/// What the runtime levels a box by on a page with no rules at run time:
/// `eldurHoldZ`, the least level it has at `auto`, on every box it levels,
/// and `eldurRuleZ`, its rule's own level, only on one that has one.
/// Without the rules, the runtime reads here that a box at `auto` is a
/// stacking context, so what it holds does not lift it.
fn push_context_marker(obj: &mut Object) {
    obj.members.push(Member::PropertyDecl {
        ty: "bool".to_owned(),
        name: "eldurContext".to_owned(),
        value: Some(Value::Bool(true)),
        readonly: true,
        required: false,
    });
}

/// A stacking level in QML. One over a CSS `z-index` is out of `i32`'s
/// range at `i32::MAX`, where saturating would tie it with the level one
/// under and let tree order put the wrong box over.
pub(super) type Level = i64;

/// `z` as QML's `real`, which holds every level one over an `i32` exactly.
#[allow(clippy::cast_precision_loss)]
pub(super) fn level_value(z: Level) -> Value {
    Value::Number(z as f64)
}

fn push_z_markers(obj: &mut Object, own: Option<Level>, hold: Level) {
    let own = own.map(|z| ("eldurRuleZ", z));
    for (name, z) in own.into_iter().chain([("eldurHoldZ", hold)]) {
        obj.members.push(Member::PropertyDecl {
            ty: "real".to_owned(),
            name: name.to_owned(),
            value: Some(level_value(z)),
            readonly: true,
            required: false,
        });
    }
}
