//! `<input type=file>` is a button that opens a `FileDialog`, with the names
//! chosen beside it. On a page with scripts `files` holds a `File` of each
//! chosen file, read from the disk, and choosing fires `input` and `change`
//! (WebRTC's datachannel/filetransfer sample sends the file it is given).
//!
//! Headless tests choose through the input's `eldurChoose(urls)`, which is
//! what the dialog's `onAccepted` calls with its `selectedFiles`.
//!
//! The expected values are Chromium's: Playwright's Chromium 158.0.8127.18,
//! launched with `--disable-gpu`, loading the same page with the same files
//! (same names, bytes and modification times) given by `setInputFiles`, and
//! calling the same functions.

mod support;

use std::path::Path;
use std::time::{Duration, SystemTime};

use eldur_convert::{Options, RootKind, convert_str};

const PAGE: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:8px;font:16px Arial}
</style></head><body>
<p><input type="file" id="f"> <input type="file" id="m" multiple></p>
<script>
var f = document.querySelector("#f");
var m = document.querySelector("#m");
var log = [];
["click", "input", "change"].forEach(function(t) {
  f.addEventListener(t, function(e) {
    log.push([t, e.bubbles, e.cancelable, e.composed, f.files.length, f.value].join(" "));
  });
});
function show(list) {
  return Array.prototype.map.call(list, function(x) {
    return [x.name, x.size, JSON.stringify(x.type), x.lastModified].join(" ");
  }).join(" | ");
}
function initial() {
  var r = f.getBoundingClientRect();
  return [f.value === "", f.files.length, String(f.files), typeof f.files.item, f.type,
    f.multiple, m.multiple, f.files === f.files, r.width, r.height].join(" ");
}
function events() {
  var s = log.join(" | ");
  log = [];
  return s;
}
function chosen() {
  var x = f.files[0];
  return [f.value, f.files.length, show(f.files), f.files === f.files, f.files.item(0) === x,
    f.files.item(5), x instanceof File, x instanceof Blob, JSON.stringify(x.webkitRelativePath)].join(" ");
}
function many() {
  return [m.value, m.files.length, show(m.files)].join(" ");
}
var got = "";
function reading() {
  var x = f.files[0];
  x.text().then(function(t) {
    var fr = new FileReader();
    fr.onload = function() {
      got = JSON.stringify(t) + " " + Array.prototype.join.call(new Uint8Array(fr.result), ",");
    };
    fr.readAsArrayBuffer(x.slice(1, 5));
  });
  return "reading";
}
function read() {
  return got;
}
function clearing() {
  var before = f.files;
  f.value = "";
  var r = [f.files.length, f.value === "", f.files === before, log.length];
  try {
    f.value = "x";
  } catch (e) {
    r.push(e.name, e.message);
  }
  return r.join(" ");
}
</script></body></html>"##;

const CALLS: &[&str] = &[
    "initial", "events", "chosen", "many", "reading", "read", "clearing",
];

/// The same inputs on a page without scripts: the names chosen still show.
const STATIC: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:8px;font:16px Arial}
</style></head><body>
<p><input type="file" id="f"> <input type="file" id="m" multiple> <input type="file" id="d" disabled></p>
</body></html>"##;

const TEST: &str = r##"
import QtQuick
import QtTest
@IMPORT@

Item {
    id: host
    width: 800
    height: 600

TestCase {
    name: "FileInput"
    when: windowShown

    property var page

    function init() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        page = createTemporaryObject(component, host, { width: 800, height: 600 })
        waitForRendering(page)
        wait(50)
    }

    function named(name) {
        let found = null
        const walk = function(item) {
            if (item.objectName === name)
                found = item
            for (let i = 0; i < item.children.length && !found; ++i)
                walk(item.children[i])
        }
        walk(page)
        verify(found !== null, "no item named " + name)
        return found
    }

    // The visible texts `item` draws, in order.
    function drawn(item) {
        const found = []
        const walk = function(at) {
            if (!at.visible)
                return
            if (at instanceof Text && at.text !== "")
                found.push(at.text)
            for (let i = 0; i < at.children.length; ++i)
                walk(at.children[i])
        }
        walk(item)
        return found.join("|")
    }

    // The button whose text is `text`.
    function labelled(text) {
        let found = null
        const walk = function(item) {
            if (item.text === text && typeof item.clicked === "function")
                found = item
            for (let i = 0; i < item.children.length && !found; ++i)
                walk(item.children[i])
        }
        walk(page)
        verify(found !== null, "no button " + text)
        return found
    }

    function url(name) {
        return "file://@FILES@/" + name
    }

    // The events the page heard once there are any. Reading them empties
    // the page's log, and tryVerify asks its function once more after it
    // holds, so they are kept here.
    function heard() {
        let events = ""
        tryVerify(function() {
            if (events === "")
                events = page.eventsForTest()
            return events !== ""
        })
        return events
    }

@TESTS@
}
}
"##;

