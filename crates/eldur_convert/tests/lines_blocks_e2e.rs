//! Boxes among a block's lines that a script makes block-level, on a page
//! without cascade rules: each takes a line of its own (EldurLines' block
//! entries), and the lines around it, its margins and the block's baselines
//! follow. A page's `step(n)` is the script's n-th change; `sizes()`, and the
//! QML `qmlSizes()` the case adds, say where things are after it. The
//! expected values are Chromium's.

mod support;

use eldur_convert::{Options, RootKind, convert_str};

struct Case<'a> {
    name: &'a str,
    page: String,
    /// Members added to Main.qml's root; `qmlSizes()` is appended to `sizes()`.
    qml: &'a str,
    /// What `sizes()` gives before any step, then after each.
    expected: &'a [&'a str],
}

const STYLE: &str = "<style>body{margin:0;font:16px/20px Arial}\
    div{width:300px}video{width:60px;height:40px;background:#00f}</style>";

const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "LinesBlocks"
    when: windowShown

    function test_page() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        const expected = @EXPECTED@
        for (let n = 0; n < expected.length; ++n) {
            if (n > 0) {
                // A sample from before the step would match a step whose
                // geometry is the last one's without the lines being laid
                // out again: only one taken after it counts.
                page.sizesNow = ""
                page.stepForTest(n)
            }
            tryCompare(page, "sizesNow", expected[n], 2000, "after step " + n)
        }
    }
}
}
"##;

fn run(case: &Case<'_>) {
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let page = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\">{STYLE}</head><body>{}</body></html>",
        case.page
    );
    let out = convert_str(&page, &options);
    let dir = std::env::temp_dir().join(format!(
        "eldur-lines-blocks-{}-{}",
        case.name,
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    let main = dir.join("Main.qml");
    let qml = std::fs::read_to_string(&main).expect("Main.qml");
    let at = qml.rfind('}').expect("root object");
    // `sizesNow` is read again and again, as the lines are laid out a turn
    // after a write.
    let hooks = format!(
        "    property string sizesNow: \"\"\n\
        \x20   Timer {{ running: true; repeat: true; interval: 10; onTriggered: parent.sizesNow = Page.sizes() + parent.qmlSizes(parent) }}\n\
        \x20   function stepForTest(n) {{ return Page.step(n); }}\n\
        \x20   function qmlFind(item, pred) {{ if (pred(item)) return item; for (let i = 0; i < item.children.length; ++i) {{ const f = qmlFind(item.children[i], pred); if (f) return f; }} return null; }}\n\
        {}\n",
        if case.qml.is_empty() {
            "    function qmlSizes(root) { return \"\"; }"
        } else {
            case.qml
        }
    );
    std::fs::write(&main, format!("{}{hooks}{}", &qml[..at], &qml[at..])).expect("write");
    let expected = format!(
        "[{}]",
        case.expected
            .iter()
            .map(|e| format!("\"{e}\""))
            .collect::<Vec<_>>()
            .join(", ")
    );
    std::fs::write(
        dir.join("tst_lines.qml"),
        TEST.replace("@EXPECTED@", &expected),
    )
    .expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_lines.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    let name = case.name;
    assert!(output.status.success(), "{name}:\n{text}");
    assert!(!text.contains("eldur:"), "{name}:\n{text}");
    assert!(!text.contains("Warning:"), "{name}:\n{text}");
}

/// A video's rect and its `<div>`'s height.
const VIDEO_SIZES: &str = "function sizes() {
  var r = document.getElementById('v').getBoundingClientRect();
  var d = document.getElementById('d').getBoundingClientRect();
  return [r.left, r.top, r.width, r.height, d.height].map(function(n) { return n.toFixed(1); }).join(' ');
}";

/// Chromium 158 (Playwright's), 1280×800.
#[test]
fn a_block_level_box_with_margins_takes_a_line_of_its_own() {
    if support::no_qt() {
        return;
    }
    // Its margins put the video in an item of its own (`eldurPlacesBox`).
    run(&Case {
        name: "margins",
        page: format!(
            "<div id=\"d\">before <video id=\"v\" style=\"display:none;margin:10px 0 5px 8px\"></video> after</div>\
             <script>function step(n) {{ document.getElementById('v').style.display = ['', 'block', 'inline', 'block'][n]; }}\n{VIDEO_SIZES}</script>"
        ),
        qml: "",
        expected: &[
            "0.0 0.0 0.0 0.0 20.0",
            "8.0 30.0 60.0 40.0 95.0",
            "57.8 10.0 60.0 40.0 60.0",
            "8.0 30.0 60.0 40.0 95.0",
        ],
    });
}

