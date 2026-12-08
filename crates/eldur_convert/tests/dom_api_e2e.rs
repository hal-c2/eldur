//! DOM and JavaScript behaviour of converted pages, against Chromium's.
//!
//! Each page in `tests/dom_api/` logs what its scripts see as console lines
//! starting `T `, ending with `T done`. The test converts the page, runs it in
//! qml6 off-screen and compares the lines with Chromium's for the same page,
//! recorded in `tests/dom_api/chromium.json` by
//! `node crates/eldur_convert/tests/dom_api/gen.mjs`.

mod support;

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};

use eldur_convert::{Input, Options, Resource, Resources, convert};

/// The files beside the pages, which a page names by a plain relative name
/// (its frames' documents, `_name.ext`); nothing else is served.
struct Beside<'a>(&'a Path);

impl Resources for Beside<'_> {
    fn read(&mut self, url: &str, _base: &str) -> Option<Resource> {
        let name = url.split(['?', '#']).next().unwrap_or(url);
        if !name.starts_with('_') || name.contains(['/', '\\']) {
            return None;
        }
        let bytes = std::fs::read(self.0.join(name)).ok()?;
        Some(Resource {
            resolved: name.to_owned(),
            bytes,
        })
    }
}

fn check(name: &str) {
    if support::no_qt() || support::missing(&["qml6", "timeout"]) {
        return;
    }
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/dom_api");
    let recorded: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(here.join("chromium.json")).expect("json"))
            .expect("chromium.json");
    let want: Vec<String> = recorded[name]
        .as_array()
        .unwrap_or_else(|| panic!("{name} is not recorded: run gen.mjs"))
        .iter()
        .map(|l| l.as_str().expect("line").to_owned())
        .collect();
    let (got, said) = run(&here, name);
    assert_eq!(got, want, "qml6 also said:\n{}", said.join("\n"));
}

/// A page of `tests/dom_speed/`, which reads the runtime's own counts
/// (`Eldur._itemsMade`, `Eldur._itemsWalked`, `Eldur._itemsVisited`,
/// `Eldur._itemsClimbed`) and so has no Chromium recording: its lines are the
/// ones given.
fn check_counts(name: &str, want: &[&str]) {
    if support::no_qt() || support::missing(&["qml6", "timeout"]) {
        return;
    }
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/dom_speed");
    let (got, said) = run(&here, name);
    assert_eq!(got, want, "qml6 also said:\n{}", said.join("\n"));
}