const SCRIPTED_TESTS: &str = r##"
    function test_an_input_with_no_file() {
        // Chromium: "true 0 [object FileList] function file false true true 253 21".
        compare(page.initialForTest(), "true 0 [object FileList] function file false true true 253 21")
        compare(drawn(named("f")), "Choose File|No file chosen")
        compare(drawn(named("m")), "Choose Files|No file chosen")
    }

    function test_choosing_a_file() {
        named("f").eldurChoose([url("data.txt")])
        // Chromium, input then change, each heard with the file chosen.
        compare(heard(), "input true false true 1 C:\\fakepath\\data.txt | change true false false 1 C:\\fakepath\\data.txt")
        compare(page.chosenForTest(),
            "C:\\fakepath\\data.txt 1 data.txt 13 \"text/plain\" 1772597167891 true true  true true \"\"")
        compare(drawn(named("f")), "Choose File|data.txt")
        compare(page.readingForTest(), "reading")
        // Chromium: the text, then bytes 1 to 4 read by a FileReader.
        tryVerify(function() { return page.readForTest() !== "" })
        compare(page.readForTest(), "\"h\u00e9llo world\\n\" 195,169,108,108")
    }

    function test_choosing_files() {
        named("m").eldurChoose([url("pic.png"), url("empty.txt"), url("notes.zzq")])
        tryVerify(function() { return page.manyForTest() !== " 0 " })
        // Chromium: in the order given; a type only for the extensions it knows.
        compare(page.manyForTest(), "C:\\fakepath\\pic.png 3 pic.png 4 \"image/png\" 1767319445000 | "
            + "empty.txt 0 \"text/plain\" 1767221999500 | notes.zzq 2 \"\" 1780812550011")
        compare(drawn(named("m")), "Choose Files|3 files")
    }

    function test_choosing_nothing() {
        named("f").eldurChoose([url("data.txt")])
        heard()
        named("f").eldurChoose([])
        // Chromium (`setInputFiles` with no file): both events, nothing chosen.
        compare(heard(), "input true false true 0  | change true false false 0 ")
        compare(drawn(named("f")), "Choose File|No file chosen")
    }

    function test_value_clears_but_names_no_file() {
        named("f").eldurChoose([url("data.txt")])
        heard()
        // Chromium: the same list, emptied, with no event; any other value throws.
        compare(page.clearingForTest(), "0 true true 0 InvalidStateError Failed to set the 'value' property "
            + "on 'HTMLInputElement': This input element accepts a filename, which may only be "
            + "programmatically set to the empty string.")
        compare(page.eventsForTest(), "")
        compare(drawn(named("f")), "Choose File|No file chosen")
    }
"##;

const STATIC_TESTS: &str = r##"
    function test_names_chosen_show_without_scripts() {
        const f = named("f")
        // Chromium: 253 by 21, as on the scripted page.
        compare(f.width, 253)
        compare(f.height, 21)
        compare(drawn(f), "Choose File|No file chosen")
        f.eldurChoose([url("data.txt")])
        compare(drawn(f), "Choose File|data.txt")
        named("m").eldurChoose([url("pic.png"), url("empty.txt")])
        compare(drawn(named("m")), "Choose Files|2 files")
        compare(named("d").enabled, false)
    }
"##;

/// What a refused read says, and that it leaves the input as it was.
const REFUSED_TESTS: &str = r##"
    function test_a_file_qt_may_not_read_is_not_chosen() {
        named("f").eldurChoose([url("data.txt")])
        wait(200)
        compare(page.eventsForTest(), "")
        compare(drawn(named("f")), "Choose File|No file chosen")
    }
"##;

/// A button of the page's own that clicks a hidden file input, as an upload
/// button does.
const CLICKED: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:8px;font:16px Arial}
</style></head><body>
<p><button id="b">Upload</button> <input type="file" id="f" hidden></p>
<script>
var f = document.querySelector("#f");
var prevent = false;
var clicks = 0;
f.addEventListener("click", function(e) {
  clicks += 1;
  if (prevent) e.preventDefault();
});
document.querySelector("#b").addEventListener("click", function() {
  f.click();
});
function tapping() { document.querySelector("#b").click(); return clicks; }
function refusing() { prevent = true; return clicks; }
</script></body></html>"##;