/// Two videos' tops and their `<div>`'s height.
const TWO_SIZES: &str = "function sizes() {
  var a = document.getElementById('a').getBoundingClientRect();
  var b = document.getElementById('b').getBoundingClientRect();
  var d = document.getElementById('d').getBoundingClientRect();
  return [a.top, b.top, d.height].map(function(n) { return n.toFixed(1); }).join(' ');
}
function step(n) {
  var display = ['', 'block', 'none'][n];
  document.getElementById('a').style.display = display;
  document.getElementById('b').style.display = display;
}";

/// Chromium 158 (Playwright's), 1280×800: the 20px bottom margin of one and
/// the 30px top margin of the next are one 30px gap; a line between them
/// keeps both.
#[test]
fn adjacent_block_level_boxes_collapse_their_margins() {
    if support::no_qt() {
        return;
    }
    let a = "<video id=\"a\" style=\"display:none;margin-bottom:20px\"></video>";
    let b = "<video id=\"b\" style=\"display:none;margin-top:30px\"></video>";
    for (name, between, shown) in [
        ("adjacent", "", "20.0 90.0 150.0"),
        // A space between collapses away with the lines' edges.
        ("spaced", " ", "20.0 90.0 150.0"),
        ("text", " mid ", "20.0 130.0 190.0"),
    ] {
        run(&Case {
            name,
            page: format!(
                "<div id=\"d\">before {a}{between}{b} after</div><script>{TWO_SIZES}</script>"
            ),
            qml: "",
            expected: &["0.0 0.0 20.0", shown, "0.0 0.0 20.0"],
        });
    }
}

/// Chromium 158 (Playwright's), 1280×800: the video's rect and both
/// `<div>`s' heights as it is shown block-level in one, moved to the other,
/// made inline there, and moved back. A page that moves elements and writes
/// `el.style.display` holds the cascade rules, which place a box on their
/// own; `el['style'].display` is a write the converter's analysis does not
/// see, so this page keeps none, and its lines place the box.
#[test]
fn a_box_moved_between_lines_keeps_its_own_display() {
    if support::no_qt() {
        return;
    }
    run(&Case {
        name: "moved",
        page: "<div id=\"a\">before <video id=\"v\" style=\"display:none\"></video> after</div>\
               <div id=\"b\">one <video id=\"w\" style=\"display:none\"></video> two</div>\
               <script>\
               function step(n) {\
                 var v = document.getElementById('v');\
                 if (n === 1 || n === 5) { v['style'].display = 'block'; }\
                 if (n === 2) { document.getElementById('b').appendChild(v); }\
                 if (n === 3) { v['style'].display = 'inline'; }\
                 if (n === 4) { document.getElementById('a').appendChild(v); }\
               }\
               function sizes() {\
                 var r = document.getElementById('v').getBoundingClientRect();\
                 var a = document.getElementById('a').getBoundingClientRect();\
                 var b = document.getElementById('b').getBoundingClientRect();\
                 return [r.left, r.top, r.width, r.height, a.height, b.height]\
                   .map(function(n) { return n.toFixed(1); }).join(' ');\
               }\
               </script>"
            .to_owned(),
        qml: "",
        expected: &[
            "0.0 0.0 0.0 0.0 20.0 20.0",
            "0.0 20.0 60.0 40.0 80.0 20.0",
            "0.0 40.0 60.0 40.0 20.0 60.0",
            "56.0 20.0 60.0 40.0 20.0 45.0",
            "81.8 0.0 60.0 40.0 45.0 20.0",
            "0.0 20.0 60.0 40.0 60.0 20.0",
        ],
    });
}

