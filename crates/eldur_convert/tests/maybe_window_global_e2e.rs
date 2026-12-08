//! A name a script may have set on the window, through a parameter its
//! function may have replaced by an element of `arguments` first, is read
//! bare by a later script. In a browser the bare name is the window's
//! property when it has one and throws ReferenceError when nothing set it;
//! a bare call of one runs with the window as `this`, and a bare assignment
//! sets the window property.
//!
//! The expected values are V8's (Node 26, both scripts run in one `vm`
//! context whose global object is `window`): a bare name nothing declares
//! resolves through the global object (`void arguments[1]` replaces nothing
//! here, as no getter runs).

mod support;

use eldur_convert::{Options, RootKind, convert_str};

/// The page's first script: it sets `Answer` and `Who` on the window through
/// a parameter its function may have replaced, and `Never` not at all.
const SETTER: &str = r##"<script>
(function(w) {
  void arguments[1];
  w.Answer = 42;
  w.Who = function() { return this === window; };
  if (w.nothing) w.Never = 1;
})(window);
</script>"##;

/// Converts a page of [`SETTER`] and `script`, whose `events()` the page
/// returns, and checks in qmltestrunner that it comes to `want`.
fn check(name: &str, script: &str, want: &str) {
    check_page(name, "<p>probe</p>", script, want);
}