const CLICKED_TESTS: &str = r##"
    // The input's dialog: no item, so not among its children.
    function chooser() {
        const f = named("f")
        for (let i = 0; i < f.resources.length; ++i) {
            if (f.resources[i].fileMode !== undefined)
                return f.resources[i]
        }
        verify(false, "no dialog")
    }

    function test_a_click_opens_the_dialog_unless_refused() {
        // Chromium: the click is heard and a chooser opens.
        compare(page.tappingForTest(), 1)
        tryVerify(function() { return chooser().visible })
        chooser().reject()
        tryVerify(function() { return !chooser().visible })
        // Chromium: a listener's preventDefault() keeps it shut.
        page.refusingForTest()
        compare(page.tappingForTest(), 2)
        wait(100)
        verify(!chooser().visible)
    }
"##;

/// Inputs a user clicks: one whose listener cancels the click, one whose
/// listener does not, and one a document listener cancels for.
const PRESSED: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:8px;font:16px Arial}
</style></head><body>
<p><input type="file" id="f"></p>
<p><input type="file" id="g"></p>
<p><input type="file" id="h"></p>
<script>
var log = [];
document.getElementById("f").addEventListener("click", function(e) {
  log.push("f");
  e.preventDefault();
});
document.getElementById("g").addEventListener("click", function(e) {
  log.push("g");
});
document.addEventListener("click", function(e) {
  if (e.target.id === "h") {
    log.push("h");
    e.preventDefault();
  }
});
function heard() { return log.join(","); }
</script></body></html>"##;

/// A mouse click on the input, as a user's: its dialog opens unless a
/// listener cancelled the click.
const CHOOSER: &str = r##"
    // The input's dialog: no item, so not among its children.
    function chooserOf(name) {
        const input = named(name)
        for (let i = 0; i < input.resources.length; ++i) {
            if (input.resources[i].fileMode !== undefined)
                return input.resources[i]
        }
        verify(false, "no dialog")
    }

    function press(name) {
        const input = named(name)
        mouseClick(input, 10, input.height / 2)
    }

    // The input layer dispatches a press's click once it has seen it end.
    function heardAs(log) {
        tryVerify(function() { return page.heardForTest() === log }, 2000,
                  "heard " + page.heardForTest())
    }
"##;

const PRESSED_TESTS: &str = r##"
    function test_a_cancelled_click_opens_no_dialog() {
        press("f")
        // Chromium: the listener hears it, and no chooser opens.
        heardAs("f")
        wait(100)
        verify(!chooserOf("f").visible)
    }

    function test_a_heard_click_opens_the_dialog() {
        press("g")
        // Chromium: the listener hears it, and the chooser opens.
        heardAs("g")
        tryVerify(function() { return chooserOf("g").visible })
        chooserOf("g").reject()
        tryVerify(function() { return !chooserOf("g").visible })
    }
"##;

const DOCUMENT_TESTS: &str = r##"
    function test_a_click_cancelled_further_up_opens_no_dialog() {
        press("h")
        // Chromium: the document's listener hears it, and no chooser opens.
        heardAs("h")
        wait(100)
        verify(!chooserOf("h").visible)
    }
"##;

/// The same listeners on inputs a script holds in variables, which the
/// converter wires to their objects rather than looking up at run time.
const WIRED: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:8px;font:16px Arial}
</style></head><body>
<p><input type="file" id="f"></p>
<p><input type="file" id="g"></p>
<script>
var f = document.getElementById("f");
var g = document.getElementById("g");
var log = [];
f.addEventListener("click", function(e) { log.push("f"); e.preventDefault(); });
g.addEventListener("click", function(e) { log.push("g"); });
function heard() { return log.join(","); }
</script></body></html>"##;

const STATIC_PRESSED_TESTS: &str = r##"
    function test_a_click_opens_the_dialog_without_scripts() {
        press("f")
        tryVerify(function() { return chooserOf("f").visible })
        chooserOf("f").reject()
        tryVerify(function() { return !chooserOf("f").visible })
    }
"##;

/// Two inputs on a page whose script listens to the first only: the
/// second, which has no id, is no element the converter names, yet a press
/// on it is still a click on a file input.
const UNNAMED: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:8px;font:16px Arial}
input{display:block}
</style></head><body>
<input type="file" id="f">
<input type="file">
<script>
var log = [];
var f = document.getElementById("f");
f.addEventListener("click", function(e) { log.push("f1"); e.preventDefault(); });
f.addEventListener("click", function(e) { log.push("f2"); });
function heard() { return log.join(","); }
</script></body></html>"##;