/// Chromium 158 (Playwright's), 1280×800: under `text-align: justify` the
/// line before a block-level box ends an anonymous block, so it is a last
/// line and stays as it is: "words" ends at 72.0, not at the 300px edge.
/// Before the video shows, "two words after" is one last line, and the run
/// holds the space before "after", so it is measured once the video shows.
#[test]
fn the_line_before_a_block_level_box_is_not_justified() {
    if support::no_qt() {
        return;
    }
    run(&Case {
        name: "justify",
        page: format!(
            "<div id=\"d\" style=\"text-align:justify\">two words <video id=\"v\" style=\"display:none\"></video> after</div>\
             <script>function step(n) {{ document.getElementById('v').style.display = 'block'; }}\n{VIDEO_SIZES}</script>"
        ),
        // Where the Text of "two words" ends on the line it ends.
        qml: "    function qmlSizes(root) {
        const v = qmlFind(root, k => k.objectName === \"v\");
        if (!v || !v.visible) {
            return \"\";
        }
        const t = qmlFind(root, k => typeof k.text === \"string\" && k.text.indexOf(\"two words\") === 0);
        return t ? \" \" + (t.x + t.width).toFixed(1) : \" none\";
    }",
        expected: &["0.0 0.0 0.0 0.0 20.0", "0.0 20.0 60.0 40.0 80.0 72.0"],
    });
}

/// Chromium 158 (Playwright's), 1280×800: with the video block-level before
/// it, the first line's baseline is 55.0, not 15.0, and the font's box on it
/// (an inline element's rect) starts at 41.0, not 1.0.
#[test]
fn the_first_baseline_is_the_first_lines_after_a_block_level_box() {
    if support::no_qt() {
        return;
    }
    run(&Case {
        name: "baseline",
        page: format!(
            "<div id=\"d\"><video id=\"v\" style=\"display:none\"></video>after</div>\
             <script>function step(n) {{ document.getElementById('v').style.display = n === 2 ? 'none' : 'block'; }}\n{VIDEO_SIZES}</script>"
        ),
        qml: "    function qmlSizes(root) {
        const l = qmlFind(root, k => typeof k.firstBaseline === \"number\" && typeof k.setBlockLevel === \"function\");
        return l ? \" \" + l.firstBaseline.toFixed(1) + \" \" + l.fontTop.toFixed(1) : \" none\";
    }",
        expected: &[
            "0.0 0.0 0.0 0.0 20.0 15.0 1.0",
            "0.0 0.0 60.0 40.0 60.0 55.0 41.0",
            "0.0 0.0 0.0 0.0 20.0 15.0 1.0",
            "0.0 0.0 60.0 40.0 60.0 55.0 41.0",
        ],
    });
}

/// Chromium 159 (Playwright's headless shell), 1280×800: a zero-height
/// video made block-level before the text takes no room, so "after" stays
/// on the first line beside the 10px float, at 30.0, not past it at 0.0.
/// The float is measured against where the line is, not against how many
/// lines and boxes came before it.
#[test]
fn a_line_after_a_zero_height_block_level_box_stays_beside_the_float() {
    if support::no_qt() {
        return;
    }
    run(&Case {
        name: "float",
        page: "<div id=\"d\"><span style=\"float:left;width:30px;height:10px;background:#ccc\"></span>\
               <video id=\"v\" style=\"display:none;height:0\"></video><span id=\"t\">after</span></div>\
               <script>\
               function step(n) { document.getElementById('v')['style'].display = 'block'; }\
               function sizes() {\
                 var t = document.getElementById('t').getBoundingClientRect();\
                 var d = document.getElementById('d').getBoundingClientRect();\
                 return [t.left, t.top, d.height].map(function(n) { return n.toFixed(1); }).join(' ');\
               }\
               </script>"
            .to_owned(),
        qml: "",
        expected: &["30.0 1.0 20.0", "30.0 1.0 20.0"],
    });
}

/// Chromium 159 (Playwright's headless shell), 1280×800: a 100px
/// inline-block makes the first line 105.0 tall, so "after", on the line
/// after the zero-height video made block-level, starts at 106.0, past the
/// 30px float, and at 0.0, not beside it at 30.0. The float is measured
/// against the lines' real heights, not the strut's.
#[test]
fn a_line_after_a_tall_line_and_a_block_level_box_is_past_the_float() {
    if support::no_qt() {
        return;
    }
    run(&Case {
        name: "tall",
        page: "<div id=\"d\"><span style=\"float:left;width:30px;height:30px;background:#ccc\"></span>\
               <span style=\"display:inline-block;width:10px;height:100px;background:#f00\"></span>\
               <video id=\"v\" style=\"display:none;height:0\"></video><span id=\"t\">after</span></div>\
               <script>\
               function step(n) { document.getElementById('v')['style'].display = 'block'; }\
               function sizes() {\
                 var t = document.getElementById('t').getBoundingClientRect();\
                 var d = document.getElementById('d').getBoundingClientRect();\
                 return [t.left, t.top, d.height].map(function(n) { return n.toFixed(1); }).join(' ');\
               }\
               </script>"
            .to_owned(),
        qml: "",
        expected: &["40.0 86.0 105.0", "0.0 106.0 125.0"],
    });
}

/// Chromium 159 (Playwright's headless shell), 1280×800: an inline-block
/// whose only child is made block-level has no line box left, so it sits on
/// the line by its bottom margin edge (CSS 2.2 §10.8.1): its top is 0.0 and
/// the line 45.0 tall, not hung from its top at the baseline (15.0, 55.0).
#[test]
fn an_inline_block_with_no_line_left_sits_on_its_bottom_edge() {
    if support::no_qt() {
        return;
    }
    run(&Case {
        name: "inline-block",
        page: "<div id=\"d\">x<span id=\"b\" style=\"display:inline-block\">\
               <video id=\"v\" style=\"display:none\"></video></span>y</div>\
               <script>\
               function step(n) { document.getElementById('v')['style'].display = 'block'; }\
               function sizes() {\
                 var b = document.getElementById('b').getBoundingClientRect();\
                 var d = document.getElementById('d').getBoundingClientRect();\
                 return [b.left, b.top, b.width, b.height, d.height]\
                   .map(function(n) { return n.toFixed(1); }).join(' ');\
               }\
               </script>"
            .to_owned(),
        qml: "",
        expected: &["8.0 15.0 0.0 0.0 20.0", "8.0 0.0 60.0 40.0 45.0"],
    });
}

/// Runs `test`, a QML test file, beside the converter's `EldurLines.qml`.
/// A page's text stays where a script on a page without cascade rules
/// cannot take it away, so a test that needs lines of its own makes
/// `EldurLines` itself, with boxes and runs of its own.
fn run_with_lines(name: &str, test: &str) {
    let out = convert_str(
        &format!(
            "<!doctype html><html><head>{STYLE}</head><body><div><video></video>after</div></body></html>"
        ),
        &Options::default(),
    );
    let dir = std::env::temp_dir().join(format!(
        "eldur-lines-blocks-qml-{name}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    assert!(
        dir.join("EldurLines.qml").exists(),
        "no EldurLines.qml written"
    );
    std::fs::write(dir.join("tst_lines.qml"), test).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_lines.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    assert!(output.status.success(), "{name}:\n{text}");
    assert!(!text.contains("Warning:"), "{name}:\n{text}");
}

/// Lines with no line left. Chromium has no first baseline for a block
/// without lines; the lines say where an empty first line's strut would put
/// it, 15.0 at 16px/20px Arial (Chromium's for a line holding only a
/// zero-sized box), rather than keep the last one they had.
#[test]
fn lines_with_no_line_left_have_the_struts_first_baseline() {
    if support::no_qt() {
        return;
    }
    run_with_lines(
        "empty",
        r#"
import QtQuick
import QtTest

Item {
    width: 300
    height: 200

    EldurLines {
        id: lines
        width: 300
        font.family: "Arial"
        font.pixelSize: 16
        lineHeight: 20

        Rectangle { id: box; width: 60; height: 40 }
        Text { id: run; text: "after"; font: lines.font }
    }

TestCase {
    name: "LinesNoLine"
    when: windowShown

    function test_no_line() {
        // The box's bottom on the baseline, as Chromium puts an inline
        // video's: top 0, 40 tall, on a 45px line.
        lines.settleLines()
        compare(lines.firstBaseline.toFixed(1), "40.0")
        lines.setBlockLevel(box, true)
        lines.settleLines()
        compare(lines.firstBaseline.toFixed(1), "55.0")
        run.visible = false
        lines.settleLines()
        compare(lines.implicitHeight.toFixed(1), "40.0")
        compare(lines.firstBaseline.toFixed(1), "15.0")
        compare(lines.fontTop.toFixed(1), "1.0")
    }
}
}
"#,
    );
}

/// A float beside the first line of a long run: each line asks what the
/// float takes from it, which is to know where the line is. Finding that
/// by walking every entry before it made a run of thousands of lines lay
/// out in time quadratic in its lines; with each entry's top kept as it
/// completes, the float costs the layout next to nothing. The bound is
/// loose, as it is a time: the walk took many times as long.
#[test]
fn a_float_beside_a_long_run_does_not_slow_its_layout() {
    if support::no_qt() {
        return;
    }
    run_with_lines(
        "long",
        r#"
import QtQuick
import QtTest

Item {
    width: 300
    height: 200

    EldurLines {
        id: lines
        width: 300
        font.family: "Arial"
        font.pixelSize: 16
        lineHeight: 20

        Text { id: run; font: lines.font; wrapMode: Text.Wrap }
    }

TestCase {
    name: "LinesLong"
    when: windowShown

    function timed() {
        let best = 1e9
        for (let n = 0; n < 3; ++n) {
            const start = Date.now()
            lines.layout()
            best = Math.min(best, Date.now() - start)
        }
        return best
    }

    function test_long() {
        run.text = new Array(@WORDS@).fill("word").join(" ")
        lines.settleLines()
        verify(lines.implicitHeight >= @LINES@ * 20, "only " + lines.implicitHeight + "px of lines")
        const free = timed()
        lines.exclusion = { left: true, from: 0, to: 30, top: 0, bottom: 10 }
        const beside = timed()
        verify(beside < 2 * free + 100,
               "beside a float " + beside + " ms, without one " + free + " ms")
    }
}
}
"#
        .replace("@WORDS@", &(LONG_LINES * 7).to_string())
        .replace("@LINES@", &LONG_LINES.to_string())
        .as_str(),
    );
}

/// How many lines the long run has at least: seven words of "word" fill a
/// 300px line of 16px Arial.
const LONG_LINES: usize = 12000;

/// Chromium 159 (Playwright's), 1280×800, with a float the lines meet
/// below their first line: an 80px block, a 100×120 left float, then the
/// lines' block pulled up 110px, so the float is at 110–230 in their terms.
/// The 100px inline-block makes the first line 105 tall, so the second,
/// "nine ten eleven twelve", is at 105, beside the float: its words are
/// broken for the 200px left there, where it is placed, not for the 300px
/// a line one strut down from the first would have.
#[test]
fn a_line_beside_a_float_is_broken_where_it_is_placed() {
    if support::no_qt() {
        return;
    }
    run_with_lines(
        "beside",
        r#"
import QtQuick
import QtTest

Item {
    width: 300
    height: 300

    EldurLines {
        id: lines
        width: 300
        font.family: "Arial"
        font.pixelSize: 16
        lineHeight: 20
        exclusion: ({ left: true, from: 0, to: 100, top: 110, bottom: 230 })

        Rectangle { width: 10; height: 100 }
        Text {
            id: run
            font: lines.font
            wrapMode: Text.Wrap
            text: "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen twenty"
        }
    }

TestCase {
    name: "LinesBeside"
    when: windowShown

    function test_beside() {
        // What Qt drew of each line, as it last laid the run out.
        const drawn = []
        run.lineLaidOut.connect(function(line) {
            drawn[line.number] = { width: line.implicitWidth, x: line.x }
        })
        lines.layout()
        // Where each line of the run starts and its top, and how wide it
        // is, which says which words it holds: Qt's Arial is a fraction of
        // a pixel off Chromium's on a line.
        const widths = [268.6, 158.3, 164.6, 194.8, 112.1]
        const placed = lines.runLines(run)
        compare(placed.map(function(p) {
            return (run.x + p.x).toFixed(1) + " " + (run.y + p.y).toFixed(1)
        }).join(" | "), "10.0 86.0 | 100.0 106.0 | 100.0 126.0 | 100.0 146.0 | 100.0 166.0")
        compare(drawn.length, widths.length, "lines drawn")
        for (let n = 0; n < widths.length; ++n) {
            verify(Math.abs(placed[n].width - widths[n]) < 1,
                   "line " + n + " placed " + placed[n].width + " wide, not " + widths[n])
            verify(Math.abs(drawn[n].width - widths[n]) < 1,
                   "line " + n + " drawn " + drawn[n].width + " wide, not " + widths[n])
        }
        compare(lines.implicitHeight.toFixed(1), "185.0")
    }
}
}
"#,
    );
}

/// The tops of `a`, `b` and `c` and their `<div>`'s height; `step(1)` makes
/// `a` and `c` block-level, `step(2)` `b`.
const THREE_SIZES: &str = "function step(n) {
  var ids = n === 1 ? ['a', 'c'] : ['b'];
  ids.forEach(function(id) { document.getElementById(id)['style'].display = 'block'; });
}
function sizes() {
  return ['a', 'b', 'c', 'd'].map(function(id) {
    var r = document.getElementById(id).getBoundingClientRect();
    return id === 'd' ? r.height : r.top;
  }).map(function(n) { return n.toFixed(1); }).join(' ');
}";

/// Chromium 159 (Playwright's headless shell), 1280×800, for
/// `<div>{a}{b}{c}after</div>` with `a` a video 10px tall with a 20px
/// bottom margin, `b` an empty inline-block, `c` a video with a 10px top
/// margin, all three made block-level: B has no height, so its margins
/// adjoin each other and those either side of it. A's 20, B's 30 and 40
/// and C's 10 are one 40px gap: C starts at 50.0, not at 80.0 past B's
/// bottom margin alone, B's top is where it would be with no bottom
/// margin, 40.0, and the lines are 110.0 tall. A negative margin in the
/// group takes its size off the largest: B's -5 and 40 are 35, so C is at
/// 45.0. These lines are made here: on a page, B is on a line before it is
/// block-level, which the lines measure 18px taller than Chromium does,
/// apart from this.
#[test]
fn margins_collapse_through_an_empty_block_level_box() {
    if support::no_qt() {
        return;
    }
    run_with_lines(
        "through",
        r#"
import QtQuick
import QtQuick.Layouts
import QtTest

Item {
    width: 300
    height: 300

    EldurLines {
        id: lines
        width: 300
        font.family: "Arial"
        font.pixelSize: 16
        lineHeight: 20

        Rectangle {
            id: a
            property string eldurTag: "video"
            width: 60; height: 10
            Layout.bottomMargin: 20
        }
        Item {
            id: b
            property string eldurTag: "span"
            Layout.topMargin: 30
            Layout.bottomMargin: 40
        }
        Rectangle {
            id: c
            property string eldurTag: "video"
            width: 60; height: 40
            Layout.topMargin: 10
        }
        Text { font: lines.font; text: "after" }
    }

TestCase {
    name: "LinesThrough"
    when: windowShown

    function tops() {
        return [a.y, b.y, c.y, lines.implicitHeight].map(function(n) { return n.toFixed(1); }).join(" ")
    }

    function test_through() {
        lines.setBlockLevel(a, true)
        lines.setBlockLevel(b, true)
        lines.setBlockLevel(c, true)
        lines.settleLines()
        compare(tops(), "0.0 40.0 50.0 110.0")
        b.Layout.topMargin = -5
        lines.layout()
        compare(tops(), "0.0 25.0 45.0 105.0")
    }
}
}
"#,
    );
}

/// Chromium 159 (Playwright's headless shell), 1280×800: a video is
/// replaced content, so a zero-height one made block-level is no empty
/// block the margins collapse through: C is past its 40px bottom margin.
#[test]
fn margins_do_not_collapse_through_a_zero_height_video() {
    if support::no_qt() {
        return;
    }
    let a = "<video id=\"a\" style=\"display:none;height:10px;margin-bottom:20px\"></video>";
    let b = "<video id=\"b\" style=\"display:none;height:0;margin:30px 0 40px\"></video>";
    let c = "<video id=\"c\" style=\"display:none;margin-top:10px\"></video>";
    run(&Case {
        name: "zero-video",
        page: format!("<div id=\"d\">{a}{b}{c}after</div><script>{THREE_SIZES}</script>"),
        qml: "",
        expected: &[
            "0.0 0.0 0.0 20.0",
            "0.0 0.0 30.0 90.0",
            "0.0 40.0 80.0 140.0",
        ],
    });
}

/// Chromium 159 (Playwright's headless shell), 1280×800: the left and top
/// of `v`, made block-level beside a float, and of the text after it. A
/// block-level video is replaced content, which no float may overlap
/// (CSS 2.2 §9.5): beside a 30px left float its border box starts at the
/// float's edge, its own 5px left margin lying under the float; where it
/// does not fit beside the float, as a 60px video does not beside a 260px
/// one, or a 260px one with a 20px left margin beside a 30px right float,
/// it goes down to the float's bottom, 100.0, past its own top margin, and
/// the line after it follows it. A margin on the float's side may reach
/// under the float: a 250px video with a 40px right margin is beside a
/// 30px right float. An empty span made block-level is no replaced
/// content: it overlaps the float, at 0.0.
#[test]
fn a_block_level_video_is_placed_outside_a_float() {
    if support::no_qt() {
        return;
    }
    const SIZES: &str =
        "function step(n) { document.getElementById('v')['style'].display = 'block'; }
function sizes() {
  var r = document.getElementById('v').getBoundingClientRect();
  var t = document.getElementById('t').getBoundingClientRect();
  return [r.left, r.top, t.left, t.top].map(function(n) { return n.toFixed(1); }).join(' ');
}";
    let left = "float:left;width:30px;height:100px";
    let right = "float:right;width:30px;height:100px";
    for (name, float, style, expected) in [
        (
            "beside",
            left,
            "",
            ["0.0 0.0 30.0 1.0", "30.0 0.0 30.0 41.0"],
        ),
        (
            "margin-under",
            left,
            "margin-left:5px",
            ["0.0 0.0 30.0 1.0", "30.0 0.0 30.0 41.0"],
        ),
        (
            "below",
            "float:left;width:260px;height:100px",
            "margin:10px 0 7px 5px",
            ["0.0 0.0 260.0 1.0", "5.0 100.0 0.0 148.0"],
        ),
        (
            "right-below",
            right,
            "width:260px;margin-left:20px",
            ["0.0 0.0 0.0 1.0", "20.0 100.0 0.0 141.0"],
        ),
        (
            "right-beside",
            right,
            "width:250px;margin-right:40px",
            ["0.0 0.0 0.0 1.0", "0.0 0.0 0.0 41.0"],
        ),
    ] {
        run(&Case {
            name,
            page: format!(
                "<div id=\"d\"><span style=\"{float};background:#ccc\"></span>\
                 <video id=\"v\" style=\"display:none;{style}\"></video><span id=\"t\">after</span></div>\
                 <script>{SIZES}</script>"
            ),
            qml: "",
            expected: &expected,
        });
    }
    run(&Case {
        name: "span",
        page: format!(
            "<div id=\"d\"><span style=\"{left};background:#ccc\"></span>\
             <span id=\"v\" style=\"display:none;width:60px;height:40px;background:#f00\"></span>\
             <span id=\"t\">after</span></div><script>{SIZES}</script>"
        ),
        qml: "",
        expected: &["0.0 0.0 30.0 1.0", "0.0 0.0 30.0 41.0"],
    });
}

/// Lines a script put inside lines, as the runtime makes them of a created
/// inline element given a box: on a line they are as wide as what they
/// hold and do not wrap, whatever the element's own `white-space`. Made
/// block-level, they are a block's again. Chromium 159 (Playwright's
/// headless shell), 1280×800, for `<div style="width:300px">` at
/// 16px/20px Arial holding text and then a span of "one " and a 60×40
/// video: 45.0 tall with the span inline; with the span `display: block`,
/// the span is at 0.0, 20.0, 300.0 wide and 45.0 tall, in a div 65.0
/// tall, and once " two three … thirteen" is added to it, its text breaks
/// as a block's does: 65.0 tall, in a div 85.0 tall. Made inline again,
/// the lines are sized as they were inline before; with that text, still
/// 300px wide but kept to one line, they are 45.0 tall again, and
/// block-level once more, they wrap again.
#[test]
fn lines_inside_lines_made_block_level_are_sized_as_a_block() {
    if support::no_qt() {
        return;
    }
    run_with_lines(
        "nested",
        r#"
import QtQuick
import QtQuick.Layouts
import QtTest

Item {
    id: root
    width: 300
    height: 300
    readonly property string geometry: [s.x, s.y, s.width, s.height, lines.implicitHeight]
        .map(function(n) { return n.toFixed(1); }).join(" ")

    EldurLines {
        id: lines
        width: 300
        font.family: "Arial"
        font.pixelSize: 16
        lineHeight: 20

        Text { font: lines.font; text: "before after" }
        EldurLines {
            id: s
            property string eldurTag: "span"
            Layout.fillWidth: true
            Layout.preferredHeight: implicitHeight
            font: lines.font
            lineHeight: 20
            noWrap: false

            Text { font: s.font; text: "one " }
            Rectangle {
                property string eldurTag: "video"
                width: 60; height: 40
            }
        }
    }

TestCase {
    name: "LinesNested"
    when: windowShown

    function test_nested() {
        tryCompare(lines, "implicitHeight", 45)
        const inline = s.width
        verify(inline < 300, "inline, the lines are as wide as what they hold: " + inline)
        lines.setBlockLevel(s, true)
        tryCompare(root, "geometry", "0.0 20.0 300.0 45.0 65.0")
        lines.setBlockLevel(s, false)
        tryCompare(lines, "implicitHeight", 45)
        tryCompare(s, "width", inline)
        compare(s.noWrap, true)
        lines.setBlockLevel(s, true)
        const tail = Qt.createQmlObject("import QtQuick; Text {}", s)
        tail.font = s.font
        tail.text = " two three four five six seven eight nine ten eleven twelve thirteen"
        tryCompare(root, "geometry", "0.0 20.0 300.0 65.0 85.0")
        // Inline again, its lines are kept to one, at the 300px they had
        // as a block: only their wrapping says they are to be laid out.
        lines.setBlockLevel(s, false)
        tryCompare(root, "geometry", "0.0 20.0 300.0 45.0 65.0")
        compare(s.noWrap, true)
        // And block-level again, at the same width, they wrap.
        lines.setBlockLevel(s, true)
        tryCompare(root, "geometry", "0.0 20.0 300.0 65.0 85.0")
        compare(s.noWrap, false)
    }
}
}
"#,
    );
}

/// `THREE_SIZES` with all three made block-level by `step(1)`.
const ALL_AT_ONCE: &str = "function step(n) {
  ['a', 'b', 'c'].forEach(function(id) { document.getElementById(id)['style'].display = 'block'; });
}
function sizes() {
  return ['a', 'b', 'c', 'd'].map(function(id) {
    var r = document.getElementById(id).getBoundingClientRect();
    return id === 'd' ? r.height : r.top;
  }).map(function(n) { return n.toFixed(1); }).join(' ');
}";