/// [`check`] of a page whose body starts with `html`.
fn check_page(name: &str, html: &str, script: &str, want: &str) {
    let page = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"></head><body>\n{html}\n\
         {SETTER}\n<script>\n{script}\nfunction events() {{ return log.join(\",\"); }}\n\
         </script></body></html>"
    );
    let test = format!(
        r##"
import QtQuick
import QtTest

Item {{
    id: host
    width: 400
    height: 300

TestCase {{
    name: "MaybeWindowGlobal"
    when: windowShown

    function test_page() {{
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, {{ width: 400, height: 300 }})
        tryCompare(page, "eventsForTest", "{want}")
    }}
}}
}}
"##
    );
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = convert_str(&page, &options);
    let dir =
        std::env::temp_dir().join(format!("eldur-maybe-window-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    // A test can only reach the page's functions through the page's root.
    let main = dir.join("Main.qml");
    let qml = std::fs::read_to_string(&main).expect("Main.qml");
    let at = qml.rfind('}').expect("root object");
    let events = "    property string eventsForTest: \"\"\n    \
                  Timer { interval: 20; running: true; repeat: true; \
                  onTriggered: parent.eventsForTest = Page.events() }\n";
    std::fs::write(&main, format!("{}{events}{}", &qml[..at], &qml[at..])).expect("write");
    std::fs::write(dir.join("tst_maybe_window.qml"), test).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_maybe_window.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let page_js = std::fs::read_to_string(dir.join("page.js")).unwrap_or_default();
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    assert!(output.status.success(), "{text}\n{page_js}");
    assert!(!text.contains("eldur:"), "{text}");
    assert!(!text.contains("Warning:"), "{text}");
}

#[test]
fn a_name_a_script_may_set_on_the_window_is_read_from_it_when_set() {
    if support::no_qt() {
        return;
    }
    check(
        "read",
        r##"
var log = [];
log.push(Answer);
log.push(typeof Never);
try { log.push(Never); } catch (e) { log.push(e.name); }
log.push(Who())
Who()
Answer = 7;
log.push(window.Answer);
"##,
        // A browser: "42,undefined,ReferenceError,true,7".
        "42,undefined,ReferenceError,true,7",
    );
}

/// An update or a compound assignment reads the name first: unset, it throws
/// ReferenceError before the right-hand side runs and sets no property;
/// set, the window's property is updated.
#[test]
fn an_update_of_a_name_a_script_may_set_on_the_window_reads_it_first() {
    if support::no_qt() {
        return;
    }
    check(
        "update",
        r##"
var log = [];
var ran = 0;
try { Never++; } catch (e) { log.push(e.name); }
log.push("Never" in window);
try { Never += (ran = 1); } catch (e) { log.push(e.name); }
log.push(ran, "Never" in window);
try { Never ||= (ran = 2); } catch (e) { log.push(e.name); }
log.push(ran, "Never" in window);
Answer++;
Answer += 1;
log.push(window.Answer);
delete Answer;
try { Answer++; } catch (e) { log.push(e.name); }
log.push("Answer" in window);
"##,
        // A browser: "ReferenceError,false,ReferenceError,0,false,
        // ReferenceError,0,false,44,ReferenceError,false".
        "ReferenceError,false,ReferenceError,0,false,ReferenceError,0,false,44,\
         ReferenceError,false",
    );
}

/// A logical assignment resolves its name once: a window getter that deletes
/// its own property and returns 0 still has `Probe ||= 7` write the window's
/// property, where resolving it again would find nothing and throw.
#[test]
fn a_logical_assignment_chooses_the_window_once() {
    if support::no_qt() {
        return;
    }
    check(
        "logical-once",
        r##"
var log = [];
Object.defineProperty(window, "Probe", {
    configurable: true,
    get: function() { delete window.Probe; return 0; }
});
try { Probe ||= 7; } catch (e) { log.push(e.name); }
log.push(window.Probe);
Probe &&= 8;
log.push(window.Probe);
"##,
        // A browser: "7,8".
        "7,8",
    );
}

/// A simple assignment in strict code of a name nothing set throws
/// ReferenceError after its right-hand side runs and sets no property; of
/// one a script set, it sets the window's property. In sloppy code it sets
/// the property either way.
#[test]
fn a_strict_write_of_a_name_a_script_may_set_on_the_window_finds_it_first() {
    if support::no_qt() {
        return;
    }
    check(
        "strict",
        r##"
var log = [];
var ran = 0;
(function () {
  "use strict";
  try { Never = (ran = 3); } catch (e) { log.push(e.name); }
  log.push(ran, "Never" in window);
  Answer = 5;
  log.push(window.Answer);
})();
Never = 6;
log.push(window.Never);
"##,
        // A browser: "ReferenceError,3,false,5,6".
        "ReferenceError,3,false,5,6",
    );
}

/// A parameter after a spread argument may be the window, as a spread may
/// fill fewer parameters than its place: a name written through it is the
/// window's property when that is what it was, else nothing sets it.
#[test]
fn a_name_written_through_a_parameter_after_a_spread_is_read_from_the_window() {
    if support::no_qt() {
        return;
    }
    check(
        "spread",
        r##"
var log = [];
(function (_, w) { w.SpreadAnswer = 42; })(...[0], window);
(function (_, w) { w.SpreadMissed = 1; })(...[0, {}], window);
log.push(SpreadAnswer);
try { log.push(SpreadMissed); } catch (e) { log.push(e.name); }
"##,
        // A browser: "42,ReferenceError".
        "42,ReferenceError",
    );
}

/// A function whose direct `eval` replaces its parameter writes a name
/// through it on what it holds then, not the window; one whose `eval` leaves
/// the parameter writes it on the window.
#[test]
fn a_name_written_after_a_direct_eval_is_read_from_the_window_when_set() {
    if support::no_qt() {
        return;
    }
    check(
        "eval",
        r##"
var log = [];
(function (w) { eval("w = {}"); w.EvalMissed = 1; })(window);
(function (w) { eval("0"); w.EvalKept = 2; })(window);
try { log.push(EvalMissed); } catch (e) { log.push(e.name); }
log.push(EvalKept);
"##,
        // A browser: "ReferenceError,2".
        "ReferenceError,2",
    );
}

/// An element's id that a script may also have set on the window names the
/// window property when the script set it, as the window's own properties
/// come before named access, and the element when it did not.
#[test]
fn an_id_a_script_may_set_on_the_window_is_the_element_only_when_unset() {
    if support::no_qt() {
        return;
    }
    let element = "<div id=\"AliasProbe\">probe</div>";
    check_page(
        "alias-set",
        element,
        r##"
var log = [];
(function (w) { void arguments[1]; w.AliasProbe = 42; })(window);
log.push(AliasProbe, typeof AliasProbe);
"##,
        // A browser: "42,number".
        "42,number",
    );
    check_page(
        "alias-unset",
        element,
        r##"
var log = [];
(function (w) { void arguments[1]; if (w.nothing) w.AliasProbe = 42; })(window);
log.push(AliasProbe.id, typeof AliasProbe);
"##,
        // A browser: "AliasProbe,object".
        "AliasProbe,object",
    ); // Inside a function whose parameters hide every name of the window.
    check_page(
        "alias-shadowed",
        element,
        r##"
var log = [];
(function (w) { void arguments[1]; w.AliasProbe = 42; })(window);
function read(window, globalThis, self) { return AliasProbe; }
log.push(read(null, null, null));
"##,
        // A browser: "42".
        "42",
    ); // A parameter named like the runtime hides none of it.
    check_page(
        "alias-runtime-name",
        element,
        r##"
var log = [];
(function (w) { void arguments[1]; w.AliasProbe = 42; })(window);
function read(window, globalThis, self, Eldur) { return AliasProbe; }
log.push(read(null, null, null, null));
"##,
        // A browser: "42".
        "42",
    );
    // Unset, the element, though a parameter hides `document` too.
    check_page(
        "alias-runtime-name-unset",
        element,
        r##"
var log = [];
(function (w) { void arguments[1]; if (false) w.AliasProbe = 42; })(window);
function read(document, window, globalThis, self, Eldur) { return AliasProbe.id; }
log.push(read(null, null, null, null, null));
"##,
        // A browser: "AliasProbe".
        "AliasProbe",
    );
    // A `delete` of it deletes the window's property, and the name is the
    // element again; with nothing set, it deletes nothing.
    check_page(
        "alias-delete",
        element,
        r##"
var log = [];
(function (w) { void arguments[1]; w.AliasProbe = 42; })(window);
log.push(AliasProbe, delete AliasProbe, AliasProbe.id, typeof AliasProbe);
"##,
        // Chromium 159.0.8154.6: "42,true,AliasProbe,object".
        "42,true,AliasProbe,object",
    );
    check_page(
        "alias-delete-unset",
        element,
        r##"
var log = [];
(function (w) { void arguments[1]; if (false) w.AliasProbe = 42; })(window);
log.push(delete AliasProbe, AliasProbe.id, typeof AliasProbe);
"##,
        // Chromium 159.0.8154.6: "true,AliasProbe,object".
        "true,AliasProbe,object",
    );
    check_page(
        "alias-delete-shadowed",
        element,
        r##"
var log = [];
(function (w) { void arguments[1]; w.AliasProbe = 42; })(window);
function d(window, globalThis, self) { return delete (AliasProbe); }
log.push(d(null, null, null), AliasProbe.id);
"##,
        // Chromium 159.0.8154.6: "true,AliasProbe".
        "true,AliasProbe",
    );
}

/// A page's own binding named `Eldur`, which the runtime is called in the
/// lowered script, is the page's: it holds what the page puts in it, and code
/// in its scope still reaches the window and the document.
#[test]
fn a_page_binding_named_like_the_runtime_is_the_page_s() {
    if support::no_qt() {
        return;
    }
    check_page(
        "runtime-name",
        "<div id=\"x\">probe</div>",
        r##"
var log = [];
var Eldur = "mine";
function f(Eldur) {
  window.q = Eldur;
  return [Eldur, document.getElementById("x").textContent, typeof innerWidth].join(" ");
}
log.push(f(7), q, Eldur, typeof Eldur);
"##,
        // A browser: "7 probe number,7,mine,string".
        "7 probe number,7,mine,string",
    );
    // A classic script's top-level `Eldur` is the window's `Eldur` too.
    check(
        "runtime-name-window",
        r##"
var log = [];
var Eldur = 7;
log.push(window.Eldur);
window.Eldur = 9;
log.push(Eldur);
"##,
        // A browser: "7,9".
        "7,9",
    );
    // Written with an escape, the name is the same binding.
    check_page(
        "runtime-name-escaped",
        "<div id=\"x\">probe</div>",
        r##"
var log = [];
function f(\u0045ldur) { window.q = \u{45}ldur; return typeof innerWidth; }
log.push(f(7), q);
"##,
        // Chromium 159.0.8154.6: "number,7".
        "number,7",
    );
    // A module's own top-level `Eldur` does not stand in for the runtime
    // where a parameter hides `document`. The module runs after the classic
    // script that declares `log`.
    check_page(
        "runtime-name-module",
        "<div id=\"x\">probe</div>\n<script type=\"module\">\n\
         const Eldur = null;\n\
         function f(document) { return x.id + \" \" + document; }\n\
         log.push(f(\"local\"), Eldur);\n</script>",
        "var log = [];",
        // Chromium 159.0.8154.6: "x local,".
        "x local,",
    );
}

/// An element's id used as a name, where a binding of the function hides
/// `document`, is still the page's element: named access is on the window,
/// whatever the script calls `document`.
#[test]
fn an_element_name_beside_a_local_document_is_the_page_s_element() {
    if support::no_qt() {
        return;
    }
    check_page(
        "named-local-document",
        "<div id=\"x\">probe</div>",
        r##"
var log = [];
function f(document) { return x.id + " " + typeof document; }
log.push(f(null), x.textContent);
"##,
        // A browser: "x object,probe".
        "x object,probe",
    );
}