const UNNAMED_TESTS: &str = r##"
    // The file inputs, in document order.
    function inputs() {
        const found = []
        const walk = function(item) {
            if (typeof item.eldurChoose === "function")
                found.push(item)
            for (let i = 0; i < item.children.length; ++i)
                walk(item.children[i])
        }
        walk(page)
        compare(found.length, 2)
        return found
    }

    function chooser(input) {
        for (let i = 0; i < input.resources.length; ++i) {
            if (input.resources[i].fileMode !== undefined)
                return input.resources[i]
        }
        verify(false, "no dialog")
    }

    function test_a_press_on_an_unnamed_input_opens_its_dialog() {
        const input = inputs()[1]
        mouseClick(input, 10, input.height / 2)
        // Chromium: the chooser opens; no listener is on this input.
        tryVerify(function() { return chooser(input).visible }, 2000)
        chooser(input).reject()
        tryVerify(function() { return !chooser(input).visible })
        compare(page.heardForTest(), "")
    }

    function test_a_cancelled_press_on_the_named_one_still_opens_none() {
        const input = inputs()[0]
        mouseClick(input, 10, input.height / 2)
        // Chromium: both listeners hear it, and no chooser opens.
        tryVerify(function() { return page.heardForTest() === "f1,f2" }, 2000,
                  "heard " + page.heardForTest())
        wait(100)
        verify(!chooser(input).visible)
    }
"##;

/// A form's reset button forgets the files chosen, and says nothing.
const RESET: &str = r##"<!doctype html><html><head><meta charset="utf-8"><style>
body{margin:8px;font:16px Arial}
</style></head><body>
<form><input type="file" id="r"> <input type="reset" id="x"></form>
<script>
var r = document.querySelector("#r"); var log = []; var kept = null;
r.addEventListener("input", function(){ log.push("input"); });
r.addEventListener("change", function(){ log.push("change"); kept = r.files; });
function state() { return [r.files.length, JSON.stringify(r.value), log.join(",")].join(" "); }
function keptState() { return [kept.length, kept === r.files, String(kept[0])].join(" "); }
</script></body></html>"##;

const RESET_TESTS: &str = r##"
    function test_a_reset_forgets_the_files() {
        named("r").eldurChoose([url("data.txt")])
        // Chromium: "1 \"C:\\fakepath\\data.txt\" input,change".
        tryVerify(function() { return page.stateForTest() !== "0 \"\" " })
        compare(page.stateForTest(), "1 \"C:\\\\fakepath\\\\data.txt\" input,change")
        compare(page.keptStateForTest(), "1 true [object File]")
        const reset = labelled("Reset")
        mouseClick(reset, reset.width / 2, reset.height / 2)
        // Chromium: the FileList the change listener kept is emptied with
        // the input's, before `files` is read again: "0 true undefined".
        compare(page.keptStateForTest(), "0 true undefined")
        // Chromium: "0 \"\" input,change", no event of its own.
        compare(page.stateForTest(), "0 \"\" input,change")
        compare(drawn(named("r")), "Choose File|No file chosen")
    }
"##;

/// The files the tests choose, as Chromium was given them.
fn write_files(dir: &Path) {
    let at = |ms: u64| SystemTime::UNIX_EPOCH + Duration::from_millis(ms);
    for (name, bytes, modified) in [
        ("data.txt", &b"h\xc3\xa9llo world\n"[..], 1_772_597_167_891),
        ("empty.txt", &b""[..], 1_767_221_999_500),
        ("pic.png", &b"\x89PNG"[..], 1_767_319_445_000),
        ("notes.zzq", &b"zz"[..], 1_780_812_550_011),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, bytes).expect("write file");
        std::fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|f| f.set_modified(at(modified)))
            .expect("set modified");
    }
}