/// Chromium 158 (Playwright's headless shell), 1280×800, for
/// `<div>{a}{b}{c}after</div>` with `a` a hidden video 10px tall with a
/// 20px bottom margin, `b` an inline-block `height: 0` holding "text"
/// with margins of 30px and 40px, and `c` a hidden video with a 10px top
/// margin, all three made block-level at once. B has no height, but it
/// has a line box, so it is no empty block the margins collapse through
/// (CSS 2.2 §8.3.1): its top margin collapses with A's, at 40.0, and C is
/// past its 40px bottom margin, at 80.0, not 50.0; the div is 140.0 tall.
#[test]
fn margins_do_not_collapse_through_a_zero_height_block_with_text() {
    if support::no_qt() {
        return;
    }
    let a = "<video id=\"a\" style=\"display:none;height:10px;margin-bottom:20px\"></video>";
    let b = "<span id=\"b\" style=\"display:inline-block;height:0;margin:30px 0 40px\">text</span>";
    let c = "<video id=\"c\" style=\"display:none;margin-top:10px\"></video>";
    run(&Case {
        name: "zero-text",
        page: format!("<div id=\"d\">{a}{b}{c}after</div><script>{ALL_AT_ONCE}</script>"),
        qml: "",
        expected: &["0.0 30.0 0.0 70.0", "0.0 40.0 80.0 140.0"],
    });
}