/// The page's `T ` lines, up to `T done`, and the rest qml6 said.
fn run(here: &Path, name: &str) -> (Vec<String>, Vec<String>) {
    let html = std::fs::read_to_string(here.join(format!("{name}.html"))).expect("page");
    let out = convert(
        &Input {
            html,
            url: format!("{name}.html"),
        },
        &Options::default(),
        &mut Beside(here),
    );
    let dir = std::env::temp_dir().join(format!("eldur-dom-api-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    let mut child = Command::new("timeout")
        .args([
            "-k",
            "1",
            "60",
            "qml6",
            "-platform",
            "offscreen",
            "Main.qml",
        ])
        .current_dir(&dir)
        .env("QT_FORCE_STDERR_LOGGING", "1")
        // See support::qmltestrunner: a desktop theme needs a display.
        .env_remove("QT_QPA_PLATFORMTHEME")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run qml6");
    let mut got = Vec::new();
    let mut said = Vec::new();
    for line in BufReader::new(child.stderr.take().expect("stderr")).lines() {
        let line = line.expect("line");
        match line.find("T ") {
            Some(at) if line.starts_with("qml: T ") || line.starts_with("T ") => {
                got.push(line[at..].to_owned());
                if line.ends_with("T done") {
                    break;
                }
            }
            _ => said.push(line),
        }
    }
    let _ = child.kill();
    child.wait().expect("reap qml6");
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    (got, said)
}

#[test]
fn body_onload() {
    check("body_onload");
}

#[test]
fn run_removal() {
    check("run_removal");
}

#[test]
fn sliced_settle() {
    check("sliced_settle");
}

#[test]
fn dom_exceptions() {
    check("dom_exceptions");
}

#[test]
fn document_write() {
    check("document_write");
}

#[test]
fn frame_document() {
    check("frame_document");
}

#[test]
fn node_iterator_removal() {
    check("node_iterator_removal");
}

#[test]
fn traversal_filters() {
    check("traversal_filters");
}

#[test]
fn membrane() {
    check("membrane");
}

#[test]
fn mirror_nodes() {
    check("mirror_nodes");
}

/// Nodes a script puts into the page's own elements, which the realm holds
/// before the host has them: reads among them, lookups, lists, an iterator and
/// an observer see what Chromium's do.
#[test]
fn mirror_held() {
    check("mirror_held");
}

/// Reads of the page's nodes that the realm keeps see each way the host's
/// nodes change: the page's writes, a listener the host calls mid-operation,
/// text the host replaces or parses, and the next task.
#[test]
fn seen_reads() {
    check("seen_reads");
}

#[test]
fn runtime_lookups() {
    check("runtime_lookups");
}

#[test]
fn inline_block_parent() {
    check("inline_block_parent");
}

#[test]
fn reflected_attributes() {
    check("reflected_attributes");
}

#[test]
fn document_children() {
    check("document_children");
}

#[test]
fn has_child_nodes() {
    check("has_child_nodes");
}

#[test]
fn form_controls() {
    check("form_controls");
}

#[test]
fn input_changes() {
    check("input_changes");
}

#[test]
fn implicit_globals() {
    check("implicit_globals");
}

/// The name is the window's only once the assignment has run.
#[test]
fn implicit_global_early() {
    check("implicit_global_early");
}

/// A name a sloppy script assigns: a logical assignment resolves it once, and
/// once the window lets it go, the name is its element again.
#[test]
fn window_name_guards() {
    check("window_name_guards");
}

/// The guard of a name a script may set on the window holds where a
/// parameter named `undefined` is in scope.
#[test]
fn window_name_undefined() {
    check("window_name_undefined");
}

#[test]
fn style_attribute() {
    check("style_attribute");
}

#[test]
fn written_map() {
    check("written_map");
}

#[test]
fn window_declarations() {
    check("window_declarations");
}

#[test]
fn frame_loads() {
    check("frame_loads");
}

#[test]
fn object_fallback() {
    check("object_fallback");
}

#[test]
fn object_data_removed() {
    check("object_data_removed");
}

#[test]
fn object_data_removed_by_load() {
    check("object_data_removed_by_load");
}

#[test]
fn created_fixed_height_text() {
    check("created_fixed_height_text");
}

#[test]
fn computed_overflow_pair() {
    check("computed_overflow_pair");
}

#[test]
fn clip_shadow_children() {
    check("clip_shadow_children");
}

#[test]
fn created_nowrap_scroll() {
    check("created_nowrap_scroll");
}

#[test]
fn object_fixed_fallback() {
    check("object_fixed_fallback");
}

#[test]
fn visited_mentions() {
    check("visited_mentions");
}

#[test]
fn visited_hidden() {
    check("visited_hidden");
}

/// A page's lines that no Chromium recording has, as it reads the runtime's
/// own names (a `_` page, which `gen.mjs` passes by): the ones given.
fn check_given(name: &str, want: &[&str]) {
    if support::no_qt() || support::missing(&["qml6", "timeout"]) {
        return;
    }
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/dom_api");
    let (got, said) = run(&here, name);
    assert_eq!(got, want, "qml6 also said:\n{}", said.join("\n"));
}

#[test]
fn drawn_style_unreached() {
    // How a link is drawn is the test's to read (`frame_visits_e2e`), from
    // the page's root; the page's scripts cannot.
    check_given("_drawn_style_unreached", &["T undefined", "T done"]);
}

#[test]
fn keyframe_names() {
    check("keyframe_names");
}

#[test]
fn idle_start() {
    check("idle_start");
}

#[test]
fn created_nested_sizes() {
    check("created_nested_sizes");
}

#[test]
fn fixed_created_sizes() {
    check("fixed_created_sizes");
}

#[test]
fn iframe_children() {
    check("iframe_children");
}

#[test]
fn inline_holds_blocks() {
    check("inline_holds_blocks");
}

#[test]
fn handler_attributes() {
    check("handler_attributes");
}

#[test]
fn frame_shown() {
    check("frame_shown");
}

#[test]
fn frame_viewport() {
    check("frame_viewport");
}

#[test]
fn table_part_setters() {
    check("table_part_setters");
}

#[test]
fn svg_dom() {
    check("svg_dom");
}

#[test]
fn frame_image_height() {
    check("frame_image_height");
}

#[test]
fn drawn_style_sheets() {
    check("drawn_style_sheets");
}

#[test]
fn written_map_walk() {
    check("written_map_walk");
}

#[test]
fn deferred_nodes() {
    check("deferred_nodes");
}

/// What an element computes after a write, read back between writes: a
/// class, an attribute, an id, text and elements going in and out, over
/// descendant, child and sibling combinators, positions, `:empty` and `:not`.
#[test]
fn restyle_selectors() {
    check("restyle_selectors");
}

/// A moved node leaves a parent as well as joining one: the old parent's
/// other children are restyled by their places, and the parent by
/// `:empty`, as a table row moved to another section is in `apps/table_dom`.
#[test]
fn restyle_moves() {
    check("restyle_moves");
}

/// Acid3's test 26 in small: thousands of nodes in and out of the drawn page
/// in one turn make no QML item and walk a few items a pass.
#[test]
fn insert_remove_loop() {
    check_counts(
        "insert_remove_loop",
        &[
            "T failed 0",
            "T made 0",
            "T a pass walks at most 10 items",
            "T a pass visits less than one item of the tree",
            "T a pass climbs at most 2 items",
            "T a pass works out less than one parent",
            "T a pass looks up less than one record",
            "T a pass crosses to the host less than once",
            "T result H1 0 #text P",
            "T done",
        ],
    );
}

/// A write restyles what a selector can see change, not the page: Acid3
/// writes between its tests and reads styles back within them.
#[test]
fn restyle_counts() {
    check_counts(
        "restyle_counts",
        &[
            "T nothing written matches at most 0 and draws at most 0, styles at most 0",
            "T a class of one element matches at most 1 and draws at most 1, styles at most 1",
            "T style 3px",
            "T an attribute no selector names matches at most 0 and draws at most 0, styles at most 0",
            "T a class over ten boxes matches at most 11 and draws at most 0, styles at most 10",
            "T box 2px",
            "T an item put first in a list matches at most 21 and draws at most 21, styles at most 23",
            "T odd 1px",
            "T a class of one inline element matches at most 1 and draws at most 1, styles at most 0",
            "T span rgb(0, 128, 0)",
            "T text of one inline element matches at most 0 and draws at most 1, styles at most 0",
            "T a class of one element, with lines drawn matches at most 1 and draws at most 0, styles at most 1",
            "T style 0px",
            "T done",
        ],
    );
}

/// Acid3's test 4 in small: lookups by tag between a node iterator's steps
/// walk the page once while it does not change, and see what a write changed.
#[test]
fn lookup_walks() {
    check_counts(
        "lookup_walks",
        &[
            "T found 50",
            "T a lookup again visits less than one item of the tree",
            "T steps 15",
            "T a step and a lookup visit less than one item of the tree",
            "T first new 11",
            "T by class new 11",
            "T again a 10 10",
            "T done",
        ],
    );
}

/// Acid3's selector tests in small: a frame's computed style lays the page out
/// only when one of its media queries asks for the frame's size, and not even
/// then when the frame's own style fixes its size; the size is its content box.
#[test]
fn frame_style_reads() {
    check_counts(
        "frame_style_reads",
        &[
            "T right 20",
            "T page settles 0",
            "T sized uppercase normal",
            "T wider uppercase pre",
            "T size reads settle the page 0",
            "T sizes 100x40 150x40 90x30 0x0",
            "T acid 100x100",
            "T done",
        ],
    );
}

/// The settle at the end of a turn stops between its phases when its dispatch
/// has used its slice, and goes on in the next: a read in between gets what a
/// whole settle gives, a write in between starts it again, and left alone it
/// draws what it would have drawn at once.
#[test]
fn settle_slices() {
    check_counts(
        "settle_slices",
        &[
            "T first 30",
            "T stopped true",
            "T read 10px 50",
            "T finished true",
            "T written 0 none 70 1",
            "T later true true",
            "T drawn 0px 90 0",
            "T done",
        ],
    );
}

/// Acid3's sibling chains in small: a drawn node's neighbours are read without
/// listing its parent's children again, or looking up their nodes, while the
/// page does not change, and a move, a waiting insert, a restyle, a removal
/// and the next turn are seen.
#[test]
fn sibling_reads() {
    check_counts(
        "sibling_reads",
        &[
            "T read a c a c",
            "T a read again lists no children",
            "T a read again looks up no node",
            "T moved null c b a c null",
            "T waiting null d b a d",
            "T styled block null d b a d",
            "T removed null null null d",
            "T later d #t #t a",
            "T done",
        ],
    );
}

/// Acid3's result line before each test: a removal of a class a span lacks and
/// a write of the text a node holds lay out nothing, while the write is still
/// observed and a real change is drawn.
#[test]
fn score_writes() {
    check_counts(
        "score_writes",
        &[
            "T first false 100 JS/100",
            "T a write of what is there lays out nothing",
            "T changed true JS JS JS/100",
            "T observed 23",
            "T done",
        ],
    );
}

#[test]
fn animation_handlers() {
    check("animation_handlers");
}

#[test]
fn form_data() {
    check("form_data");
}

#[test]
fn setter_values() {
    check("setter_values");
}

#[test]
fn data_clone() {
    check("data_clone");
}

#[test]
fn on_computed() {
    check("on_computed");
}

#[test]
fn operations() {
    check("operations");
}

#[test]
fn float_dom_order() {
    check("float_dom_order");
}

#[test]
fn right_created_fit() {
    // A box a script places by `right` alone fits its text without its width
    // waiting on its own x, which waits on its width.
    if support::no_qt() || support::missing(&["qml6", "timeout"]) {
        return;
    }
    check("right_created_fit");
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/dom_api");
    let (_, said) = run(&here, "right_created_fit");
    assert!(
        !said.iter().any(|l| l.contains("Binding loop")),
        "qml6 said:\n{}",
        said.join("\n")
    );
}