/// Converts `html`, gives its root a `<name>ForTest()` for each page function
/// in `calls`, and runs `tests` on it in qmltestrunner. Returns its output.
fn run(name: &str, html: &str, calls: &[&str], tests: &str, read_files: bool) -> String {
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(html, &options);
    let dir = std::env::temp_dir().join(format!("eldur-file-{name}-{}", std::process::id()));
    let files = dir.join("files");
    std::fs::create_dir_all(&files).expect("temp dir");
    write_files(&files);
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    let main = dir.join("Main.qml");
    let qml = std::fs::read_to_string(&main).expect("Main.qml");
    let at = qml.rfind('}').expect("root object");
    let functions: String = calls
        .iter()
        .map(|call| format!("    function {call}ForTest() {{ return Page.{call}(); }}\n"))
        .collect();
    std::fs::write(&main, format!("{}{functions}{}", &qml[..at], &qml[at..])).expect("write");
    let import = if calls.is_empty() {
        ""
    } else {
        "import \"eldur_runtime.js\" as Eldur"
    };
    let test = TEST
        .replace("@IMPORT@", import)
        .replace("@FILES@", &files.display().to_string())
        .replace("@TESTS@", tests);
    std::fs::write(dir.join("tst_file.qml"), test).expect("write test");
    let mut runner = support::qmltestrunner();
    runner
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_file.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1");
    if read_files {
        runner.env("QML_XHR_ALLOW_FILE_READ", "1");
    } else {
        runner.env_remove("QML_XHR_ALLOW_FILE_READ");
    }
    let output = runner.output().expect("run qmltestrunner");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    assert!(output.status.success(), "{text}");
    text
}

#[test]
fn a_file_input_is_a_chooser_not_a_text_field() {
    let out = convert_str(STATIC, &Options::default());
    let picker: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("picker"))
        .collect();
    assert!(picker.is_empty(), "{picker:?}");
    let qml = out.main_qml().expect("Main.qml");
    assert!(qml.contains("import QtQuick.Dialogs"), "{qml}");
    assert!(qml.contains("FileDialog {"), "{qml}");
    assert!(qml.contains("fileMode: FileDialog.OpenFiles"), "{qml}");
    assert!(!qml.contains("TextField"), "{qml}");
}

#[test]
fn chosen_files_are_read_and_announced() {
    if support::no_qt() {
        return;
    }
    let text = run("scripted", PAGE, CALLS, SCRIPTED_TESTS, true);
    assert!(!text.contains("eldur:"), "{text}");
    assert!(!text.contains("Warning:"), "{text}");
}

#[test]
fn chosen_names_show_on_a_page_without_scripts() {
    if support::no_qt() {
        return;
    }
    let text = run("static", STATIC, &[], STATIC_TESTS, false);
    assert!(!text.contains("Warning:"), "{text}");
}

#[test]
fn a_file_qt_may_not_read_says_how_to_allow_it() {
    if support::no_qt() {
        return;
    }
    let text = run("refused", PAGE, CALLS, REFUSED_TESTS, false);
    assert!(text.contains("QML_XHR_ALLOW_FILE_READ"), "{text}");
}

#[test]
fn a_scripts_click_opens_the_dialog() {
    if support::no_qt() {
        return;
    }
    let text = run(
        "clicked",
        CLICKED,
        &["tapping", "refusing"],
        CLICKED_TESTS,
        true,
    );
    assert!(!text.contains("eldur:"), "{text}");
    assert!(!text.contains("Warning:"), "{text}");
}

#[test]
fn a_reset_forgets_the_files() {
    if support::no_qt() {
        return;
    }
    let text = run("reset", RESET, &["state", "keptState"], RESET_TESTS, true);
    assert!(!text.contains("eldur:"), "{text}");
    assert!(!text.contains("Warning:"), "{text}");
}

#[test]
fn a_users_click_opens_the_dialog_unless_cancelled() {
    if support::no_qt() {
        return;
    }
    let tests = format!("{CHOOSER}{PRESSED_TESTS}{DOCUMENT_TESTS}");
    let text = run("pressed", PRESSED, &["heard"], &tests, true);
    assert!(!text.contains("eldur:"), "{text}");
    assert!(!text.contains("Warning:"), "{text}");
    let tests = format!("{CHOOSER}{PRESSED_TESTS}");
    let text = run("wired", WIRED, &["heard"], &tests, true);
    assert!(!text.contains("eldur:"), "{text}");
    assert!(!text.contains("Warning:"), "{text}");
}

#[test]
fn a_users_click_opens_the_dialog_of_an_input_without_an_id() {
    if support::no_qt() {
        return;
    }
    let text = run("unnamed", UNNAMED, &["heard"], UNNAMED_TESTS, true);
    assert!(!text.contains("eldur:"), "{text}");
    assert!(!text.contains("Warning:"), "{text}");
}

#[test]
fn a_users_click_opens_the_dialog_on_a_page_without_scripts() {
    if support::no_qt() {
        return;
    }
    let tests = format!("{CHOOSER}{STATIC_PRESSED_TESTS}");
    let text = run("static-pressed", STATIC, &[], &tests, false);
    assert!(!text.contains("Warning:"), "{text}");
}