/// Chromium 158 (Playwright's headless shell), 1280×800, as for
/// `margins_collapse_through_an_empty_block_level_box`, with the empty B
/// made `flow-root`, `flex`, `grid` or `table` (`setBlockLevel`'s `root`):
/// each is a formatting context's root, which margins do not collapse
/// through (CSS 2.2 §8.3.1). Its top margin still collapses with A's, so
/// it is at 40.0, and its bottom one with C's: C is at 80.0, not 50.0, and
/// the lines are 140.0 tall. Made `block` again, it is an empty block they
/// collapse through.
#[test]
fn margins_do_not_collapse_through_an_empty_flow_root() {
    if support::no_qt() {
        return;
    }
    run_with_lines(
        "flow-root",
        r#"
import QtQuick
import QtQuick.Layouts
import QtTest

Item {
    width: 300
    height: 300

    EldurLines {
        id: lines
        width: 300
        font.family: "Arial"
        font.pixelSize: 16
        lineHeight: 20

        Rectangle {
            id: a
            property string eldurTag: "video"
            width: 60; height: 10
            Layout.bottomMargin: 20
        }
        Item {
            id: b
            property string eldurTag: "span"
            Layout.topMargin: 30
            Layout.bottomMargin: 40
        }
        Rectangle {
            id: c
            property string eldurTag: "video"
            width: 60; height: 40
            Layout.topMargin: 10
        }
        Text { font: lines.font; text: "after" }
    }

TestCase {
    name: "LinesFlowRoot"
    when: windowShown

    function tops() {
        return [a.y, b.y, c.y, lines.implicitHeight].map(function(n) { return n.toFixed(1); }).join(" ")
    }

    function test_flow_root() {
        lines.setBlockLevel(a, true)
        lines.setBlockLevel(b, true, true)
        lines.setBlockLevel(c, true)
        lines.settleLines()
        compare(tops(), "0.0 40.0 80.0 140.0")
        lines.setBlockLevel(b, true, false)
        lines.settleLines()
        compare(tops(), "0.0 40.0 50.0 110.0")
        lines.setBlockLevel(b, true, true)
        lines.settleLines()
        compare(tops(), "0.0 40.0 80.0 140.0")
    }
}
}
"#,
    );
}
