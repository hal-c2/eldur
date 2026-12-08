use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eldur_js::{
    DomQuery, DomResolver, ElementKey, FONTS_JS, JsOutput, QmlTarget, REALM_JS, RUNTIME_JS,
    ScriptInput, ScriptKind, TargetKind, analyze, rewrite,
};

#[derive(Default)]
struct FakeResolver {
    queries: HashMap<DomQuery, Vec<QmlTarget>>,
    elements: HashMap<ElementKey, QmlTarget>,
}

impl FakeResolver {
    fn target(key: u32, qml_id: &str, kind: TargetKind) -> QmlTarget {
        QmlTarget {
            key: ElementKey(key),
            qml_id: qml_id.to_string(),
            kind,
        }
    }

    fn with_id(mut self, html_id: &str, key: u32, qml_id: &str, kind: TargetKind) -> Self {
        let t = Self::target(key, qml_id, kind);
        self.queries
            .insert(DomQuery::ById(html_id.to_string()), vec![t.clone()]);
        self.queries
            .insert(DomQuery::Selector(format!("#{html_id}")), vec![t.clone()]);
        self.elements.insert(ElementKey(key), t);
        self
    }

    fn with_selector(mut self, sel: &str, targets: Vec<QmlTarget>) -> Self {
        if let Some(first) = targets.first().cloned() {
            self.queries
                .insert(DomQuery::Selector(sel.to_string()), vec![first]);
        }
        self.queries
            .insert(DomQuery::SelectorAll(sel.to_string()), targets);
        self
    }

    fn with_element(mut self, key: u32, qml_id: &str, kind: TargetKind) -> Self {
        self.elements
            .insert(ElementKey(key), Self::target(key, qml_id, kind));
        self
    }
}

impl DomResolver for FakeResolver {
    fn resolve(&self, query: &DomQuery) -> Vec<QmlTarget> {
        self.queries.get(query).cloned().unwrap_or_default()
    }

    fn element(&self, key: ElementKey) -> Option<QmlTarget> {
        self.elements.get(&key).cloned()
    }
}

/// Whether a Qt tool is on PATH. A test without it returns early or leaves out
/// its lint, and a skipped test passes; so with `ELDUR_REQUIRE_QT=1` (CI's Qt
/// job, as for `eldur_convert`'s end-to-end tests) a missing tool fails the
/// test instead of letting it pass without running any QML.
fn has_binary(name: &str) -> bool {
    let found = Command::new(name)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok();
    if !found && std::env::var_os("ELDUR_REQUIRE_QT").is_some_and(|v| !v.is_empty() && v != "0") {
        panic!("ELDUR_REQUIRE_QT is set, so this test may not skip: {name} not on PATH");
    }
    found
}

struct TempQmlDir {
    path: PathBuf,
}

impl TempQmlDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir_name = format!("eldur_js_{prefix}_{}_{nanos}_{seq}", std::process::id());
        let path = std::env::temp_dir().join(dir_name);
        fs::create_dir_all(&path).expect("failed to create temp qml test directory");
        Self { path }
    }

    fn write_file(&self, name: &str, contents: &str) -> PathBuf {
        let file_path = self.path.join(name);
        fs::write(&file_path, contents).expect("failed to write test file");
        // page.js reaches the runtime through the realm, which goes with it.
        if name == "eldur_runtime.js" {
            fs::write(self.path.join("eldur_realm.js"), REALM_JS)
                .expect("failed to write test file");
        }
        file_path
    }
}

/// `path` as a `file://` URL whose bytes outside the unreserved set and `/`
/// are percent-encoded, so it can go in a QML or JS string literal and be a
/// valid URL whatever the temporary directory is called (`TMPDIR` may hold a
/// quote, a space, a `#` or a `%`).
fn file_url(path: &std::path::Path) -> String {
    let mut url = String::from("file://");
    for b in path.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            url.push(char::from(b));
        } else {
            url.push_str(&format!("%{b:02X}"));
        }
    }
    url
}

impl Drop for TempQmlDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn run_qml6_offscreen(main_qml: &PathBuf, timeout: Duration) -> String {
    run_qml6_offscreen_importing(main_qml, &[], timeout)
}

/// As [`run_qml6_offscreen`], with `imports` on the QML import path.
fn run_qml6_offscreen_importing(
    main_qml: &PathBuf,
    imports: &[PathBuf],
    timeout: Duration,
) -> String {
    run_qml6_offscreen_env(main_qml, imports, timeout, &[])
}

/// As [`run_qml6_offscreen_importing`], with `envs` set for qml6.
fn run_qml6_offscreen_env(
    main_qml: &PathBuf,
    imports: &[PathBuf],
    timeout: Duration,
    envs: &[(&str, &str)],
) -> String {
    let mut cmd = Command::new("qml6");
    for dir in imports {
        cmd.arg("-I").arg(dir);
    }
    cmd.envs(envs.iter().copied());
    let mut child = cmd
        .arg(main_qml)
        .env("QT_QPA_PLATFORM", "offscreen")
        // A desktop platform theme (gtk3) needs a display and exits without one.
        .env_remove("QT_QPA_PLATFORMTHEME")
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn qml6");

    let start = Instant::now();
    let mut killed = false;
    loop {
        match child.try_wait().expect("failed polling qml6 process") {
            Some(_) => break,
            None => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    killed = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    let output = child
        .wait_with_output()
        .expect("failed reading qml6 output");
    let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
    combined.push_str(&String::from_utf8_lossy(&output.stderr));
    if killed {
        combined.push_str(&format!("\n[qml6 killed after {timeout:?}]\n"));
    }
    combined
}

/// Every page quits once it has said what it checks, so the deadline only
/// catches one that hangs. A loaded machine can take seconds just to start
/// qml6, and a page killed then has said nothing.
const QML6_DEADLINE: Duration = Duration::from_secs(60);

/// These pages exercise the resolved lowering and its operand order. They also
/// write through open receivers, so the analysis alone would send their lookups
/// to the runtime, and their items carry no converter tags to be found by. The
/// live path has its own end-to-end test (`eldur_convert`'s `live_lookups_e2e`).
fn analyze_resolved(scripts: &[ScriptInput]) -> eldur_js::Analysis {
    let mut analysis = analyze(scripts);
    analysis.live_queries.clear();
    analysis
}

#[test]
fn qmllint_accepts_runtime_and_rewritten_page_js_without_warnings() {
    if !has_binary("qmllint") {
        eprintln!("skipping qmllint test: qmllint not on PATH");
        return;
    }

    let dir = TempQmlDir::new("qmllint");
    let resolver = FakeResolver::default()
        .with_id("label", 1, "statusLabel", TargetKind::Text)
        .with_id("btn", 2, "actionBtn", TargetKind::Button);

    let script = ScriptInput {
        source: r#"
const greeting = "Ready";
let clicks = 0;
const btn = document.getElementById("btn");
btn.addEventListener("click", () => {
    clicks += 1;
    document.getElementById("label").textContent = greeting + ":" + clicks;
});
document.getElementById("label").textContent = greeting;
"#
        .to_string(),
        name: "app.js".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
    };

    let scripts = [script];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);

    dir.write_file("eldur_fonts.js", FONTS_JS);

    let runtime_path = dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let page_path = dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import QtQuick.Controls.Basic
import "page.js" as Page

Item {
    id: root
    width: 400
    height: 300

    Text {
        id: statusLabel
        text: ""
    }

    Button {
        id: actionBtn
        text: "Go"
        onClicked: Page.__eldur_on_click_actionBtn(Page.Eldur.event("click", actionBtn, null))
    }

    Component.onCompleted: {
        Page.__eldur_init(root)
    }
}
"#,
    );

    for path in [&runtime_path, &page_path, &main_qml] {
        let output = Command::new("qmllint")
            .arg(path)
            .output()
            .expect("failed to run qmllint");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success() && stdout.trim().is_empty() && stderr.trim().is_empty(),
            "qmllint failed or warned on {}:\nstatus: {}\nstdout: {}\nstderr: {}",
            path.display(),
            output.status,
            stdout,
            stderr
        );
    }
}

#[test]
fn qml6_executes_rewritten_dom_events_timers_storage_and_lowered_syntax() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 runtime test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("e2e");
    let resolver = FakeResolver::default()
        .with_id("title", 1, "titleText", TargetKind::Text)
        .with_id("card", 2, "cardBox", TargetKind::Box)
        .with_id("input", 3, "nameField", TargetKind::TextField)
        .with_id("btn", 4, "goBtn", TargetKind::Button)
        .with_element(5, "inlineBtn", TargetKind::Button)
        .with_selector(
            ".tag",
            vec![
                FakeResolver::target(6, "tag0", TargetKind::Text),
                FakeResolver::target(7, "tag1", TargetKind::Text),
            ],
        );

    let s1 = ScriptInput {
        source: r#"
const PREFIX = "Eldur";
let count = 0;
const btn = document.getElementById("btn");
const card = document.getElementById("card");

btn.addEventListener("click", (ev) => {
    count += 1;
    const inputVal = document.getElementById("input").value;
    document.getElementById("title").textContent = PREFIX + ":" + inputVal + ":" + count + ":" + ev.type;
    card.textContent = "box:" + count;
    card.classList.add("active");
    card.dataset.clicks = String(count);
    card.style.display = "none";
});

document.addEventListener("DOMContentLoaded", () => {
    document.getElementById("input").value = "Alice";
    const tags = document.querySelectorAll(".tag");
    tags[0].textContent = "T0";
    tags[1].textContent = "T1";
});
"#
        .to_string(),
        name: "s1.js".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
    };

    let s2 = ScriptInput {
        source: r#"
async function verifyAsyncAndPolyfills() {
    const base = { a: 1, b: 2, c: 3 };
    const merged = { ...base, d: [1, [2, 3]].flat().at(-1) };
    const { a, ...rest } = merged;
    let label = null;
    label ??= "defaulted";

    localStorage.setItem("eldur_test_key", "stored_val");
    const roundTrip = localStorage.getItem("eldur_test_key");
    sessionStorage.setItem("sess_k", "sess_v");
    const sessVal = sessionStorage.getItem("sess_k");

    const dynNode = document.getElementById("dyn-item");
    dynNode.textContent = "dynamic-ok";

    const awaited = await Promise.resolve("async-ok").finally(() => {});
    const rep = "a-b-c".replaceAll("-", "_");
    return [a, rest.b, rest.c, rest.d, label, roundTrip, sessVal, dynNode.textContent, awaited, rep].join("|");
}

window.addEventListener("load", () => {
    verifyAsyncAndPolyfills().then((summary) => {
        setTimeout(() => {
            console.log("ELDUR_OK_DOM",
                document.getElementById("title").textContent,
                card.textContent,
                card.classList.contains("active"),
                card.dataset.clicks,
                card.style.display,
                document.getElementById("inline-target").textContent
            );
            console.log("ELDUR_OK_ASYNC", summary);
            Qt.quit();
        }, 10);
    });
});
"#
        .to_string(),
        name: "s2.js".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
    };

    let handler_attr = ScriptInput {
        source: r#"this.textContent = "inline:" + event.key + ":" + event.code; return false;"#
            .to_string(),
        name: "onkeydown of inlineBtn".to_string(),
        kind: ScriptKind::HandlerAttribute {
            element: ElementKey(5),
            event: "onkeydown".to_string(),
        },
        line_offset: 1,
        imports: Vec::new(),
    };

    let inputs = vec![s1, s2, handler_attr];
    let analysis = analyze_resolved(&inputs);
    let out = rewrite(&inputs, &analysis, &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(out.init_function.as_deref(), Some("__eldur_init"));

    dir.write_file("eldur_fonts.js", FONTS_JS);

    dir.write_file("eldur_runtime.js", RUNTIME_JS);
    dir.write_file("page.js", &out.page_js);

    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import QtQuick.Controls.Basic
import "page.js" as Page
import "eldur_runtime.js" as Eldur

Item {
    id: root
    width: 640
    height: 480

    Text { id: titleText; text: "init" }

    Rectangle {
        id: cardBox
        property bool cls_active: false
        Text { id: cardBoxText; text: "" }
    }

    TextField { id: nameField; text: "" }
    Button { id: goBtn; text: "Go" }
    Button {
        id: inlineBtn
        objectName: "inline-target"
        text: "Inline"
    }
    Text { id: tag0; text: "" }
    Text { id: tag1; text: "" }
    Text {
        id: dynText
        objectName: "dyn-item"
        text: "before"
    }

    Component.onCompleted: {
        Page.__eldur_init(root);
        Page.__eldur_on_click_goBtn(Eldur.event("click", goBtn, { x: 5, y: 6, button: Qt.LeftButton }));
        var keyEv = Eldur.event("keydown", inlineBtn, { key: 0x41, text: "a", modifiers: 0, accepted: false });
        Page.__eldur_on_keydown_inlineBtn(keyEv);
        if (keyEv.defaultPrevented && cardBox.cls_active && tag0.text === "T0" && tag1.text === "T1") {
            console.log("ELDUR_OK_SYNC", inlineBtn.text);
        }
    }
}
"#,
    );

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains("ELDUR_OK_SYNC inline:a:KeyA"),
        "missing ELDUR_OK_SYNC in qml6 output:\n{output}"
    );
    assert!(
        output.contains("ELDUR_OK_DOM Eldur:Alice:1:click box:1 true 1 none inline:a:KeyA"),
        "missing ELDUR_OK_DOM in qml6 output:\n{output}"
    );
    assert!(
        output.contains(
            "ELDUR_OK_ASYNC 1|2|3|3|defaulted|stored_val|sess_v|dynamic-ok|async-ok|a_b_c"
        ),
        "missing ELDUR_OK_ASYNC in qml6 output:\n{output}"
    );
}

#[test]
fn qml6_executes_controls_modules_classes_raf_and_dynamic_listen() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 controls/modules test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("controls_mod");
    let resolver = FakeResolver::default()
        .with_id("roleCombo", 1, "roleCombo", TargetKind::ComboBox)
        .with_id("agreeCheck", 2, "agreeCheck", TargetKind::CheckBox)
        .with_id("volSlider", 3, "volSlider", TargetKind::Range)
        .with_id("panelBox", 4, "panelBox", TargetKind::Box)
        .with_id("outLabel", 5, "outLabel", TargetKind::Text);

    let util_mod = ScriptInput {
        name: "src/util.js".to_string(),
        kind: ScriptKind::Module,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
export class Tracker {
    base = 10;
    static prefix = "TRK";

    constructor(step) {
        this.base += step;
    }

    async compute(mult) {
        const v = await Promise.resolve(mult * 3);
        return this.base + v;
    }
}

export default function fmt(tag, val) {
    return tag + "=" + val;
}
"#
        .to_string(),
    };

    let main_mod = ScriptInput {
        name: "src/main.js".to_string(),
        kind: ScriptKind::Module,
        line_offset: 1,
        imports: Vec::new(),
        source: r##"
import fmt, { Tracker as Trk } from "./util.js";

const combo = document.getElementById("roleCombo");
const check = document.getElementById("agreeCheck");
const slider = document.getElementById("volSlider");
const panel = document.getElementById("panelBox");
const out = document.getElementById("outLabel");

combo.value = "Admin";
check.checked = true;
slider.value = 75;
panel.style.color = "#224466";
document.title = "ControlsMod";

async function finishChecks() {
    let dynClicks = 0;
    const dynBtn = document.getElementById("dynBtn");
    dynBtn.addEventListener("click", () => {
        dynClicks += 1;
    });
    dynBtn._item.clicked();

    const trk = new Trk(5);
    const total = await trk.compute(4);
    const settled = await Promise.allSettled([Promise.resolve(1), Promise.reject("x")]);
    const winner = await Promise.any([Promise.reject("a"), Promise.resolve("win")]);
    const fromEnt = Object.fromEntries([["ok", 9]]).ok;

    const summary = [
        fmt(Trk.prefix, total),
        combo.value,
        check.checked,
        slider.value,
        panel.style.color,
        dynClicks,
        settled.length,
        winner,
        fromEnt,
        document.title,
        window.innerWidth
    ].join("|");
    out.textContent = summary;

    requestAnimationFrame((ts) => {
        console.log("ELDUR_OK_MOD_CONTROLS", summary, typeof ts === "number");
        Qt.quit();
    });
}

finishChecks();
"##
        .to_string(),
    };

    let scripts = [main_mod, util_mod];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);

    dir.write_file("eldur_fonts.js", FONTS_JS);

    let runtime_path = dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let page_path = dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import QtQuick.Controls.Basic
import "page.js" as Page

Item {
    id: root
    width: 500
    height: 360
    property string title: ""

    ComboBox { id: roleCombo; model: ["Viewer", "Editor", "Admin"] }
    CheckBox { id: agreeCheck; checked: false }
    Slider { id: volSlider; from: 0; to: 100; value: 10 }
    Rectangle {
        id: panelBox
        Text { id: panelBoxText; text: "hello" }
    }
    Text { id: outLabel; text: "" }
    Button { id: dynBtnItem; objectName: "dynBtn"; text: "Dyn" }

    Component.onCompleted: Page.__eldur_init(root)
}
"#,
    );

    if has_binary("qmllint") {
        for path in [&runtime_path, &page_path, &main_qml] {
            let lint = Command::new("qmllint")
                .arg(path)
                .output()
                .expect("failed to run qmllint");
            assert!(
                lint.status.success(),
                "qmllint failed on {}: {}{}",
                path.display(),
                String::from_utf8_lossy(&lint.stdout),
                String::from_utf8_lossy(&lint.stderr)
            );
        }
    }

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains(
            "ELDUR_OK_MOD_CONTROLS TRK=27|Admin|true|75|#224466|1|2|win|9|ControlsMod|500 true"
        ),
        "unexpected qml6 controls/modules output:\n{output}\npage.js:\n{}",
        out.page_js
    );
}

#[test]
fn qml6_unifies_resolved_target_add_remove_dispatch_and_dedup_listeners() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 resolved listener unification test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("unified_listen");
    let resolver = FakeResolver::default().with_id("box", 1, "boxItem", TargetKind::Box);

    let script = ScriptInput {
        name: "listeners.js".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
let hits = 0;
let log = [];

function onHit(ev) {
    hits += 1;
    log.push(ev.type + ":" + hits);
}

function onOnce(ev) {
    log.push("once:" + ev.type);
}

const topBox = document.getElementById("box");
topBox.addEventListener("click", onHit);
topBox.addEventListener("click", onOnce, { once: true });

function registerDuplicate() {
    const box = document.getElementById("box");
    box.addEventListener("click", onHit);
    box.addEventListener("click", onHit);
}

function dispatchClick() {
    const box = document.getElementById("box");
    box.dispatchEvent(new CustomEvent("click"));
}

function unregisterAndDispatch() {
    const box = document.getElementById("box");
    box.removeEventListener("click", onHit);
    box.dispatchEvent(new CustomEvent("click"));
    return hits + "|" + log.join(",");
}
"#
        .to_string(),
    };

    let scripts = [script];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(out.bindings.len(), 1);
    assert_eq!(out.bindings[0].function, "__eldur_on_click_boxItem_0");
    assert_eq!(out.init_function.as_deref(), Some("__eldur_init"));

    dir.write_file("eldur_fonts.js", FONTS_JS);

    dir.write_file("eldur_runtime.js", RUNTIME_JS);
    dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "page.js" as Page
import "eldur_runtime.js" as Eldur

Item {
    id: root
    width: 200
    height: 200

    Rectangle {
        id: boxItem
        Text { id: boxItemText; text: "" }
    }

    Component.onCompleted: {
        Page.__eldur_init(root);
        Page.registerDuplicate();
        Page.dispatchClick();
        Page.__eldur_on_click_boxItem_0(Eldur.event("click", boxItem, null));
        var summary = Page.unregisterAndDispatch();
        Page.__eldur_on_click_boxItem_0(Eldur.event("click", boxItem, null));
        var finalSummary = Page.unregisterAndDispatch();
        console.log("ELDUR_OK_UNIFIED_LISTEN", summary, finalSummary);
        Qt.quit();
    }
}
"#,
    );

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains(
            "ELDUR_OK_UNIFIED_LISTEN 2|click:1,once:click,click:2 2|click:1,once:click,click:2"
        ),
        "unexpected qml6 unified listener output:\n{output}\npage.js:\n{}",
        out.page_js
    );
}

#[test]
fn qml6_retains_uninitialized_top_level_let_with_script_order_reset() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 top-level let test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("top_let");
    let resolver = FakeResolver::default();

    let script = ScriptInput {
        name: "state.js".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
setState("before_decl");
console.log("boot");
let state;
function setState(v) { state = v; }
function getState() { return state; }
"#
        .to_string(),
    };

    let scripts = [script];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(out.init_function.as_deref(), Some("__eldur_init"));

    dir.write_file("eldur_fonts.js", FONTS_JS);

    dir.write_file("eldur_runtime.js", RUNTIME_JS);
    dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "page.js" as Page

Item {
    id: root
    width: 100
    height: 100

    Component.onCompleted: {
        Page.__eldur_init(root);
        var afterInit = String(Page.getState());
        Page.setState("ready");
        var afterSet = String(Page.getState());
        Page.__eldur_init(root);
        var afterReinit = String(Page.getState());
        console.log("ELDUR_OK_TOP_LET", afterInit + "|" + afterSet + "|" + afterReinit);
        Qt.quit();
    }
}
"#,
    );

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains("ELDUR_OK_TOP_LET undefined|ready|undefined"),
        "unexpected qml6 top-level let output:\n{output}\npage.js:\n{}",
        out.page_js
    );
}

#[test]
fn qml6_executes_compound_and_logical_dom_assignments_with_short_circuiting() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 compound/logical assignment test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("compound_logical");
    let resolver = FakeResolver::default()
        .with_id("saveBtn", 1, "saveBtn", TargetKind::Button)
        .with_id("roleCombo", 2, "roleCombo", TargetKind::ComboBox)
        .with_id("cardBox", 3, "cardBox", TargetKind::Box)
        .with_id("htmlLabel", 4, "htmlLabel", TargetKind::Text)
        .with_id("nameInput", 5, "nameInput", TargetKind::TextField);

    let script = ScriptInput {
        name: "compound_logical.js".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
        source: r##"
let rhsCalls = 0;
function rhs(val) {
    rhsCalls += 1;
    return val;
}

const save = document.getElementById("saveBtn");
const role = document.getElementById("roleCombo");
const card = document.getElementById("cardBox");
const htmlEl = document.getElementById("htmlLabel");
const nameEl = document.getElementById("nameInput");
document.title = "Doc";

function runChecks() {
    // 1. document.title += and logical operators with short-circuiting
    document.title += rhs(":v1"); // evaluates rhs (1) -> "Doc:v1"
    document.title ||= rhs("unused-title"); // short-circuits!
    document.title ??= rhs("unused-nullish"); // short-circuits!

    // 2. disabled ||= true and hidden &&= false with inversion + short-circuiting
    // Initially saveBtn.enabled = true (disabled = false), saveBtn.visible = false (hidden = true)
    save.disabled ||= rhs(true); // evaluates rhs (2) -> enabled becomes false
    save.disabled ||= rhs(false); // short-circuits! (disabled is already true)
    save.hidden &&= rhs(false); // evaluates rhs (3) -> visible becomes true
    save.hidden &&= rhs(true); // short-circuits! (hidden is now false)

    // 3. ComboBox value ||= text only assigns currentIndex/find when falsy
    // Initially roleCombo index 0 is "" (falsy)
    role.value &&= rhs("Admin"); // short-circuits! (currentText is "")
    role.value ||= rhs("Editor"); // evaluates rhs (4) -> selects "Editor" (index 2)
    role.value ||= rhs("Admin"); // short-circuits! (currentText is "Editor")
    role.value ??= rhs("Viewer"); // short-circuits!

    // 4. className += appends rather than replacing, logical ops short-circuit
    card.className = "card";
    card.className += rhs(" primary"); // evaluates rhs (5) -> "card primary"
    card.className ||= rhs("fallback"); // short-circuits!

    // 5. resolved innerHTML += and ||= &&= ??=
    htmlEl.innerHTML = "<b>Hi</b>";
    htmlEl.innerHTML += rhs("<i>!</i>"); // evaluates rhs (6) -> "<b>Hi</b><i>!</i>"
    htmlEl.innerHTML ||= rhs("<b>skip</b>"); // short-circuits!
    htmlEl.innerHTML ??= rhs("<b>skip2</b>"); // short-circuits!
    htmlEl.innerHTML &&= rhs("<u>OK</u>"); // evaluates rhs (7) -> "<u>OK</u>"

    // 6. mapped text/value/style and ordinary JS object logical assignments
    nameEl.value ||= rhs("Alice"); // evaluates rhs (8)
    nameEl.value ||= rhs("Bob"); // short-circuits!
    nameEl.value += rhs("!"); // evaluates rhs (9) -> "Alice!"
    card.style.color ||= rhs("#123456"); // evaluates rhs (10)
    card.style.color ||= rhs("#654321"); // short-circuits!

    const obj = { count: 2, tag: "" };
    obj.count += 3;
    obj.tag ||= rhs("tagged"); // evaluates rhs (11)
    obj.tag ||= rhs("ignored"); // short-circuits!

    return [
        document.title,
        save.disabled,
        saveBtn.enabled,
        save.hidden,
        saveBtn.visible,
        role.value,
        roleCombo.currentIndex,
        card.className,
        cardBox.cls_card,
        cardBox.cls_primary,
        htmlEl.innerHTML,
        nameEl.value,
        card.style.color,
        obj.count,
        obj.tag,
        rhsCalls
    ].join("|");
}
"##
        .to_string(),
    };

    let scripts = [script];
    let analysis = analyze_resolved(&scripts);
    let out = rewrite(&scripts, &analysis, &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);

    dir.write_file("eldur_fonts.js", FONTS_JS);

    let runtime_path = dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let page_path = dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import QtQuick.Controls.Basic
import "page.js" as Page

Item {
    id: root
    width: 400
    height: 300
    property string title: ""

    Button { id: saveBtn; enabled: true; visible: false }
    ComboBox { id: roleCombo; model: ["", "Viewer", "Editor", "Admin"]; currentIndex: 0 }
    Rectangle {
        id: cardBox
        property bool cls_card: false
        property bool cls_primary: false
        Text { id: cardBoxText; text: "" }
    }
    Text { id: htmlLabel; text: "" }
    TextField { id: nameInput; text: "" }

    Component.onCompleted: {
        Page.__eldur_init(root);
        var res = Page.runChecks();
        console.log("ELDUR_OK_COMPOUND_LOGICAL", res);
        Qt.quit();
    }
}
"#,
    );

    if has_binary("qmllint") {
        for path in [&runtime_path, &page_path, &main_qml] {
            let lint = Command::new("qmllint")
                .arg(path)
                .output()
                .expect("failed to run qmllint");
            assert!(
                lint.status.success(),
                "qmllint failed on {}: {}{}",
                path.display(),
                String::from_utf8_lossy(&lint.stdout),
                String::from_utf8_lossy(&lint.stderr)
            );
        }
    }

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains(
            "ELDUR_OK_COMPOUND_LOGICAL Doc:v1|true|false|false|true|Editor|2|card primary|true|true|<u>OK</u>|Alice!|#123456|5|tagged|11"
        ),
        "unexpected qml6 compound/logical output:\n{output}\npage.js:\n{}",
        out.page_js
    );
}

#[test]
fn qml6_assignment_expressions_return_dom_values_and_evaluate_operands_once() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 assignment-expression return value test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("assign_expr_values");
    let resolver = FakeResolver::default()
        .with_id("saveBtn", 1, "saveBtn", TargetKind::Button)
        .with_id("roleCombo", 2, "roleCombo", TargetKind::ComboBox)
        .with_id("cardBox", 3, "cardBox", TargetKind::Box)
        .with_id("htmlLabel", 4, "htmlLabel", TargetKind::Text)
        .with_id("nameInput", 5, "nameInput", TargetKind::TextField);

    let script = ScriptInput {
        name: "assign_expr_values.js".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
        source: r##"
let rhsCalls = 0;
let order = [];

function rhs(val) {
    rhsCalls += 1;
    return val;
}

function pickNode(tag, node) {
    order.push("recv:" + tag);
    return node;
}

function taggedRhs(tag, val) {
    order.push("rhs:" + tag);
    rhsCalls += 1;
    return val;
}

const save = document.getElementById("saveBtn");
const role = document.getElementById("roleCombo");
const card = document.getElementById("cardBox");
const htmlEl = document.getElementById("htmlLabel");
const nameEl = document.getElementById("nameInput");
document.title = "";

function runExprChecks() {
    // 1. document.title assignment expressions (logical, compound, simple)
    const t1 = (document.title ||= rhs("default")); // call 1 -> "default"
    const t2 = (document.title ||= rhs("ignored")); // short-circuit -> "default"
    const t3 = (document.title += rhs(":v2")); // call 2 -> "default:v2"
    const t4 = (document.title = rhs("Fresh")); // call 3 -> "Fresh"

    // 2. hidden and disabled assignment expressions return DOM bool, not inverted QML bool
    // Initially saveBtn.enabled = true (disabled = false), saveBtn.visible = false (hidden = true)
    const h1 = (save.hidden &&= rhs(false)); // call 4 -> false
    const h2 = (save.hidden &&= rhs(true)); // short-circuit -> false
    const d1 = (save.disabled = rhs(true)); // call 5 -> true
    const d2 = (save.disabled ||= rhs(false)); // short-circuit -> true
    const d3 = (save.disabled &&= rhs(false)); // call 6 -> false
    const d4 = (save.disabled |= rhs(true)); // call 7 -> true

    // 3. ComboBox value assignment expressions return DOM text, not currentIndex
    const r1 = (role.value ||= rhs("Editor")); // call 8 -> "Editor"
    const r2 = (role.value ||= rhs("Admin")); // short-circuit -> "Editor"
    const r3 = (role.value = rhs("Admin")); // call 9 -> "Admin"
    const r4 = (role.value = ""); // reset to "" -> ""
    const r5 = (role.value += rhs("Viewer")); // call 10 -> "Viewer"

    // 4. className, innerHTML, style.<prop>, style.display, textContent/value
    const c1 = (card.className = rhs("card")); // call 11 -> "card"
    const c2 = (card.className += rhs(" active")); // call 12 -> "card active"
    const c3 = (card.className ||= rhs("skip")); // short-circuit -> "card active"

    const m1 = (htmlEl.innerHTML = rhs("<b>A</b>")); // call 13 -> "<b>A</b>"
    const m2 = (htmlEl.innerHTML += rhs("<i>B</i>")); // call 14 -> "<b>A</b><i>B</i>"
    const m3 = (htmlEl.innerHTML ||= rhs("skip")); // short-circuit -> "<b>A</b><i>B</i>"

    const s1 = (card.style.color = rhs("#111")); // call 15 -> "#111"
    const s2 = (card.style.color += rhs("222")); // call 16 -> "#111222"
    const s3 = (card.style.color ||= rhs("#999")); // short-circuit -> "#111222"

    const disp1 = (card.style.display = rhs("none")); // call 17 -> "none"
    const disp2 = (card.style.display ||= rhs("flex")); // short-circuit ("none" is truthy) -> "none"
    const disp3 = (card.style.display &&= rhs("flex")); // call 18 -> "flex"

    const v1 = (nameEl.value ||= rhs("Ada")); // call 19 -> "Ada"
    const v2 = (nameEl.value ||= rhs("Skip")); // short-circuit -> "Ada"
    const v3 = (nameEl.value += rhs("!")); // call 20 -> "Ada!"

    // 5. Dynamic receiver with side effects + normal JS evaluation order (receiver before RHS, once each)
    const dynNode = document.getElementById("dynLabel");
    const dyn1 = (pickNode("1", dynNode).textContent = taggedRhs("1", "Alpha")); // call 21 -> "Alpha"
    const dyn2 = (pickNode("2", dynNode).textContent += taggedRhs("2", "+Beta")); // call 22 -> "Alpha+Beta"
    const dyn3 = (pickNode("3", dynNode).textContent ||= taggedRhs("3", "Skip")); // short-circuit -> "Alpha+Beta"
    const dyn4 = (pickNode("4", dynNode).innerHTML = taggedRhs("4", "<em>Z</em>")); // call 23 -> "<em>Z</em>"
    const dyn5 = (pickNode("5", dynNode).innerHTML += taggedRhs("5", "!")); // call 24 -> "<em>Z</em>!"

    return [
        t1, t2, t3, t4,
        h1, h2, d1, d2, d3, d4,
        r1, r2, r3, r4, r5, roleCombo.currentIndex,
        c1, c2, c3,
        m1, m2, m3,
        s1, s2, s3,
        disp1, disp2, disp3, cardBox.visible,
        v1, v2, v3,
        dyn1, dyn2, dyn3, dyn4, dyn5,
        order.join(","),
        rhsCalls
    ].join("|");
}
"##
        .to_string(),
    };

    let scripts = [script];
    let analysis = analyze_resolved(&scripts);
    let out = rewrite(&scripts, &analysis, &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);

    dir.write_file("eldur_fonts.js", FONTS_JS);

    let runtime_path = dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let page_path = dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import QtQuick.Controls.Basic
import "page.js" as Page

Item {
    id: root
    width: 400
    height: 300
    property string title: ""

    Button { id: saveBtn; enabled: true; visible: false }
    ComboBox { id: roleCombo; model: ["", "Viewer", "Editor", "Admin"]; currentIndex: 0 }
    Rectangle {
        id: cardBox
        property bool cls_card: false
        property bool cls_active: false
        Text { id: cardBoxText; text: "" }
    }
    Text { id: htmlLabel; text: "" }
    TextField { id: nameInput; text: "" }
    Text { id: dynLabelItem; objectName: "dynLabel"; text: "" }

    Component.onCompleted: {
        Page.__eldur_init(root);
        var res = Page.runExprChecks();
        console.log("ELDUR_OK_ASSIGN_EXPR", res);
        Qt.quit();
    }
}
"#,
    );

    if has_binary("qmllint") {
        for path in [&runtime_path, &page_path, &main_qml] {
            let lint = Command::new("qmllint")
                .arg(path)
                .output()
                .expect("failed to run qmllint");
            assert!(
                lint.status.success(),
                "qmllint failed on {}: {}{}",
                path.display(),
                String::from_utf8_lossy(&lint.stdout),
                String::from_utf8_lossy(&lint.stderr)
            );
        }
    }

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains(
            "ELDUR_OK_ASSIGN_EXPR default|default|default:v2|Fresh|false|false|true|true|false|true|Editor|Editor|Admin||Viewer|1|card|card active|card active|<b>A</b>|<b>A</b><i>B</i>|<b>A</b><i>B</i>|#111|#111222|#111222|none|none|flex|true|Ada|Ada|Ada!|Alpha|Alpha+Beta|Alpha+Beta|<em>Z</em>|<em>Z</em>!|recv:1,rhs:1,recv:2,rhs:2,recv:3,recv:4,rhs:4,recv:5,rhs:5|24"
        ),
        "unexpected qml6 assignment-expression output:\n{output}\npage.js:\n{}",
        out.page_js
    );
}

#[test]
fn qml6_executes_classic_block_nested_var_hoisting() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 classic block-nested var hoisting test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("classic_block_var_hoist");
    let resolver = FakeResolver::default().with_id("out", 1, "outText", TargetKind::Text);

    let s1 = ScriptInput {
        name: "s1.js".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
if (false) {
    var falseVar = "skipped";
}
var beforeTrue = (msg === undefined) && (falseVar === undefined);
if (true) {
    var msg = "ready", uninit;
}
for (var i = 0; i < 3; i++) {}
for (var item of ["x", "y"]) {}

function readFromTopFn() {
    return [beforeTrue, falseVar === undefined, msg, i, item, uninit === undefined].join(":");
}

function checkFunctionLocal() {
    if (true) {
        var innerOnly = "local";
    }
    for (var k = 0; k < 2; k++) {}
    return innerOnly + ":" + k;
}
"#
        .to_string(),
    };
    let s2 = ScriptInput {
        name: "s2.js".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
var out = document.getElementById("out");
var summary = [
    readFromTopFn(),
    msg,
    i,
    item,
    checkFunctionLocal(),
    typeof innerOnly
].join("|");
out.textContent = summary;
"#
        .to_string(),
    };

    let scripts = [s1, s2];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(out.init_function.as_deref(), Some("__eldur_init"));

    dir.write_file("eldur_fonts.js", FONTS_JS);

    let runtime_path = dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let page_path = dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "page.js" as Page

Item {
    id: root
    width: 200
    height: 100

    Text { id: outText; text: "" }

    Component.onCompleted: {
        Page.__eldur_init(root);
        console.log("ELDUR_OK_BLOCK_VAR", outText.text, Page.readFromTopFn());
        Qt.quit();
    }
}
"#,
    );

    if has_binary("qmllint") {
        for path in [&runtime_path, &page_path, &main_qml] {
            let lint = Command::new("qmllint")
                .arg(path)
                .output()
                .expect("failed to run qmllint");
            assert!(
                lint.status.success(),
                "qmllint failed on {}: {}{}",
                path.display(),
                String::from_utf8_lossy(&lint.stdout),
                String::from_utf8_lossy(&lint.stderr)
            );
        }
    }

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains(
            "ELDUR_OK_BLOCK_VAR true:true:ready:3:y:true|ready|3|y|local:2|undefined true:true:ready:3:y:true"
        ),
        "unexpected qml6 classic block-nested var output:\n{output}\npage.js:\n{}",
        out.page_js
    );
}

#[test]
fn qml6_executes_colliding_modules_classic_globals_shared_imports_and_shadowing() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 colliding modules test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("colliding_modules");
    let resolver = FakeResolver::default().with_id("out", 1, "outText", TargetKind::Text);

    let shared_mod = ScriptInput {
        name: "src/shared.js".to_string(),
        kind: ScriptKind::Module,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
const step = 2;
export let ticks = 0;
export const order = [];
export function bump(tag) {
    ticks += step;
    order.push(tag + "@" + ticks);
    return ticks;
}
bump("S");
"#
        .to_string(),
    };

    let mod_a = ScriptInput {
        name: "src/mod_a.js".to_string(),
        kind: ScriptKind::Module,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
import { bump, ticks as seenTicks } from "./shared.js";
const factor = 2;
let offset = 10;
function helper(v) {
    return v * factor + offset;
}
class Box {
    static tag = "A";
    constructor(v) {
        this.v = helper(v);
    }
    read() {
        return Box.tag + ":" + this.v;
    }
}
export const token = factor + offset;
export function calc(x) {
    offset += 1;
    return new Box(x).read() + ":" + seenTicks;
}
export function shadowA(factor, offset) {
    const helper = (n) => n + factor + offset;
    return helper(3) + ":" + token;
}
bump("A");
"#
        .to_string(),
    };

    let mod_b = ScriptInput {
        name: "src/mod_b.js".to_string(),
        kind: ScriptKind::Module,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
import { bump, ticks as seenTicks } from "./shared.js";
const factor = 3;
let offset = 100;
function helper(v) {
    return v * factor + offset;
}
class Box {
    static tag = "B";
    constructor(v) {
        this.v = helper(v);
    }
    read() {
        return Box.tag + ":" + this.v;
    }
}
export const token = factor + offset;
export function calc(x) {
    offset += 5;
    return new Box(x).read() + ":" + seenTicks;
}
bump("B");
"#
        .to_string(),
    };

    let classic_script = ScriptInput {
        name: "src/classic.js".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
const factor = 1000;
let offset = 500;
var sharedName = "classic";
function helper(v) {
    return v + factor + offset;
}
class Box {
    constructor(v) {
        this.v = helper(v);
    }
    read() {
        return sharedName + ":" + this.v;
    }
}
function readClassic(v) {
    return new Box(v).read();
}
"#
        .to_string(),
    };

    let main_mod = ScriptInput {
        name: "src/main.js".to_string(),
        kind: ScriptKind::Module,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
import { calc as calcA, token as tokenA, shadowA } from "./mod_a.js";
import { calc as calcB, token as tokenB } from "./mod_b.js";
import { bump, order, ticks as seenTicks } from "./shared.js";

const factor = 7;
bump("M");
const summary = [
    calcA(4),
    calcB(4),
    shadowA(5, 6),
    readClassic(1),
    tokenA + "+" + tokenB + "+" + factor + "+" + seenTicks,
    order.join(",")
].join("|");
document.getElementById("out").textContent = summary;
"#
        .to_string(),
    };

    let scripts = [main_mod, mod_a, mod_b, shared_mod, classic_script];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);

    dir.write_file("eldur_fonts.js", FONTS_JS);

    let runtime_path = dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let page_path = dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "page.js" as Page

Item {
    id: root
    width: 200
    height: 100

    Text { id: outText; text: "" }

    Component.onCompleted: {
        Page.__eldur_init(root);
        console.log("ELDUR_OK_COLLIDING_MODULES", outText.text, Page.readClassic(2));
        Qt.quit();
    }
}
"#,
    );

    if has_binary("qmllint") {
        for path in [&runtime_path, &page_path, &main_qml] {
            let lint = Command::new("qmllint")
                .arg(path)
                .output()
                .expect("failed to run qmllint");
            assert!(
                lint.status.success(),
                "qmllint failed on {}: {}{}\npage.js:\n{}",
                path.display(),
                String::from_utf8_lossy(&lint.stdout),
                String::from_utf8_lossy(&lint.stderr),
                out.page_js
            );
        }
    }

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains(
            "ELDUR_OK_COLLIDING_MODULES A:19:8|B:117:8|14:12|classic:1501|12+103+7+8|S@2,A@4,B@6,M@8 classic:1502"
        ),
        "unexpected qml6 colliding modules output:\n{output}\npage.js:\n{}",
        out.page_js
    );
}

#[test]
fn qml6_executes_top_level_destructured_var_across_scripts_in_statement_order() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 test: qml6 not found on PATH");
        return;
    }

    let dir = TempQmlDir::new("top_destructured_var");
    let resolver = FakeResolver::default().with_id("out", 1, "outText", TargetKind::Text);

    let s1 = ScriptInput {
        name: "s1.js".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
var trace = [];
var a = 1;
function step(label) {
    trace.push(label + ":" + a + ":" + (b === undefined ? "u" : b) + ":" + (c === undefined ? "u" : c));
    a = 99;
}
step("s1-pre");
var { a, nested: [b, { c = 30 }] } = { a: 2, nested: [20, {}] };
step("s1-mid");
var [a, b] = [3, 40];
step("s1-post");
"#
        .to_string(),
    };
    let s2 = ScriptInput {
        name: "s2.js".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
var a = 4;
step("s2-scalar");
var { b, c } = { b: 50, c: 60 };
var [a, d] = [5, 70];
function summary() {
    return trace.join("|") + "=>a=" + a + ",b=" + b + ",c=" + c + ",d=" + d;
}
document.getElementById("out").textContent = summary();
"#
        .to_string(),
    };

    let scripts = [s1, s2];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);

    dir.write_file("eldur_fonts.js", FONTS_JS);

    let runtime_path = dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let page_path = dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "page.js" as Page

Item {
    id: root
    width: 200
    height: 100

    Text { id: outText; text: "" }

    Component.onCompleted: {
        Page.__eldur_init(root);
        console.log("ELDUR_OK_DESTRUCTURED_VAR", outText.text);
        Qt.quit();
    }
}
"#,
    );

    if has_binary("qmllint") {
        for path in [&runtime_path, &page_path, &main_qml] {
            let lint = Command::new("qmllint")
                .arg(path)
                .output()
                .expect("failed to run qmllint");
            assert!(
                lint.status.success(),
                "qmllint failed on {}: {}{}\npage.js:\n{}",
                path.display(),
                String::from_utf8_lossy(&lint.stdout),
                String::from_utf8_lossy(&lint.stderr),
                out.page_js
            );
        }
    }

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains(
            "ELDUR_OK_DESTRUCTURED_VAR s1-pre:1:u:u|s1-mid:2:20:30|s1-post:3:40:30|s2-scalar:4:40:30=>a=5,b=50,c=60,d=70"
        ),
        "unexpected qml6 destructured var output:\n{output}\npage.js:\n{}",
        out.page_js
    );
}

#[test]
fn qml6_executes_uninitialized_nested_var_in_control_flow_and_for_headers() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 test: qml6 not found on PATH");
        return;
    }

    let dir = TempQmlDir::new("uninit_nested_var");
    let resolver = FakeResolver::default().with_id("out", 1, "outText", TargetKind::Text);

    let s1 = ScriptInput {
        name: "s1.js".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
var trace = [];
if (false) var branchSingle;
trace.push("single:" + (branchSingle === undefined));
if (false)
    var branchNewline;
trace.push("newline:" + (branchNewline === undefined));
branchNewline = "set";
if (true) var thenOnly; else var elseOnly;
while (false) var whileOnly;
do var doOnly; while (false);
forHdr = 0;
for (var forHdr; forHdr < 2; forHdr++) var forBody;
for (var forOfHdr of ["m", "n"]) var forOfBody;
if (true) {
    var blockOnly;
}
function readAll() {
    var localUninit;
    if (false) var localBranch;
    for (var localIdx = 0; localIdx < 3; localIdx++) {}
    return [
        trace.join(","),
        branchNewline,
        forHdr,
        forOfHdr,
        blockOnly === undefined,
        localUninit === undefined,
        localBranch === undefined,
        localIdx
    ].join("|");
}
document.getElementById("out").textContent = readAll();
"#
        .to_string(),
    };

    let scripts = [s1];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);

    dir.write_file("eldur_fonts.js", FONTS_JS);

    let runtime_path = dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let page_path = dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "page.js" as Page

Item {
    id: root
    width: 200
    height: 100

    Text { id: outText; text: "" }

    Component.onCompleted: {
        Page.__eldur_init(root);
        console.log("ELDUR_OK_UNINIT_NESTED_VAR", outText.text);
        Qt.quit();
    }
}
"#,
    );

    if has_binary("qmllint") {
        for path in [&runtime_path, &page_path, &main_qml] {
            let lint = Command::new("qmllint")
                .arg(path)
                .output()
                .expect("failed to run qmllint");
            assert!(
                lint.status.success(),
                "qmllint failed on {}: {}{}\npage.js:\n{}",
                path.display(),
                String::from_utf8_lossy(&lint.stdout),
                String::from_utf8_lossy(&lint.stderr),
                out.page_js
            );
        }
    }

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains(
            "ELDUR_OK_UNINIT_NESTED_VAR single:true,newline:true|set|2|n|true|true|true|3"
        ),
        "unexpected qml6 uninit nested var output:\n{output}\npage.js:\n{}",
        out.page_js
    );
}

#[test]
fn qml6_unifies_mixed_onclick_and_add_event_listener_across_qml_and_dispatch_event() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 mixed onclick/addEventListener test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("mixed_on_and_listener");
    let resolver = FakeResolver::default()
        .with_id("btn", 1, "btnItem", TargetKind::Button)
        .with_id("dup", 2, "dupItem", TargetKind::Button);

    let script = ScriptInput {
        name: "mixed_events.js".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
let log = [];
let mode = "normal";

function f1(ev) {
    log.push("f1:" + ev.defaultPrevented);
    if (mode === "prevent-in-on") {
        ev.preventDefault();
    } else if (mode === "return-false-in-on") {
        return false;
    } else if (mode === "stop-in-on") {
        ev.stopImmediatePropagation();
    }
}

function f2(ev) {
    log.push("f2:" + ev.defaultPrevented);
    if (mode === "prevent-in-listener") {
        ev.preventDefault();
    }
}

const btn = document.getElementById("btn");
btn.onclick = f1;
btn.addEventListener("click", f2);

const dup = document.getElementById("dup");
let dupCount = 0;
function onDup() {
    dupCount += 1;
}
dup.addEventListener("click", onDup);
dup.addEventListener("click", onDup, { once: true });

function runProgChecks() {
    const b = document.getElementById("btn");
    const r1 = b.dispatchEvent(new Event("click", { cancelable: true }));

    mode = "prevent-in-on";
    const r2 = b.dispatchEvent(new Event("click", { cancelable: true }));

    mode = "return-false-in-on";
    const r3 = b.dispatchEvent(new Event("click", { cancelable: true }));

    mode = "stop-in-on";
    const r4 = b.dispatchEvent(new Event("click", { cancelable: true }));

    mode = "prevent-in-listener";
    const r5 = b.dispatchEvent(new Event("click", { cancelable: true }));

    mode = "normal";
    return [r1, r2, r3, r4, r5].join(",") + "|" + log.join(",");
}

function setModeForQml(m) {
    log = [];
    mode = m;
}

function takeLogAndClearOnclick() {
    const out = log.join(",");
    log = [];
    document.getElementById("btn").onclick = null;
    return out;
}

function checkDuplicateOnceUpgradeIgnored() {
    const d = document.getElementById("dup");
    d.dispatchEvent(new Event("click"));
    d.dispatchEvent(new Event("click"));
    return dupCount;
}
"#
        .to_string(),
    };

    let scripts = [script];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(out.bindings.len(), 2);
    assert_eq!(out.bindings[0].function, "__eldur_on_click_btnItem_0");
    assert_eq!(out.bindings[1].function, "__eldur_on_click_dupItem_1");

    dir.write_file("eldur_fonts.js", FONTS_JS);

    let runtime_path = dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let page_path = dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import QtQuick.Controls.Basic
import "page.js" as Page
import "eldur_runtime.js" as Eldur

Item {
    id: root
    width: 200
    height: 100

    Button { id: btnItem }
    Button { id: dupItem }

    Component.onCompleted: {
        Page.__eldur_init(root);
        var prog = Page.runProgChecks();

        Page.setModeForQml("prevent-in-on");
        var qmlEv1 = Eldur.event("click", btnItem, null);
        Page.__eldur_on_click_btnItem_0(qmlEv1);
        var qml1 = Page.takeLogAndClearOnclick() + ":" + qmlEv1.defaultPrevented;

        Page.setModeForQml("normal");
        var qmlEv2 = Eldur.event("click", btnItem, null);
        Page.__eldur_on_click_btnItem_0(qmlEv2);
        var qml2 = Page.takeLogAndClearOnclick() + ":" + qmlEv2.defaultPrevented;

        var dupHits = Page.checkDuplicateOnceUpgradeIgnored();
        Page.__eldur_on_click_dupItem_1(Eldur.event("click", dupItem, null));
        var dupHitsAfterQml = Page.checkDuplicateOnceUpgradeIgnored();

        console.log("ELDUR_OK_MIXED_ON_LISTEN", prog + "||" + qml1 + "||" + qml2 + "||" + dupHits + ":" + dupHitsAfterQml);
        Qt.quit();
    }
}
"#,
    );

    if has_binary("qmllint") {
        for path in [&runtime_path, &page_path, &main_qml] {
            let lint = Command::new("qmllint")
                .arg(path)
                .output()
                .expect("failed to run qmllint");
            assert!(
                lint.status.success(),
                "qmllint failed on {}: {}{}\npage.js:\n{}",
                path.display(),
                String::from_utf8_lossy(&lint.stdout),
                String::from_utf8_lossy(&lint.stderr),
                out.page_js
            );
        }
    }

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains(
            "ELDUR_OK_MIXED_ON_LISTEN true,false,false,true,false|f1:false,f2:false,f1:false,f2:true,f1:false,f2:true,f1:false,f1:false,f2:false||f1:false,f2:true:true||f2:false:false||2:5"
        ),
        "unexpected qml6 mixed onclick/addEventListener output:\n{output}\npage.js:\n{}",
        out.page_js
    );
}

#[test]
fn qml6_executes_shorthand_property_key_preservation_across_literals_bindings_and_destructuring() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 runtime test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("shorthand_keys");
    let resolver = FakeResolver::default()
        .with_id("save-btn", 1, "save_btn", TargetKind::Button)
        .with_id("status", 2, "status_txt", TargetKind::Text);

    let s_classic = ScriptInput {
        name: "app.js".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
const btn = document.getElementById("save-btn");
const statusEl = document.getElementById("status");
const count = 5;
const state = { btn, count, explicit: btn };
const { picked = btn, count: cVal = 0, ...restTop } = { count: 9, extra: "ok" };
let assigned;
let kept;
({ assigned = btn, kept } = { kept: "keptVal" });

function checkClassic(input) {
    const { localBtn = btn, tag, ...restLocal } = input;
    let localAssigned;
    ({ localAssigned = statusEl } = input);
    const snap = { btn, statusEl, count, tag, explicitStatus: statusEl, ...restLocal };
    return [
        state.btn === btn,
        typeof state.save_btn === "undefined",
        state.count === 5,
        state.explicit === btn,
        picked === btn,
        cVal === 9,
        restTop.extra === "ok",
        typeof restTop.count === "undefined",
        assigned === btn,
        kept === "keptVal",
        localBtn === btn,
        localAssigned === statusEl,
        snap.btn === btn,
        snap.statusEl === statusEl,
        typeof snap.save_btn === "undefined",
        typeof snap.status_txt === "undefined",
        snap.count === 5,
        snap.tag === "t1",
        snap.explicitStatus === statusEl,
        snap.more === 42
    ].every(Boolean);
}
"#
        .to_string(),
    };

    let m1 = ScriptInput {
        name: "m1.js".to_string(),
        kind: ScriptKind::Module,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
export const shared = "m1";
"#
        .to_string(),
    };

    let m2 = ScriptInput {
        name: "m2.js".to_string(),
        kind: ScriptKind::Module,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
const btn = document.getElementById("save-btn");
const shared = "m2";
const { shared: modShared = "fallback", modPick = btn, ...modRest } = { keepMod: 77 };
let modAssign;
({ modAssign = btn } = {});
const modObj = { btn, shared, modPick, modAssign };

export function verifyMod() {
    const expectedBtn = document.getElementById("save-btn");
    return [
        modObj.btn === expectedBtn,
        typeof modObj.save_btn === "undefined",
        modObj.shared === "m2",
        modObj.modPick === expectedBtn,
        modObj.modAssign === expectedBtn,
        modShared === "fallback",
        modRest.keepMod === 77
    ].every(Boolean);
}
"#
        .to_string(),
    };

    let scripts = [s_classic, m1, m2];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);

    dir.write_file("eldur_fonts.js", FONTS_JS);

    let runtime_path = dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let page_path = dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import QtQuick.Controls.Basic
import "page.js" as Page
import "eldur_runtime.js" as Eldur

Item {
    id: root
    width: 200
    height: 100

    Button { id: save_btn; text: "Save" }
    Text { id: status_txt; text: "Ready" }

    Component.onCompleted: {
        Page.__eldur_init(root);
        var okClassic = Page.checkClassic({ tag: "t1", more: 42 });
        var okMod = Page.verifyMod();
        console.log("ELDUR_OK_SHORTHAND_KEYS", okClassic + ":" + okMod);
        Qt.quit();
    }
}
"#,
    );

    if has_binary("qmllint") {
        for path in [&runtime_path, &page_path, &main_qml] {
            let lint = Command::new("qmllint")
                .arg(path)
                .output()
                .expect("failed to run qmllint");
            assert!(
                lint.status.success(),
                "qmllint failed on {}: {}{}\npage.js:\n{}",
                path.display(),
                String::from_utf8_lossy(&lint.stdout),
                String::from_utf8_lossy(&lint.stderr),
                out.page_js
            );
        }
    }

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains("ELDUR_OK_SHORTHAND_KEYS true:true"),
        "unexpected qml6 shorthand property key output:\n{output}\npage.js:\n{}",
        out.page_js
    );
}

#[test]
fn qml6_executes_module_exports_of_block_nested_var() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 module block-nested var export test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("module_block_var_export");
    let resolver = FakeResolver::default();

    let c = ScriptInput {
        name: "c.js".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
        source: "var count = 'classic';\n".to_string(),
    };
    let a = ScriptInput {
        name: "a.js".to_string(),
        kind: ScriptKind::Module,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
{ var count = 10; }
if (false) { var skipped = 1; }
export { count, skipped as renamedSkipped };
"#
        .to_string(),
    };
    let b = ScriptInput {
        name: "b.js".to_string(),
        kind: ScriptKind::Module,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
import { count, renamedSkipped } from "./a.js";
import * as ns from "./a.js";
console.log("ELDUR_OK_MOD_BLOCK_VAR", count, renamedSkipped, ns.count, typeof ns.renamedSkipped);
"#
        .to_string(),
    };

    let scripts = [c, a, b];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);

    dir.write_file("eldur_fonts.js", FONTS_JS);

    let runtime_path = dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let page_path = dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "page.js" as Page

Item {
    id: root
    width: 100
    height: 100

    Component.onCompleted: {
        Page.__eldur_init(root);
        Qt.quit();
    }
}
"#,
    );

    if has_binary("qmllint") {
        for path in [&runtime_path, &page_path, &main_qml] {
            let lint = Command::new("qmllint")
                .arg(path)
                .output()
                .expect("failed to run qmllint");
            assert!(
                lint.status.success(),
                "qmllint failed on {}: {}{}\npage.js:\n{}",
                path.display(),
                String::from_utf8_lossy(&lint.stdout),
                String::from_utf8_lossy(&lint.stderr),
                out.page_js
            );
        }
    }

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains("ELDUR_OK_MOD_BLOCK_VAR 10 undefined 10 undefined"),
        "unexpected qml6 module block-nested var output:\n{output}\npage.js:\n{}",
        out.page_js
    );
}

/// Runs `script` against `main` (imports added) and returns qml6's output.
fn run_page_allowing_unsupported(
    resolver: &FakeResolver,
    script: &str,
    main: &str,
) -> (String, JsOutput) {
    let dir = TempQmlDir::new("controls");
    let scripts = [ScriptInput {
        source: script.to_string(),
        name: "inline script #1".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
    }];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, resolver);
    assert!(
        out.diagnostics
            .iter()
            .all(|d| d.severity == eldur_js::Severity::Unsupported),
        "{:?}",
        out.diagnostics
    );
    dir.write_file("eldur_fonts.js", FONTS_JS);
    dir.write_file("eldur_runtime.js", RUNTIME_JS);
    dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        &format!(
            "import QtQuick\nimport QtQuick.Controls.Basic\nimport \"page.js\" as Page\n\
             import \"eldur_runtime.js\" as Eldur\n\n{main}\n"
        ),
    );
    (run_qml6_offscreen(&main_qml, QML6_DEADLINE), out)
}

fn run_page(resolver: &FakeResolver, script: &str, main: &str) -> (String, JsOutput) {
    run_page_with_modules(resolver, script, main, &[])
}

/// As [`run_page`], with `modules` (path under an import directory, contents)
/// written there and that directory on qml6's import path.
fn run_page_with_modules(
    resolver: &FakeResolver,
    script: &str,
    main: &str,
    modules: &[(&str, &str)],
) -> (String, JsOutput) {
    run_page_with_env(resolver, script, main, modules, &[])
}

/// As [`run_page_with_modules`], with `envs` set for qml6.
fn run_page_with_env(
    resolver: &FakeResolver,
    script: &str,
    main: &str,
    modules: &[(&str, &str)],
    envs: &[(&str, &str)],
) -> (String, JsOutput) {
    let dir = TempQmlDir::new("controls");
    let imports = dir.path.join("imports");
    for (path, contents) in modules {
        let file = imports.join(path);
        fs::create_dir_all(file.parent().expect("a module file is in a directory"))
            .expect("failed to create a module directory");
        fs::write(&file, contents).expect("failed to write a module file");
    }
    let scripts = [ScriptInput {
        source: script.to_string(),
        name: "inline script #1".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
    }];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, resolver);
    // A page constructing an RTCPeerConnection is told it needs Ljós's
    // module, which a stand-in in `modules` is.
    let gives_webrtc = modules
        .iter()
        .any(|(path, _)| path.starts_with("Ljos/WebRtc/"));
    assert!(
        out.diagnostics
            .iter()
            .all(|d| gives_webrtc && d.message.contains("Ljos.WebRtc")),
        "{:?}",
        out.diagnostics
    );
    dir.write_file("eldur_fonts.js", FONTS_JS);
    dir.write_file("eldur_runtime.js", RUNTIME_JS);
    dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        &format!(
            "import QtQuick\nimport QtQuick.Controls.Basic\nimport \"page.js\" as Page\n\
             import \"eldur_runtime.js\" as Eldur\n\n{main}\n"
        ),
    );
    let import_path: Vec<PathBuf> = if modules.is_empty() {
        Vec::new()
    } else {
        vec![imports]
    };
    (
        run_qml6_offscreen_env(&main_qml, &import_path, QML6_DEADLINE, envs),
        out,
    )
}

#[test]
fn qml6_connects_listeners_for_each_control_signal_once() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("c", 1, "check", TargetKind::CheckBox)
        .with_id("r", 2, "range", TargetKind::Range)
        .with_id("n", 3, "spin", TargetKind::Range)
        .with_id("s", 4, "combo", TargetKind::ComboBox);
    let (output, _) = run_page(
        &resolver,
        r#"
var seen = [];
function note(e) { seen.push(e.type + ":" + e.target.value); }
function add(el) { el.addEventListener("input", note); el.addEventListener("change", note); }
function start() {
    add(document.querySelector('#c'));
    add(document.querySelector('#r'));
    add(document.querySelector('#n'));
    add(document.querySelector('#s'));
}
function report() { return seen.join(","); }
"#,
        r#"Item {
    id: root
    CheckBox { id: check; objectName: "c"; property string value: "yes" }
    Slider { id: range; objectName: "r"; from: 0; to: 10; value: 3 }
    SpinBox { id: spin; objectName: "n"; value: 4 }
    ComboBox {
        id: combo; objectName: "s"; textRole: "text"; valueRole: "value"
        model: [{ text: "Alpha", value: "a" }]
    }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        Page.start();
        check.toggled();
        range.moved();
        range.pressedChanged();
        spin.valueModified();
        combo.activated(0);
        console.log("ELDUR_OK_SIGNALS", Page.report());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains(
            "ELDUR_OK_SIGNALS input:yes,change:yes,input:3,change:3,input:4,change:4,input:a,change:a"
        ),
        "{output}"
    );
    assert!(!output.contains("cannot bind"), "{output}");
}

#[test]
fn qml6_key_listener_on_a_known_element_needs_no_connection() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("t", 1, "field", TargetKind::TextField);
    let (output, out) = run_page(
        &resolver,
        r#"
var keys = [];
function note(e) { keys.push(e.key + "/" + e.code); e.preventDefault(); }
var field = document.getElementById("t");
field.addEventListener("keydown", note);
field.removeEventListener("keydown", note);
field.addEventListener("keydown", note);
function report() { return keys.join(","); }
"#,
        r#"Item {
    id: root
    TextField { id: field; objectName: "t" }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        var qt = { key: Qt.Key_Return, text: "\r", modifiers: 0, accepted: false };
        var dom = Eldur.event("keydown", field, qt);
        Page.__eldur_on_keydown_field_0(dom);
        console.log("ELDUR_OK_KEYS", Page.report(), dom.defaultPrevented, qt.accepted);
        Qt.quit();
    }
}"#,
    );
    assert!(
        out.page_js.contains("Eldur.listenBound(field"),
        "{}",
        out.page_js
    );
    assert!(
        output.contains("ELDUR_OK_KEYS Enter/Enter true true"),
        "{output}"
    );
    assert!(!output.contains("cannot bind"), "{output}");
}

#[test]
fn qml6_generated_handler_defers_to_a_connected_signal() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("b", 1, "btn", TargetKind::Button);
    let (output, out) = run_page(
        &resolver,
        r#"
var hits = 0;
function hit() { hits += 1; }
var btn = document.getElementById("b");
btn.addEventListener("click", hit);
btn.removeEventListener("click", hit);
btn.addEventListener("click", hit);
function report() { return hits; }
"#,
        r#"Item {
    id: root
    Button { id: btn; objectName: "b" }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_CONNECTED", Eldur.connected(btn, "click"), Eldur.connected(btn, "input"));
        btn.clicked();
        console.log("ELDUR_OK_HITS", Page.report());
        Qt.quit();
    }
}"#,
    );
    assert_eq!(out.redispatching_slots, ["__eldur_on_click_btn_0"]);
    assert!(output.contains("ELDUR_OK_CONNECTED true false"), "{output}");
    assert!(output.contains("ELDUR_OK_HITS 1"), "{output}");
}

#[test]
fn qml6_created_input_becomes_what_its_type_says_and_keeps_listeners() {
    if !has_binary("qml6") {
        return;
    }
    let (output, _) = run_page(
        &FakeResolver::default(),
        r#"
var seen = [];
function run() {
    var box = document.createElement("input");
    box.addEventListener("change", function () { seen.push("change:" + box.checked); });
    box.type = "checkbox";
    box.checked = true;
    box._item.toggled();
    var text = document.createElement("input");
    text.addEventListener("keydown", function (e) { seen.push("key:" + e.key); });
    text._item.eldurKeyDown({ key: Qt.Key_A, text: "a", modifiers: 0, accepted: false });
    text.value = "v";
    return seen.join(",") + "|" + box.type + "|" + text.value;
}
"#,
        r#"Item {
    id: root
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_CREATED", Page.run());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains("ELDUR_OK_CREATED change:true,key:a|checkbox|v"),
        "{output}"
    );
}

#[test]
fn qml6_empty_box_grows_with_appended_children_until_text_content_clears_them() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("l", 1, "list", TargetKind::Box);
    let (output, _) = run_page(
        &resolver,
        r#"
var list = document.getElementById("l");
function add() {
    var li = document.createElement("li");
    var label = document.createElement("span");
    label.textContent = "x";
    li.appendChild(label);
    list.appendChild(li);
}
function clear() {
    list.textContent = "";
}
"#,
        r#"Window {
    // Layouts settle their implicit size on the window's polish pass, so the
    // growth is only there to read after a frame.
    visible: true
    width: 200
    height: 200
    Item {
        id: root
        width: 200
        Rectangle {
            id: list
            objectName: "l"
            width: 200
            implicitHeight: listText.implicitHeight + 1
            Text { id: listText; text: ""; width: parent.width; y: 1 }
        }
    }
    Timer {
        id: settled
        interval: 100
        onTriggered: {
            var grownHeight = list.implicitHeight;
            var appended = Eldur.wrap(list).children.length;
            var textHidden = !listText.visible;
            Page.clear();
            var left = Eldur.wrap(list).children.length;
            cleared.report = [appended, textHidden, grownHeight > 1, left];
            cleared.start();
        }
    }
    Timer {
        id: cleared
        property var report
        interval: 100
        onTriggered: {
            console.log("ELDUR_OK_APPEND", report.join(" "), list.implicitHeight);
            Qt.quit();
        }
    }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        Page.add();
        Page.add();
        settled.start();
    }
}"#,
    );
    assert!(
        output.contains("ELDUR_OK_APPEND 2 true true 0 1"),
        "{output}"
    );
}

#[test]
fn qml6_unmapped_dom_members_use_wrapper_and_skip_box_text_child() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("empty", 1, "emptyBox", TargetKind::Box)
        .with_id("list", 2, "listBox", TargetKind::Box)
        .with_id("item-1", 3, "item1", TargetKind::Box)
        .with_id("item-2", 4, "item2", TargetKind::Button);

    let (output, _) = run_page(
        &resolver,
        r##"
function verify() {
    const empty = document.getElementById("empty");
    const list = document.getElementById("list");
    const first = document.getElementById("item-1");
    const second = document.getElementById("item-2");

    list.setAttribute("data-role", "nav");
    const checks = [
        empty.children.length === 0,
        empty.childElementCount === 0,
        empty.firstElementChild === null,
        empty.lastElementChild === null,
        list.children.length === 2,
        list.childElementCount === 2,
        list.firstElementChild.id === "item-1",
        list.lastElementChild.id === "item-2",
        first.nextElementSibling.id === "item-2",
        first.previousElementSibling === null,
        second.previousElementSibling.id === "item-1",
        second.nextElementSibling === null,
        first.parentElement.id === "list",
        list.id === "list",
        list.tagName === "DIV",
        second.tagName === "BUTTON",
        list.getAttribute("data-role") === "nav"
    ];
    list.id = "renamed-list";
    checks.push(list.id === "renamed-list");
    checks.push(first.parentElement.id === "renamed-list");

    const dynA = document.createElement("div");
    dynA.id = "dyn-a";
    const dynB = document.createElement("span");
    dynB.id = "dyn-b";
    empty.appendChild(dynA);
    empty.appendChild(dynB);
    checks.push(empty.children.length === 2);
    checks.push(empty.firstElementChild.id === "dyn-a");
    checks.push(empty.lastElementChild.id === "dyn-b");
    checks.push(dynA.nextElementSibling.id === "dyn-b");
    checks.push(dynB.previousElementSibling.id === "dyn-a");
    checks.push(dynA.parentElement.id === "empty");
    return checks.map((c, idx) => c ? "ok" : ("fail@" + idx)).join(",");
}
"##,
        r#"Item {
    id: root
    Rectangle {
        id: emptyBox
        objectName: "empty"
        Text { id: emptyBoxText; text: "Only text" }
    }
    Rectangle {
        id: listBox
        objectName: "list"
        Text { id: listBoxText; text: "Header text" }
        Rectangle { id: item1; objectName: "item-1" }
        Button { id: item2; objectName: "item-2"; text: "Second" }
    }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_WRAP_MEMBERS", Page.verify());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains("ELDUR_OK_WRAP_MEMBERS") && !output.contains("fail@"),
        "{output}"
    );
}

#[test]
fn qml6_range_and_spinbox_value_reads_as_string_and_increments_correctly() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("range", 1, "rangeSlider", TargetKind::Range)
        .with_id("spin", 2, "spinBox", TargetKind::Range)
        .with_id("prog", 3, "progBar", TargetKind::Progress);

    let (output, _) = run_page(
        &resolver,
        r##"
function verify() {
    const range = document.getElementById("range");
    const spin = document.getElementById("spin");
    const prog = document.getElementById("prog");
    const dynRange = document.querySelector("#range");
    const dynSpin = document.querySelector("#spin");

    const r1 = range.value + 1;
    const dr1 = dynRange.value + 1;
    range.value = 2.5;
    const r2 = range.value;
    const r2Concat = range.value + 1;
    const dr2 = dynRange.value;

    const sBefore = spin.value + 1;
    spin.value++;
    const sAfterInc = spin.value;
    const dsAfterInc = dynSpin.value;
    dynSpin.value++;
    const sAfterDynInc = spin.value;
    --spin.value;
    const sAfterDec = spin.value;

    const pType = typeof prog.value;
    const pAdd = prog.value + 1;

    range.value = 2;
    range.value += 1;
    const rCompound = range.value;

    spin.value = 2;
    spin.value += 1;
    const sCompound = spin.value;

    return [r1, dr1, r2, r2Concat, dr2, sBefore, sAfterInc, dsAfterInc, sAfterDynInc, sAfterDec, pType, pAdd, rCompound, sCompound].join("|");
}
"##,
        r#"Item {
    id: root
    Slider { id: rangeSlider; objectName: "range"; from: 0; to: 10; stepSize: 0.5; value: 2 }
    SpinBox { id: spinBox; objectName: "spin"; from: 0; to: 100; value: 2 }
    ProgressBar { id: progBar; objectName: "prog"; from: 0; to: 10; value: 4 }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_RANGE_STR", Page.verify());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains("ELDUR_OK_RANGE_STR 21|21|2.5|2.51|2.5|21|3|3|4|3|number|5|10|21"),
        "{output}"
    );
}

/// `<progress>`'s `max`, `value` and `position` are doubles, the value
/// clamped to `[0, max]` while its attribute keeps what was written. The
/// expected lines are Chromium 158.0.8127.18's (Playwright's, `--disable-gpu`)
/// for the same script on `<progress id=a max=0 value=0>` and
/// `<progress id=c>`. The datachannel datatransfer sample adds to `value` and
/// finishes when it equals `max`, which a string `max` never did.
#[test]
fn qml6_progress_max_value_and_position_are_clamped_doubles() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("a", 1, "progA", TargetKind::Progress)
        .with_id("c", 2, "progC", TargetKind::Progress);
    let (output, _) = run_page(
        &resolver,
        r##"
var lines = [];
function L() {
    lines.push([].slice.call(arguments).map(function(x) { return typeof x + ":" + x; }).join(" "));
}
function verify() {
    var a = document.getElementById("a"), c = document.getElementById("c");
    var dynA = document.querySelector("#a");
    L("init", a.max, a.value, a.position, c.max, c.value, c.position);
    a.max = 1000; L("max", a.max, a.getAttribute("max"), a.position);
    a.value += 10; L("+=", a.value, a.getAttribute("value"), a.position);
    a.value = 2000; L("over", a.value, a.getAttribute("value"), a.position);
    a.value = -5; L("neg", a.value, a.getAttribute("value"), a.position);
    a.max = 0; L("max0", a.max, a.getAttribute("max"));
    a.max = -3; L("maxneg", a.max, a.getAttribute("max"));
    a.setAttribute("max", "abc"); L("maxabc", a.max);
    a.setAttribute("max", "50"); a.setAttribute("value", " 7"); L("attrs", a.max, a.value, a.position);
    a.setAttribute("value", "7.5e1"); L("exp", a.value);
    try { a.max = NaN; } catch (e) { L("nan", e.name, e.message); }
    try { a.value = Infinity; } catch (e) { L("inf", e.name, e.message); }
    a.max = "12"; L("strmax", a.max);
    c.value = 0.3; L("c", c.max, c.value, c.position, c.getAttribute("value"));
    a.removeAttribute("value"); L("noval", a.value, a.position);
    // What the bar draws follows, through the static and the dynamic path.
    a.max = 20; a.value = 0; a.value += 10; dynA.value += 10;
    L("full", a.value === a.max, dynA.value === dynA.max);
    return lines.join("\n");
}
"##,
        r#"Item {
    id: root
    ProgressBar { id: progA; objectName: "a"; property string eldurTag: "progress"; property var eldurAttrs: ({ "max": "0", "value": "0" }); from: 0; to: 1; value: 0 }
    ProgressBar { id: progC; objectName: "c"; property string eldurTag: "progress"; property var eldurAttrs: ({}); from: 0; to: 1; indeterminate: true }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_PROGRESS\n" + Page.verify());
        console.log("ELDUR_PROGRESS_RAW", progA.to, progA.value, progA.indeterminate, progC.to, progC.value, progC.indeterminate);
        Qt.quit();
    }
}"#,
    );
    let expected = "ELDUR_PROGRESS
string:init number:1 number:0 number:0 number:1 number:0 number:-1
string:max number:1000 string:1000 number:0
string:+= number:10 string:10 number:0.01
string:over number:1000 string:2000 number:1
string:neg number:0 string:0 number:0
string:max0 number:1000 string:1000
string:maxneg number:1000 string:1000
string:maxabc number:1
string:attrs number:50 number:7 number:0.14
string:exp number:50
string:nan string:TypeError string:Failed to set the 'max' property on 'HTMLProgressElement': The provided double value is non-finite.
string:inf string:TypeError string:Failed to set the 'value' property on 'HTMLProgressElement': The provided double value is non-finite.
string:strmax number:12
string:c number:1 number:0.3 number:0.3 string:0.3
string:noval number:0 number:-1
string:full boolean:true boolean:true";
    assert!(output.contains(expected), "{output}");
    assert!(
        output.contains("ELDUR_PROGRESS_RAW 20 20 false 1 0.3 false"),
        "{output}"
    );
}

#[test]
fn qml6_reflected_attributes_and_control_name_property() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("seats", 1, "seatsInput", TargetKind::TextField)
        .with_id("link", 2, "navLink", TargetKind::Text)
        .with_id("pic", 3, "heroImg", TargetKind::Image);

    let (output, _) = run_page(
        &resolver,
        r##"
function verify() {
    const input = document.getElementById("seats");
    const a = document.getElementById("link");
    const img = document.getElementById("pic");

    const initialName = input.name;
    input.name = "passengers";
    const updatedName = input.name;

    const missingTitle = a.title;
    a.setAttribute("title", "Go home");
    const attrTitle = a.title;
    a.title = "Updated title";
    const getAttrTitle = a.getAttribute("title");

    const w = img.width;
    const h = img.height;

    return [initialName, updatedName, missingTitle, attrTitle, getAttrTitle, w, h].join("|");
}
"##,
        r#"Item {
    id: root
    TextField { id: seatsInput; objectName: "seats"; property string name: "seats" }
    Text { id: navLink; objectName: "link"; text: "Home" }
    Image { id: heroImg; objectName: "pic"; width: 120; height: 80 }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_REFLECTED", Page.verify());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains("ELDUR_OK_REFLECTED seats|passengers||Go home|Updated title|120|80"),
        "{output}"
    );
}

/// Markup a script inserts has attribute names without case, as the HTML
/// parser reads them, except SVG's camel-cased ones inside an `<svg>`: they
/// keep their case, so `getAttribute("viewBox")` finds what the markup wrote.
/// Markup set into an element inside an `<svg>` is SVG content too, as the
/// fragment parser takes it from the element it goes into, and a
/// `<foreignObject>`'s content is HTML again.
#[test]
fn qml6_inserted_markup_lowers_attribute_names_but_keeps_svg_camel_case() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("box", 1, "box", TargetKind::Box);

    let (output, _) = run_page(
        &resolver,
        r##"
function verify() {
    const box = document.getElementById("box");
    box.innerHTML = '<P TITLE="Tip">x</P>'
        + '<svg VIEWBOX="0 0 10 10" preserveaspectratio="none" Width="10">'
        + '<linearGradient gradientUnits="userSpaceOnUse"></linearGradient>'
        + '<foreignObject><div viewBox="html"></div></foreignObject></svg>';
    const p = box.children[0];
    const svg = box.children[1];
    const gradient = svg.children[0];
    const foreign = svg.children[1];
    const div = foreign.children[0];
    const inserted = [
        p.getAttribute("title"),
        svg.getAttribute("viewBox"),
        svg.getAttribute("preserveAspectRatio"),
        svg.getAttribute("width"),
        gradient.getAttribute("gradientUnits"),
        div.getAttribute("viewbox"),
    ];
    gradient.insertAdjacentHTML("afterend", '<radialGradient gradientTransform="t"></radialGradient>');
    const radial = svg.children[1].getAttribute("gradientTransform");
    foreign.innerHTML = '<div viewBox="fo"></div>';
    const inForeign = foreign.children[0].getAttribute("viewbox");
    gradient.outerHTML = '<clipPath clipPathUnits="objectBoundingBox"></clipPath>';
    const clip = svg.children[0].getAttribute("clipPathUnits");
    svg.innerHTML = '<rect pathLength="5"></rect>';
    const rect = svg.children[0].getAttribute("pathLength");
    return inserted.concat([radial, inForeign, clip, rect]).join("|");
}
"##,
        r#"Item {
    id: root
    Column { id: box; objectName: "box" }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_SVG_CASE", Page.verify());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains(
            "ELDUR_OK_SVG_CASE Tip|0 0 10 10|none|10|userSpaceOnUse|html|t|fo|objectBoundingBox|5"
        ),
        "{output}"
    );
}

/// An HTML element in SVG markup a script inserts leaves the SVG as the HTML
/// parser takes it out: in a page's own content a `<p>`, `<div>`, `<b>`, a
/// `<font>` with a color, face or size, and the rest close the SVG elements
/// open around them up to the nearest HTML element or `<foreignObject>`,
/// `<desc>` or `<title>`, and what follows goes on in it. Markup set into an
/// SVG element by `innerHTML`, `insertAdjacentHTML` or `outerHTML` has nothing
/// of its own to close, so such an element is an HTML child of the SVG one.
/// A `<font>` breaks out by its attribute names alone: one whose `title`
/// mentions a size stays SVG. The expected string is Chromium 158's, for the
/// same script run through Playwright: `svg:` marks an element that kept
/// `viewBox` in its case, as only SVG ones do.
#[test]
fn qml6_html_elements_in_inserted_svg_markup_break_out_as_chromium_parses_them() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("box", 1, "box", TargetKind::Box);

    let (output, _) = run_page(
        &resolver,
        r##"
function verify() {
    const box = document.getElementById("box");
    const v = ' viewBox="v"';
    const show = n => (n.getAttribute("viewbox") === null ? "svg:" : "")
        + n.tagName.toLowerCase()
        + (n.children.length ? "[" + Array.from(n.children).map(show).join(",") + "]" : "");
    const made = markup => {
        const d = document.createElement("div");
        box.appendChild(d);
        d.innerHTML = markup;
        return d;
    };
    const a = made('<svg' + v + '><circle' + v + '></circle><g' + v + '><p' + v + '>para</p></g>'
        + '<rect' + v + '></rect></svg>after');
    const b = made('<svg' + v + '></svg>');
    b.children[0].innerHTML = '<circle' + v + '></circle><p' + v + '>x</p><b' + v + '>y</b>';
    const c = made('<svg' + v + '><g' + v + '></g></svg>');
    c.children[0].children[0].insertAdjacentHTML("beforeend", '<div' + v + '>z</div>');
    const d = made('<svg' + v + '><rect' + v + '></rect></svg>');
    d.children[0].children[0].outerHTML = '<span' + v + '>w</span>';
    const e = made('<svg' + v + '><foreignObject' + v + '><p' + v + '>f</p></foreignObject>'
        + '<font color="red"' + v + '>c</font><font' + v + '>k</font></svg>');
    const f = made('<svg' + v + '><desc' + v + '><p' + v + '>d</p></desc></svg><p' + v + '>q</p>');
    const g = made('<svg' + v + '><font' + v + '>n</font></svg>');
    const h = made('<svg' + v + '><font title="pick a size here"' + v + '>t</font>'
        + '<font size=3' + v + '>u</font></svg>');
    return [a, b, c, d, e, f, g, h].map(x => Array.from(x.children).map(show).join(",")).join(" ")
        + " " + a.children[1].textContent + "|" + a.textContent;
}
"##,
        r#"Item {
    id: root
    Column { id: box; objectName: "box" }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_BREAKOUT", Page.verify());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains(
            "ELDUR_OK_BREAKOUT svg:svg[svg:circle,svg:g],p,rect svg:svg[svg:circle,p,b] \
             svg:svg[svg:g[div]] svg:svg[span] svg:svg[svg:foreignobject[p]],font,font \
             svg:svg[svg:desc[p]],p svg:svg[svg:font] svg:svg[svg:font],font para|paraafter"
        ),
        "{output}"
    );
}

/// A quoted attribute value in markup a script inserts runs to its closing
/// quote, `>` and `<` included, and an unclosed one to the end of the markup,
/// taking its tag with it, as in the HTML tokenizer's attribute-value states.
/// An end tag the markup cuts off still ends its element, and an element
/// whose end tag never comes holds the rest. So `<font title="size>x` is
/// gone, not a `<font>` with a size that leaves the SVG, and `title="<p>"`
/// opens no paragraph. The expected string is Chromium 158's, for the same
/// script run through Playwright; `svg:` marks an element without `viewBox`.
#[test]
fn qml6_quoted_attribute_values_in_inserted_markup_run_as_chromium_tokenizes_them() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("box", 1, "box", TargetKind::Box);

    let (output, _) = run_page(
        &resolver,
        r##"
function verify() {
    const box = document.getElementById("box");
    const v = ' viewBox="v"';
    const show = n => (n.getAttribute("viewbox") === null ? "svg:" : "")
        + n.tagName.toLowerCase()
        + (n.children.length ? "[" + Array.from(n.children).map(show).join(",") + "]" : "");
    const made = markup => {
        const d = document.createElement("div");
        box.appendChild(d);
        d.innerHTML = markup;
        return d;
    };
    const cases = {
        i: '<svg' + v + '><font title="size>x',
        j: '<svg' + v + '><font title="a>b" size=3' + v + '>u</font></svg>',
        k: "<svg" + v + "><font title='size>x</font></svg><p>q</p>",
        l: '<svg' + v + '><font size=3' + v + '>u</font',
        m: '<div title="a>b"' + v + '>w</div>',
        n: '<svg' + v + '><font title=size>x</font></svg>',
        o: '<svg' + v + '><g' + v + ' title="<p>"></g></svg>',
    };
    return Object.entries(cases).map(([k, m]) => {
        const d = made(m);
        const titled = d.querySelector("[title]");
        return k + "=" + Array.from(d.children).map(show).join(",")
            + " text=" + JSON.stringify(d.textContent)
            + (titled ? " title=" + JSON.stringify(titled.getAttribute("title")) : "");
    }).join(" ; ");
}
"##,
        r#"Item {
    id: root
    Column { id: box; objectName: "box" }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_QUOTES", Page.verify());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains(
            "ELDUR_OK_QUOTES i=svg:svg text=\"\" ; \
             j=svg:svg,font text=\"u\" title=\"a>b\" ; \
             k=svg:svg text=\"\" ; \
             l=svg:svg,font text=\"u\" ; \
             m=div text=\"w\" title=\"a>b\" ; \
             n=svg:svg[svg:font] text=\"x\" title=\"size\" ; \
             o=svg:svg[svg:g] text=\"\" title=\"<p>\""
        ),
        "{output}"
    );
}

/// A `/>` ends a tag in inserted markup, however many unquoted values holding
/// `=` come before it; a `/` inside a quoted value ends none.
#[test]
fn qml6_a_self_closed_tag_ends_where_it_closes() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("box", 1, "box", TargetKind::Box);

    let (output, _) = run_page(
        &resolver,
        r##"
function verify() {
    const box = document.getElementById("box");
    const cases = {
        query: '<div><img src="/i?w=640&h=480&fit=crop&auto=format&q=80&dpr=2&v=3" alt="" /></div><p>Next</p><p>End</p>',
        quoted: '<b><input value="<i/></b>"/>tail</b>after',
        close: '<b>x</b/>y',
    };
    return Object.entries(cases).map(([k, markup]) => {
        const d = document.createElement("div");
        box.appendChild(d);
        d.innerHTML = markup;
        return k + "=" + Array.from(d.children).map(n => n.tagName.toLowerCase() + ":" + n.textContent).join(",")
            + " text=" + JSON.stringify(d.textContent);
    }).join(" ; ");
}
"##,
        r#"Item {
    id: root
    Column { id: box; objectName: "box" }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_SELF_CLOSED", Page.verify());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains(
            "ELDUR_OK_SELF_CLOSED query=div:,p:Next,p:End text=\"NextEnd\" ; \
             quoted=b:tail text=\"tailafter\" ; \
             close=b:x text=\"xy\""
        ),
        "{output}"
    );
}

/// The content of a raw-text or RCDATA element in markup a script inserts is
/// text up to the element's own end tag, as the HTML tokenizer reads it, so
/// a `<b` in a script, a style or a textarea is no tag and the `<p>` after it
/// is kept. Only `</tag` followed by a space, `/` or `>` ends it, and only
/// once its `>` comes; a textarea's and a title's references are decoded.
/// The expected string is Chromium 1254's (headless shell, `--dump-dom`) for
/// the same cases.
#[test]
fn qml6_raw_text_in_inserted_markup_ends_only_at_its_own_end_tag() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("box", 1, "box", TargetKind::Box);

    let (output, _) = run_page(
        &resolver,
        r##"
function verify() {
    const box = document.getElementById("box");
    const show = n => n.tagName.toLowerCase() + JSON.stringify(n.textContent);
    const cases = {
        a: '<textarea>He said "x<y"</textarea><p>after</p>',
        b: '<style>a<b{}</style><p>after</p>',
        c: '<script>if(a<b)x()</' + 'script><p>after</p>',
        d: '<title>a<b &amp; c</title><p>q</p>',
        e: '<textarea>a</TEXTAREA ><p>q</p>',
        f: '<xmp>a<b>c</b></xmp><p>q</p>',
        g: '<textarea>a</textareax></textarea><p>q</p>',
        h: '<style>x</style',
        // One newline right after <textarea> is dropped.
        y: '<textarea>\nfoo</textarea>',
        // The outer element's end tag written inside raw text does not end it.
        z: '<div><textarea>s="</div>"</textarea></div><p>after</p>',
        w: '<div><style>p</div>{}</style>x</div><p>q</p>',
        // In an <svg> the raw-text names are elements, and may close themselves.
        v: '<div><svg><title/></svg></div><p>after</p>',
        u: '<div><svg><style>s</style><title>t</title></svg></div><p>after</p>',
        t: '<div><svg><title/></svg><textarea></div></textarea></div><p>q</p>',
    };
    // Markup set into an <svg>: an HTML element that breaks out of SVG
    // holds raw text again, and an SVG end tag written in it closes nothing.
    const inSvg = {
        s1: '<g><p><style>a</g>b</style></p></g>',
        s3: '<g><p><textarea>x</g></textarea></p></g><rect/>',
    };
    const shown = d => Array.from(d.children).map(show).join(",");
    return Object.entries(cases).map(([k, m]) => {
        const d = document.createElement("div");
        box.appendChild(d);
        // innerHTML refuses <script> and <style> outright, so every case
        // goes through insertAdjacentHTML, and innerHTML is held to the
        // same result for the ones it takes.
        d.insertAdjacentHTML("beforeend", m);
        let got = shown(d);
        if (!/<(script|style)/i.test(m)) {
            const e = document.createElement("div");
            box.appendChild(e);
            e.innerHTML = m;
            if (shown(e) !== got) got += " innerHTML=" + shown(e);
        }
        return k + "=" + got;
    }).concat(Object.entries(inSvg).map(([k, m]) => {
        const d = document.createElement("div");
        box.appendChild(d);
        d.innerHTML = "<svg></svg>";
        d.children[0].insertAdjacentHTML("beforeend", m);
        return k + "=" + shown(d.children[0]);
    })).join(" ; ");
}
"##,
        r#"Item {
    id: root
    Column { id: box; objectName: "box" }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_RAW", Page.verify());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains(
            "ELDUR_OK_RAW a=textarea\"He said \\\"x<y\\\"\",p\"after\" ; \
             b=style\"a<b{}\",p\"after\" ; \
             c=script\"if(a<b)x()\",p\"after\" ; \
             d=title\"a<b & c\",p\"q\" ; \
             e=textarea\"a\",p\"q\" ; \
             f=xmp\"a<b>c</b>\",p\"q\" ; \
             g=textarea\"a</textareax>\",p\"q\" ; \
             h=style\"x</style\" ; \
             y=textarea\"foo\" ; \
             z=div\"s=\\\"</div>\\\"\",p\"after\" ; \
             w=div\"p</div>{}x\",p\"q\" ; \
             v=div\"\",p\"after\" ; \
             u=div\"st\",p\"after\" ; \
             t=div\"</div>\",p\"q\" ; \
             s1=g\"\",p\"a</g>b\" ; \
             s3=g\"\",p\"x</g>\",rect\"\""
        ),
        "{output}"
    );
}

#[test]
fn qml6_anchor_href_resolves_against_document_base_and_preserves_raw_attribute() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("abs", 1, "absLink", TargetKind::Text)
        .with_id("norm", 2, "normLink", TargetKind::Text)
        .with_id("rel", 3, "relLink", TargetKind::Text)
        .with_id("rich", 4, "richLink", TargetKind::Text);

    let (output, _) = run_page_allowing_unsupported(
        &resolver,
        r##"
function verifyBeforeBase() {
    const abs = document.getElementById("abs");
    const norm = document.getElementById("norm");
    const rel = document.getElementById("rel");

    abs.setAttribute("href", "https://example.com");
    norm.setAttribute("href", "https://example.com/a/b/../c?q=1#top");
    rel.setAttribute("href", "/docs/guide.html");

    // Before a document base URL is configured via init(root, baseUrl) or root.baseUrl,
    // relative URLs return the raw attribute. Assigning location.href warns and does
    // not configure the base URL.
    location.href = "https://ignored.example/should-not-become-base.html";
    const relWithoutBase = rel.href;
    const relRawBefore = rel.getAttribute("href");

    return [
        abs.href,
        abs.getAttribute("href"),
        norm.href,
        relWithoutBase,
        relRawBefore
    ].join("|");
}

function verifyWithBase() {
    const rel = document.getElementById("rel");
    const rich = document.getElementById("rich");

    const relRootResolved = rel.href;

    rel.href = "../about.html#team";
    const relDotDotResolved = rel.href;
    const relDotDotRaw = rel.getAttribute("href");

    rel.href = "?page=2";
    const relQueryResolved = rel.href;

    rel.href = "#section";
    const relHashResolved = rel.href;

    rel.href = "mailto:info@example.com";
    const mailtoHref = rel.href;

    return [
        relRootResolved,
        relDotDotResolved,
        relDotDotRaw,
        relQueryResolved,
        relHashResolved,
        mailtoHref,
        rich.getAttribute("href"),
        rich.href
    ].join("|");
}
"##,
        r#"Item {
    id: root
    property string baseUrl: ""
    Text { id: absLink; objectName: "abs"; text: "Abs" }
    Text { id: normLink; objectName: "norm"; text: "Norm" }
    Text { id: relLink; objectName: "rel"; text: "Rel" }
    Text { id: richLink; objectName: "rich"; text: "<a href=\"https://example.org\">Rich</a>" }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        const beforeBase = Page.verifyBeforeBase();
        root.baseUrl = "https://example.com/app/sub/index.html?v=1";
        Eldur.init(root, root.baseUrl);
        const withBase = Page.verifyWithBase();
        console.log("ELDUR_OK_HREF", beforeBase + "|" + withBase);
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains(
            "ELDUR_OK_HREF https://example.com/|https://example.com|https://example.com/a/c?q=1#top|/docs/guide.html|/docs/guide.html|https://example.com/docs/guide.html|https://example.com/app/about.html#team|../about.html#team|https://example.com/app/sub/index.html?page=2|https://example.com/app/sub/index.html?v=1#section|mailto:info@example.com|https://example.org|https://example.org/"
        ),
        "{output}"
    );
    assert!(
        output.contains("eldur: location.href navigation is unsupported in QML: https://ignored.example/should-not-become-base.html"),
        "{output}"
    );
}

#[test]
fn qml6_slider_and_spinbox_min_max_step_update_qml_from_to_stepsize_and_attributes() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("rng", 1, "rngSlider", TargetKind::Range)
        .with_id("num", 2, "numSpin", TargetKind::TextField);

    let (output, _) = run_page(
        &resolver,
        r##"
function verifyRangeAndSpin() {
    const rng = document.getElementById("rng");
    const num = document.getElementById("num");

    rng.min = 10;
    rng.max = 200;
    rng.step = 5;
    rng.value = 25;

    num.min = "-50";
    num.max = "150";
    num.step = "10";

    const dynRange = document.createElement("input");
    dynRange.min = "20";
    dynRange.max = "80";
    dynRange.step = "4";
    dynRange.type = "range";
    dynRange.max = "90";

    const dynNum = document.createElement("input");
    dynNum.type = "number";
    dynNum.setAttribute("min", "5");
    dynNum.setAttribute("max", "55");
    dynNum.setAttribute("step", "5");

    return [
        rng.min, rng.max, rng.step,
        rng.getAttribute("min"), rng.getAttribute("max"), rng.getAttribute("step"),
        num.min, num.max, num.step,
        num.getAttribute("min"), num.getAttribute("max"), num.getAttribute("step"),
        dynRange._item.from, dynRange._item.to, dynRange._item.stepSize,
        dynNum._item.from, dynNum._item.to, dynNum._item.stepSize
    ].join("|");
}
"##,
        r#"Item {
    id: root
    Slider { id: rngSlider; objectName: "rng"; from: 0; to: 100; stepSize: 1; value: 50 }
    SpinBox { id: numSpin; objectName: "num"; from: 0; to: 99; stepSize: 1; value: 10 }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        const jsRes = Page.verifyRangeAndSpin();
        console.log(
            "ELDUR_OK_MINMAXSTEP",
            [jsRes, rngSlider.from, rngSlider.to, rngSlider.stepSize, numSpin.from, numSpin.to, numSpin.stepSize].join("|")
        );
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains(
            "ELDUR_OK_MINMAXSTEP 10|200|5|10|200|5|-50|150|10|-50|150|10|20|90|4|5|55|5|10|200|5|-50|150|10"
        ),
        "{output}"
    );
}

#[test]
fn qml6_selectors_closest_matches_contains_and_combinators() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("card", 1, "cardBox", TargetKind::Box)
        .with_id("saveBtn", 2, "saveBtn", TargetKind::Button)
        .with_id("cancelBtn", 3, "cancelBtn", TargetKind::Button);

    let (output, _) = run_page(
        &resolver,
        r##"
function verifySelectors() {
    const card = document.getElementById("card");
    const save = document.getElementById("saveBtn");
    const cancel = document.getElementById("cancelBtn");

    card.setAttribute("data-section", "billing");
    save.setAttribute("data-action", "save");
    cancel.setAttribute("data-action", "cancel");

    const m1 = save.matches(".btn.primary");
    const m2 = save.matches("button[data-action=\"save\"]");
    const m3 = save.matches(".card .btn");
    const m4 = save.matches(".card > .btn");
    const m5 = save.matches(".nonexistent");

    const cSelf = save.closest("button");
    const cCard = save.closest(".card[data-section=\"billing\"]");
    const cNone = save.closest(".missing");

    const hasSave = card.contains(save);
    const hasSelf = card.contains(card);
    const revContains = save.contains(card);

    const qsAttr = document.querySelector(".card button[data-action=\"cancel\"]");
    const qsaList = document.querySelectorAll("#saveBtn, [data-action=\"cancel\"]");
    const byCls = card.getElementsByClassName("btn primary");
    const byTag = card.getElementsByTagName("button");

    return [
        m1, m2, m3, m4, m5,
        cSelf ? cSelf.id : "null",
        cCard ? cCard.id : "null",
        cNone === null,
        hasSave, hasSelf, revContains,
        qsAttr ? qsAttr.id : "null",
        qsaList.length,
        byCls.length,
        byTag.length
    ].join("|");
}
"##,
        r#"Item {
    id: root
    Rectangle {
        id: cardBox
        objectName: "card"
        property string eldurTag: "div"
        property string eldurClasses: "card panel"
        Text { id: cardBoxText; text: "" }
        Column {
            Button {
                id: saveBtn
                objectName: "saveBtn"
                property string eldurTag: "button"
                property string eldurClasses: "btn primary"
                text: "Save"
            }
            Button {
                id: cancelBtn
                objectName: "cancelBtn"
                property string eldurTag: "button"
                property string eldurClasses: "btn secondary"
                text: "Cancel"
            }
        }
    }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_SELECTORS", Page.verifySelectors());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains(
            "ELDUR_OK_SELECTORS true|true|true|true|false|saveBtn|card|true|true|true|false|cancelBtn|2|1|2"
        ),
        "{output}"
    );
}

#[test]
fn qml6_dom_mutations_insert_adjacent_replace_append_prepend_before_after_clone() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("list", 1, "listBox", TargetKind::Box);

    let (output, _) = run_page(
        &resolver,
        r##"
function verifyMutations() {
    const list = document.getElementById("list");

    const mid = document.createElement("span");
    mid.id = "mid";
    mid.className = "item";
    mid.dataset.idx = "2";
    mid.textContent = "Middle";
    list.appendChild(mid);

    mid.insertAdjacentHTML("beforebegin", "<span id=\"first\" class=\"item\" data-idx=\"1\">First</span>");
    mid.insertAdjacentHTML("afterend", "<span id=\"last\" class=\"item\" data-idx=\"3\">Last</span>");

    const cloned = mid.cloneNode(true);
    cloned.id = "cloned";
    list.append(cloned);

    const head = document.createElement("span");
    head.id = "head";
    head.textContent = "Head";
    list.prepend(head);

    const beforeMid = document.createElement("span");
    beforeMid.id = "bmid";
    mid.before(beforeMid);

    const afterMid = document.createElement("span");
    afterMid.id = "amid";
    mid.after(afterMid);

    const rep = document.createElement("span");
    rep.id = "rep";
    afterMid.replaceWith(rep);

    const ids1 = Array.from(list.children).map((c) => c.id).join(",");
    const sibs = [
        list.firstChild ? list.firstChild.id : "",
        list.lastChild ? list.lastChild.id : "",
        mid.previousSibling ? mid.previousSibling.id : "",
        mid.nextSibling ? mid.nextSibling.id : ""
    ].join(",");

    const frag = document.createDocumentFragment();
    const f1 = document.createElement("span");
    f1.id = "f1";
    const f2 = document.createElement("span");
    f2.id = "f2";
    frag.appendChild(f1);
    frag.appendChild(f2);
    list.replaceChildren(frag);
    const ids2 = Array.from(list.children).map((c) => c.id).join(",");

    const f3 = document.createElement("span");
    f3.id = "f3";
    list.replaceChild(f3, f1);
    const ids3 = Array.from(list.children).map((c) => c.id).join(",");

    return [ids1, sibs, cloned.dataset.idx, cloned.textContent, ids2, ids3].join("|");
}
"##,
        r#"Item {
    id: root
    Rectangle {
        id: listBox
        objectName: "list"
        implicitHeight: 20
        Text { id: listBoxText; text: "" }
    }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_MUTATIONS", Page.verifyMutations());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains(
            "ELDUR_OK_MUTATIONS head,first,bmid,mid,rep,last,cloned|head,cloned,bmid,rep|2|Middle|f1,f2|f3,f2"
        ),
        "{output}"
    );
}

#[test]
fn qml6_focus_blur_scroll_computed_style_and_attribute_helpers() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("field", 1, "fieldInput", TargetKind::TextField)
        .with_id("box", 2, "boxRect", TargetKind::Box)
        .with_id("sel", 3, "selCombo", TargetKind::ComboBox);

    let (output, _) = run_page_allowing_unsupported(
        &resolver,
        r##"
function verifyFocusScrollStyle() {
    const field = document.getElementById("field");
    const box = document.getElementById("box");
    const sel = document.getElementById("sel");

    const focusLog = [];
    field.addEventListener("focus", () => focusLog.push("focus"));
    field.addEventListener("blur", () => focusLog.push("blur"));
    field.focus();
    const activeId = document.activeElement ? document.activeElement.id : "";
    field.blur();

    field.readOnly = true;
    field.placeholder = "Enter name";
    const toggle1 = field.toggleAttribute("data-flag");
    const toggle2 = field.toggleAttribute("data-flag");
    const toggle3 = field.toggleAttribute("data-flag", true);

    box.classList.add("alpha", "beta");
    box.classList.remove("alpha");
    const repOk = box.classList.replace("beta", "gamma");
    const togForce = box.classList.toggle("gamma", true);

    box.style.setProperty("--accent", "#ff5500");
    const customVal = box.style.getPropertyValue("--accent");
    box.style.removeProperty("--accent");
    const removedVal = box.style.getPropertyValue("--accent");
    box.style.cssText = "width: 140px; height: 60px; opacity: 0.75; border-radius: 8px";
    const cs = getComputedStyle(box);

    box.scrollIntoView();
    window.scrollTo(15, 40);
    window.scrollBy({ left: 5, top: 10 });
    box.scrollTop = 25;

    sel.selectedIndex = 1;
    const rect = box.getBoundingClientRect();

    return [
        focusLog.join(","),
        activeId,
        field.readOnly,
        field.placeholder,
        toggle1, toggle2, toggle3,
        box.className, repOk, togForce,
        customVal, removedVal,
        cs.width, cs.height, cs.opacity,
        window.scrollX, window.scrollY, window.pageXOffset, window.pageYOffset,
        box.scrollTop,
        sel.selectedIndex, sel.value,
        rect.width, rect.height, box.offsetWidth, box.clientHeight
    ].join("|");
}
"##,
        r#"Item {
    id: root
    width: 800
    height: 600
    focus: true
    TextField { id: fieldInput; objectName: "field" }
    Rectangle {
        id: boxRect
        objectName: "box"
        width: 100
        height: 50
        Text { id: boxRectText; text: "Box" }
    }
    ComboBox {
        id: selCombo
        objectName: "sel"
        model: ["One", "Two", "Three"]
    }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_FOCUS_SCROLL_STYLE", Page.verifyFocusScrollStyle());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains(
            "ELDUR_OK_FOCUS_SCROLL_STYLE focus,blur|field|true|Enter name|true|false|true|gamma|true|true|#ff5500||140px|60px|0.75|0|0|0|0|0|1|Two|140|60|140|60"
        ),
        "{output}"
    );
}

#[test]
fn qml6_browser_globals_timers_events_and_observers() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("btn", 1, "actBtn", TargetKind::Button);

    let (output, _) = run_page_allowing_unsupported(
        &resolver,
        r##"
function verifyGlobalsAndEvents(done) {
    const btn = document.getElementById("btn");
    const log = [];

    // EventTarget + typed Event constructors + stopImmediatePropagation
    const bus = new EventTarget();
    bus.addEventListener("ping", (e) => {
        log.push("bus:" + e.detail);
        e.stopImmediatePropagation();
    });
    bus.addEventListener("ping", () => log.push("bus:second"));
    bus.dispatchEvent(new CustomEvent("ping", { detail: 42 }));

    btn.addEventListener("keydown", (e) => {
        log.push("key:" + e.key + ":" + e.keyCode + ":" + e.ctrlKey);
    });
    btn.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", keyCode: 13, ctrlKey: true }));

    btn.addEventListener("click", (e) => {
        log.push("click:" + e.clientX + ":" + e.clientY + ":" + (e.currentTarget === btn || e.currentTarget._item === btn));
        e.preventDefault();
    });
    const clickRes = btn.dispatchEvent(new MouseEvent("click", { clientX: 12, clientY: 34, cancelable: true }));
    log.push("clickRes:" + clickRes);

    // hashchange & popstate
    window.addEventListener("hashchange", () => log.push("hash:" + location.hash));
    window.addEventListener("popstate", (e) => log.push("pop:" + (e.state && e.state.p)));
    location.hash = "tab1";
    history.replaceState({ p: 7 }, "", "/step7");
    history.pushState({ p: 8 }, "", "/step8");
    history.back();

    // Observers: as in a browser, observing for nothing is a TypeError.
    const mo = new MutationObserver(() => {});
    const ro = new ResizeObserver(() => {});
    const io = new IntersectionObserver(() => {});
    try {
        mo.observe(btn);
    } catch (e) {
        log.push("moOptions:" + (e instanceof TypeError));
    }
    mo.observe(btn, { attributes: true });
    ro.observe(btn);
    io.observe(btn);
    mo.disconnect();

    // Globals
    const cloned = structuredClone({ a: [1, 2] });
    const b64 = btoa("hi");
    const dec = atob(b64);
    const mq = matchMedia("(min-width: 400px)");
    const t0 = performance.now();
    const vis = document.visibilityState + ":" + document.hidden + ":" + window.devicePixelRatio;

    // setInterval + clearInterval + clipboard
    let ticks = 0;
    const cancelledId = setTimeout(() => { ticks += 100; }, 5);
    clearTimeout(cancelledId);

    navigator.clipboard.writeText("copied-text").then(() => navigator.clipboard.readText()).then((clip) => {
        const iv = setInterval(() => {
            ticks += 1;
            if (ticks === 2) {
                clearInterval(iv);
                done([
                    log.join(","),
                    cloned.a.join("+"),
                    dec,
                    mq.matches,
                    t0 >= 0,
                    vis,
                    clip,
                    ticks
                ].join("|"));
            }
        }, 5);
    });
}
"##,
        r#"Item {
    id: root
    width: 500
    height: 400
    Button { id: actBtn; objectName: "btn"; text: "Act" }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        Page.verifyGlobalsAndEvents(function(res) {
            console.log("ELDUR_OK_GLOBALS_EVENTS", res);
            Qt.quit();
        });
    }
}"#,
    );
    assert!(
        output.contains(
            "ELDUR_OK_GLOBALS_EVENTS bus:42,key:Enter:13:true,click:12:34:true,clickRes:false,hash:#tab1,pop:7,moOptions:true|1+2|hi|true|true|visible:false:1|copied-text|2"
        ),
        "{output}"
    );
}

#[test]
fn qml6_user_object_and_class_methods_are_not_hijacked_by_eldur() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default();
    let (output, _) = run_page(
        &resolver,
        r##"
class CustomWidget {
    constructor(label) {
        this.label = label;
        this.events = [];
        this.flags = {};
    }
    matches(q) { return this.label + ":matches:" + q; }
    closest(q) { return this.label + ":closest:" + q; }
    cloneNode(deep) { return this.label + ":clone:" + Boolean(deep); }
    toggleAttribute(k, force) {
        const next = force !== undefined ? Boolean(force) : !this.flags[k];
        this.flags[k] = next;
        return this.label + ":toggle:" + k + ":" + next;
    }
    addEventListener(type, fn) {
        this.events.push(type + ":" + fn());
        return this.label + ":listen:" + type;
    }
}

function invokeThroughUnknownReceiver(obj) {
    return [
        obj.matches(".item"),
        obj.closest("#root"),
        obj.cloneNode(true),
        obj.toggleAttribute("active", true),
        obj.addEventListener("custom", () => "fired")
    ].join(",");
}

function verifyUserObjects() {
    const inst = new CustomWidget("cls");
    const directRes = [
        inst.matches("a"),
        inst.closest("b"),
        inst.cloneNode(false),
        inst.toggleAttribute("pin"),
        inst.addEventListener("ready", () => "go")
    ].join(",");

    const plain = {
        matches: (q) => "plain:matches:" + q,
        closest: (q) => "plain:closest:" + q,
        cloneNode: (d) => "plain:clone:" + Boolean(d),
        toggleAttribute: (k, f) => "plain:toggle:" + k + ":" + Boolean(f),
        addEventListener: (t, fn) => "plain:listen:" + t + ":" + fn()
    };

    const dynCls = invokeThroughUnknownReceiver(inst);
    const dynPlain = invokeThroughUnknownReceiver(plain);
    return [directRes, dynCls, dynPlain, inst.events.join("+")].join("|");
}
"##,
        r#"Item {
    id: root
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_USER_OBJECTS", Page.verifyUserObjects());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains(
            "ELDUR_OK_USER_OBJECTS cls:matches:a,cls:closest:b,cls:clone:false,cls:toggle:pin:true,cls:listen:ready|cls:matches:.item,cls:closest:#root,cls:clone:true,cls:toggle:active:true,cls:listen:custom|plain:matches:.item,plain:closest:#root,plain:clone:true,plain:toggle:active:true,plain:listen:custom:fired|ready:go+custom:fired"
        ),
        "{output}"
    );
}

/// A setter that gives its receiver a new property of its own, reached by a
/// strict assignment naming the property (a class's constructor setting
/// `this.connected`, as Lit elements and WebRTC's datachannel/messaging sample
/// do): Qt 6.12.0's V4 sets the value and then throws `TypeError: Type error`.
/// Expected: Playwright's Chromium 158.0.8127.18, launched with
/// `--disable-gpu`, calling `settersAssigned()` on the same script, 3 runs.
#[test]
fn qml6_strict_assignments_through_a_setter_that_adds_a_property() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default();
    let (output, _) = run_page(
        &resolver,
        r##"
class Sample {
  constructor() {
    this.connected = false;
    this.messages = "";
  }
  set connected(v) { this._connected = v; this.log.push("connected=" + v); }
  get connected() { return this._connected; }
  set messages(v) { this._messages = v; }
  get messages() { return this._messages; }
  get log() { if (!this._log) this._log = []; return this._log; }
}
function settersAssigned() {
  "use strict";
  const s = new Sample();
  s.connected = true;
  s["messages"] = "a";
  s.messages += "b";
  const r = (s.connected = "x");
  const t = new Sample();
  t.connected = s.connected = 1;
  const plain = { set level(v) { this._level = v * 2; }, get level() { return this._level; } };
  const o = Object.create(plain);
  o.level = 4;
  return [s.connected, s.messages, r, t.connected, o.level, Object.keys(o).join("+"), s.log.join(",")].join(" ");
}
"##,
        r#"Item {
    id: root
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_SETTERS", Page.settersAssigned());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains(
            "ELDUR_SETTERS 1 ab x 1 8 _level connected=false,connected=true,connected=x,connected=1"
        ),
        "{output}"
    );
}

/// A binding a closure names before the binding's declaration, as WebRTC's
/// datachannel/filetransfer sample's `load` listener calls `readSlice`: valid,
/// but Qt 6.12.0 warns `qt.qml.usedbeforedeclared` for it. A name used
/// directly before its declaration (`tooSoon`) is the page's error, a
/// `ReferenceError`, and keeps its warning. Expected: Playwright's Chromium
/// 158.0.8127.18, launched with `--disable-gpu`, calling `laterBindings()` on
/// the same script, 3 runs.
#[test]
fn qml6_bindings_closures_name_before_their_declaration() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default();
    let (output, _) = run_page(
        &resolver,
        r##"
function laterBindings() {
  "use strict";
  const out = [];
  let offset = 0;
  const onLoad = () => {
    offset += 2;
    if (offset < 6) {
      readSlice(offset);
    }
  };
  const readSlice = o => {
    out.push("slice " + o);
    onLoad();
  };
  readSlice(0);
  const early = () => typeof later + " " + counter;
  var counter = 1;
  let later = function () { return "later"; };
  for (let i = 0; i < 2; i++) {
    const show = () => step + i;
    const step = "s";
    out.push(show());
  }
  out.push(early());
  try {
    tooSoon();
  } catch (e) {
    out.push(e.name);
  }
  const tooSoon = () => 1;
  return out.join(",");
}
"##,
        r#"Item {
    id: root
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_LATER", Page.laterBindings());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains("ELDUR_LATER slice 0,slice 2,slice 4,s0,s1,function 1,ReferenceError"),
        "{output}"
    );
    for name in ["readSlice", "step", "later", "counter"] {
        assert!(
            !output.contains(&format!("Variable \"{name}\" is used before")),
            "{output}"
        );
    }
}

#[test]
fn qml6_overflow_scroll_container_scrolltop_scrollleft_scrollto_scrollby() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("scroller", 1, "scrollBox", TargetKind::Box)
        .with_id("plainScroller", 2, "plainScrollItem", TargetKind::Box);

    let (output, _) = run_page(
        &resolver,
        r##"
function verifyElementScroll() {
    const scroller = document.getElementById("scroller");
    const plain = document.getElementById("plainScroller");
    let scrollEvents = 0;
    scroller.addEventListener("scroll", () => { scrollEvents += 1; });

    const sh = scroller.scrollHeight;
    const sw = scroller.scrollWidth;
    const ch = scroller.clientHeight;
    const cw = scroller.clientWidth;

    scroller.scrollTop = 35;
    const top1 = scroller.scrollTop;

    scroller.scrollBy({ left: 25, top: 20 });
    const top2 = scroller.scrollTop;
    const left2 = scroller.scrollLeft;

    // Clamping past max scroll (scrollHeight 160 - clientHeight 60 = 100, scrollWidth 220 - clientWidth 100 = 120)
    scroller.scrollTo(500, 500);
    const clampedTop = scroller.scrollTop;
    const clampedLeft = scroller.scrollLeft;

    // Plain clipped Item wrapper (emitted by eldur_convert when overflow: auto has no background)
    plain.scrollTo({ top: 30 });
    const plainTop = plain.scrollTop;
    const plainKidsCount = plain.children.length;

    return [
        sh, sw, ch, cw,
        top1, top2, left2,
        clampedTop, clampedLeft,
        scrollEvents,
        plainTop, plainKidsCount
    ].join("|");
}
"##,
        r#"import QtQuick
import QtQuick.Layouts

Item {
    id: root
    Rectangle {
        id: scrollBox
        objectName: "scroller"
        width: 100
        height: 60
        implicitHeight: scrollInner.implicitHeight
        clip: true
        ColumnLayout {
            id: scrollInner
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.top: parent.top
            implicitWidth: 220
            implicitHeight: 160
            spacing: 0
            Text { text: "Row 1"; Layout.preferredWidth: 220; Layout.preferredHeight: 80 }
            Text { text: "Row 2"; Layout.preferredHeight: 80 }
        }
    }
    Item {
        id: plainScrollItem
        objectName: "plainScroller"
        width: 100
        height: 50
        implicitHeight: plainInner.implicitHeight
        clip: true
        ColumnLayout {
            id: plainInner
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.top: parent.top
            implicitHeight: 120
            spacing: 0
            Rectangle { objectName: "c1"; implicitHeight: 60; Text { text: "A" } }
            Rectangle { objectName: "c2"; implicitHeight: 60; Text { text: "B" } }
        }
    }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_EL_SCROLL", Page.verifyElementScroll(), scrollInner.anchors.topMargin, scrollInner.anchors.leftMargin, plainInner.anchors.topMargin);
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains("ELDUR_OK_EL_SCROLL 160|220|60|100|35|55|25|100|120|0|30|2 -100 -120 -30"),
        "{output}"
    );
}

#[test]
fn qml6_init_base_url_resolves_relative_anchor_href_and_img_src() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("navLink", 1, "navLinkText", TargetKind::Text)
        .with_id("heroImg", 2, "heroImage", TargetKind::Image);

    let (output, _) = run_page(
        &resolver,
        r##"
function verifyBaseUrlResolution() {
    const link = document.getElementById("navLink");
    const img = document.getElementById("heroImg");

    const hrefProp = link.href;
    const hrefAttr = link.getAttribute("href");

    img.setAttribute("src", "../assets/logo.png");
    const srcProp1 = img.src;
    const srcAttr1 = img.getAttribute("src");

    img.src = "icons/check.svg";
    const srcProp2 = img.src;
    const srcAttr2 = img.getAttribute("src");

    return [hrefProp, hrefAttr, srcProp1, srcAttr1, srcProp2, srcAttr2].join("|");
}
"##,
        r#"Item {
    id: root
    Text {
        id: navLinkText
        objectName: "navLink"
        property string eldurTag: "a"
        textFormat: Text.RichText
        text: "<a href=\"docs/guide.html\">Guide</a>"
    }
    Image {
        id: heroImage
        objectName: "heroImg"
    }
    Component.onCompleted: {
        Eldur.init(root, "https://example.org/app/sub/index.html");
        if (Page.__eldur_init) Page.__eldur_init(root);
        console.log("ELDUR_OK_BASE_URL", Page.verifyBaseUrlResolution());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains(
            "ELDUR_OK_BASE_URL https://example.org/app/sub/docs/guide.html|docs/guide.html|https://example.org/app/assets/logo.png|../assets/logo.png|https://example.org/app/sub/icons/check.svg|icons/check.svg"
        ),
        "{output}"
    );
}

#[test]
fn qml6_html_collection_vs_node_list_methods_and_named_item() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("box", 1, "boxRect", TargetKind::Box)
        .with_id("firstItem", 2, "firstBtn", TargetKind::Button)
        .with_id("secondItem", 3, "secondBtn", TargetKind::Button);

    let (output, _) = run_page(
        &resolver,
        r##"
function verifyCollections() {
    const box = document.getElementById("box");
    const second = document.getElementById("secondItem");
    second.setAttribute("name", "namedSecond");

    const childrenCol = box.children;
    const byClassCol = box.getElementsByClassName("act");
    const byTagCol = box.getElementsByTagName("button");
    const qsaList = box.querySelectorAll(".act");
    const childNodesList = box.childNodes;

    const htmlCollectionHasNoForEach =
        childrenCol.forEach === undefined &&
        byClassCol.forEach === undefined &&
        byTagCol.forEach === undefined;

    const nodeListHasForEach =
        typeof qsaList.forEach === "function" &&
        typeof childNodesList.forEach === "function" &&
        typeof qsaList.item === "function" &&
        typeof childNodesList.item === "function";

    const item0 = childrenCol.item(0) ? childrenCol.item(0).id : "null";
    const itemOob = childrenCol.item(99) === null;
    const namedById = childrenCol.namedItem("firstItem") ? childrenCol.namedItem("firstItem").id : "null";
    const namedByName = byTagCol.namedItem("namedSecond") ? byTagCol.namedItem("namedSecond").id : "null";
    const propById = childrenCol.firstItem ? childrenCol.firstItem.id : "null";

    const qsaIds = [];
    qsaList.forEach((el) => qsaIds.push(el.id));
    const qsaItem1 = qsaList.item(1) ? qsaList.item(1).id : "null";

    return [
        htmlCollectionHasNoForEach,
        nodeListHasForEach,
        item0,
        itemOob,
        namedById,
        namedByName,
        propById,
        qsaIds.join(","),
        qsaItem1
    ].join("|");
}
"##,
        r#"Item {
    id: root
    Rectangle {
        id: boxRect
        objectName: "box"
        Text { id: boxRectText; text: "" }
        Column {
            Button {
                id: firstBtn
                objectName: "firstItem"
                property string eldurTag: "button"
                property string eldurClasses: "act primary"
                text: "First"
            }
            Button {
                id: secondBtn
                objectName: "secondItem"
                property string eldurTag: "button"
                property string eldurClasses: "act secondary"
                text: "Second"
            }
        }
    }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_COLLECTIONS", Page.verifyCollections());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains(
            "ELDUR_OK_COLLECTIONS true|true|firstItem|true|firstItem|secondItem|firstItem|firstItem,secondItem|secondItem"
        ),
        "{output}"
    );
}

#[test]
fn qml6_window_scroll_drives_root_flickable_with_chromium_clamping() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("target", 1, "targetBox", TargetKind::Box);

    let (output, _) = run_page(
        &resolver,
        r##"
function verifyWindowScroll() {
    let scrollEvents = 0;
    window.addEventListener("scroll", () => { scrollEvents += 1; });

    window.scrollTo(15, 40);
    const s1 = window.scrollX + "," + window.scrollY;

    window.scrollBy({ left: 5, top: 10 });
    const s2 = [window.scrollX, window.scrollY, window.pageXOffset, window.pageYOffset].join(",");

    window.scrollTo(5000, 5000);
    const sMax = window.scrollX + "," + window.scrollY;

    window.scrollTo(-50, -50);
    const sMin = window.scrollX + "," + window.scrollY;

    document.getElementById("target").scrollIntoView();
    const sInto = window.scrollX + "," + window.scrollY;

    return [s1, s2, sMax, sMin, sInto, scrollEvents].join("|");
}
"##,
        r#"import QtQuick

Item {
    id: root
    width: 800
    height: 600
    Flickable {
        id: flickable
        anchors.fill: parent
        contentWidth: page.implicitWidth
        contentHeight: page.implicitHeight
        boundsBehavior: Flickable.StopAtBounds
        Item {
            id: page
            implicitWidth: 1200
            implicitHeight: 1500
            Rectangle {
                id: targetBox
                objectName: "target"
                x: 120
                y: 340
                width: 100
                height: 50
                Text { id: targetBoxText; text: "Target" }
            }
        }
    }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_WIN_SCROLL", Page.verifyWindowScroll(), flickable.contentX, flickable.contentY);
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains("ELDUR_OK_WIN_SCROLL 15,40|20,50,20,50|400,900|0,0|0,340|0 0 340"),
        "{output}"
    );
}

#[test]
fn qml6_template_lookup_and_fallback_chain_with_single_warning() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("todo-list", 1, "todoList", TargetKind::Box)
        .with_id("other-box", 2, "otherBox", TargetKind::Box);

    let (output, _) = run_page(
        &resolver,
        r##"
function verifyTemplateLookup() {
    const todoList = document.getElementById("todo-list");
    const otherBox = document.getElementById("other-box");

    // Step 1 exact hit: classes filtered by eldurStyledClasses ("extra" ignored) and sorted ("done", "todo-item")
    const li = document.createElement("li");
    li.className = "todo-item extra done";
    const cb = document.createElement("input");
    cb.setAttribute("type", "checkbox");
    cb.className = "toggle";
    li.appendChild(cb);
    todoList.appendChild(li);

    // Step 2 fallback (tag.classes@*): span.badge@todoList -> span.badge@*
    const badge1 = document.createElement("span");
    badge1.className = "badge";
    todoList.appendChild(badge1);
    // Second miss of the same exact key must NOT warn a second time.
    const badge2 = document.createElement("span");
    badge2.className = "badge";
    todoList.appendChild(badge2);

    // Step 3 fallback (tag@context): span.unknown-styled@todoList -> span@todoList
    const sCtx = document.createElement("span");
    sCtx.className = "unknown-styled";
    todoList.appendChild(sCtx);

    // Step 4 fallback (tag@*): p.unknown-styled@otherBox -> p@*
    const pStar = document.createElement("p");
    pStar.className = "unknown-styled";
    otherBox.appendChild(pStar);

    // Step 5 fallback (generic source): div.unknown-styled@todoList -> generic
    const divGen1 = document.createElement("div");
    divGen1.className = "unknown-styled";
    todoList.appendChild(divGen1);
    const divGen2 = document.createElement("div");
    divGen2.className = "unknown-styled";
    todoList.appendChild(divGen2);

    return [
        li._item.eldurTemplate,
        li._item.eldurClasses,
        cb._item.eldurTemplate,
        badge1._item.eldurTemplate,
        badge2._item.eldurTemplate,
        sCtx._item.eldurTemplate,
        pStar._item.eldurTemplate,
        divGen1._item.eldurTemplate || "generic",
        divGen1.tagName
    ].join("|");
}
"##,
        r#"import QtQuick
import QtQuick.Layouts

Item {
    id: root
    readonly property var eldurStyledClasses: ["badge", "done", "todo-item", "toggle", "unknown-styled"]
    readonly property var eldurTemplates: ({
        "li.done.todo-item@todoList": eldurT_li_exact,
        "input[type=checkbox].toggle@eldurT_li_exact": eldurT_input_cb,
        "span.badge@*": eldurT_span_star,
        "span@todoList": eldurT_span_ctx,
        "p@*": eldurT_p_star
    })

    Component {
        id: eldurT_li_exact
        RowLayout {
            property string eldurTag: "li"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_li_exact"
            property bool cls_done: false
        }
    }
    Component {
        id: eldurT_input_cb
        CheckBox {
            property string eldurTag: "input"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_input_cb"
        }
    }
    Component {
        id: eldurT_span_star
        Text {
            property string eldurTag: "span"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_span_star"
        }
    }
    Component {
        id: eldurT_span_ctx
        Text {
            property string eldurTag: "span"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_span_ctx"
        }
    }
    Component {
        id: eldurT_p_star
        Text {
            property string eldurTag: "p"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_p_star"
        }
    }

    ColumnLayout {
        id: todoList
        objectName: "todo-list"
        property string eldurTag: "ul"
        property string eldurKey: "todoList"
    }
    ColumnLayout {
        id: otherBox
        objectName: "other-box"
        property string eldurTag: "div"
        property string eldurKey: "otherBox"
    }

    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_LOOKUP", Page.verifyTemplateLookup());
        Qt.quit();
    }
}"#,
    );

    assert!(
        output.contains("ELDUR_OK_LOOKUP eldurT_li_exact|todo-item extra done|eldurT_input_cb|eldurT_span_star|eldurT_span_star|eldurT_span_ctx|eldurT_p_star|generic|DIV"),
        "{output}"
    );
    assert_eq!(
        output
            .matches("no style template for li.done.todo-item@todoList")
            .count(),
        0,
        "{output}"
    );
    assert_eq!(
        output
            .matches("eldur: no style template for span.badge@todoList; using span.badge@*")
            .count(),
        1,
        "{output}"
    );
    assert_eq!(
        output
            .matches(
                "eldur: no style template for span.unknown-styled@todoList; using span@todoList"
            )
            .count(),
        1,
        "{output}"
    );
    assert_eq!(
        output
            .matches("eldur: no style template for p.unknown-styled@otherBox; using p@*")
            .count(),
        1,
        "{output}"
    );
    assert_eq!(
        output
            .matches("eldur: no style template for div.unknown-styled@todoList; using generic")
            .count(),
        1,
        "{output}"
    );
}

#[test]
fn qml6_template_rematerialisation_preserves_state_children_listeners_and_order() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("todo-list", 1, "todoList", TargetKind::Box);

    let (output, _) = run_page(
        &resolver,
        r##"
function verifyRematerialisation() {
    const todoList = document.getElementById("todo-list");
    const events = [];

    const first = document.createElement("li");
    first.id = "first";
    first.className = "todo-item";

    const li = document.createElement("li");
    li.className = "todo-item";
    li.id = "item-1";
    li.dataset.index = "42";
    li.style.opacity = "0.85";
    li.addEventListener("click", () => { events.push("li:" + li._item.eldurTemplate); });

    const cb = document.createElement("input");
    cb.addEventListener("change", () => { events.push("cb:" + cb.checked); });
    cb.type = "checkbox";
    cb.checked = true;
    cb.disabled = true;

    const label = document.createElement("span");
    label.className = "todo-text";
    label.textContent = "Buy oat milk";
    label.style.width = "140px";
    label.addEventListener("click", () => { events.push("label:" + label.textContent); });

    const note = document.createElement("input");
    note.value = "urgent";
    note.readOnly = true;

    li.appendChild(cb);
    li.appendChild(note);
    li.insertBefore(label, note);

    const last = document.createElement("li");
    last.id = "last";
    last.className = "todo-item";

    todoList.appendChild(first);
    todoList.appendChild(li);
    todoList.appendChild(last);

    const initialTemplates = [
        li._item.eldurTemplate,
        cb._item.eldurTemplate,
        label._item.eldurTemplate,
        note._item.eldurTemplate
    ].join(",");

    const childTagsBefore = Array.from(li.children).map((c) => c.tagName).join(",");
    const wrapperStable = (todoList.children[1] === li) && (li.children[0] === cb) && (li.children[1] === label) && (li.children[2] === note);

    // Fire listeners after initial connection rematerialisation
    li.click();
    cb._item.toggled();
    label.click();

    // Same-template class change: updates cls_done and eldurClasses without swapping _item
    const itemBeforeSame = li._item;
    li.classList.add("done");
    const sameItemKept = (li._item === itemBeforeSame);
    const clsAfterAdd = li.className + ":" + li._item.eldurClasses + ":" + li._item.cls_done;

    // Form-change class change: switches from eldurT_li_0 to eldurT_li_card in place
    li.classList.replace("todo-item", "card-item");
    const afterSwapTemplate = li._item.eldurTemplate;
    const clsAfterReplace = li.className + ":" + li._item.eldurClasses + ":" + li._item.cls_done;
    const childTagsAfter = Array.from(li.children).map((c) => c.tagName).join(",");
    const childTemplatesAfter = [cb._item.eldurTemplate, label._item.eldurTemplate, note._item.eldurTemplate].join(",");
    const listOrder = Array.from(todoList.children).map((c) => c.id).join(",");

    // Fire listener again on the newly swapped card item
    li.click();

    const stateCheck = [
        li.id,
        li.dataset.index,
        Math.round(li._item.opacity * 100),
        cb.checked,
        cb.disabled,
        label.textContent,
        label._item.width,
        note.value,
        note.readOnly
    ].join(",");

    return [
        initialTemplates,
        childTagsBefore,
        wrapperStable,
        sameItemKept,
        clsAfterAdd,
        afterSwapTemplate,
        clsAfterReplace,
        childTagsAfter,
        childTemplatesAfter,
        listOrder,
        stateCheck,
        events.join(";")
    ].join("|");
}
"##,
        r#"import QtQuick
import QtQuick.Layouts

Item {
    id: root
    readonly property var eldurStyledClasses: ["card-item", "done", "todo-item", "todo-text"]
    readonly property var eldurTemplates: ({
        "li.todo-item@todoList": eldurT_li_0,
        "li.done.todo-item@todoList": eldurT_li_0,
        "li.card-item.done@todoList": eldurT_li_card,
        "input[type=checkbox]@eldurT_li_0": eldurT_input_cb,
        "input[type=checkbox]@eldurT_li_card": eldurT_input_cb,
        "span.todo-text@eldurT_li_0": eldurT_span_text,
        "span.todo-text@eldurT_li_card": eldurT_span_text_card,
        "input@eldurT_li_0": eldurT_input_text,
        "input@eldurT_li_card": eldurT_input_text
    })

    Component {
        id: eldurT_li_0
        RowLayout {
            property string eldurTag: "li"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_li_0"
            property bool cls_done: false
        }
    }
    Component {
        id: eldurT_li_card
        ColumnLayout {
            property string eldurTag: "li"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_li_card"
            property bool cls_done: false
        }
    }
    Component {
        id: eldurT_input_cb
        CheckBox {
            property string eldurTag: "input"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_input_cb"
        }
    }
    Component {
        id: eldurT_span_text
        Text {
            property string eldurTag: "span"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_span_text"
        }
    }
    Component {
        id: eldurT_span_text_card
        Text {
            property string eldurTag: "span"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_span_text_card"
        }
    }
    Component {
        id: eldurT_input_text
        TextField {
            property string eldurTag: "input"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_input_text"
        }
    }

    ColumnLayout {
        id: todoList
        objectName: "todo-list"
        property string eldurTag: "ul"
        property string eldurKey: "todoList"
    }

    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_REMAT", Page.verifyRematerialisation());
        Qt.quit();
    }
}"#,
    );

    assert!(
        output.contains(
            "ELDUR_OK_REMAT eldurT_li_0,eldurT_input_cb,eldurT_span_text,eldurT_input_text|INPUT,SPAN,INPUT|true|true|todo-item done:todo-item done:true|eldurT_li_card|card-item done:card-item done:true|INPUT,SPAN,INPUT|eldurT_input_cb,eldurT_span_text_card,eldurT_input_text|first,item-1,last|item-1,42,85,true,true,Buy oat milk,140,urgent,true|li:eldurT_li_0;cb:true;label:Buy oat milk;li:eldurT_li_0;li:eldurT_li_card"
        ),
        "{output}"
    );
}

#[test]
fn qml6_template_eldur_up_n_tracks_ancestor_classes_and_parent_rematerialisation() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("todo-list", 1, "todoList", TargetKind::Box)
        .with_id("archive-list", 2, "archiveList", TargetKind::Box);

    let (output, _) = run_page(
        &resolver,
        r##"
function verifyUpPointers() {
    const todoList = document.getElementById("todo-list");
    const archiveList = document.getElementById("archive-list");

    const li = document.createElement("li");
    li.className = "todo-item";
    const wrapDiv = document.createElement("div");
    wrapDiv.className = "wrap";
    const leaf = document.createElement("span");
    leaf.className = "todo-text";
    leaf.textContent = "Nested item";

    wrapDiv.appendChild(leaf);
    li.appendChild(wrapDiv);
    todoList.appendChild(li);

    const upInitialOk = (wrapDiv._item.eldurUp1 === li._item)
        && (leaf._item.eldurUp1 === wrapDiv._item)
        && (leaf._item.eldurUp2 === li._item);
    const strike0 = leaf._item.font.strikeout;
    const bold0 = leaf._item.font.bold;

    // Toggling class on grandparent (eldurUp2) and parent (eldurUp1)
    li.classList.toggle("done");
    wrapDiv.classList.toggle("highlighted");
    const strike1 = leaf._item.font.strikeout;
    const bold1 = leaf._item.font.bold;

    // Form change on grandparent li swaps li._item; eldurUp1 and eldurUp2 must update to new li._item
    li.classList.replace("todo-item", "card-item");
    const upAfterSwapOk = (wrapDiv._item.eldurUp1 === li._item)
        && (leaf._item.eldurUp1 === wrapDiv._item)
        && (leaf._item.eldurUp2 === li._item)
        && (li._item.eldurTemplate === "eldurT_li_card");
    li.classList.toggle("done");
    const strike2 = leaf._item.font.strikeout;

    // Detaching does not rematerialise; reinserting into archiveList rematerialises for new context
    li.remove();
    const whileDetached = li._item.eldurTemplate;
    archiveList.appendChild(li);
    const afterReinsert = li._item.eldurTemplate;
    const upAfterReinsertOk = (wrapDiv._item.eldurUp1 === li._item) && (leaf._item.eldurUp2 === li._item);

    return [
        upInitialOk,
        strike0,
        bold0,
        strike1,
        bold1,
        upAfterSwapOk,
        strike2,
        whileDetached,
        afterReinsert,
        upAfterReinsertOk
    ].join("|");
}
"##,
        r#"import QtQuick
import QtQuick.Layouts

Item {
    id: root
    readonly property var eldurStyledClasses: ["card-item", "done", "highlighted", "todo-item", "todo-text", "wrap"]
    readonly property var eldurTemplates: ({
        "li.todo-item@todoList": eldurT_li_0,
        "li.done.todo-item@todoList": eldurT_li_0,
        "li.card-item@todoList": eldurT_li_card,
        "li.card-item.done@todoList": eldurT_li_card,
        "li.card-item@archiveList": eldurT_li_archive,
        "div.wrap@*": eldurT_div_wrap,
        "div.highlighted.wrap@*": eldurT_div_wrap,
        "span.todo-text@eldurT_div_wrap": eldurT_span_leaf
    })

    Component {
        id: eldurT_li_0
        RowLayout {
            property string eldurTag: "li"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_li_0"
            property bool cls_done: false
        }
    }
    Component {
        id: eldurT_li_card
        ColumnLayout {
            property string eldurTag: "li"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_li_card"
            property bool cls_done: false
        }
    }
    Component {
        id: eldurT_li_archive
        RowLayout {
            property string eldurTag: "li"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_li_archive"
            property bool cls_done: false
        }
    }
    Component {
        id: eldurT_div_wrap
        RowLayout {
            property string eldurTag: "div"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_div_wrap"
            property bool cls_highlighted: false
            property Item eldurUp1: null
        }
    }
    Component {
        id: eldurT_span_leaf
        Text {
            property string eldurTag: "span"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_span_leaf"
            property Item eldurUp1: null
            property Item eldurUp2: null
            font.bold: Boolean(eldurUp1 && eldurUp1.cls_highlighted)
            font.strikeout: Boolean(eldurUp2 && eldurUp2.cls_done)
        }
    }

    ColumnLayout {
        id: todoList
        objectName: "todo-list"
        property string eldurTag: "ul"
        property string eldurKey: "todoList"
    }
    ColumnLayout {
        id: archiveList
        objectName: "archive-list"
        property string eldurTag: "ul"
        property string eldurKey: "archiveList"
    }

    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_UP_N", Page.verifyUpPointers());
        Qt.quit();
    }
}"#,
    );

    assert!(
        output.contains(
            "ELDUR_OK_UP_N true|false|false|true|true|true|false|eldurT_li_card|eldurT_li_archive|true"
        ),
        "{output}"
    );
}

#[test]
fn qml6_template_no_behavior_on_insertion_and_behavior_animates_on_toggle() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("todo-list", 1, "todoList", TargetKind::Box);

    let (output, _) = run_page(
        &resolver,
        r##"
function startBehaviorTest() {
    const todoList = document.getElementById("todo-list");
    const li = document.createElement("li");
    li.className = "todo-item done";
    todoList.appendChild(li);

    // On insertion, initial properties passed to createObject must NOT trigger Behavior:
    // opacity is immediately 0.4, not 1.0.
    const opacityOnInsert = li._item.opacity.toFixed(2);

    // Toggling class after insertion MUST trigger Behavior:
    // synchronously after toggle, opacity is still at 0.4 (animating towards 1.0),
    // and reaches 1.0 after the 100ms animation finishes.
    li.classList.remove("done");
    const opacitySyncAfterToggle = li._item.opacity.toFixed(2);

    setTimeout(() => {
        const opacityAfterAnim = li._item.opacity.toFixed(2);
        console.log("ELDUR_OK_BEHAVIOR", [opacityOnInsert, opacitySyncAfterToggle, opacityAfterAnim].join("|"));
        Qt.quit();
    }, 220);
}
"##,
        r#"import QtQuick
import QtQuick.Layouts

Item {
    id: root
    readonly property var eldurStyledClasses: ["done", "todo-item"]
    readonly property var eldurTemplates: ({
        "li.todo-item@todoList": eldurT_li_anim,
        "li.done.todo-item@todoList": eldurT_li_anim
    })

    Component {
        id: eldurT_li_anim
        RowLayout {
            property string eldurTag: "li"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_li_anim"
            property bool cls_done: false
            opacity: cls_done ? 0.4 : 1.0
            Behavior on opacity { NumberAnimation { duration: 100 } }
        }
    }

    ColumnLayout {
        id: todoList
        objectName: "todo-list"
        property string eldurTag: "ul"
        property string eldurKey: "todoList"
    }

    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        Page.startBehaviorTest();
    }
}"#,
    );

    assert!(
        output.contains("ELDUR_OK_BEHAVIOR 0.40|0.40|1.00"),
        "{output}"
    );
}

// Expected values recorded from headless Chromium (Playwright) serving:
//   <!DOCTYPE html><html><body>
//     <div id="sec-a" class="panel item"><p id="p-1" class="item lead">Alpha</p><button id="btn-1" class="item action">One</button></div>
//     <div id="sec-b" class="panel"><p id="p-2" class="item">Beta</p></div>
//   </body></html>
// at https://example.com/page1.html:
//   querySelectorAll(".item").length === 4
//   Array.from(querySelectorAll(".item"), el => el.id) === ["sec-a", "p-1", "btn-1", "p-2"]
//   querySelectorAll(".panel .item").length === 3
//   Array.from(querySelectorAll(".panel .item"), el => el.id) === ["p-1", "btn-1", "p-2"]
//   getElementsByClassName("item").length === 4
//   Array.from(getElementsByClassName("item"), el => el.id) === ["sec-a", "p-1", "btn-1", "p-2"]
//   getElementsByClassName("panel").length === 2
//   getElementsByTagName("p").length === 2
//   Array.from(getElementsByTagName("p"), el => el.id) === ["p-1", "p-2"]
//   getElementsByTagName("div").length === 2
//   getElementsByTagName("button").length === 1
//   document.body.children.length === 2
//   getElementById("sec-a").nextElementSibling.id === "sec-b"
//   getElementById("sec-b").previousElementSibling.id === "sec-a"
//   getElementById("sec-a").textContent === "AlphaOne"
#[test]
fn qml6_flickable_root_query_selector_all_and_tag_class_collections_visit_once() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default();

    let (output, _) = run_page(
        &resolver,
        r##"
function verifyFlickableTraversal() {
    const dot = ".";
    const qsaItem = document.querySelectorAll(dot + "item");
    const qsaNested = document.querySelectorAll(dot + "panel " + dot + "item");
    const byClassItem = document.getElementsByClassName("item");
    const byClassPanel = document.getElementsByClassName("panel");
    const byTagP = document.getElementsByTagName("p");
    const byTagDiv = document.getElementsByTagName("div");
    const byTagBtn = document.getElementsByTagName("button");
    const secA = document.getElementById("sec-a");
    const secB = document.getElementById("sec-b");

    return [
        qsaItem.length,
        Array.from(qsaItem, (el) => el.id).join(","),
        qsaNested.length,
        Array.from(qsaNested, (el) => el.id).join(","),
        byClassItem.length,
        Array.from(byClassItem, (el) => el.id).join(","),
        byClassPanel.length,
        byTagP.length,
        Array.from(byTagP, (el) => el.id).join(","),
        byTagDiv.length,
        byTagBtn.length,
        document.body.children.length,
        secA.nextElementSibling.id,
        secB.previousElementSibling.id,
        document.getElementById("p-1").textContent
    ].join("|");
}
"##,
        r#"import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

Flickable {
    id: root
    width: 800
    height: 600
    contentWidth: col.implicitWidth
    contentHeight: col.implicitHeight

    ColumnLayout {
        id: col
        Rectangle {
            id: secA
            objectName: "sec-a"
            property string eldurTag: "div"
            property string eldurClasses: "panel item"
            ColumnLayout {
                Text {
                    id: p1
                    objectName: "p-1"
                    property string eldurTag: "p"
                    property string eldurClasses: "item lead"
                    text: "Alpha"
                }
                Button {
                    id: btn1
                    objectName: "btn-1"
                    property string eldurTag: "button"
                    property string eldurClasses: "item action"
                    text: "One"
                }
            }
        }
        Rectangle {
            id: secB
            objectName: "sec-b"
            property string eldurTag: "div"
            property string eldurClasses: "panel"
            ColumnLayout {
                Text {
                    id: p2
                    objectName: "p-2"
                    property string eldurTag: "p"
                    property string eldurClasses: "item"
                    text: "Beta"
                }
            }
        }
    }

    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_FLICKABLE_WALK", Page.verifyFlickableTraversal());
        Qt.quit();
    }
}"#,
    );

    assert!(
        output.contains(
            "ELDUR_OK_FLICKABLE_WALK 4|sec-a,p-1,btn-1,p-2|3|p-1,btn-1,p-2|4|sec-a,p-1,btn-1,p-2|2|2|p-1,p-2|2|1|2|sec-b|sec-a|Alpha"
        ),
        "{output}"
    );
}

// Expected values recorded from headless Chromium (Playwright) serving:
//   <!DOCTYPE html><html><head><base href="../api/v2/"></head><body>
//     <a id="rel" href="users/list.json">Users</a>
//     <a id="up" href="../v1/ping">Ping</a>
//     <a id="root" href="/status">Status</a>
//   </body></html>
// at https://example.com/docs/guide/index.html:
//   location.href === "https://example.com/docs/guide/index.html"
//   location.pathname === "/docs/guide/index.html"
//   document.baseURI === "https://example.com/docs/api/v2/"
//   rel.href === "https://example.com/docs/api/v2/users/list.json"
//   rel.getAttribute("href") === "users/list.json"
//   up.href === "https://example.com/docs/api/v1/ping"
//   root.href === "https://example.com/status"
//   new URL("items/42", document.baseURI).href === "https://example.com/docs/api/v2/items/42"
#[test]
fn qml6_base_href_keeps_location_href_as_document_url_and_resolves_base_uri_and_relative_anchor() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default();

    let (output, _) = run_page_allowing_unsupported(
        &resolver,
        r##"
function verifyBaseAndLocation() {
    const rel = document.createElement("a");
    rel.setAttribute("href", "users/list.json");
    const up = document.createElement("a");
    up.setAttribute("href", "../v1/ping");
    const rootLink = document.createElement("a");
    rootLink.setAttribute("href", "/status");
    const viaUrlCtor = new URL("items/42", document.baseURI).href;

    return [
        location.href,
        location.pathname,
        document.baseURI,
        rel.href,
        rel.getAttribute("href"),
        up.href,
        rootLink.href,
        viaUrlCtor
    ].join("|");
}
"##,
        r#"import QtQuick

Item {
    id: root
    property string documentUrl: ""
    property string baseUrl: "https://example.com/docs/guide/index.html"

    Item {
        id: baseElem
        property string eldurTag: "base"
        property string href: "../api/v2/"
    }

    Component.onCompleted: {
        // 1. With a <base href="../api/v2/"> element in the tree and baseUrl as the document URL
        (Page.__eldur_init || Eldur.init)(root);
        const withBaseElem = Page.verifyBaseAndLocation();

        // 2. With root.documentUrl and root.baseUrl kept apart on root (without <base> element)
        baseElem.parent = null;
        root.documentUrl = "https://example.com/docs/guide/index.html";
        root.baseUrl = "https://example.com/docs/api/v2/";
        Eldur.init(root);
        const withRootProps = Page.verifyBaseAndLocation();

        console.log("ELDUR_OK_BASE_URL", withBaseElem + "||" + (withBaseElem === withRootProps));
        Qt.quit();
    }
}"#,
    );

    assert!(
        output.contains(
            "ELDUR_OK_BASE_URL https://example.com/docs/guide/index.html|/docs/guide/index.html|https://example.com/docs/api/v2/|https://example.com/docs/api/v2/users/list.json|users/list.json|https://example.com/docs/api/v1/ping|https://example.com/status|https://example.com/docs/api/v2/items/42||true"
        ),
        "{output}"
    );
}

/// `innerHTML` and `insertAdjacentHTML` on a box make their elements the way
/// `createElement` does, so they go through the registry (§6.7): nested
/// elements take the template of their context, `innerHTML` replaces the
/// children, and a class change rematerialises as for created elements.
#[test]
fn qml6_inner_html_and_insert_adjacent_html_materialise_through_templates() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("list", 1, "list", TargetKind::Box);

    let (output, out) = run_page(
        &resolver,
        r##"
function summary() {
    const items = document.getElementById("list").children;
    return Array.prototype.map.call(items, function (li) {
        const span = li.querySelector("span");
        return li._item.eldurTemplate + ":" + li.className + ":"
            + (span ? span._item.eldurTemplate + "=" + span.textContent : "-");
    }).join(",");
}
function verifyMarkup() {
    const list = document.getElementById("list");
    const old = document.createElement("li");
    old.className = "item";
    list.appendChild(old);
    list.innerHTML = '<li class="item"><span class="label">One</span></li>'
        + '<li class="item done"><span class="label">Two &amp; more</span></li>';
    const first = summary();
    list.insertAdjacentHTML("beforeend", '<li class="item"><span class="label">Three</span></li>');
    list.insertAdjacentHTML("afterbegin", '<li class="item"><span class="label">Zero</span></li>');
    const second = summary();
    list.children[0].classList.add("done");
    const third = summary();
    list.innerHTML = "";
    return [first, second, third, list.children.length].join("|");
}
"##,
        r#"import QtQuick
import QtQuick.Layouts

Item {
    id: root
    readonly property var eldurStyledClasses: ["done", "item", "label"]
    readonly property var eldurTemplates: ({
        "li.item@list": eldurT_li_0,
        "li.done.item@list": eldurT_li_1,
        "span.label@eldurT_li_0": eldurT_span_2,
        "span.label@eldurT_li_1": eldurT_span_3
    })

    Component {
        id: eldurT_li_0
        RowLayout {
            property string eldurTag: "li"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_li_0"
        }
    }
    Component {
        id: eldurT_li_1
        RowLayout {
            property string eldurTag: "li"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_li_1"
        }
    }
    Component {
        id: eldurT_span_2
        Text {
            property string eldurTag: "span"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_span_2"
        }
    }
    Component {
        id: eldurT_span_3
        Text {
            property string eldurTag: "span"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_span_3"
        }
    }

    ColumnLayout {
        id: list
        objectName: "list"
        property string eldurTag: "ul"
        property string eldurKey: "list"
    }

    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_MARKUP", Page.verifyMarkup());
        Qt.quit();
    }
}"#,
    );

    assert!(
        output.contains(
            "ELDUR_OK_MARKUP \
             eldurT_li_0:item:eldurT_span_2=One,eldurT_li_1:item done:eldurT_span_3=Two & more|\
             eldurT_li_0:item:eldurT_span_2=Zero,eldurT_li_0:item:eldurT_span_2=One,\
             eldurT_li_1:item done:eldurT_span_3=Two & more,eldurT_li_0:item:eldurT_span_2=Three|\
             eldurT_li_1:item done:eldurT_span_3=Zero,eldurT_li_0:item:eldurT_span_2=One,\
             eldurT_li_1:item done:eldurT_span_3=Two & more,eldurT_li_0:item:eldurT_span_2=Three|0"
        ),
        "{output}\n{}",
        out.page_js
    );
    assert!(!output.contains("no style template"), "{output}");
    assert!(!output.contains("unsupported"), "{output}");
}

#[test]
fn qml6_created_text_nodes_take_the_line_text_run() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("list", 1, "list", TargetKind::Box);

    let (output, out) = run_page(
        &resolver,
        r##"
function describe(item) {
    return (item.eldurTag || "run") + "=" + JSON.stringify(item.text) + "/" + item.color;
}
function verifyRuns() {
    const list = document.getElementById("list");
    const li = document.createElement("li");
    li.className = "item";
    const label = document.createElement("span");
    label.className = "label";
    label.textContent = "First";
    li.appendChild(label);
    const by = document.createTextNode(" by ");
    li.appendChild(by);
    const who = document.createElement("strong");
    who.textContent = "Ada";
    li.appendChild(who);
    list.appendChild(li);
    const line = li._item.children[0];
    const first = Array.prototype.map.call(line.children, describe).join(",");
    const read = by.textContent;
    by.textContent = " and ";
    const second = describe(line.children[1]) + "|" + by.textContent;
    return [first, read, second, line.children.length].join("|");
}
"##,
        r##"import QtQuick

Item {
    id: root
    readonly property var eldurStyledClasses: ["item", "label"]
    readonly property var eldurTemplates: ({
        "li.item@list": eldurT_li_0,
        "span.label@eldurT_li_0": eldurT_span_1,
        "strong@eldurT_li_0": eldurT_strong_2
    })

    Component {
        id: eldurT_li_0
        Item {
            property string eldurTag: "li"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_li_0"
            width: 400
            height: line.height
            Flow {
                id: line
                readonly property Component eldurTextRun: lineRun
                width: parent.width
                spacing: 0
                Component {
                    id: lineRun
                    Text { color: "#868e96" }
                }
            }
        }
    }
    Component {
        id: eldurT_span_1
        Text {
            property string eldurTag: "span"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_span_1"
            color: "#2b8a3e"
        }
    }
    Component {
        id: eldurT_strong_2
        Text {
            property string eldurTag: "strong"
            property string eldurClasses: ""
            property string eldurTemplate: "eldurT_strong_2"
            color: "#1f2430"
            font.weight: 700
        }
    }

    Column {
        id: list
        objectName: "list"
        property string eldurTag: "ul"
        property string eldurKey: "list"
    }

    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_RUNS", Page.verifyRuns());
        Qt.quit();
    }
}"##,
    );

    assert!(
        output.contains(
            "ELDUR_OK_RUNS \
             span=\"First\"/#2b8a3e,run=\"\u{a0}by\u{a0}\"/#868e96,strong=\"Ada\"/#1f2430| by |\
             run=\"\u{a0}and\u{a0}\"/#868e96| and |3"
        ),
        "{output}\n{}",
        out.page_js
    );
    assert!(!output.contains("no style template"), "{output}");
    assert!(!output.contains("unsupported"), "{output}");
}

// What `glyphs` in these pages reads: every item below that has a `renderType`.
const GLYPHS_QML: &str = r#"
    function glyphs(item) {
        var out = typeof item.renderType === "number" ? [item.renderType] : [];
        for (var i = 0; i < item.children.length; ++i) {
            out = out.concat(glyphs(item.children[i]));
        }
        return out;
    }
"#;

fn glyph_page(script: &str, body: &str, report: &str) -> String {
    let resolver = FakeResolver::default().with_id("box", 1, "box", TargetKind::Box);
    let main = format!(
        r#"Item {{
    id: root
    {GLYPHS_QML}
    Item {{ id: box; objectName: "box" }}
    {body}
    Component.onCompleted: {{
        (Page.__eldur_init || Eldur.init)(root);
        Page.start();
        {report}
        Qt.quit();
    }}
}}"#
    );
    run_page(&resolver, script, &main).0
}

#[test]
fn created_text_asks_for_native_glyphs() {
    if !has_binary("qml6") {
        eprintln!("skipping created text test: qml6 not on PATH");
        return;
    }
    let output = glyph_page(
        r#"
function make(tag, type) {
    var el = document.createElement(tag);
    if (type) { el.type = type; }
    document.querySelector('#box').appendChild(el);
    return el;
}
function start() {
    ["span", "p", "label", "h1", "h2", "h3", "a", "textarea", "button"].forEach(function(t) { make(t); });
    ["text", "number", "submit", "button", "reset", "checkbox"].forEach(function(t) { make("input", t); });
    var box = document.querySelector('#box');
    box.appendChild(document.createTextNode("node"));
    box.insertAdjacentHTML("beforeend", "<span>a</span><button>b</button><input type=\"text\">");
    box.appendChild(make("span").cloneNode(true));
    var inner = document.createElement("div");
    box.appendChild(inner);
    inner.innerHTML = "<p>c</p><button>d</button>";
}
"#,
        "",
        r#"var seen = [];
        for (var i = 0; i < box.children.length; ++i) {
            seen.push(glyphs(box.children[i]).join("+"));
        }
        console.log("ELDUR_GLYPHS", seen.join(","));"#,
    );
    // In the order made. A field or area counts twice: its placeholder is a
    // text item of its own. The `<div>` holds its `<p>` and `<button>`.
    let expected = [
        "1,1,1,1,1,1,1", // span p label h1 h2 h3 a
        "1+1,1",         // textarea button
        "1+1,1,1,1,1,1", // input: text number submit button reset checkbox
        "1",             // text node
        "1,1,1+1",       // insertAdjacentHTML: span button input
        "1,1",           // span and its clone
        "1+1",           // innerHTML
    ]
    .join(",");
    assert!(
        output.contains(&format!("ELDUR_GLYPHS {expected}\n")),
        "{output}"
    );
    assert!(!output.contains("Error"), "{output}");
}

#[test]
fn created_button_label_follows_the_button() {
    if !has_binary("qml6") {
        eprintln!("skipping created button test: qml6 not on PATH");
        return;
    }
    let output = glyph_page(
        r#"
var button;
var input;
function start() {
    var box = document.querySelector('#box');
    button = document.createElement("button");
    box.appendChild(button);
    button.textContent = "Go";
    input = document.createElement("input");
    input.type = "submit";
    box.appendChild(input);
    input.value = "Send";
}
function setLong() { button.textContent = "A much longer label"; }
function disable() { button.disabled = true; }
function red() { button.style.color = "red"; }
"#,
        "",
        r#"var made = box.children[0];
        var label = made.contentItem;
        var before = made.implicitWidth;
        var first = label.text;
        Page.setLong();
        var longer = made.implicitWidth > before;
        var enabledColor = String(label.color);
        Page.disable();
        console.log("ELDUR_LABEL", first, label.text, longer, made.enabled, enabledColor,
            Qt.colorEqual(label.color, made.palette.buttonText),
            box.children[1].contentItem.text, label.renderType,
            label.horizontalAlignment === Text.AlignHCenter);
        Page.red();
        console.log("ELDUR_RED", String(label.color));"#,
    );
    assert!(
        output.contains("ELDUR_LABEL Go A much longer label true false #000000 true Send 1 true"),
        "{output}"
    );
    assert!(output.contains("ELDUR_RED #ff0000"), "{output}");
}

#[test]
fn text_inserted_under_a_scale_or_rotation_keeps_qt_glyphs() {
    if !has_binary("qml6") {
        eprintln!("skipping turned text test: qml6 not on PATH");
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("box", 1, "box", TargetKind::Box)
        .with_id("rotated", 2, "rotated", TargetKind::Box)
        .with_id("scaled", 3, "scaled", TargetKind::Box)
        .with_id("turned", 4, "turned", TargetKind::Box)
        .with_id("moved", 5, "moved", TargetKind::Box)
        .with_id("still", 6, "still", TargetKind::Box)
        .with_id("typed", 7, "typed", TargetKind::Box);
    let script = r#"
var built;
function start() {
    document.querySelector('#rotated').appendChild(document.createElement("span"));
    document.querySelector('#scaled').appendChild(document.createElement("button"));
    document.querySelector('#turned').appendChild(document.createTextNode("x"));
    // Built whole, then connected: the check sees it only at the last step.
    built = document.createElement("div");
    built.appendChild(document.createElement("textarea"));
    document.querySelector('#rotated').appendChild(built);
    document.querySelector('#moved').appendChild(document.createElement("p"));
    document.querySelector('#still').appendChild(document.createElement("span"));
    // Connected first: a new type makes a new control in its place.
    var input = document.createElement("input");
    document.querySelector('#typed').appendChild(input);
    input.type = "number";
}
function moveOut() { document.querySelector('#box').appendChild(built); }
"#;
    let main = format!(
        r#"Item {{
    id: root
    {GLYPHS_QML}
    Item {{ id: box; objectName: "box" }}
    Item {{ rotation: 30; Item {{ id: rotated; objectName: "rotated" }} }}
    Item {{ id: scaled; objectName: "scaled"; scale: 1.5 }}
    Item {{ id: turned; objectName: "turned"; transform: Rotation {{ angle: 10 }} }}
    Item {{
        transform: Scale {{ xScale: 2 }}
        Item {{ id: moved; objectName: "moved" }}
    }}
    Item {{
        transform: Translate {{ y: 1 }}
        Item {{ id: still; objectName: "still" }}
    }}
    Item {{ scale: 2; Item {{ id: typed; objectName: "typed" }} }}
    Component.onCompleted: {{
        (Page.__eldur_init || Eldur.init)(root);
        Page.start();
        console.log("ELDUR_TURNED", glyphs(rotated).join("+"), glyphs(scaled).join("+"),
            glyphs(turned).join("+"), glyphs(moved).join("+"), glyphs(still).join("+"), glyphs(typed).join("+"));
        Page.moveOut();
        console.log("ELDUR_MOVED", glyphs(box).join("+"));
        Qt.quit();
    }}
}}"#
    );
    let (output, _) = run_page(&resolver, script, &main);
    assert!(output.contains("ELDUR_TURNED 0+0+0 0 0 0 1 0"), "{output}");
    assert!(output.contains("ELDUR_MOVED 1+1"), "{output}");
}

#[test]
fn qml6_warns_that_a_scripts_style_position_is_not_applied() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("b", 1, "box", TargetKind::Box);
    let (output, _) = run_page(
        &resolver,
        r#"
function start(id) {
    var el = document.getElementById(id);
    el.style.position = "relative";
    console.log("ELDUR_AFTER_RELATIVE");
    el.style.position = "absolute";
    el.style.position = "fixed";
}
"#,
        r#"Item {
    id: root
    Item { id: box; objectName: "b" }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        Page.start("b");
        console.log("ELDUR_DONE");
        Qt.quit();
    }
}"#,
    );
    assert!(output.contains("ELDUR_DONE"), "{output}");
    let warned = |value: &str| {
        output.contains(&format!(
            "eldur: style.position = \"{value}\" from a script is not applied; use a class"
        ))
    };
    assert!(warned("absolute"), "{output}");
    assert!(warned("fixed"), "{output}");
    assert!(!warned("relative"), "{output}");
}

// Expected lines recorded from Chromium: /tmp/cornercheck/srt/page.html through
// `tools/visual`, and the same probes with typed arrays.
#[test]
fn qml6_sort_rejects_a_bad_compare_and_sorts_typed_arrays_as_chromium_does() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default();
    let (output, _) = run_page(
        &resolver,
        r#"
function start() {
    try { [1].sort(5); console.log("S badcmp=none"); } catch (e) { console.log("S badcmp=" + e.name); }
    try { [1].sort(null); console.log("S nullcmp=none"); } catch (e) { console.log("S nullcmp=" + e.name); }
    console.log("S undef=" + [1, 2].sort(undefined).join());
    var t = new Int32Array([3, 1, 2]);
    var same = t.sort() === t;
    console.log("S typed=" + Array.from(t).join() + " same=" + same);
    var f = new Float64Array([10, NaN, -1, 2]);
    f.sort();
    console.log("S float=" + Array.from(f).join());
    var d = new Int32Array([1, 2, 3]);
    d.sort(function(a, b) { return b - a; });
    console.log("S desc=" + Array.from(d).join());
    try { new Int32Array([1]).sort(5); console.log("S typedbad=none"); } catch (e) { console.log("S typedbad=" + e.name); }
    console.log("ELDUR_DONE");
}
"#,
        r#"Item {
    id: root
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        Page.start();
        Qt.quit();
    }
}"#,
    );
    assert!(output.contains("ELDUR_DONE"), "{output}");
    for line in [
        "S badcmp=TypeError",
        "S nullcmp=TypeError",
        "S undef=1,2",
        "S typed=1,2,3 same=true",
        "S float=-1,2,10,NaN",
        "S desc=3,2,1",
        "S typedbad=TypeError",
    ] {
        assert!(output.contains(line), "{line} missing:\n{output}");
    }
}

// Expected values recorded from headless Chromium (Playwright) serving, over HTTP
// with no missing.js next to it:
//   <!DOCTYPE html><html><body><p id="out">pending</p><script>
//   var log = [];
//   var p = import("./missing.js");
//   log.push("sync:" + (p instanceof Promise));
//   p.then(function () { log.push("loaded"); },
//          function (e) { log.push("rejected:" + (e instanceof TypeError)); });
//   setTimeout(function () { document.getElementById("out").textContent = log.join(","); }, 200);
//   </script></body></html>
//   #out === "sync:true,rejected:true"
// A module the converter could not inline must not stop page.js loading: the
// rest of the script runs and the import rejects, as a missing module does.
#[test]
fn qml6_dynamic_import_of_a_module_not_inlined_rejects_and_the_page_still_runs() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default();
    let (output, out) = run_page_allowing_unsupported(
        &resolver,
        r#"
var log = [];
var p = import("./missing.js");
log.push("sync:" + (p instanceof Promise));
p.then(function () { log.push("loaded"); },
       function (e) { log.push("rejected:" + (e instanceof TypeError)); });
var lazy = { load: function () { return import("./chunk" + ".js", { with: {} }); } };
function report() { return log.join(","); }
function reportLazy(done) {
    lazy.load().then(function () { done("loaded"); },
                     function (e) { done("lazy:" + (e instanceof TypeError) + ":" + String(e.message).indexOf("./chunk.js")); });
}
"#,
        r#"Item {
    id: root
    property string lazy: ""
    Timer {
        interval: 50; running: true
        onTriggered: {
            console.log("ELDUR_OK_IMPORT", Page.report(), root.lazy);
            Qt.quit();
        }
    }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        Page.reportLazy(function (s) { root.lazy = s; });
    }
}"#,
    );
    assert!(
        output.contains("ELDUR_OK_IMPORT sync:true,rejected:true lazy:true:"),
        "{output}"
    );
    assert!(!output.contains("lazy:true:-1"), "{output}");
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.message.contains("./missing.js") && d.message.contains("import(")),
        "{:?}",
        out.diagnostics
    );
    assert!(!out.page_js.contains("import("), "{}", out.page_js);
}

// Expected value recorded from headless Chromium (Playwright) serving, over
// HTTP, index.html `<p id="out">pending</p><script type="module"
// src="./main.js">` with chunk.js and main.js as below, main.js writing the
// log into #out instead of the console:
//   #out === "sync:true,ns:2:chunk:3:3:bump|count|default"
// A module imported both statically and lazily is one module: the lazy import
// resolves to its namespace, whose bindings are live and keys sorted.
#[test]
fn qml6_dynamic_import_of_an_inlined_module_resolves_to_its_live_namespace() {
    if !has_binary("qml6") {
        return;
    }
    let dir = TempQmlDir::new("dynamic_import_namespace");
    let resolver = FakeResolver::default();
    let chunk = ScriptInput {
        name: "chunk.js".to_string(),
        kind: ScriptKind::Module,
        line_offset: 1,
        imports: Vec::new(),
        source: "export let count = 1;\nexport function bump() { count += 1; return count; }\nexport default \"chunk\";\n".to_string(),
    };
    let main = ScriptInput {
        name: "main.js".to_string(),
        kind: ScriptKind::Module,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
import { bump } from "./chunk.js";
bump();
var log = [];
var p = import("./chunk.js");
log.push("sync:" + (p instanceof Promise));
p.then(function (m) {
  log.push("ns:" + m.count + ":" + m.default + ":" + m.bump() + ":" + m.count + ":" + Object.keys(m).join("|"));
  console.log("ELDUR_OK_DYN_NS", log.join(","));
});
"#
        .to_string(),
    };
    let scripts = [chunk, main];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    dir.write_file("eldur_fonts.js", FONTS_JS);
    dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let page_path = dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "page.js" as Page

Item {
    id: root
    Timer { interval: 50; running: true; onTriggered: Qt.quit() }
    Component.onCompleted: Page.__eldur_init(root)
}
"#,
    );
    if has_binary("qmllint") {
        let lint = Command::new("qmllint")
            .arg(&page_path)
            .output()
            .expect("failed to run qmllint");
        assert!(
            lint.status.success(),
            "qmllint: {}{}\npage.js:\n{}",
            String::from_utf8_lossy(&lint.stdout),
            String::from_utf8_lossy(&lint.stderr),
            out.page_js
        );
    }
    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains("ELDUR_OK_DYN_NS sync:true,ns:2:chunk:3:3:bump|count|default"),
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

// Chromium 158, the page `<script src="app.js">`, `<script src="later.js">`,
// `<script type="module" src="chunk.js">` with the sources below:
//   ELDUR_OK_DYN_ORDER classic,later,chunk:7,ns:1
// A lazy import in an earlier script leaves the module's top-level code at the
// module's own place, and the promise resolves once that code has run.
#[test]
fn qml6_a_lazily_imported_module_runs_at_its_own_place_on_the_page() {
    if !has_binary("qml6") {
        return;
    }
    let dir = TempQmlDir::new("dynamic_import_order");
    let resolver = FakeResolver::default();
    let script = |name: &str, kind: ScriptKind, source: &str| ScriptInput {
        name: name.to_string(),
        kind,
        line_offset: 1,
        imports: Vec::new(),
        source: source.to_string(),
    };
    let scripts = [
        script(
            "app.js",
            ScriptKind::Classic,
            "var log = [];\nvar cfg = 7;\nlog.push('classic');\nfunction go() { return import(\"./chunk.js\"); }\n",
        ),
        script(
            "later.js",
            ScriptKind::Classic,
            "log.push('later');\ngo().then(function (m) {\n  log.push('ns:' + m.x);\n  console.log(\"ELDUR_OK_DYN_ORDER\", log.join(\",\"));\n});\n",
        ),
        script(
            "chunk.js",
            ScriptKind::Module,
            "log.push('chunk:' + cfg);\nexport const x = 1;\n",
        ),
    ];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    dir.write_file("eldur_fonts.js", FONTS_JS);
    dir.write_file("eldur_runtime.js", RUNTIME_JS);
    dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "page.js" as Page

Item {
    id: root
    Timer { interval: 50; running: true; onTriggered: Qt.quit() }
    Component.onCompleted: Page.__eldur_init(root)
}
"#,
    );
    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains("ELDUR_OK_DYN_ORDER classic,later,chunk:7,ns:1"),
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

// Expected line recorded from Chromium: the same two scripts in a page, read
// back from its console.
#[test]
fn qml6_a_name_set_on_the_window_is_a_global_in_every_script() {
    if !has_binary("qml6") {
        return;
    }
    let dir = TempQmlDir::new("window_globals");
    let resolver = FakeResolver::default();
    let head = ScriptInput {
        name: "inline script #1".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
window.Provider = (() => ({ n: 1, bump() { return ++this.n; } }))();
globalThis["Other"] = "o";
function later() { return typeof Provider + ":" + Late; }
self.Late = "late";
"#
        .to_string(),
    };
    let body = ScriptInput {
        name: "inline script #2".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
var log = [];
log.push(typeof Provider, Provider.n, Provider.bump(), Other, later());
Provider = { n: 10, bump() { return ++this.n; } };
log.push(window.Provider.n);
log.push(typeof Missing);
try { Missing; log.push("no-error"); } catch (e) { log.push(e.name); }
console.log("ELDUR_OK_WIN_GLOBALS " + log.join(","));
"#
        .to_string(),
    };
    let scripts = [head, body];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    dir.write_file("eldur_fonts.js", FONTS_JS);
    dir.write_file("eldur_runtime.js", RUNTIME_JS);
    dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "page.js" as Page

Item {
    id: root
    Component.onCompleted: {
        Page.__eldur_init(root);
        Qt.quit();
    }
}
"#,
    );
    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output
            .contains("ELDUR_OK_WIN_GLOBALS object,1,2,o,object:late,10,undefined,ReferenceError"),
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

// Expected line recorded from Chromium 158: the same two scripts in a page,
// read back from its console. Chromium has every name natively; QML's global
// object lacks requestIdleCallback and cancelIdleCallback, so the polyfills
// are what the bare names reach, while JSON stays QML's own.
#[test]
fn qml6_a_polyfilled_browser_global_is_callable_bare() {
    if !has_binary("qml6") {
        return;
    }
    let dir = TempQmlDir::new("window_polyfill");
    let resolver = FakeResolver::default();
    let head = ScriptInput {
        name: "inline script #1".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
window.requestIdleCallback = window.requestIdleCallback || function (cb) { return setTimeout(cb, 1); };
window.cancelIdleCallback = window.cancelIdleCallback || function (id) { clearTimeout(id); };
window.JSON = window.JSON || {};
"#
        .to_string(),
    };
    let body = ScriptInput {
        name: "inline script #2".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
        source: r#"
var log = [typeof requestIdleCallback, typeof cancelIdleCallback, JSON.stringify([1])];
cancelIdleCallback(requestIdleCallback(function () {}));
console.log("ELDUR_OK_WIN_POLYFILL " + log.join(","));
"#
        .to_string(),
    };
    let scripts = [head, body];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    dir.write_file("eldur_fonts.js", FONTS_JS);
    dir.write_file("eldur_runtime.js", RUNTIME_JS);
    dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "page.js" as Page

Item {
    id: root
    Component.onCompleted: {
        Page.__eldur_init(root);
        Qt.quit();
    }
}
"#,
    );
    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains("ELDUR_OK_WIN_POLYFILL function,function,[1]"),
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// The runtime keeps a record per item. Qt's Map looks a key up by walking
/// every key, so the records sit in a table found by each item's address; this
/// checks that the table answers as a Map did, for live items and for one Qt
/// has destroyed.
#[test]
fn qml6_item_records_follow_items_through_renames_and_destruction() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 item record test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("item_records");
    dir.write_file("eldur_fonts.js", FONTS_JS);
    dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "eldur_runtime.js" as R

Item {
    id: root
    Component { id: made; Item {} }
    // A `var` property naming a QObject reads null once it is destroyed; one
    // held in an array is still the destroyed object.
    property var held: []
    property var b: null
    property var plain: ({})
    property var seen: []

    Timer {
        id: later
        interval: 50
        onTriggered: {
            var table = R._itemMeta;
            // Every destroyed QObject is `===` every other, so a Map found
            // a's record for any of them; the table does too.
            var a = root.held[0];
            seen.push(table.has(a) && table.get(a).mark === "a");
            var before = table.size;
            table.deleteWhere(function(value) { return value.mark === "a"; });
            seen.push(before - table.size);
            seen.push(table.get(root.b).mark);
            console.log("ELDUR_OK_ITEM_RECORDS", seen.join("|"));
            Qt.quit();
        }
    }

    Component.onCompleted: {
        var table = R._itemMeta;
        var a = made.createObject(root);
        held.push(a);
        b = made.createObject(root);
        table.set(a, { mark: "a" });
        table.set(b, { mark: "b" });
        table.set(plain, { mark: "plain" });
        a.objectName = "renamed";
        seen.push(table.get(a).mark + table.get(b).mark + table.get(plain).mark);
        seen.push(table.has(made.createObject(root)));
        seen.push(table.size);
        // Items take the hashed path; were Qt to call a QObject something else
        // to `Object.prototype.toString`, every item would fall back to the
        // linear Map, still right but slow, and this would read 0/3.
        seen.push(table._addressed + "/" + table._others.size);
        table.delete(b);
        seen.push(table.has(b));
        // Script objects that print like a QObject are still two keys.
        var e1 = { toString: function() { return "X(0x1)"; } };
        var e2 = { toString: function() { return "X(0x1)"; } };
        table.set(e1, { mark: "e1" });
        table.set(e2, { mark: "e2" });
        seen.push(table.get(e1).mark + table.get(e2).mark);
        table.delete(e1);
        table.delete(e2);
        table.set(b, { mark: "b2" });
        a.destroy();
        later.start();
    }
}
"#,
    );

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains("ELDUR_OK_ITEM_RECORDS abplain|false|3|2/1|false|e1e2|true|1|b2"),
        "unexpected qml6 item record output:\n{output}"
    );
}

/// `_itemsWalked` is what the append-scaling page counts, so each walk adds
/// exactly what it steps over: every key the item table's Map holds for each
/// `set`, `get`, `has` and `delete` that looks there, every record for a walk
/// of the whole table, and every child for a walk of an element's children. A
/// live item's first read walks nothing, since the Map never holds one. A
/// walk left out, or one counted short, would let a cost that grows only
/// through it past that page.
#[test]
fn qml6_every_item_table_map_walk_is_counted() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 items walked test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("items_walked");
    dir.write_file("eldur_fonts.js", FONTS_JS);
    dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "eldur_runtime.js" as R

Item {
    id: root
    Component { id: made; Item {} }
    property var held: []
    property var seen: []

    Column {
        id: captioned
        spacing: 0
        Item { property string eldurTag: "caption" }
        Grid { id: cells; Item {} Item {} Item {} }
    }
    Item {
        id: flexed
        Item { id: flowed; Item {} Item {} }
        Item {}
        Item {}
    }
    Item { id: box; Item {} Item {} Item {} }
    // Named items, then a spacer, which an append goes before.
    Column {
        id: spaced
        Item { objectName: "a" }
        Item { objectName: "b" }
        Item { objectName: "c" }
        Item {}
    }

    // What `step` adds to the runtime's count against `want`, given how many
    // keys the table's Map holds and how many records it keeps by address.
    function walks(name, step, want) {
        var table = R._itemMeta;
        var m = table._others.size;
        var a = Object.keys(table._byAddress).length;
        var before = R._itemsWalked;
        step();
        var got = R._itemsWalked - before;
        var wanted = want(m, a);
        seen.push(name + (got === wanted ? "" : " " + got + "!=" + wanted));
    }

    Timer {
        id: later
        interval: 50
        onTriggered: {
            var table = R._itemMeta;
            var gone = root.held[0];
            // The first lookup of a destroyed item checks the Map, scans the
            // addressed records, moves its record to the Map and looks there.
            walks("adopt", function() { table.has(gone); }, function(m, a) { return m + a + m + (m + 1); });
            // In the Map now, another lookup checks it and then looks there.
            walks("gone", function() { table.get(gone); }, function(m) { return 2 * m; });
            walks("delete-gone", function() { table.delete(gone); }, function(m) { return 2 * m; });
            // The last name is followed too, so its mismatch can't pass.
            console.log("ELDUR_ITEMS_WALKED", seen.join("|") + "|end");
            Qt.quit();
        }
    }

    Component.onCompleted: {
        var table = R._itemMeta;
        
        R._meta(captioned).tableGrid = cells;
        R._meta(flexed).flow = flowed;
        for (var i = 0; i < 20; ++i) {
            table.set({}, { n: i });
        }
        var plain = {};
        walks("set", function() { table.set(plain, { mark: "plain" }); }, function(m) { return m; });
        walks("get", function() { table.get(plain); }, function(m) { return m; });
        walks("has", function() { table.has(plain); }, function(m) { return m; });
        walks("delete", function() { table.delete(plain); }, function(m) { return m; });
        // A live item's first read finds no record by its address, and the
        // Map never holds a live item.
        var fresh = made.createObject(root);
        walks("new", function() { table.get(fresh); table.has(fresh); }, function() { return 0; });
        walks("forEach", function() { table.forEach(function() {}); }, function(m, a) { return a + m; });
        // A key `fn` deletes before the Map's turn is not visited there.
        var spare = {};
        table.set(spare, { n: -1 });
        var dropped = false;
        walks("forEach-delete", function() {
            table.forEach(function() {
                if (!dropped) {
                    dropped = true;
                    table.delete(spare);
                }
            });
        }, function(m, a) { return a + m + (m - 1); });
        walks("deleteWhere", function() { table.deleteWhere(function() { return false; }); },
              function(m, a) { return a + m; });
        // Each of the two dropped keys is looked for in the Map as it shrinks.
        walks("deleteWhere-drop", function() { table.deleteWhere(function(v) { return v.n >= 18; }); },
              function(m, a) { return a + m + m + (m - 1); });
        // A table's captions, then each cell of its grid.
        walks("captions", function() { R._rawKids(captioned, false, false, false); },
              function() { return captioned.children.length + cells.children.length; });
        // Its own Text, its flow's items, then the boxes beside the flow.
        walks("corners", function() { R._rawKids(flexed, false, false, false); },
              function() { return flexed.children.length + flowed.children.length + flexed.children.length; });
        // The spacer from the end, then the item before it, which ends the
        // run of spacers; then the spacer is found and is the whole tail.
        walks("append", function() { R._insertInFlow(spaced, [made.createObject(root)], null); },
              function() { return 2 + 1 + 1; });
        // Before "b", of five: from the end back to it, then it and the
        // three after it.
        walks("insert", function() { R._insertInFlow(spaced, [made.createObject(root)], spaced.children[1]); },
              function() { return 4 + 4; });
        walks("text", function() { R._findTextChild(box); }, function() { return box.children.length; });
        walks("lines", function() { R._anonLinesOf(box); }, function() { return box.children.length; });
        var gone = made.createObject(root);
        held.push(gone);
        table.set(gone, { mark: "gone" });
        gone.destroy();
        later.start();
    }
}

"#,
    );

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains(
            "ELDUR_ITEMS_WALKED set|get|has|delete|new|forEach|forEach-delete|deleteWhere\
             |deleteWhere-drop|captions|corners|append|insert|text|lines|adopt|gone|delete-gone|end"
        ),
        "a walk the count leaves out or counts short:\n{output}"
    );
}

/// A button's hidden text is read between its nodes from records that each
/// name the nodes on both sides. Every record the runtime makes comes from
/// `_hiddenRecord`, which sets both lists; a record missing one reads as one
/// with no anchors there, never as an error.
#[test]
fn qml6_button_hidden_text_reads_between_nodes_from_any_record() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 hidden text test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("hidden_text");
    dir.write_file("eldur_fonts.js", FONTS_JS);
    dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "eldur_runtime.js" as R

Item {
    Component.onCompleted: {
        var a = { t: "A" };
        var b = { t: "B" };
        var textOf = function(n) { return n.t; };
        var made = R._hiddenRecord("H", [a], [b]);
        var seen = [Array.isArray(made.after) && Array.isArray(made.before),
            R._hiddenRecord("E").after.length + R._hiddenRecord("E").before.length];
        var hidden = [made, { text: "K", after: [] }, { text: "Z" }, R._hiddenRecord("Y", [], [b])];
        seen.push(R._linesHiddenText(hidden, [a, b], textOf));
        // `a` put in again after `b`: H no longer follows it, so it goes
        // before `b`, the node that followed it.
        R._meta(a).linesPut = (R._meta(a).linesPut || 0) + 1;
        seen.push(R._linesHiddenText(hidden, [b, a], textOf));
        console.log("ELDUR_OK_HIDDEN_TEXT", seen.join("|"));
        Qt.quit();
    }
}
"#,
    );

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains("ELDUR_OK_HIDDEN_TEXT true|0|KZAHYB|KZHYBA"),
        "unexpected qml6 hidden text output:\n{output}"
    );
}

/// An end tag no open element has is passed over without reading the name of
/// any open element, so markup deep in unclosed elements followed by stray end
/// tags parses in linear time. The reads are counted, not timed: a loaded
/// machine makes linear work look slow. A matching end tag does read a name,
/// which shows the count sees the walk.
#[test]
fn qml6_stray_end_tags_read_no_open_element() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 stray end tag test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("stray_ends");
    dir.write_file("eldur_fonts.js", FONTS_JS);
    dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "eldur_runtime.js" as R

Item {
    Component.onCompleted: {
        var reads = 0;
        Object.defineProperty(R._VProto, "eldurTag", {
            configurable: true,
            get: function() { ++reads; return this.countedTag; },
            set: function(tag) { this.countedTag = tag; }
        });
        var parse = function(after) {
            var holder = R._vElement("b", [], null, null);
            reads = 0;
            R._vParseInto(holder, "<i>".repeat(100) + after + "z");
            var read = reads, depth = 0;
            for (var k = holder.kids; k.length > 0 && k[0].kids; k = k[0].kids) {
                ++depth;
            }
            return { reads: read, depth: depth };
        };
        var none = parse("");
        var stray = parse("</q>".repeat(1000));
        var closed = parse("</i>");
        console.log("ELDUR_OK_STRAY_ENDS", stray.reads - none.reads, stray.depth, closed.reads - none.reads);
        Qt.quit();
    }
}
"#,
    );

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains("ELDUR_OK_STRAY_ENDS 0 100 1"),
        "unexpected qml6 stray end tag output:\n{output}"
    );
}

/// The element parser looks for each start tag once: elements ending one after
/// another before a tag each leave their parent to go on from the same tag,
/// which would otherwise be read again at every end. The searches are counted
/// in a copy of the runtime, since QML's `RegExp` can't be patched.
#[test]
fn qml6_nested_ends_look_for_the_next_tag_once() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 next tag test: qml6 not on PATH");
        return;
    }

    let search = "tagOpenRe.exec(src)";
    assert_eq!(
        RUNTIME_JS.matches(search).count(),
        1,
        "the parser's search moved"
    );
    let counted = format!(
        "{}\nvar tagSearches = 0;\n",
        RUNTIME_JS.replace(search, "(++tagSearches, tagOpenRe.exec(src))")
    );
    let dir = TempQmlDir::new("next_tag");
    dir.write_file("eldur_fonts.js", FONTS_JS);
    dir.write_file("eldur_runtime.js", &counted);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "eldur_runtime.js" as R

Item {
    Component.onCompleted: {
        var searches = function(n) {
            var before = R.tagSearches;
            R._parseFragment("<i>".repeat(n) + "x" + "</i>x".repeat(n) + '<span title="t">y</span>');
            return R.tagSearches - before;
        };
        console.log("ELDUR_OK_NEXT_TAG", searches(1), searches(100));
        Qt.quit();
    }
}
"#,
    );

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains("ELDUR_OK_NEXT_TAG 2 101"),
        "each start tag is looked for once:\n{output}"
    );
}

/// A packed flex layout takes an append or an insert where it lands: it walks
/// what follows the new items, not the whole layout, and leaves the spacers as
/// a fresh pack would for every kind of packing. Packed and unchanged, a
/// settle only counts its children.
///
/// A settle trusts its spacer count, so after every step the count is checked
/// against the spacers there: for an append and inserts before the first and an
/// inner item in each packing, and for a layout whose hidden items leave it a
/// collapser, which looks like a spacer and must stay out of the count.
#[test]
fn qml6_packed_flex_inserts_walk_what_follows() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 packed flex test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("packed_flex");
    dir.write_file("eldur_fonts.js", FONTS_JS);
    dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let main_qml = dir.write_file(
        "Main.qml",
        r##"import QtQuick
import QtQuick.Layouts
import "eldur_runtime.js" as R

Item {
    id: root
    Component { id: rect; Rectangle {} }
    Component { id: column; ColumnLayout { property string eldurPack; property bool eldurPackRow: false; property real eldurPackGap: 6 } }
    property var seen: []
    property int made: 0

    ColumnLayout { id: between; property string eldurPack: "between"; property bool eldurPackRow: false; property real eldurPackGap: 6; Rectangle { objectName: "p0" } Rectangle { objectName: "p1" } }
    ColumnLayout { id: around; property string eldurPack: "around"; property bool eldurPackRow: false; property real eldurPackGap: 6; Rectangle { objectName: "p0" } Rectangle { objectName: "p1" } }
    ColumnLayout { id: evenly; property string eldurPack: "evenly"; property bool eldurPackRow: false; property real eldurPackGap: 6; Rectangle { objectName: "p0" } Rectangle { objectName: "p1" } }
    RowLayout { id: start; property string eldurPack: "start"; property bool eldurPackRow: true; property real eldurPackGap: 6; Rectangle { objectName: "p0" } Rectangle { objectName: "p1" } }
    ColumnLayout { id: end; property string eldurPack: "end"; property bool eldurPackRow: false; property real eldurPackGap: 6; Rectangle { objectName: "p0" } Rectangle { objectName: "p1" } }
    ColumnLayout { id: center; property string eldurPack: "center"; property bool eldurPackRow: false; property real eldurPackGap: 6; Rectangle { objectName: "p0" } Rectangle { objectName: "p1" } }
    ColumnLayout { id: counted; property string eldurPack: "between"; property bool eldurPackRow: false; property real eldurPackGap: 6; Rectangle { objectName: "p0" } Rectangle { objectName: "p1" } }

    function walks(name, step, wanted) {
        var before = R._itemsWalked;
        step();
        var got = R._itemsWalked - before;
        seen.push(name + (got === wanted ? "" : " " + got + "!=" + wanted));
    }
    function fresh() {
        return rect.createObject(root, { objectName: "n" + made++ });
    }
    // Each child in order: an item's name, or a spacer's minimum.
    function shape(layout) {
        var out = [];
        for (var i = 0; i < layout.children.length; ++i) {
            var c = layout.children[i];
            out.push(c === R._meta(layout).collapser ? "collapser"
                : c.objectName || "s" + (layout.eldurPackRow ? c.Layout.minimumWidth : c.Layout.minimumHeight));
        }
        return out.join(" ");
    }
    // What a settle trusts: the spacers it counts are the spacers there, and
    // a collapser stays in its layout, last. Empty when they hold.
    function broken(layout) {
        var m = R._meta(layout);
        var real = 0;
        for (var i = 0; i < layout.children.length; ++i) {
            var c = layout.children[i];
            if (c !== m.collapser && R._isLayoutSpacer(c)) ++real;
        }
        var out = [];
        if (m.packedSpacers !== real) out.push("spacers " + m.packedSpacers + "!=" + real);
        if (m.collapser && m.collapser.parent !== layout) out.push("collapser lost");
        if (m.collapser && layout.children[layout.children.length - 1] !== m.collapser) out.push("collapser moved");
        return out.join(",");
    }
    // A packed column of two items, shown or not.
    function packed(pack, visible) {
        var layout = column.createObject(root, { eldurPack: pack });
        fresh().parent = layout;
        fresh().parent = layout;
        layout.children[0].visible = visible;
        layout.children[1].visible = visible;
        R._packFlex(layout, true);
        return layout;
    }
    // Runs `steps` on `layout`, checking `broken` after each and after a
    // settle, then compares it with a fresh pack; "" when all of it holds.
    function holds(layout, steps) {
        var out = [];
        steps.forEach(function(step) {
            step[1](layout);
            var after = broken(layout);
            R._packFlex(layout, false);
            var settled = broken(layout);
            if (after || settled) out.push(step[0] + ": " + (after || "settle " + settled));
        });
        var got = shape(layout);
        R._packFlex(layout, true);
        if (got !== shape(layout)) out.push(got + " != " + shape(layout));
        return out.join("; ");
    }
    function nth(layout, at) {
        for (var i = 0; i < layout.children.length; ++i) {
            if (!R._isLayoutSpacer(layout.children[i]) && at-- === 0) return layout.children[i];
        }
        return null;
    }
    function item(layout, name) {
        for (var i = 0; i < layout.children.length; ++i) {
            if (layout.children[i].objectName === name) return layout.children[i];
        }
        return null;
    }

    Component.onCompleted: {
        // A first pack walks the children, then moves each item out and back.
        walks("pack", function() { R._packFlex(counted, true); }, 2 + 2 + 2);
        // Packed and unchanged, a settle only counts.
        walks("pack-settle", function() { R._packFlex(counted, false); }, 0);
        // The insert's search from the end, its one check that the new item
        // is not a spacer, and the item read, moved out and back after its
        // gap.
        walks("pack-append", function() { R._insertInFlow(counted, [fresh()], null); }, 1 + 1 + 3 * 1);
        // Before p1 the insert searches from the end to it and moves what
        // follows; the pack checks the item, then reads, detaches and
        // reattaches it and what follows again, now with a gap after it.
        walks("pack-insert", function() { R._insertInFlow(counted, [fresh()], item(counted, "p1")); }, 3 + 3 + 1 + 3 * 4);
        // Appends and inserts leave each kind of packing as a fresh pack would.
        [between, around, evenly, start, end, center].forEach(function(layout) {
            R._packFlex(layout, true);
            for (var k = 0; k < 3; ++k) R._insertInFlow(layout, [fresh()], null);
            R._insertInFlow(layout, [fresh()], item(layout, "p1"));
            R._insertInFlow(layout, [fresh(), fresh()], item(layout, "p1"));
            var got = shape(layout);
            R._packFlex(layout, true);
            var want = shape(layout);
            seen.push(layout.eldurPack + (got === want ? "" : " " + got + " != " + want));
        });
        // An append, an insert before the first item and one before an inner
        // item, in each kind of packing, end as a fresh pack would.
        var modes = ["between", "around", "evenly", "start", "end", "center"];
        var table = [];
        modes.forEach(function(pack) {
            [["append", null], ["first", 0], ["inner", 1]].forEach(function(where) {
                var layout = packed(pack, true);
                var before = where[1] === null ? null : nth(layout, where[1]);
                var why = holds(layout, [[where[0], function(l) { R._insertInFlow(l, [fresh()], before); }]]);
                if (why) table.push(pack + " " + where[0] + ": " + why);
            });
        });
        seen.push("table" + (table.length ? " " + table.join(" / ") : ""));
        // A layout whose items are all hidden holds a collapser, shaped like
        // a spacer: settles, repacks and an append keep it out of the count
        // and in its place, and end as a fresh pack would.
        var collapse = [];
        ["none"].concat(modes).forEach(function(pack) {
            var why = holds(packed(pack, false), [
                ["collapse", function(l) { R._keepCollapsing(l); }],
                ["repack", function(l) { R._packFlex(l, true); }],
                ["append", function(l) { R._insertInFlow(l, [fresh()], null); }],
                ["uncollapse", function(l) { R._keepCollapsing(l); }],
            ]);
            if (why) collapse.push(pack + ": " + why);
        });
        seen.push("collapse" + (collapse.length ? " " + collapse.join(" / ") : ""));
        console.log("ELDUR_PACK_WALKED", seen.join("|") + "|end");
        Qt.quit();
    }
}
"##,
    );

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains(
            "ELDUR_PACK_WALKED pack|pack-settle|pack-append|pack-insert\
             |between|around|evenly|start|end|center|table|collapse|end"
        ),
        "a packed insert walks more than what follows it, or packs unlike a fresh pack:\n{output}"
    );
}

/// With no cascade, a custom property a script writes reaches only the boxes
/// whose script-written display reads a `var()`, and only those under it: a
/// write anywhere else checks nothing (#85).
#[test]
fn qml6_a_custom_property_write_rechecks_only_the_var_displays_under_it() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 var display test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("var_displays");
    dir.write_file("eldur_fonts.js", FONTS_JS);
    dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "eldur_runtime.js" as R

Item {
    id: root
    Item { id: box; Item { id: shy } Item { id: plain } }
    Item { id: other; Item { id: far } }

    Component.onCompleted: {
        var seen = [];
        // No display reads a variable: a write checks nothing.
        R._setStyleAt(plain, "display", "block");
        R._setStyleAt(box, "--d", "block");
        seen.push(R._varDisplaysFollow(box));
        R._setStyleAt(shy, "display", "var(--d, block)");
        // Elsewhere in the tree: still nothing to check.
        seen.push(R._varDisplaysFollow(other));
        R._setStyleAt(box, "--d", "none");
        seen.push(R._varDisplaysFollow(box), shy.visible, plain.visible, far.visible);
        R._setStyleAt(box, "--d", "block");
        seen.push(shy.visible);
        // Its display cleared, it is no longer one to follow.
        R._setStyleAt(shy, "display", "");
        seen.push(R._varDisplaysFollow(root));
        console.log("ELDUR_OK_VAR_DISPLAYS", seen.join("|"));
        Qt.quit();
    }
}
"#,
    );

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains("ELDUR_OK_VAR_DISPLAYS 0|0|1|false|true|true|true|0"),
        "unexpected qml6 var display output:\n{output}"
    );
}

/// A closed `<details>` keeps a child folded whose script-written display
/// reads a `var()`, when it is written and when the property changes; open,
/// the child follows it. A page reset forgets the elements it followed (#85).
#[test]
fn qml6_a_var_display_under_a_closed_details_stays_folded() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 folded var display test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("folded_var_display");
    dir.write_file("eldur_fonts.js", FONTS_JS);
    dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "eldur_runtime.js" as R

Item {
    id: root
    Item {
        id: det
        property string eldurTag: "details"
        Item { property string eldurTag: "summary" }
        Item { id: kid }
    }

    Component.onCompleted: {
        var seen = [];
        R._detailsShow(det, false);
        seen.push(kid.visible);
        R._setStyleAt(kid, "display", "var(--gate, block)");
        seen.push(kid.visible);
        R._setStyleAt(root, "--gate", "block");
        seen.push(kid.visible);
        R._detailsShow(det, true);
        seen.push(kid.visible);
        R._setStyleAt(root, "--gate", "none");
        seen.push(kid.visible);
        R._setStyleAt(kid, "display", "var(--gate)");
        var followed = R._gVarDisplays.size;
        R._resetPageState();
        seen.push(followed, R._gVarDisplays.size);
        console.log("ELDUR_OK_FOLDED", seen.join("|"));
        Qt.quit();
    }
}
"#,
    );

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains("ELDUR_OK_FOLDED false|false|false|true|false|1|0"),
        "unexpected qml6 folded var display output:\n{output}"
    );
}

/// What a page visited (a frame's load) is no history of the next page's: a
/// link to the same URL there is not `:visited`, and a script's read of a
/// style is again what is drawn.
#[test]
fn qml6_a_page_reset_forgets_the_visited_urls() {
    if !has_binary("qml6") {
        eprintln!("skipping qml6 visited reset test: qml6 not on PATH");
        return;
    }

    let dir = TempQmlDir::new("visited_reset");
    dir.write_file("eldur_fonts.js", FONTS_JS);
    dir.write_file("eldur_runtime.js", RUNTIME_JS);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "eldur_runtime.js" as R

Item {
    id: root
    Item {
        id: link
        property string eldurTag: "a"
    }

    Component.onCompleted: {
        R.init(root, "https://example.org/page.html");
        R.setAttribute(link, "href", "other.html");
        var seen = [R._isVisited(link)];
        R._visit("https://example.org/other.html");
        seen.push(R._isVisited(link), R._visitedMatched);
        R._resetPageState();
        seen.push(R._isVisited(link), R._visitedMatched);
        console.log("ELDUR_OK_VISITED", seen.join("|"));
        Qt.quit();
    }
}
"#,
    );

    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(
        output.contains("ELDUR_OK_VISITED false|true|true|false|false"),
        "unexpected qml6 visited reset output:\n{output}"
    );
}

/// A box inside a faded inline element is converted with the element's fade
/// folded into its `opacity` and declared as `eldurInlineFade`. An opacity a
/// script writes keeps that fade, and what it reads back is the box's own.
#[test]
fn qml6_an_opacity_a_script_writes_keeps_an_inline_elements_fade() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("box", 1, "box", TargetKind::Box)
        .with_id("uneven", 2, "uneven", TargetKind::Box)
        .with_id("hidden", 3, "hidden", TargetKind::Box);

    let (output, _) = run_page(
        &resolver,
        r##"
function verify() {
    const box = document.getElementById("box");
    const before = getComputedStyle(box).opacity;
    box.style.opacity = "0.6";
    // .75 in .5 is declared 0.375, which divides back to .75 exactly; a
    // fade of 0 has the own opacity declared beside it.
    const uneven = getComputedStyle(document.getElementById("uneven")).opacity;
    const hiddenBox = document.getElementById("hidden");
    const hidden = getComputedStyle(hiddenBox).opacity;
    // The declared own opacity is readonly: a write to a box faded to 0 still
    // reads back.
    hiddenBox.style.opacity = "0.6";
    const rewritten = getComputedStyle(hiddenBox).opacity;
    // Clearing it goes back to the declared one, and so does a box whose
    // only write is its visibility.
    hiddenBox.style.opacity = "";
    const cleared = getComputedStyle(hiddenBox).opacity;
    hiddenBox.style.visibility = "visible";
    const visible = getComputedStyle(hiddenBox).opacity;
    hiddenBox.style.visibility = "";
    // A fade above 0 reads the box's own opacity through the one it paints
    // at: shown again, or with its opacity cleared while its visibility is
    // still written, it is the declared one, not what was held.
    const u = document.getElementById("uneven");
    u.style.visibility = "hidden";
    u.style.visibility = "visible";
    const reshown = getComputedStyle(u).opacity;
    u.style.opacity = "0.2";
    u.style.opacity = "";
    const uncleared = getComputedStyle(u).opacity;
    u.style.visibility = "";
    return [before, getComputedStyle(box).opacity, uneven, hidden, rewritten, cleared, visible,
        reshown, uncleared].join(" ");
}
"##,
        r#"Item {
    id: root
    Rectangle {
        id: box
        objectName: "box"
        property real level: 0.5
        readonly property real eldurInlineFade: level
        width: 4; height: 4; color: "red"
        opacity: 0.4
    }
    Rectangle {
        id: uneven
        objectName: "uneven"
        readonly property real eldurInlineFade: 0.5
        width: 4; height: 4; color: "red"
        opacity: 0.375
    }
    Rectangle {
        id: hidden
        objectName: "hidden"
        readonly property real eldurInlineFade: 0
        readonly property real eldurOwnOpacity: 0.75
        width: 4; height: 4; color: "red"
        opacity: 0
    }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_FADE", Page.verify(), box.opacity.toFixed(2), hidden.opacity);
        box.level = 1;
        console.log("ELDUR_OK_FADE_FOLLOWS", box.opacity.toFixed(2));
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains("ELDUR_OK_FADE 0.8 0.6 0.75 0.75 0.6 0.75 0.75 0.75 0.75 0.30 0"),
        "{output}"
    );
    // The held write is written again when a class or state changes the fade.
    assert!(output.contains("ELDUR_OK_FADE_FOLLOWS 0.60"), "{output}");
}

/// Bundlers emit class static blocks (Next.js: `static{this.contextType=…}`),
/// which QML's JS engine cannot parse. They run as the class's static fields
/// do, in textual order once the class exists, with `this` the class.
#[test]
fn qml6_executes_class_static_blocks_in_order_with_static_fields() {
    if !has_binary("qml6") {
        return;
    }
    let (output, out) = run_page(
        &FakeResolver::default(),
        r#"
var log = [];
class A {
    static a = 1;
    static { this.b = this.a + 1; log.push("b" + this.b); }
    static c = 3;
    static {
        var x = 2;
        const f = () => this.c * x;
        this.d = f();
    }
}
class Only {
    static { this.tag = "only"; }
}
const E = class {
    static { this.tag = "expr"; }
};
const N = class Named {
    static own = Named;
    static { this.self = Named; }
};
function make() {
    class Inner {
        static n = 4;
        static { this.m = this.n + 1; }
    }
    return Inner;
}
function makeSub() {
    return class extends this.Base { static t = this; static { this.ready = true; } };
}
const Sub = makeSub.call({ Base: class { static base = "base"; } });
var Blocked;
{
    class InBlock { static { this.tag = "block"; } }
    Blocked = InBlock;
}
function report() {
    const I = make();
    return [log.join(","), A.b, A.d, Only.tag, E.tag, I.n, I.m, Blocked.tag,
        N.own === N && N.self === N,
        Sub.base === "base" && Sub.ready === true && Sub.t === Sub].join(" ");
}
"#,
        r#"Item {
    id: root
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_STATIC_BLOCKS", Page.report());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains("ELDUR_OK_STATIC_BLOCKS b2 2 6 only expr 4 5 block true true"),
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// An async method of an object literal is lowered as a class's is, its
/// `async` before the key included (Next.js: `new ReadableStream({async pull(r){…}})`).
#[test]
fn qml6_executes_async_object_literal_methods() {
    if !has_binary("qml6") {
        return;
    }
    let (output, out) = run_page(
        &FakeResolver::default(),
        r#"
var seen = [];
var source = {
    async pull(x) { const v = await Promise.resolve(x); return v + 1; },
    async "quoted"(x) { return (await this.pull(x)) * 10; },
};
function start() { source.quoted(1).then(function (v) { seen.push(v); }); }
function report() { return seen.join(","); }
"#,
        r#"Item {
    id: root
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        Page.start();
        done.start();
    }
    Timer {
        id: done
        interval: 10
        onTriggered: { console.log("ELDUR_OK_ASYNC_METHODS", Page.report()); Qt.quit(); }
    }
}"#,
    );
    assert!(
        output.contains("ELDUR_OK_ASYNC_METHODS 20"),
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// qml6 has no `Ljos.WebRtc`: the constructor is there for a feature test,
/// making a connection throws `NotSupportedError` (and says so once), and the
/// page goes on. The value classes need no module, nor do the RTP classes a
/// page tests or asks (`RTCRtpSender.getCapabilities`), nor `RTCTrackEvent`'s
/// checks.
#[test]
fn qml6_a_peer_connection_without_ljos_webrtc_throws_not_supported() {
    if !has_binary("qml6") {
        return;
    }
    let (output, out) = run_page_allowing_unsupported(
        &FakeResolver::default(),
        r#"
var seen = [];
function attempt() {
    try {
        new RTCPeerConnection(null);
        return "made";
    } catch (e) {
        return [e.name, e instanceof DOMException, e.code, String(e)].join("|");
    }
}
function start() {
    seen.push(typeof window.RTCPeerConnection, typeof RTCDataChannel, "RTCPeerConnection" in window);
    seen.push(attempt());
    seen.push(attempt());
    var d = new RTCSessionDescription({ type: "offer", sdp: "v=0\r\n" });
    seen.push(d.type, JSON.stringify(d), d instanceof RTCSessionDescription);
    var c = new RTCIceCandidate({
        candidate: "candidate:1 1 udp 2122260223 192.168.1.5 50000 typ host generation 0",
        sdpMid: "0", sdpMLineIndex: 0, usernameFragment: "abcd"
    });
    seen.push(c.foundation, c.component, c.protocol, c.priority, c.address, c.port, c.type, c.relatedAddress === null);
    seen.push(JSON.stringify(c));
    try { new RTCIceCandidate({}); seen.push("no throw"); } catch (e) { seen.push(e.name); }
    var end = new RTCIceCandidate({ candidate: "", sdpMid: "0" });
    seen.push(end.foundation === null, end.type === null);
    seen.push([typeof RTCRtpSender, typeof RTCRtpReceiver, typeof RTCRtpTransceiver, typeof RTCTrackEvent].join(" "));
    seen.push(RTCRtpSender.getCapabilities("audio").codecs[0].mimeType, RTCRtpReceiver.getCapabilities("video").codecs[0].mimeType,
        String(RTCRtpSender.getCapabilities("text")));
    try { new RTCTrackEvent("track", {}); seen.push("no throw"); } catch (e) { seen.push(String(e)); }
    try { new RTCRtpTransceiver(); seen.push("no throw"); } catch (e) { seen.push(String(e)); }
    setTimeout(function () { seen.push("still running"); }, 0);
}
function report() { return seen.join(" ; "); }
"#,
        r#"Item {
    id: root
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        Page.start();
        done.start();
    }
    Timer {
        id: done
        interval: 50
        onTriggered: { console.log("ELDUR_OK_RTC", Page.report()); Qt.quit(); }
    }
}"#,
    );
    let says = "NotSupportedError|true|9|NotSupportedError: this runtime has no Ljos.WebRtc module";
    let expected = format!(
        "ELDUR_OK_RTC function ; function ; true ; {says} ; {says} ; offer ; \
         {{\"type\":\"offer\",\"sdp\":\"v=0\\r\\n\"}} ; true ; \
         1 ; rtp ; udp ; 2122260223 ; 192.168.1.5 ; 50000 ; host ; true ; \
         {{\"candidate\":\"candidate:1 1 udp 2122260223 192.168.1.5 50000 typ host generation 0\",\
         \"sdpMid\":\"0\",\"sdpMLineIndex\":0,\"usernameFragment\":\"abcd\"}} ; \
         TypeError ; true ; true ; function function function function ; audio/opus ; video/H264 ; null ; \
         TypeError: Failed to construct 'RTCTrackEvent': Failed to read the 'receiver' property from \
         'RTCTrackEventInit': Required member is undefined. ; \
         TypeError: Failed to construct 'RTCRtpTransceiver': Illegal constructor ; still running"
    );
    assert!(
        output.contains(&expected),
        "{output}\nexpected {expected}\npage.js:\n{}",
        out.page_js
    );
    assert_eq!(
        output
            .matches("eldur: this runtime has no Ljos.WebRtc module")
            .count(),
        1,
        "{output}"
    );
}

/// What a page said about its rejected promises, in order: what it logged
/// with `log(…)`, and each console report from its `Uncaught` on (its first
/// line; a stack follows on the next ones). `body` runs as a page's script
/// does, and the page has 400 ms to settle.
fn rejection_trace(body: &str) -> (Vec<String>, String, JsOutput) {
    let script = format!(
        "function log(s) {{ console.log(\"REJ \" + s); }}\nfunction start() {{\n{body}\n}}\n"
    );
    let (output, out) = run_page(
        &FakeResolver::default(),
        &script,
        r#"Item {
    id: root
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        Page.start();
        done.start();
    }
    Timer {
        id: done
        interval: 400
        onTriggered: Qt.quit()
    }
}"#,
    );
    let said = output
        .lines()
        .filter_map(|l| {
            l.find("REJ ")
                .map(|at| l[at + 4..].trim_end().to_owned())
                .or_else(|| l.find("Uncaught").map(|at| l[at..].trim_end().to_owned()))
        })
        .collect();
    (said, output, out)
}

/// A promise rejected with no handler, as Chromium tells of it: an
/// `unhandledrejection` event at the window, in a task after the microtask
/// checkpoint that found it, then `Uncaught (in promise) <reason>` on the
/// console unless a listener prevented it; `rejectionhandled` when one already
/// told of is handled later.
///
/// Each case's expected lines were captured from Chromium 158 (Playwright's)
/// running the same script in a page: what it logged, and for each exception
/// CDP's `Runtime.exceptionThrown` text with the first line of the
/// exception's description, which is what DevTools' console prints. `null`'s
/// description there is its type; the console prints `null`.
#[test]
fn qml6_unhandled_rejections_are_told_as_chromium_tells_them() {
    if !has_binary("qml6") {
        return;
    }
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "values",
            r#"Promise.reject(new Error("boom"));
Promise.reject(42);
Promise.reject(undefined);
Promise.reject("nope");
Promise.reject(null);"#,
            &[
                "Uncaught (in promise) Error: boom",
                "Uncaught (in promise) 42",
                "Uncaught (in promise) undefined",
                "Uncaught (in promise) nope",
                "Uncaught (in promise) null",
            ],
        ),
        (
            "handled",
            r#"Promise.reject(new Error("h")).catch(function () { log("caught"); });
var p = Promise.reject(1);
queueMicrotask(function () { p.catch(function () { log("catch"); }); });
Promise.allSettled([Promise.reject(2)]).then(function (r) { log("settled " + r[0].status); });
Promise.race([Promise.reject(3), new Promise(function () {})]).then(null, function (e) { log("race " + e); });"#,
            &["caught", "catch", "settled rejected", "race 3"],
        ),
        (
            "prevented",
            r#"log("before " + (window.onunhandledrejection === null) + " " + ("onunhandledrejection" in window));
window.onunhandledrejection = function (e) {
  log(["on", e.type, e.cancelable, e.bubbles, e.isTrusted, e.reason.message, e.promise === p, e instanceof PromiseRejectionEvent, e.target === window].join(" "));
  e.preventDefault();
};
log("after " + (typeof window.onunhandledrejection));
var p = Promise.reject(new Error("prev"));"#,
            &[
                "before true true",
                "after function",
                "on unhandledrejection true false true prev true true true",
            ],
        ),
        (
            "order",
            r#"window.addEventListener("unhandledrejection", function (e) { log("listener " + e.defaultPrevented); });
window.onunhandledrejection = function (e) { log("on"); };
log("sync");
var p = Promise.reject(new Error("o"));
p.then(function () {});
queueMicrotask(function () { log("micro"); });
setTimeout(function () { log("timeout"); }, 0);"#,
            &[
                "sync",
                "micro",
                "timeout",
                "listener false",
                "on",
                "Uncaught (in promise) Error: o",
            ],
        ),
        (
            "late",
            r#"window.addEventListener("unhandledrejection", function (e) { log("unhandled " + e.reason.message); });
window.addEventListener("rejectionhandled", function (e) {
  log(["handled", e.reason.message, e.cancelable, e.promise === p, e instanceof PromiseRejectionEvent].join(" "));
});
var p = Promise.reject(new Error("late"));
setTimeout(function () {
  log("timeout");
  p.catch(function () { log("catch"); });
  log("after catch");
}, 50);"#,
            &[
                "unhandled late",
                "Uncaught (in promise) Error: late",
                "timeout",
                "after catch",
                "catch",
                "handled late false true true",
            ],
        ),
        (
            "late prevented",
            r#"window.addEventListener("unhandledrejection", function (e) { e.preventDefault(); log("unhandled"); });
window.addEventListener("rejectionhandled", function (e) { log("rejectionhandled"); });
var p = Promise.reject(new Error("lp"));
setTimeout(function () { p.catch(function () {}); }, 50);"#,
            &["unhandled", "rejectionhandled"],
        ),
        (
            "handled in listener",
            r#"window.addEventListener("unhandledrejection", function (e) { e.promise.catch(function () { log("caught in listener"); }); log("unhandled"); });
window.addEventListener("rejectionhandled", function (e) { log("rejectionhandled"); });
Promise.reject(new Error("hl"));"#,
            &[
                "unhandled",
                "caught in listener",
                "Uncaught (in promise) Error: hl",
            ],
        ),
        (
            "chain",
            r#"window.addEventListener("unhandledrejection", function (e) { log("unhandled " + e.reason.message + " " + (e.promise === q)); });
var p = Promise.reject(new Error("c"));
var q = p.then(function () { return 1; });"#,
            &["unhandled c true", "Uncaught (in promise) Error: c"],
        ),
        (
            "async throw",
            r#"async function f() { throw new TypeError("x"); }
f();"#,
            &["Uncaught (in promise) TypeError: x"],
        ),
        (
            "await reject",
            r#"async function g() { await Promise.reject(new RangeError("aw")); }
g();"#,
            &["Uncaught (in promise) RangeError: aw"],
        ),
        (
            "async caught",
            r#"async function h() { try { await Promise.reject(new Error("in")); } catch (e) { log("caught " + e.message); } }
h();
async function k() { throw new Error("k"); }
k().catch(function (e) { log("k caught"); });"#,
            &["caught in", "k caught"],
        ),
        (
            "finally",
            r#"Promise.reject(new Error("fin")).finally(function () { log("finally"); });"#,
            &["finally", "Uncaught (in promise) Error: fin"],
        ),
        (
            "timer",
            r#"setTimeout(function () { Promise.reject(new Error("timer")); log("after reject"); }, 0);
setTimeout(function () { log("next task"); }, 0);"#,
            &[
                "after reject",
                "next task",
                "Uncaught (in promise) Error: timer",
            ],
        ),
        (
            "throwing listener",
            r#"window.addEventListener("unhandledrejection", function (e) { log("h1"); throw new Error("in handler"); });
Promise.reject("z");"#,
            &[
                "h1",
                "Uncaught Error: in handler",
                "Uncaught (in promise) z",
            ],
        ),
        (
            "all",
            r#"Promise.all([Promise.reject(new Error("a")), Promise.reject(new Error("b"))]);"#,
            &["Uncaught (in promise) Error: a"],
        ),
        (
            "getUserMedia",
            r#"navigator.mediaDevices.getUserMedia({}).catch(function (e) { log("gum caught " + e.name); });
navigator.mediaDevices.getUserMedia({}).then(function () { log("got"); });"#,
            &[
                "gum caught TypeError",
                "Uncaught (in promise) TypeError: Failed to execute 'getUserMedia' on 'MediaDevices': At least one of audio and video must be requested",
            ],
        ),
        (
            "constructor",
            r#"log(typeof PromiseRejectionEvent + " " + (window.PromiseRejectionEvent === PromiseRejectionEvent));
var e = new PromiseRejectionEvent("unhandledrejection", { promise: Promise.resolve(1), reason: 7, cancelable: true });
log([e.type, e.reason, e.cancelable, e.bubbles, e.isTrusted, e instanceof PromiseRejectionEvent, typeof e.promise.then].join(" "));
try { new PromiseRejectionEvent("x"); } catch (err) { log(err.name + ": " + err.message); }
try { new PromiseRejectionEvent("x", {}); } catch (err) { log(err.name + ": " + err.message); }
var own = Promise.resolve(2);
log("same " + (new PromiseRejectionEvent("x", { promise: own }).promise === own) + " " + new PromiseRejectionEvent("x", { promise: own }).reason);
var heard = 0;
window.addEventListener("unhandledrejection", function (ev) { heard++; log("heard " + ev.reason); });
window.dispatchEvent(new PromiseRejectionEvent("unhandledrejection", { promise: own, reason: "synthetic" }));
log("dispatched " + heard);"#,
            &[
                "function true",
                "unhandledrejection 7 true false false true function",
                "TypeError: Failed to construct 'PromiseRejectionEvent': 2 arguments required, but only 1 present.",
                "TypeError: Failed to construct 'PromiseRejectionEvent': Failed to read the 'promise' property from 'PromiseRejectionEventInit': Required member is undefined.",
                "same true undefined",
                "heard synthetic",
                "dispatched 1",
            ],
        ),
    ];
    let failures: Vec<String> = std::thread::scope(|scope| {
        let runs: Vec<_> = cases
            .iter()
            .map(|(name, body, want)| {
                scope.spawn(move || {
                    let (said, output, out) = rejection_trace(body);
                    let mut problems = Vec::new();
                    if said != *want {
                        problems.push(format!("said {said:#?}\nwanted {want:#?}"));
                    }
                    if output.contains("eldur:") || output.contains("ReferenceError") {
                        problems.push("the runtime complained".to_owned());
                    }
                    (!problems.is_empty()).then(|| {
                        format!(
                            "case {name}: {}\n{output}\npage.js:\n{}",
                            problems.join("\n"),
                            out.page_js
                        )
                    })
                })
            })
            .collect();
        runs.into_iter()
            .filter_map(|run| run.join().expect("case thread"))
            .collect()
    });
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// An error's report carries its stack, as Chromium's does, here V4's.
#[test]
fn qml6_an_unhandled_rejections_report_carries_the_errors_stack() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, out) = rejection_trace(
        r#"function thrower() { throw new Error("deep"); }
new Promise(function () { thrower(); });"#,
    );
    assert_eq!(said, ["Uncaught (in promise) Error: deep"], "{output}");
    let after: Vec<&str> = output
        .lines()
        .skip_while(|l| !l.contains("Uncaught (in promise) Error: deep"))
        .skip(1)
        .take(2)
        .collect();
    assert!(
        after
            .iter()
            .any(|l| l.contains("thrower") && l.contains("page.js")),
        "no stack after the report: {after:?}\n{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A reason whose `toString` throws is still reported, and the page goes on.
/// Chromium's console shows the object there (`Object`); the runtime has no
/// preview of an object, so it says it could not format the value, as it
/// does for an exception (`_ceReport`).
#[test]
fn qml6_a_rejection_reason_that_cannot_be_formatted_is_still_reported() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, _) = rejection_trace(
        r#"Promise.reject({ toString: function () { throw new Error("ts"); } });
setTimeout(function () { log("still running"); }, 100);"#,
    );
    assert_eq!(
        said,
        [
            "Uncaught (in promise) exception (value could not be formatted)",
            "still running"
        ],
        "{output}"
    );
}

/// Helpers every File API case's script has, in qml6 and in Chromium alike.
const FILE_API_PRELUDE: &str = r#"function log(s) { console.log("FAPI " + s); }
function codes(s) { var o = []; for (var i = 0; i < s.length; i++) { o.push(s.charCodeAt(i).toString(16)); } return o.join(","); }
function bytes(x) { return Array.prototype.slice.call(new Uint8Array(x)).join(","); }
function err(e) { return e.name + ": " + e.message; }
// The realm's init, which a converted page's `__eldur_init` calls: it is what
// gives the page the runtime's test hooks (`Eldur._mediaState`).
function begin(r) { Eldur.init(r); }
"#;

/// What a File API case logged with `log(…)`, in order, and each `Uncaught`
/// report. `body` is `start()`'s, and the page has 400 ms to settle.
fn file_api_trace(
    resolver: &FakeResolver,
    body: &str,
    items: &str,
    modules: &[(&str, &str)],
) -> (Vec<String>, String, JsOutput) {
    file_api_trace_importing(resolver, "", body, items, modules)
}

/// [`file_api_trace`] with `imports` (lines such as `import QtMultimedia`)
/// before the page's root item.
fn file_api_trace_importing(
    resolver: &FakeResolver,
    imports: &str,
    body: &str,
    items: &str,
    modules: &[(&str, &str)],
) -> (Vec<String>, String, JsOutput) {
    file_api_trace_with(
        resolver,
        &TraceRun {
            imports,
            ..TraceRun::default()
        },
        body,
        items,
        modules,
    )
}

/// How a File API case's page is run.
struct TraceRun<'a> {
    /// Lines such as `import QtMultimedia` before the page's root item.
    imports: &'a str,
    /// How long the page has to settle before it quits.
    settle_ms: u32,
    /// The environment qml6 runs in, besides the test's own.
    envs: &'a [(&'a str, &'a str)],
}

impl Default for TraceRun<'_> {
    fn default() -> Self {
        Self {
            imports: "",
            settle_ms: 400,
            envs: &[],
        }
    }
}

/// [`file_api_trace`] run as `run` says.
fn file_api_trace_with(
    resolver: &FakeResolver,
    run: &TraceRun<'_>,
    body: &str,
    items: &str,
    modules: &[(&str, &str)],
) -> (Vec<String>, String, JsOutput) {
    let TraceRun {
        imports,
        settle_ms,
        envs,
    } = run;
    let script = format!("{FILE_API_PRELUDE}function start() {{\n{body}\n}}\n");
    let (output, out) = run_page_with_env(
        resolver,
        &script,
        &format!(
            r#"{imports}Item {{
    id: root
    {items}
    Component.onCompleted: {{
        // Started first, so a page that throws still quits.
        done.start();
        (Page.__eldur_init || Page.begin)(root);
        Page.start();
    }}
    Timer {{
        id: done
        interval: {settle_ms}
        onTriggered: Qt.quit()
    }}
}}"#
        ),
        modules,
        envs,
    );
    let said = output
        .lines()
        .filter_map(|l| {
            l.find("FAPI ")
                .map(|at| l[at + 5..].trim_end().to_owned())
                .or_else(|| l.find("Uncaught").map(|at| l[at..].trim_end().to_owned()))
        })
        .collect();
    (said, output, out)
}

/// `Blob`, `File` and `FileReader` as Chromium has them.
///
/// Each case's expected lines were captured from Chromium 158.0.8127.18
/// (Playwright's) running the same script, with the same helpers, in a page
/// loaded from `file://`: what it logged, in order.
#[test]
fn qml6_blob_file_and_file_reader_behave_as_chromium() {
    if !has_binary("qml6") {
        return;
    }
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "blob_parts",
            r#"var u8 = new Uint8Array([9, 8, 7]);
var b = new Blob(["héllo", " ", new Uint8Array([1, 2, 255]).buffer, new Uint16Array([0x4142]), new DataView(u8.buffer, 1, 2)], { type: "Text/Plain;Charset=UTF-8" });
log([b.size, b.type, String(b), Object.prototype.toString.call(b), b instanceof Blob].join(" "));
b.arrayBuffer().then(function (ab) { log("bytes " + bytes(ab)); });
var n = new Blob([b, "x"]);
log(n.size + " [" + n.type + "]");
var e = new Blob();
log(e.size + " [" + e.type + "]");
log(["[" + new Blob([], { type: "ä/x" }).type + "]", "[" + new Blob([], { type: "a\u0001b" }).type + "]", "[" + new Blob([], { type: "A B" }).type + "]"].join(" "));
var odd = new Blob([12, null, undefined, {}]);
odd.text().then(function (t) { log("odd " + t); });
var s = new Set(); s.add("a"); s.add("b");
new Blob(s).text().then(function (t) { log("set " + t); });
var src = new Uint8Array([1, 2, 3]);
var snap = new Blob([src]);
src[0] = 9;
snap.arrayBuffer().then(function (ab) { new Uint8Array(ab)[1] = 7; return snap.arrayBuffer(); }).then(function (ab) { log("snap " + bytes(ab)); });
new Blob(["a\nb\r\nc"], { endings: "native" }).arrayBuffer().then(function (ab) { log("native " + bytes(ab)); });
new Blob(["a\nb\r\nc"], { endings: "transparent" }).arrayBuffer().then(function (ab) { log("transparent " + bytes(ab)); });
var u = new Blob(["a\ud800b", "😀"]);
u.bytes().then(function (x) { log("lone " + Object.prototype.toString.call(x) + " " + bytes(x)); });"#,
            &[
                "14 text/plain;charset=utf-8 [object Blob] [object Blob] true",
                "15 []",
                "0 []",
                "[] [] [a b]",
                "bytes 104,195,169,108,108,111,32,1,2,255,66,65,8,7",
                "odd 12nullundefined[object Object]",
                "set ab",
                "native 97,10,98,10,99",
                "transparent 97,10,98,13,10,99",
                "lone [object Uint8Array] 97,239,191,189,98,240,159,152,128",
                "snap 1,2,3",
            ],
        ),
        (
            "blob_slice",
            r#"var b = new Blob(["0123456789"], { type: "text/plain" });
var cases = [[], [2], [-3], [2, -2], [-20, 3], [5, 2], [1, 4, "Foo/Bar"], [1.7, 4.2], ["2", "5"], [NaN, Infinity], [undefined, 3], [0, 3, "é"]];
var chain = Promise.resolve();
cases.forEach(function (c) {
  var s = b.slice.apply(b, c);
  chain = chain.then(function () { return s.text(); }).then(function (t) { log(JSON.stringify(c) + " " + t + " " + s.size + " [" + s.type + "]"); });
});"#,
            &[
                "[] 0123456789 10 []",
                "[2] 23456789 8 []",
                "[-3] 789 3 []",
                "[2,-2] 234567 6 []",
                "[-20,3] 012 3 []",
                "[5,2]  0 []",
                "[1,4,\"Foo/Bar\"] 123 3 [foo/bar]",
                "[1.7,4.2] 23 2 []",
                "[\"2\",\"5\"] 234 3 []",
                "[null,null] 0123456789 10 []",
                "[null,3] 012 3 []",
                "[0,3,\"é\"] 012 3 []",
            ],
        ),
        (
            "blob_text",
            r#"new Blob([new Uint8Array([0x68, 0xc3, 0xa9, 0xff, 0xe2, 0x82])]).text().then(function (t) { log("utf8 " + codes(t)); });
new Blob([new Uint8Array([0xc0, 0x80, 0xed, 0xa0, 0x80, 0xf4, 0x90, 0x80, 0x80, 0x41])]).text().then(function (t) { log("bad " + codes(t)); });
new Blob([new Uint8Array([0xef, 0xbb, 0xbf, 0x41])]).text().then(function (t) { log("bom " + codes(t)); });
new Blob([new Uint8Array([0xff, 0xfe, 0x41, 0x00])]).text().then(function (t) { log("utf16bom " + codes(t)); });
new Blob([new Uint8Array([0x41, 0xe2, 0x82, 0x41])]).text().then(function (t) { log("mid " + codes(t)); });"#,
            &[
                "utf8 68,e9,fffd,fffd",
                "bad fffd,fffd,fffd,fffd,fffd,fffd,fffd,fffd,fffd,41",
                "bom 41",
                "utf16bom 41",
                "mid 41,fffd,41",
            ],
        ),
        (
            "blob_errors_and_shape",
            r#"try { new Blob("abc"); log("no throw"); } catch (e) { log(err(e)); }
try { Blob(["a"]); log("no throw"); } catch (e) { log(err(e)); }
try { new Blob(["a"], { endings: "bad" }); log("no throw"); } catch (e) { log(err(e)); }
try { new File(["a"]); log("no throw"); } catch (e) { log(err(e)); }
log([Blob.length, File.length, FileReader.length, Blob.name, File.name, FileReader.name].join(" "));
var b = new Blob(["a"]);
log([JSON.stringify(b), Object.keys(b).length, typeof b.text, typeof b.arrayBuffer, typeof b.bytes, typeof b.slice, window.Blob === Blob, window.File === File, window.FileReader === FileReader].join(" "));"#,
            &[
                "TypeError: Failed to construct 'Blob': The provided value cannot be converted to a sequence.",
                "TypeError: Failed to construct 'Blob': Please use the 'new' operator, this DOM object constructor cannot be called as a function.",
                "TypeError: Failed to construct 'Blob': Failed to read the 'endings' property from 'BlobPropertyBag': The provided value 'bad' is not a valid enum value of type EndingType.",
                "TypeError: Failed to construct 'File': 2 arguments required, but only 1 present.",
                "0 2 0 Blob File FileReader",
                "{} 0 function function function function true true true",
            ],
        ),
        (
            "blob_timing",
            r#"var seen = [];
setTimeout(function () { seen.push("timeout0"); }, 0);
new Blob(["a"]).text().then(function (t) { seen.push("text:" + t); log(seen.join(" , ")); });
Promise.resolve().then(function () { seen.push("micro"); });"#,
            &["micro , timeout0 , text:a"],
        ),
        (
            "file",
            r#"var f = new File(["abc", new Uint8Array([1])], "dir/na:me.txt", { type: "TEXT/X", lastModified: 12345 });
log([f.name, f.size, f.type, f.lastModified, f instanceof Blob, f instanceof File, Object.prototype.toString.call(f), "[" + f.webkitRelativePath + "]"].join(" "));
var g = new File([], 1);
log([g.name, Math.abs(g.lastModified - Date.now()) < 5000, typeof g.lastModified].join(" "));
var s = f.slice();
log([s instanceof File, s.constructor === Blob, "[" + s.type + "]", s.size].join(" "));"#,
            &[
                "dir/na:me.txt 4 text/x 12345 true true [object File] []",
                "1 true number",
                "false true [] 4",
            ],
        ),
        (
            "reader_order",
            r#"var fr = new FileReader();
var seen = [];
log([FileReader.EMPTY, FileReader.LOADING, FileReader.DONE, fr.EMPTY, fr.LOADING, fr.DONE, fr.readyState, fr.result, fr.error].join(" "));
["loadstart", "progress", "load", "loadend", "error", "abort"].forEach(function (t) {
  fr.addEventListener(t, function (e) {
    seen.push([t, fr.readyState, fr.result === null ? "null" : typeof fr.result, e.loaded + "/" + e.total, e.lengthComputable, e instanceof ProgressEvent, e.target === fr].join(":"));
    if (t === "loadend") { log(seen.join(" , ")); log(Object.prototype.toString.call(fr.result) + " " + fr.result.byteLength + " " + bytes(fr.result)); }
  });
});
fr.onload = function () { seen.push("onload"); };
Promise.resolve().then(function () { seen.push("microtask"); });
setTimeout(function () { seen.push("timeout0"); }, 0);
fr.readAsArrayBuffer(new Blob(["abcd"]));
seen.push("sync:" + fr.readyState + ":" + fr.result);
var p = new ProgressEvent("x", { loaded: 2, total: 3, lengthComputable: true });
log([p.type, p.loaded, p.total, p.lengthComputable, p instanceof ProgressEvent].join(" "));"#,
            &[
                "0 1 2 0 1 2 0",
                "x 2 3 true true",
                "sync:1:null , microtask , timeout0 , loadstart:1:null:0/4:true:true:true , progress:1:null:4/4:true:true:true , load:2:object:4/4:true:true:true , onload , loadend:2:object:4/4:true:true:true",
                "[object ArrayBuffer] 4 97,98,99,100",
            ],
        ),
        (
            "reader_tasks",
            r#"var fr = new FileReader();
var seen = [];
["loadstart", "progress", "load", "loadend"].forEach(function (t) {
  fr.addEventListener(t, function () {
    seen.push(t);
    Promise.resolve().then(function () { seen.push("m-" + t); });
    setTimeout(function () { seen.push("t-" + t); if (t === "loadend") { log(seen.join(" , ")); } }, 0);
  });
});
fr.readAsText(new Blob(["abc"]));"#,
            &[
                "loadstart , m-loadstart , t-loadstart , progress , m-progress , load , m-load , loadend , m-loadend , t-progress , t-load , t-loadend",
            ],
        ),
        (
            "reader_states",
            r#"var a = new FileReader();
a.onloadend = function () {
  if (a.result === "x") {
    a.onloadend = function () { log("again " + a.result); };
    a.readAsText(new Blob(["y"]));
    log("after done " + a.readyState);
  }
};
a.readAsText(new Blob(["x"]));
var b = new FileReader();
b.readAsText(new Blob(["a"]));
try { b.readAsText(new Blob(["b"])); log("no throw"); } catch (e) { log(err(e) + " " + (e instanceof DOMException)); }
try { new FileReader().readAsText("str"); log("no throw"); } catch (e) { log(err(e)); }
var c = new FileReader();
var cs = [];
["loadstart", "progress", "load", "loadend", "abort"].forEach(function (t) { c.addEventListener(t, function () { cs.push(t + ":" + c.readyState + ":" + c.result); }); });
c.readAsText(new Blob(["c"]));
c.abort();
cs.push("returned:" + c.readyState);
setTimeout(function () { log("abort " + cs.join(" , ")); }, 50);
var d = new FileReader();
d.onabort = function () { log("empty abort fired"); };
d.abort();
log("empty " + d.readyState);
var e2 = new FileReader();
var es = [];
e2.onloadstart = function () { es.push("loadstart:" + e2.readyState); e2.abort(); };
e2.onabort = function () { es.push("abort:" + e2.readyState); };
e2.onload = function () { es.push("load"); };
e2.onloadend = function () { es.push("loadend:" + e2.readyState); };
e2.readAsText(new Blob(["e"]));
setTimeout(function () { log("in loadstart " + es.join(" , ")); }, 50);
var f = new FileReader();
var fs = [];
f.onload = function () { fs.push("load"); f.abort(); fs.push("aborted:" + f.readyState + ":" + f.result); };
f.onabort = function () { fs.push("abort"); };
f.onloadend = function () { fs.push("loadend:" + f.readyState + ":" + f.result); };
f.readAsText(new Blob(["first"]));
setTimeout(function () { log("in load " + fs.join(" , ")); }, 50);
var g = new FileReader();
var n = 0;
g.onload = function () { log("g load " + g.result); if (n++ === 0) { g.readAsText(new Blob(["second"])); log("g rs " + g.readyState); } };
g.onloadend = function () { log("g loadend " + g.result); };
g.readAsText(new Blob(["first"]));"#,
            &[
                "InvalidStateError: Failed to execute 'readAsText' on 'FileReader': The object is already busy reading Blobs. true",
                "TypeError: Failed to execute 'readAsText' on 'FileReader': parameter 1 is not of type 'Blob'.",
                "empty 0",
                "after done 1",
                "g load first",
                "g rs 1",
                "again y",
                "g load second",
                "g loadend second",
                "abort abort:2:null , loadend:2:null , returned:2",
                "in loadstart loadstart:1 , abort:2 , loadend:2",
                "in load load , aborted:2:first , loadend:2:first",
            ],
        ),
        (
            "reader_text",
            r#"var cases = [
  [[0x41, 0xe9, 0x80], "latin1"], [[0x41, 0xe9, 0x80], "windows-1252"], [[0x41, 0xe9, 0x80], "ISO-8859-1"], [[0x41, 0xe9], "ascii"],
  [[0x41, 0x00, 0x42, 0x00], "utf-16le"], [[0x00, 0x41, 0x00, 0x42], "utf-16be"], [[0x41, 0x00, 0x42, 0x00], "utf-16"],
  [[0x41, 0xc3, 0xa9], "bogus"], [[0x41, 0xc3, 0xa9], undefined], [[0xff, 0xfe, 0x41, 0x00], "utf-8"], [[0xef, 0xbb, 0xbf, 0x41], "latin1"],
  [[0x41, 0x00, 0x42], "utf-16le"], [[0x00, 0xd8, 0x41, 0x00], "utf-16le"], [[0x41, 0xe2, 0x82], "utf-8"]
];
var i = 0;
function next() {
  if (i >= cases.length) { return; }
  var c = cases[i++];
  var fr = new FileReader();
  fr.onload = function () { log(c[1] + " " + codes(fr.result)); next(); };
  if (c[1] === undefined) { fr.readAsText(new Blob([new Uint8Array(c[0])])); } else { fr.readAsText(new Blob([new Uint8Array(c[0])]), c[1]); }
}
next();"#,
            &[
                "latin1 41,e9,20ac",
                "windows-1252 41,e9,20ac",
                "ISO-8859-1 41,e9,20ac",
                "ascii 41,e9",
                "utf-16le 41,42",
                "utf-16be 41,42",
                "utf-16 41,42",
                "bogus 41,e9",
                "undefined 41,e9",
                "utf-8 41",
                "latin1 41",
                "utf-16le 41",
                "utf-16le fffd,41",
                "utf-8 41,fffd",
            ],
        ),
        (
            "reader_data_url",
            r#"var blobs = [new Blob(["hello"], { type: "text/plain" }), new Blob(["hello"]), new Blob([]), new Blob([], { type: "image/png" }),
  new Blob(["hi"], { type: "text/plain;charset=utf-8" }), new Blob([new Uint8Array([0, 255, 254, 1])]), new File(["x"], "x.txt", { type: "text/plain" })];
var i = 0;
function next() {
  if (i >= blobs.length) {
    var bs = new FileReader();
    bs.onload = function () { log("binary " + codes(bs.result)); };
    bs.readAsBinaryString(new Blob([new Uint8Array([0x41, 0xe9])]));
    return;
  }
  var fr = new FileReader();
  fr.onload = function () { log(fr.result); next(); };
  fr.readAsDataURL(blobs[i++]);
}
next();"#,
            &[
                "data:text/plain;base64,aGVsbG8=",
                "data:application/octet-stream;base64,aGVsbG8=",
                "data:application/octet-stream;base64,",
                "data:image/png;base64,",
                "data:text/plain;charset=utf-8;base64,aGk=",
                "data:application/octet-stream;base64,AP/+AQ==",
                "data:text/plain;base64,eA==",
                "binary 41,e9",
            ],
        ),
    ];
    let mut failures = Vec::new();
    for (name, body, expected) in cases {
        let (said, output, out) = file_api_trace(&FakeResolver::default(), body, "", &[]);
        if said != *expected {
            failures.push(format!(
                "case {name}:\n  said     {said:#?}\n  expected {expected:#?}\n{output}\npage.js:\n{}",
                out.page_js
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// Object URLs, `fetch` of one, and `FormData` holding Blobs, as Chromium has
/// them. The page holds `<img id=im>` and `<a id=a>x</a>`.
///
/// Each case's expected lines were captured from Chromium 158.0.8127.18
/// (Playwright's) running the same script in a page loaded from `file://`,
/// whose origin is `null` as a converted page's is.
#[test]
fn qml6_object_urls_fetch_and_form_data_behave_as_chromium() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("im", 1, "im", TargetKind::Image)
        .with_id("a", 2, "aText", TargetKind::Text);
    let items = r#"Image { id: im; objectName: "im" }
    Text { id: aText; objectName: "a"; property string eldurTag: "a"; text: "x" }"#;
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "object_urls",
            r#"var b = new Blob(["hi"], { type: "text/plain" });
var url = URL.createObjectURL(b);
log([/^blob:null\/[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(url), URL.createObjectURL(b) !== url, url.slice(0, 10)].join(" "));
log(URL.createObjectURL(new File(["f"], "f.txt")).indexOf("blob:null/") === 0);
try { URL.createObjectURL("x"); log("no throw"); } catch (e) { log(err(e)); }
URL.revokeObjectURL("nonsense");
log("revoked nonsense");
var u = new URL("https://example.org/a/b?c#d");
log([u.pathname, u.search, u.hash, u instanceof URL, typeof URL.createObjectURL, typeof URL.revokeObjectURL, window.URL === URL].join(" "));
fetch(url).then(function (r) {
  log([r.ok, r.status, r.statusText, r.url === url, r.headers.get("content-type"), r.headers.get("content-length"), typeof r.blob, typeof r.arrayBuffer, typeof r.bytes].join(" "));
  return r.text();
}).then(function (t) {
  log("text " + t);
  return fetch(url);
}).then(function (r) { return r.blob(); }).then(function (x) {
  log(["blob", x instanceof Blob, x !== b, x.size, x.type].join(" "));
  return fetch(url);
}).then(function (r) { return r.arrayBuffer(); }).then(function (ab) {
  log("arrayBuffer " + Object.prototype.toString.call(ab) + " " + bytes(ab));
  return fetch(url);
}).then(function (r) { return r.bytes(); }).then(function (x) {
  log("bytes " + Object.prototype.toString.call(x) + " " + bytes(x));
  URL.revokeObjectURL(url);
  return fetch(url);
}).then(function () { log("fetched after revoke"); }, function (e) { log("after revoke " + err(e)); });"#,
            &[
                "true true blob:null/",
                "true",
                "TypeError: Failed to execute 'createObjectURL' on 'URL': Overload resolution failed.",
                "revoked nonsense",
                "/a/b ?c #d true function function true",
                "true 200 OK true text/plain 2 function function function",
                "text hi",
                "blob true true 2 text/plain",
                "arrayBuffer [object ArrayBuffer] 104,105",
                "bytes [object Uint8Array] 104,105",
                "after revoke TypeError: Failed to fetch",
            ],
        ),
        (
            "form_data",
            r#"var fd = new FormData();
fd.append("a", new Blob(["x"], { type: "t/x" }));
fd.append("b", new Blob(["yy"]), "named.bin");
fd.append("c", "str");
fd.append("d", new File(["z"], "orig.txt", { type: "text/plain" }));
fd.append("e", new File(["z"], "orig.txt"), "renamed.txt");
fd.set("f", new Blob(["q"]), "set.txt");
fd.set("c", new Blob(["w"]));
["a", "b", "c", "d", "e", "f"].forEach(function (k) {
  var v = fd.get(k);
  log(k + " " + (typeof v === "string" ? "string " + v : [Object.prototype.toString.call(v), v.name, "[" + v.type + "]", v.size, v instanceof File].join(" ")));
});
log(fd.get("a") === fd.get("a"));
fd.append("g", 5);
log(typeof fd.get("g") + " " + fd.getAll("a").length);"#,
            &[
                "a [object File] blob [t/x] 1 true",
                "b [object File] named.bin [] 2 true",
                "c [object File] blob [] 1 true",
                "d [object File] orig.txt [text/plain] 1 true",
                "e [object File] renamed.txt [] 1 true",
                "f [object File] set.txt [] 1 true",
                "true",
                "string 1",
            ],
        ),
        (
            "elements",
            r#"var png = atob("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==");
var arr = new Uint8Array(png.length);
for (var i = 0; i < png.length; i++) { arr[i] = png.charCodeAt(i); }
var url = URL.createObjectURL(new Blob([arr], { type: "image/png" }));
var img = document.getElementById("im");
img.src = url;
log([img.src === url, img.getAttribute("src") === url].join(" "));
img.setAttribute("src", url);
log([img.src === url, img.getAttribute("src") === url].join(" "));
var a = document.getElementById("a");
a.href = url;
a.setAttribute("download", "f.txt");
log([a.href === url, a.getAttribute("href") === url, a.getAttribute("download")].join(" "));"#,
            &["true true", "true true", "true true f.txt"],
        ),
    ];
    let mut failures = Vec::new();
    for (name, body, expected) in cases {
        let (said, output, out) = file_api_trace(&resolver, body, items, &[]);
        if said != *expected {
            failures.push(format!(
                "case {name}:\n  said     {said:#?}\n  expected {expected:#?}\n{output}\npage.js:\n{}",
                out.page_js
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// A file input's chosen files, as a form sees them: a required input is
/// missing a value until files are chosen, `FormData(form)` holds the chosen
/// `File`s (an empty one, named "" and typed `application/octet-stream`, when
/// none is), and `form.reset()` empties the input's files, the `FileList` a
/// script kept, and the names it shows, unless the `reset` event is
/// cancelled. A selection still being read when the page clears the input
/// (`value = ""` or a reset) is dropped, with no `input` or `change`: the
/// runtime holds each read's end until the input has been cleared, then lets
/// it go and the page looks before anything else is chosen.
///
/// Chromium 158.0.8127.18 (Playwright's, `--disable-gpu`) ran the same
/// script on `<form id=f><input type=file id=up name=up required multiple>
/// </form>` with `a.txt` ("hello") and `b.txt` ("xy") set as the input's
/// files, and logged the lines up to `reset`. Chromium has no way to clear an
/// input while its selection is read, so the lines after it are the
/// standard's: a selection the page has cleared is no longer the input's.
#[test]
fn qml6_a_file_inputs_files_follow_its_form() {
    if !has_binary("qml6") {
        return;
    }
    let files = TempQmlDir::new("chosen");
    let a = files.write_file("a.txt", "hello");
    let b = files.write_file("b.txt", "xy");
    let url = |p: &PathBuf| file_url(p);
    let resolver = FakeResolver::default()
        .with_id("f", 1, "formBox", TargetKind::Box)
        .with_id("up", 2, "fileIn", TargetKind::File);
    let script = r#"function log(s) { console.log("FAPI " + s); }
var f, up, list, cancel = true;
function start() {
  f = document.getElementById("f");
  up = document.getElementById("up");
  list = up.files;
  log("empty " + up.validity.valueMissing + " " + f.checkValidity() + " " + up.files.length + " [" + up.value + "]");
  var e0 = new FormData(f).get("up");
  log("fd0 " + [Object.prototype.toString.call(e0), "[" + e0.name + "]", "[" + e0.type + "]", e0.size, e0 instanceof File].join(" "));
  f.addEventListener("reset", function (e) { if (cancel) { e.preventDefault(); } });
  up.addEventListener("input", function () { log("input " + up.files.length); });
  up.addEventListener("change", function () { log("change " + up.files.length); });
}
function chosen() {
  log("chosen " + up.files.length + " " + up.validity.valueMissing + " " + f.checkValidity() + " " + up.value);
  var all = new FormData(f).getAll("up");
  log("fd " + all.length + " " + all.map(function (x) { return x instanceof File ? x.name + ":" + x.size + ":" + x.type : "s " + x; }).join(" ") + " " + (all[0] === up.files[0]));
  f.reset();
  log("cancelled " + up.files.length + " " + list.length);
  cancel = false;
  f.reset();
  log("reset " + up.files.length + " " + list.length + " " + (list === up.files) + " [" + up.value + "] " + up.validity.valueMissing);
}
function clearValue() { up.value = ""; log("cleared " + list.length); }
function clearReset() { f.reset(); log("reset while read " + list.length); }
function settled() { log("settled " + list.length + " [" + up.value + "]"); }
"#;
    let main = format!(
        r#"Item {{
    id: root
    property int at: 0
    property int waited: 0
    // The cleared selection's read, once it has ended, is let go; until
    // then the step is taken again, and false says so.
    function release() {{
        if (Eldur._fileReadsWaiting() === 0) {{
            root.at--;
            return false;
        }}
        console.log("FAPI released " + Eldur._releaseFileReads());
        Page.settled();
        return true;
    }}
    Item {{
        id: formBox
        objectName: "f"
        property string eldurTag: "form"
        Button {{
            id: fileIn
            objectName: "up"
            property string eldurTag: "input"
            property var eldurAttrs: ({{ "type": "file", "name": "up", "required": "", "multiple": "" }})
            property var eldurChosen: []
            function eldurChoose(urls) {{ Eldur.chooseFiles(fileIn, urls); }}
        }}
    }}
    Component.onCompleted: {{
        (Page.__eldur_init || Eldur.init)(root);
        Page.start();
        step.start();
    }}
    Timer {{
        id: step
        interval: 150
        repeat: true
        onTriggered: {{
            switch (root.at++) {{
            case 0: fileIn.eldurChoose(["{a}", "{b}"]); break;
            // Both reads end at their own pace: the step waits for the
            // selection, with a deadline of its own past which the trace
            // shows what it missed.
            case 1: if (fileIn.eldurChosen.length !== 2 && ++root.waited < 40) {{ root.at--; }} break;
            case 2: Page.chosen(); console.log("FAPI label " + fileIn.eldurChosen.length); break;
            case 3: Eldur._holdFileReads(true); fileIn.eldurChoose(["{a}"]); Page.clearValue(); break;
            case 4: root.release(); break;
            case 5: fileIn.eldurChoose(["{b}"]); Page.clearReset(); break;
            case 6: if (root.release()) {{ console.log("FAPI label " + fileIn.eldurChosen.length); Qt.quit(); }} break;
            }}
        }}
    }}
}}"#,
        a = url(&a),
        b = url(&b),
    );
    let (output, out) = run_page_with_env(
        &resolver,
        script,
        &main,
        &[],
        &[("QML_XHR_ALLOW_FILE_READ", "1")],
    );
    let said: Vec<String> = output
        .lines()
        .filter_map(|l| {
            l.find("FAPI ")
                .map(|at| l[at + 5..].trim_end().to_owned())
                .or_else(|| l.find("Uncaught").map(|at| l[at..].trim_end().to_owned()))
        })
        .collect();
    assert_eq!(
        said,
        [
            "empty true false 0 []",
            "fd0 [object File] [] [application/octet-stream] 0 true",
            "input 2",
            "change 2",
            "chosen 2 false true C:\\fakepath\\a.txt",
            "fd 2 a.txt:5:text/plain b.txt:2:text/plain true",
            "cancelled 2 2",
            "reset 0 0 true [] true",
            "label 0",
            "cleared 0",
            "released 1",
            "settled 0 []",
            "reset while read 0",
            "released 1",
            "settled 0 []",
            "label 0",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// What `log(…)` and an uncaught error said, in order, in a qml6 run's
/// output.
fn fapi_lines(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|l| {
            l.find("FAPI ")
                .map(|at| l[at + 5..].trim_end().to_owned())
                .or_else(|| l.find("Uncaught").map(|at| l[at..].trim_end().to_owned()))
        })
        .collect()
}

/// An object URL is its page's: another page of the engine fetches it while
/// the page that made it is up, covered or not, and once that page has gone
/// the URL names nothing and its Blob is not kept (FileAPI §8.3: a
/// document's blob URL store entries are revoked when it unloads).
#[test]
fn qml6_an_object_url_goes_with_its_page() {
    if !has_binary("qml6") {
        return;
    }
    let script = r#"function log(s) { console.log("FAPI " + s); }
var url;
function make() { url = URL.createObjectURL(new Blob(["kept"])); }
function get(when) {
  fetch(url).then(function (r) { return r.text(); })
    .then(function (t) { log(when + " " + t); }, function (e) { log(when + " " + e.name + ": " + e.message); });
}
"#;
    let main = r#"Item {
    id: root
    property var a
    property var b
    Component { id: pageMaker; Item {} }
    Component.onCompleted: {
        a = pageMaker.createObject(root, { objectName: "A" });
        (Page.__eldur_init || Eldur.init)(a);
        Page.make();
        b = pageMaker.createObject(root, { objectName: "B" });
        (Page.__eldur_init || Eldur.init)(b);
        Page.get("covered");
        step.start();
    }
    Timer {
        id: step
        interval: 150
        repeat: true
        property int at: 0
        onTriggered: {
            switch (at++) {
            case 0: root.a.destroy(); break;
            case 1: Page.get("gone"); break;
            case 2:
                (Page.__eldur_init || Eldur.init)(pageMaker.createObject(root, { objectName: "C" }));
                console.log("FAPI kept " + Object.keys(Eldur._blobUrls).length);
                Qt.quit();
                break;
            }
        }
    }
}"#;
    let (output, out) = run_page_with_modules(&FakeResolver::default(), script, main, &[]);
    assert_eq!(
        fapi_lines(&output),
        ["covered kept", "gone TypeError: Failed to fetch", "kept 0"],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// QML's `Image` knows no `blob:` scheme, so an `<img>` given an object URL
/// is shown from a `data:` URL of the Blob's bytes, while the page still sees
/// the URL it set (Chromium loads the same 1×1 PNG, `naturalWidth` 1). A
/// link to one is followed only from input, which `eldur_convert`'s
/// `object_urls_e2e` taps.
#[test]
fn qml6_an_image_shows_an_object_url() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("im", 1, "im", TargetKind::Image)
        .with_id("a", 2, "aText", TargetKind::Text);
    let (said, output, out) = file_api_trace(
        &resolver,
        r#"var png = atob("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==");
var arr = new Uint8Array(png.length);
for (var i = 0; i < png.length; i++) { arr[i] = png.charCodeAt(i); }
var url = URL.createObjectURL(new Blob([arr], { type: "image/png" }));
document.getElementById("im").src = url;"#,
        r#"Image { id: im; objectName: "im" }
    Text { id: aText; objectName: "a"; property string eldurTag: "a"; text: "x" }
    Timer { running: true; interval: 200; onTriggered: console.log("FAPI image " + im.status + " " + im.sourceSize.width + " " + String(im.source).slice(0, 22)) }"#,
        &[],
    );
    assert_eq!(
        said,
        ["image 1 1 data:image/png;base64,"],
        "{output}\npage.js:\n{}",
        out.page_js
    );
    assert!(!output.contains("Protocol \"blob\" is unknown"), "{output}");
}

/// Every event is an `Event`: one a page makes, one of the kinds made from
/// it, and one the runtime dispatches.
///
/// Chromium 158.0.8127.18 (Playwright's, `--disable-gpu`) ran the same
/// script and gave ten `true`s.
#[test]
fn qml6_every_event_is_an_event() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, out) = file_api_trace(
        &FakeResolver::default(),
        r#"var t = new EventTarget(), seen = "";
t.addEventListener("x", function (e) { seen = String(e instanceof Event); });
t.dispatchEvent(new Event("x"));
log([new Event("a") instanceof Event, new CustomEvent("a") instanceof Event,
  new ProgressEvent("a") instanceof Event, new ProgressEvent("a") instanceof ProgressEvent,
  new PromiseRejectionEvent("unhandledrejection", { promise: Promise.resolve() }) instanceof Event,
  new KeyboardEvent("k") instanceof Event, new MouseEvent("m") instanceof Event,
  Object.getPrototypeOf(new Event("a")) === Event.prototype, new Event("a").constructor === Event, seen].join(" "));"#,
        "",
        &[],
    );
    assert_eq!(
        said,
        ["true true true true true true true true true true"],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A stand-in `Ljos.WebRtc` for qml6, with what the runtime uses of Ljós's
/// (its `docs/ARCHITECTURE.md`): a peer connection whose data channels open
/// at once and echo what is sent, in order, as Ljós's `message(data, binary)`
/// would deliver it from a peer, one message a tick. `sendBinary` takes what
/// Ljós's takes, an ArrayBuffer or a view, and throws a `TypeError` for
/// anything else. As Ljós's driver does, it tells `bufferedAmount`, the bytes
/// sent and not yet delivered, after the turn that sent them, and signals
/// `bufferedAmountLow` when delivering takes it from above
/// `bufferedAmountLowThreshold` to it or below.
///
/// Its media part has the types and members of Ljós's M2b
/// (`ljos_webrtc/src/types.rs`): `MediaTrack`, `RtpTransceiver`, `RtpSender`,
/// `RtpReceiver`, and a connection's `addTrack`, `addTransceiver`, lists and
/// `track` signal. Offers and answers are JSEP's in miniature: a section per
/// transceiver with its mid, direction and msid; answering intersects the
/// directions; `track` is told for each section the other end began sending,
/// after the signaling state and before the request resolves, as Ljós's
/// `sync()` tells it. A received track unmutes 20 ms after the answer when
/// the other end's sender sends a live, enabled track that makes media
/// (audio, a camera or the "bars" pattern), as Ljós's does at its first
/// packet; `close()` stops the transceivers and ends the received tracks,
/// as Ljós's `closed()`. A received track's `videoOutput` is logged.
const FAKE_LJOS_WEBRTC: &[(&str, &str)] = &[
    (
        "Ljos/WebRtc/qmldir",
        "module Ljos.WebRtc\nPeerConnection 1.0 PeerConnection.qml\nDataChannel 1.0 DataChannel.qml\n\
         MediaTrack 1.0 MediaTrack.qml\nRtpTransceiver 1.0 RtpTransceiver.qml\n\
         RtpSender 1.0 RtpSender.qml\nRtpReceiver 1.0 RtpReceiver.qml\n",
    ),
    (
        "Ljos/WebRtc/PeerConnection.qml",
        r#"import QtQuick
import "hub.js" as Hub
QtObject {
    id: pc
    property var iceServers: []
    property string iceTransportPolicy: "all"
    property string bundlePolicy: "balanced"
    property string signalingState: "stable"
    property string iceGatheringState: "new"
    property string iceConnectionState: "new"
    property string connectionState: "new"
    property string sctpState: ""
    property var canTrickleIceCandidates: null
    property var localDescription: null
    property var remoteDescription: null
    property var currentLocalDescription: null
    property var pendingLocalDescription: null
    property var currentRemoteDescription: null
    property var pendingRemoteDescription: null
    property var txs: []
    property bool isClosed: false
    property int serial: 0
    property int requests: 0
    property int version: 0
    property int mids: 0
    property bool needs: false
    property var jobs: []
    signal negotiationNeeded()
    signal iceCandidate(var candidate)
    signal dataChannel(var channel)
    signal resolved(int request, var value)
    signal rejected(int request, string name, string message)
    signal track(var receiver, var track, var transceiver, var streams)
    Component.onCompleted: serial = Hub.add(pc)
    property Timer runner: Timer {
        interval: 0
        onTriggered: {
            var now = pc.jobs;
            pc.jobs = [];
            now.forEach(function (job) { job(); });
        }
    }
    property Timer linker: Timer {
        interval: 20
        onTriggered: pc.link()
    }
    function later(job) {
        jobs.push(job);
        runner.start();
    }
    function fail(name, message) {
        throw new Error(name + ": " + message);
    }
    // An operation's request id; it settles in a later turn, in order.
    function request(work) {
        var id = ++requests;
        later(function () {
            if (pc.isClosed)
                return;
            var value;
            try {
                value = work();
            } catch (e) {
                var m = /^([A-Za-z]*Error): ([\s\S]*)$/.exec(String(e.message));
                pc.rejected(id, m ? m[1] : "OperationError", m ? m[2] : String(e.message));
                return;
            }
            pc.resolved(id, value === undefined ? null : value);
        });
        return id;
    }
    function sends(d) { return d === "sendrecv" || d === "sendonly"; }
    function receives(d) { return d === "sendrecv" || d === "recvonly"; }
    function reverse(d) { return d === "sendonly" ? "recvonly" : d === "recvonly" ? "sendonly" : d; }
    function direction(s, r) { return s && r ? "sendrecv" : s ? "sendonly" : r ? "recvonly" : "inactive"; }
    function need() {
        if (needs || isClosed)
            return;
        needs = true;
        later(function () {
            pc.needs = false;
            if (!pc.isClosed && pc.signalingState === "stable")
                pc.negotiationNeeded();
        });
    }
    function make(kind, dir, track, streams) {
        var remote = Qt.createComponent("MediaTrack.qml").createObject(pc, {
            kind: kind, fakeRemote: true, fakeMuted: true, fakeTrackId: Hub.uuid()
        });
        var tx = Qt.createComponent("RtpTransceiver.qml").createObject(pc, {
            direction: dir, fakeKind: kind, fakeStreams: streams || [], fakeId: Hub.uuid()
        });
        tx.sender = Qt.createComponent("RtpSender.qml").createObject(tx, { track: track || null });
        tx.receiver = Qt.createComponent("RtpReceiver.qml").createObject(tx, { track: remote });
        txs.push(tx);
        return tx;
    }
    function given(track) {
        if (!track || typeof track !== "object" || track.trackId === undefined || track.readyState === undefined)
            fail("TypeError", "a MediaTrack is needed");
        if (track.readyState === "ended")
            fail("InvalidStateError", "the track has ended");
        return track;
    }
    function sentAlready(track) {
        return txs.some(function (t) { return t.sender.track === track && !t.fakeStopped; });
    }
    function strings(list) {
        return list ? Array.prototype.slice.call(list).map(String) : [];
    }
    function addTrack(track, streams) {
        given(track);
        if (isClosed)
            fail("InvalidStateError", "the connection is closed");
        if (sentAlready(track))
            fail("InvalidAccessError", "the track is already sent on this connection");
        var ids = strings(streams);
        var tx = null;
        for (var i = 0; i < txs.length && !tx; ++i) {
            var t = txs[i];
            if (!t.fakeStopped && t.fakeKind === track.kind && !t.sender.track && !t.fakeSent)
                tx = t;
        }
        if (tx) {
            tx.sender.track = track;
            tx.fakeStreams = ids;
            tx.direction = tx.direction === "recvonly" ? "sendrecv" : tx.direction === "inactive" ? "sendonly" : tx.direction;
        } else {
            tx = make(track.kind, "sendrecv", track, ids);
        }
        need();
        return tx.sender;
    }
    function addTransceiver(what, init) {
        var dir = "sendrecv";
        if (init && init.direction !== undefined) {
            dir = String(init.direction);
            if (["sendrecv", "sendonly", "recvonly", "inactive"].indexOf(dir) < 0)
                fail("TypeError", "not a transceiver's direction");
        }
        var streams = init ? strings(init.streams) : [];
        var track = null;
        var kind;
        if (what && typeof what === "object") {
            track = given(what);
            kind = track.kind;
        } else {
            kind = String(what);
            if (kind !== "audio" && kind !== "video")
                fail("TypeError", "a transceiver is for \"audio\" or \"video\"");
        }
        if (isClosed)
            fail("InvalidStateError", "the connection is closed");
        if (track && sentAlready(track))
            fail("InvalidAccessError", "the track is already sent on this connection");
        var tx = make(kind, dir, track, streams);
        need();
        return tx;
    }
    function getTransceivers() { return txs.slice(); }
    function getSenders() { return txs.filter(function (t) { return !t.fakeStopped; }).map(function (t) { return t.sender; }); }
    function getReceivers() { return txs.filter(function (t) { return !t.fakeStopped; }).map(function (t) { return t.receiver; }); }
    // A media section as JSEP writes it: its mid, direction and, when it
    // sends, the msid of what it sends ("-" for no stream).
    function section(t, dir) {
        var lines = ["m=" + t.fakeKind + " " + (t.fakeStopped ? 0 : 9) + " UDP/TLS/RTP/SAVPF 96", "a=mid:" + t.fakeMid, "a=" + dir];
        if (sends(dir)) {
            var id = t.sender.track ? t.sender.track.trackId : t.fakeId;
            (t.fakeStreams.length ? t.fakeStreams : ["-"]).forEach(function (s) { lines.push("a=msid:" + s + " " + id); });
        }
        return lines.join("\r\n");
    }
    function sdp(sections) {
        version += 1;
        return ["v=0", "o=- " + serial + " " + version + " IN IP4 127.0.0.1", "s=-", "t=0 0"].concat(sections).join("\r\n") + "\r\n";
    }
    function parse(text) {
        var out = [];
        var serialOf = /^o=- (\d+) /m.exec(text);
        String(text).split(/\r?\n/).forEach(function (l) {
            if (l.indexOf("m=") === 0) {
                var parts = l.substring(2).split(" ");
                out.push({ kind: parts[0], rejected: parts[1] === "0", dir: "sendrecv", mid: null, streams: [], track: null });
                return;
            }
            var s = out[out.length - 1];
            if (!s)
                return;
            if (/^a=(sendrecv|sendonly|recvonly|inactive)$/.test(l))
                s.dir = l.substring(2);
            else if (l.indexOf("a=mid:") === 0)
                s.mid = l.substring(6);
            else if (l.indexOf("a=msid:") === 0) {
                var p = l.substring(7).split(" ");
                if (p[0] !== "-" && s.streams.indexOf(p[0]) < 0)
                    s.streams.push(p[0]);
                s.track = p[1] || null;
            }
        });
        out.serial = serialOf ? Number(serialOf[1]) : 0;
        return out;
    }
    function byMid(mid) {
        for (var i = 0; i < txs.length; ++i) {
            if (txs[i].fakeMid === mid)
                return txs[i];
        }
        return null;
    }
    function offer() {
        var sections = [];
        txs.forEach(function (t) {
            if (t.fakeMid === "") {
                if (t.fakeStopped)
                    return;
                t.fakeMid = String(pc.mids++);
            }
            sections.push(pc.section(t, t.fakeStopped ? "inactive" : t.direction));
        });
        return { type: "offer", sdp: sdp(sections) };
    }
    function answer() {
        if (signalingState !== "have-remote-offer")
            fail("InvalidStateError", "there is no remote offer to answer");
        var sections = parse(remoteDescription.sdp).map(function (r) {
            var t = pc.byMid(r.mid);
            var dir = r.rejected || t.fakeStopped ? "inactive"
                : pc.direction(pc.sends(t.direction) && pc.receives(r.dir), pc.receives(t.direction) && pc.sends(r.dir));
            return pc.section(t, dir);
        });
        return { type: "answer", sdp: sdp(sections) };
    }
    function createOffer(options) {
        return request(function () { return pc.offer(); });
    }
    function createAnswer(options) {
        return request(function () { return pc.answer(); });
    }
    function setLocalDescription(desc) {
        return request(function () {
            var d = desc;
            if (!d)
                d = pc.signalingState === "have-remote-offer" ? pc.answer() : pc.offer();
            d = { type: String(d.type), sdp: String(d.sdp) };
            pc.localDescription = d;
            if (d.type === "offer") {
                pc.pendingLocalDescription = d;
                pc.txs.forEach(function (t) { if (t.fakeMid !== "") t.mid = t.fakeMid; });
                pc.signalingState = "have-local-offer";
            } else {
                pc.currentLocalDescription = d;
                pc.pendingLocalDescription = null;
                pc.currentRemoteDescription = pc.remoteDescription;
                pc.pendingRemoteDescription = null;
                pc.parse(d.sdp).forEach(function (s) { pc.settle(pc.byMid(s.mid), s.dir); });
                pc.signalingState = "stable";
                pc.connect();
            }
        });
    }
    function setRemoteDescription(desc) {
        return request(function () {
            var d = { type: String(desc.type), sdp: String(desc.sdp) };
            var sections = pc.parse(d.sdp);
            pc.remoteDescription = d;
            pc.peer = sections.serial;
            if (d.type === "offer") {
                pc.pendingRemoteDescription = d;
                sections.forEach(function (s) {
                    var t = pc.byMid(s.mid);
                    for (var i = 0; i < pc.txs.length && !t; ++i) {
                        var c = pc.txs[i];
                        if (c.fakeMid === "" && !c.fakeStopped && c.fakeKind === s.kind)
                            t = c;
                    }
                    if (!t)
                        t = pc.make(s.kind, "recvonly", null, []);
                    t.fakeMid = s.mid;
                    t.mid = s.mid;
                    t.fakeRemote = s;
                });
                pc.signalingState = "have-remote-offer";
            } else {
                pc.currentRemoteDescription = d;
                pc.pendingRemoteDescription = null;
                pc.currentLocalDescription = pc.localDescription;
                pc.pendingLocalDescription = null;
                sections.forEach(function (s) {
                    var t = pc.byMid(s.mid);
                    t.fakeRemote = s;
                    pc.settle(t, pc.reverse(s.dir));
                });
                pc.signalingState = "stable";
                pc.connect();
            }
            pc.announce();
        });
    }
    property int peer: 0
    function settle(t, dir) {
        if (!t || t.fakeStopped)
            return;
        t.currentDirection = dir;
        if (sends(dir))
            t.fakeSent = true;
    }
    // `track` for each section the other end began sending, as Ljós's
    // sync() tells it: after the state, before the request resolves.
    function announce() {
        txs.forEach(function (t) {
            var r = t.fakeRemote;
            if (r && !r.rejected && pc.sends(r.dir) && !t.fakeStopped) {
                if (!t.fakeTold) {
                    t.fakeTold = true;
                    if (r.track)
                        t.receiver.track.fakeTrackId = r.track;
                    pc.track(t.receiver, t.receiver.track, t, r.streams);
                }
            } else {
                t.fakeTold = false;
            }
        });
    }
    function connect() {
        iceConnectionState = "connected";
        connectionState = "connected";
        linker.start();
        var other = Hub.find(peer);
        if (other)
            other.linker.start();
    }
    // A received track unmutes at its first packet: when the other end's
    // sender sends a live, enabled track that makes media.
    function link() {
        var other = Hub.find(peer);
        if (!other || isClosed || other.isClosed)
            return;
        txs.forEach(function (t) {
            var o = other.byMid(t.fakeMid);
            var l = o && o.sender.track;
            if (!t.fakeStopped && receives(t.currentDirection) && l && sends(o.currentDirection) && l.enabled
                    && l.readyState === "live" && (l.kind === "audio" || l.camera || l.pattern === "bars"))
                t.receiver.track.fakeMuted = false;
        });
    }
    function addIceCandidate(candidate) {
        return request(function () {});
    }
    function createDataChannel(label, init) {
        return Qt.createComponent("DataChannel.qml").createObject(this, { label: label });
    }
    // As Ljós's closed(): stopped transceivers, ended received tracks.
    function close() {
        if (isClosed)
            return;
        isClosed = true;
        txs.forEach(function (t) {
            t.fakeStopped = true;
            t.direction = "stopped";
            t.currentDirection = null;
            t.receiver.track.fakeReadyState = "ended";
        });
    }
}
"#,
    ),
    (
        "Ljos/WebRtc/DataChannel.qml",
        r#"import QtQuick
QtObject {
    id: channel
    property string label: ""
    property bool ordered: true
    property int maxPacketLifeTime: -1
    property int maxRetransmits: -1
    property string protocol: ""
    property bool negotiated: false
    property int id: 1
    property string readyState: "connecting"
    property int bufferedAmount: 0
    property int bufferedAmountLowThreshold: 0
    property var queue: []
    property int queued: 0
    signal opened()
    signal message(var data, bool binary)
    signal bufferedAmountLow()
    signal error(string name, string message)
    signal closing()
    signal closed()
    property Timer opener: Timer {
        running: true
        interval: 0
        onTriggered: { channel.readyState = "open"; channel.opened(); }
    }
    property Timer teller: Timer {
        interval: 0
        onTriggered: channel.bufferedAmount = channel.queued
    }
    // A repeating Timer of interval 0 never fires.
    property Timer pump: Timer {
        interval: 1
        repeat: true
        onTriggered: {
            var m = channel.queue.shift();
            if (m === undefined) {
                stop();
                return;
            }
            var was = channel.queued;
            channel.queued -= m[2];
            channel.bufferedAmount = channel.queued;
            channel.message(m[0], m[1]);
            var low = channel.bufferedAmountLowThreshold;
            if (was > low && channel.queued <= low)
                channel.bufferedAmountLow();
        }
    }
    function put(data, binary, size) {
        queue.push([data, binary, size]);
        queued += size;
        teller.start();
        pump.start();
    }
    function utf8Length(s) {
        var n = 0;
        for (var i = 0; i < s.length; ++i) {
            var c = s.charCodeAt(i);
            if (c < 0x80) n += 1;
            else if (c < 0x800) n += 2;
            else if (c >= 0xd800 && c < 0xdc00 && i + 1 < s.length
                     && s.charCodeAt(i + 1) >= 0xdc00 && s.charCodeAt(i + 1) < 0xe000) { n += 4; ++i; }
            else n += 3;
        }
        return n;
    }
    function send(text) {
        var s = String(text);
        put(s, false, utf8Length(s));
    }
    function sendBinary(data) {
        var copy;
        if (data instanceof ArrayBuffer) {
            copy = data.slice(0);
        } else if (ArrayBuffer.isView(data)) {
            copy = data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength);
        } else {
            throw new TypeError("sendBinary takes an ArrayBuffer or a view of one");
        }
        put(copy, true, copy.byteLength);
    }
    function close() {}
}
"#,
    ),
    (
        "Ljos/WebRtc/MediaTrack.qml",
        r#"import QtQuick
import "hub.js" as Hub
QtObject {
    property string kind: ""
    property string label: ""
    // Ljós's readonly properties: only the module sets them.
    readonly property string trackId: fakeTrackId
    property bool enabled: true
    readonly property bool muted: fakeMuted
    readonly property string readyState: fakeReadyState
    property var camera: null
    property real tone: 0
    property string pattern: ""
    property var videoOutput: null
    readonly property bool remote: fakeRemote
    property string fakeTrackId: ""
    property bool fakeMuted: false
    property string fakeReadyState: "live"
    property bool fakeRemote: false
    signal ended()
    Component.onCompleted: {
        if (kind === "")
            kind = camera || pattern !== "" ? "video" : "audio";
        if (fakeTrackId === "")
            fakeTrackId = Hub.uuid();
    }
    onVideoOutputChanged: console.log("FAPI fake videoOutput " + (videoOutput ? videoOutput.objectName : "null"))
    function stop() {
        fakeReadyState = "ended";
    }
}
"#,
    ),
    (
        "Ljos/WebRtc/RtpTransceiver.qml",
        r#"import QtQuick
QtObject {
    property var mid: null
    property string direction: "sendrecv"
    property var currentDirection: null
    property var sender: null
    property var receiver: null
    // The fake's own bookkeeping, which Ljós keeps natively.
    property string fakeKind: ""
    property string fakeMid: ""
    property string fakeId: ""
    property var fakeStreams: []
    property var fakeRemote: null
    property bool fakeStopped: false
    property bool fakeTold: false
    property bool fakeSent: false
    function stop() {
        if (fakeStopped)
            return;
        fakeStopped = true;
        direction = "stopped";
        currentDirection = null;
        receiver.track.fakeReadyState = "ended";
    }
}
"#,
    ),
    (
        "Ljos/WebRtc/RtpSender.qml",
        r#"import QtQuick
QtObject {
    property var track: null
    property int packetsSent: 0
    property real bytesSent: 0
    property int framesEncoded: 0
}
"#,
    ),
    (
        "Ljos/WebRtc/RtpReceiver.qml",
        r#"import QtQuick
QtObject {
    property var track: null
    property int packetsReceived: 0
    property real bytesReceived: 0
    property int framesDecoded: 0
    property real audioLevel: 0
}
"#,
    ),
    (
        "Ljos/WebRtc/hub.js",
        r#".pragma library
// The fake connections of a run, so one end can see the other's senders.
var connections = [];
var made = 0;
function add(pc) {
    connections.push(pc);
    return connections.length;
}
function find(serial) {
    return connections[serial - 1] || null;
}
function uuid() {
    made += 1;
    return "fake-track-" + made;
}
"#,
    ),
];

/// A data channel sends a Blob's bytes, at once, and with `binaryType` "blob"
/// delivers what it receives as Blobs.
///
/// Chromium 158.0.8127.18 (Playwright's) ran the same script over two
/// connected peer connections whose far side echoed each message back. It
/// logged these lines, also warning of the bogus `binaryType`, but it put
/// `string text` before the first Blob: Chromium reads a Blob given to
/// `send` asynchronously and sends the text meanwhile. Eldur has the bytes
/// already, so its messages go in the order they were sent, as they would in
/// Chromium for ArrayBuffers.
#[test]
fn qml6_a_data_channel_sends_and_delivers_blobs() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, out) = file_api_trace(
        &FakeResolver::default(),
        r#"var pc = new RTCPeerConnection();
var ch = pc.createDataChannel("files");
ch.onopen = function () {
  log("open " + ch.binaryType + " " + ch.bufferedAmount);
  ch.binaryType = "bogus";
  log("bogus " + ch.binaryType);
  ch.send(new Uint8Array([7]));
};
var n = 0;
var chain = Promise.resolve();
ch.onmessage = function (e) {
  var d = e.data;
  n++;
  if (n === 1) {
    log("first " + Object.prototype.toString.call(d) + " " + bytes(d));
    ch.binaryType = "blob";
    ch.send(new Blob(["hé", new Uint8Array([1, 2])], { type: "x/y" }));
    log("after blob " + ch.bufferedAmount);
    ch.send(new Uint8Array([5, 6, 7]));
    log("after u8 " + ch.bufferedAmount);
    ch.send("text");
    log("after text " + ch.bufferedAmount);
    ch.send(new Blob([]));
    log("after empty " + ch.bufferedAmount);
    return;
  }
  var kind = typeof d === "string" ? "string " + d : Object.prototype.toString.call(d) + " " + d.size + " [" + d.type + "]";
  chain = chain.then(function () { return typeof d === "string" ? "" : d.arrayBuffer().then(bytes); }).then(function (b) { log(kind + " " + b); });
};"#,
        "",
        FAKE_LJOS_WEBRTC,
    );
    assert_eq!(
        said,
        [
            "open arraybuffer 0",
            "bogus arraybuffer",
            "first [object ArrayBuffer] 7",
            "after blob 5",
            "after u8 8",
            "after text 12",
            "after empty 12",
            "[object Blob] 5 [] 104,195,169,1,2",
            "[object Blob] 3 [] 5,6,7",
            "string text",
            "[object Blob] 0 []",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
    assert!(
        output.contains("The provided value 'bogus' is not a valid enum value of type BinaryType."),
        "{output}"
    );
}

/// A page that sends more than a data channel holds at once, as WebRTC's
/// datachannel/datatransfer sample does: it sends until `bufferedAmount`
/// reaches a high-water mark, and sends again on `bufferedamountlow`, which
/// fires once the channel has sent down to `bufferedAmountLowThreshold`.
///
/// How many `bufferedamountlow` events come once everything is sent depends
/// on how far the channel has drained when each one is handled, so the test
/// counts what does not: each pause that leaves data unsent is ended by one.
///
/// Chromium 158.0.8127.18 (Playwright's, `--disable-gpu`) ran `bulk` on a
/// channel between two local peer connections whose far side echoed each
/// message back, four times, logging these lines each time.
#[test]
fn qml6_a_data_channel_sends_again_when_its_buffer_runs_low() {
    if !has_binary("qml6") {
        return;
    }
    // The stand-in delivers a message a tick, and a QML Timer ticks at best
    // every 16 ms (it follows the animation timer): 64 messages take over a
    // second, so the page has several.
    let (said, output, out) = file_api_trace_with(
        &FakeResolver::default(),
        &TraceRun {
            settle_ms: 5000,
            ..TraceRun::default()
        },
        r#"function bulk(ch) {
  var chunk = 16384, total = 64 * chunk, high = 8 * chunk, low = chunk;
  var data = "X".repeat(chunk);
  var sent = 0, received = 0, pauses = 0, resumes = 0, lows = 0, early = 0;
  function send() {
    while (sent < total) {
      ch.send(data);
      sent += chunk;
      if (ch.bufferedAmount >= high) {
        if (sent < total) {
          pauses++;
        }
        return;
      }
    }
  }
  ch.addEventListener("open", function () {
    ch.bufferedAmountLowThreshold = low;
    log("threshold " + ch.bufferedAmountLowThreshold);
    send();
    log("first turn " + sent + " " + ch.bufferedAmount);
  });
  ch.addEventListener("bufferedamountlow", function (e) {
    lows++;
    if (ch.bufferedAmount > low) {
      early++;
    }
    if (lows === 1) {
      log("low " + e.type + " " + (e.target === ch) + " " + (e instanceof Event) + " " + (ch.bufferedAmount <= low));
    }
    if (sent < total) {
      resumes++;
    }
    send();
  });
  ch.addEventListener("message", function (e) {
    received += e.data.length;
    if (received === total) {
      log("received " + received + " sent " + sent + " paused " + (pauses > 1) + " resumed " + (resumes === pauses) + " early " + early + " left " + ch.bufferedAmount);
    }
  });
}
bulk(new RTCPeerConnection().createDataChannel("bulk"));"#,
        "",
        FAKE_LJOS_WEBRTC,
    );
    assert_eq!(
        said,
        [
            "threshold 16384",
            "first turn 131072 131072",
            "low bufferedamountlow true true true",
            "received 1048576 sent 1048576 paused true resumed true early 0 left 0",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// Closing a peer connection closes its data channels: the states change at
/// once but the channels' `readyState` holds until a task fires `closing` and
/// `close` on each one that was open, the last made first, and only `close`
/// on one that never opened. `send` still takes data in between, and what it
/// took stays in `bufferedAmount` once the channel has closed.
///
/// Chromium 158.0.8127.18 (Playwright's, `--disable-gpu`) ran `closing` on
/// two open channels made by the first of two connected local peer
/// connections, three times, logging these lines each time.
#[test]
fn qml6_closing_a_peer_connection_closes_its_data_channels() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, out) = file_api_trace(
        &FakeResolver::default(),
        r#"function closing(pc, dc1, dc3, log) {
  var out = [];
  [["dc1", dc1], ["dc3", dc3]].forEach(function (p) {
    ["closing", "close", "error"].forEach(function (t) {
      p[1].addEventListener(t, function (e) { out.push(p[0] + ":" + e.type + ":" + p[1].readyState + ":" + (e instanceof Event)); });
    });
  });
  pc.close();
  out.push("after close " + dc1.readyState + " " + dc3.readyState + " " + pc.connectionState + " " + pc.signalingState);
  try { dc1.send("late"); out.push("sent " + dc1.bufferedAmount); } catch (e) { out.push("send threw " + e.name); }
  out.push("sync end");
  setTimeout(function () {
    out.push("t0");
    try { dc1.send("later"); out.push("sent2"); } catch (e) { out.push("send2 threw " + e.name + " " + dc1.readyState + " " + dc1.bufferedAmount); }
    log(out.join(" | "));
    var o = [];
    var pc2 = new RTCPeerConnection();
    var dc = pc2.createDataChannel("y");
    ["open", "closing", "close"].forEach(function (t) { dc.addEventListener(t, function () { o.push("dc:" + t + ":" + dc.readyState); }); });
    pc2.close();
    o.push("after close " + dc.readyState);
    o.push("sync end");
    setTimeout(function () { o.push("later " + dc.readyState); log(o.join(" | ")); }, 300);
  }, 0);
}
var pc = new RTCPeerConnection();
var dc1 = pc.createDataChannel("x"), dc3 = pc.createDataChannel("z");
var opened = 0;
function both() {
  if (++opened === 2) {
    closing(pc, dc1, dc3, log);
  }
}
dc1.onopen = both;
dc3.onopen = both;"#,
        "",
        FAKE_LJOS_WEBRTC,
    );
    assert_eq!(
        said,
        [
            "after close open open closed closed | sent 4 | sync end | dc3:closing:closing:true | dc3:close:closed:true | dc1:closing:closing:true | dc1:close:closed:true | t0 | send2 threw InvalidStateError closed 4",
            "after close connecting | sync end | dc:close:closed | later closed",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A string sent on a data channel adds its UTF-8 length to `bufferedAmount`,
/// a lone surrogate counting as the three bytes of U+FFFD that replace it.
///
/// Chromium 158.0.8127.18 (Playwright's, `--disable-gpu`), sending the same
/// strings on an open channel between two local peer connections, added
/// 5, 3, 4, 4, 3 and 65536.
#[test]
fn qml6_a_data_channel_counts_the_utf8_bytes_of_what_it_sends() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, out) = file_api_trace(
        &FakeResolver::default(),
        r#"var pc = new RTCPeerConnection();
var ch = pc.createDataChannel("bytes");
ch.onopen = function () {
  var added = [];
  ["\ud800é", "\udc00", "a\ud800", "😀", "€", "x".repeat(65536)].forEach(function (s) {
    var at = ch.bufferedAmount;
    ch.send(s);
    added.push(ch.bufferedAmount - at);
  });
  log("added " + added.join(" "));
};"#,
        "",
        FAKE_LJOS_WEBRTC,
    );
    assert_eq!(
        said,
        ["added 5 3 4 4 3 65536"],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A stand-in `QtMultimedia` with one camera and one microphone, as
/// Chromium's fake devices are named, for a page that calls `getUserMedia`
/// in qml6 off-screen, which has none. Imported before Qt's own, it hides
/// it, so it also has the members of `MediaPlayer`, `AudioOutput`,
/// `VideoOutput` and `CaptureSession` the runtime uses: what a case checks
/// with it is where Eldur sends media, not how Qt plays it (and Qt's
/// `VideoOutput` needs a GPU off-screen).
const FAKE_QT_MULTIMEDIA: &[(&str, &str)] = &[
    (
        "QtMultimedia/qmldir",
        "module QtMultimedia\nMediaDevices 6.0 MediaDevices.qml\nCamera 6.0 Camera.qml\n\
         AudioInput 6.0 AudioInput.qml\nAudioOutput 6.0 AudioOutput.qml\n\
         MediaPlayer 6.0 MediaPlayer.qml\nVideoOutput 6.0 VideoOutput.qml\n\
         CaptureSession 6.0 CaptureSession.qml\n",
    ),
    (
        "QtMultimedia/MediaDevices.qml",
        r#"import QtQuick
QtObject {
    property var videoInputs: [{ id: "fake-camera", description: "fake_device_0", isDefault: true }]
    property var audioInputs: [{ id: "fake-mic", description: "Fake Default Audio Input", isDefault: true }]
    property var audioOutputs: []
}
"#,
    ),
    (
        "QtMultimedia/Camera.qml",
        r#"import QtQuick
QtObject {
    property var cameraDevice: null
    property bool active: false
    property int error: 0
    property string errorString: ""
    property var cameraFormat: ({ resolution: Qt.size(640, 480), maxFrameRate: 30 })
    signal errorOccurred(int error, string errorString)
}
"#,
    ),
    (
        "QtMultimedia/AudioInput.qml",
        r#"import QtQuick
QtObject {
    property var device: null
    property bool muted: false
    property real volume: 1
}
"#,
    ),
    (
        "QtMultimedia/AudioOutput.qml",
        r#"import QtQuick
QtObject {
    property var device: null
    property bool muted: false
    property real volume: 1
}
"#,
    ),
    (
        "QtMultimedia/MediaPlayer.qml",
        r#"import QtQuick
QtObject {
    property url source
    property var audioOutput: null
    property var videoOutput: null
    property int mediaStatus: 0
    property int playbackState: 0
    property int loops: 1
    property real position: 0
    property var videoTracks: []
    property int activeVideoTrack: -1
    property var metaData: null
    signal errorOccurred(int error, string errorString)
    function play() { playbackState = 1; }
    function pause() { playbackState = 2; }
    function stop() { playbackState = 0; }
    function setPosition(p) { position = p; }
}
"#,
    ),
    (
        "QtMultimedia/VideoOutput.qml",
        r#"import QtQuick
Item {
    property rect sourceRect: Qt.rect(0, 0, 0, 0)
    // Qt 6.9's: drops the frame shown. Counted, for a case to see it.
    property int cleared: 0
    function clearOutput() { cleared++; }
}
"#,
    ),
    (
        "QtMultimedia/CaptureSession.qml",
        r#"import QtQuick
QtObject {
    property var camera: null
    property var videoOutput: null
    property var audioInput: null
    property var audioOutput: null
    // An output taken off the session loses its frame's `sourceRect`, as
    // on the backends that clear it, so a case sees what the runtime kept
    // of the size before then, not what the output happens to still hold.
    property var shown: null
    onVideoOutputChanged: {
        if (shown && shown !== videoOutput) {
            shown.sourceRect = Qt.rect(0, 0, 0, 0);
        }
        shown = videoOutput;
    }
}
"#,
    ),
];

/// A camera and a microphone run while some live, enabled track of them does:
/// a clone shares its original's device, which stopping or disabling one of
/// them leaves on for the other (Media Capture §4.3.1: a source stops when
/// every track of it has ended).
#[test]
fn qml6_a_cloned_track_keeps_its_device_running() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, out) = file_api_trace_importing(
        &FakeResolver::default(),
        "",
        r#"navigator.mediaDevices.getUserMedia({ audio: true, video: true }).then(function (s) {
  var t = s.getVideoTracks()[0], c = t.clone(), cam = t._qml;
  var a = s.getAudioTracks()[0], ac = a.clone(), mic = a._qml;
  t.stop();
  a.stop();
  log("original stopped " + cam.active + " " + c.readyState + " " + mic.muted);
  c.enabled = false;
  ac.enabled = false;
  log("clone disabled " + cam.active + " " + mic.muted);
  c.enabled = true;
  ac.enabled = true;
  log("clone enabled " + cam.active + " " + mic.muted);
  var d = c.clone();
  c.stop();
  log("clone stopped " + cam.active);
  d.stop();
  ac.stop();
  log("all stopped " + cam.active + " " + mic.muted);
  var e = t.clone();
  e.enabled = true;
  log("clone of ended " + e.readyState + " " + cam.active);
});"#,
        "",
        FAKE_QT_MULTIMEDIA,
    );
    assert_eq!(
        said,
        [
            "original stopped true live false",
            "clone disabled false true",
            "clone enabled true false",
            "clone stopped true",
            "all stopped false true",
            "clone of ended ended false",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A disabled track shows no pictures in the element that plays it, though a
/// clone keeps their camera running for another element: the element's
/// output is taken off its capture session and its frame dropped (Chromium
/// shows a disabled video track's frames black, Media Capture §4.3.1), and
/// enabling it gives the output back. A stopped track's element is taken
/// off too, while its live clone's goes on.
#[test]
fn qml6_a_disabled_tracks_element_shows_none_of_its_cameras_pictures() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, out) = file_api_trace_importing(
        &FakeResolver::default()
            .with_id("v", 1, "v", TargetKind::Media)
            .with_id("w", 2, "w", TargetKind::Media),
        "import QtMultimedia\n",
        r#"var v = document.getElementById("v"), w = document.getElementById("w");
navigator.mediaDevices.getUserMedia({ video: true }).then(function (s) {
  var t = s.getVideoTracks()[0], c = t.clone(), cam = t._qml;
  var vOut = v._item.eldurVideoOutput, wOut = w._item.eldurVideoOutput;
  var vs = Eldur._mediaState(v._item), ws = Eldur._mediaState(w._item);
  function shown(tag) {
    log(tag + " camera " + cam.active + " v " + (vs.session.videoOutput === vOut) + " " + vOut.cleared
      + " w " + (ws.session.videoOutput === wOut) + " " + wOut.cleared);
  }
  v.srcObject = s;
  w.srcObject = new MediaStream([c]);
  vOut.sourceRect = Qt.rect(0, 0, 640, 480);
  wOut.sourceRect = Qt.rect(0, 0, 640, 480);
  return Promise.all([v.play(), w.play()]).then(function () {
    shown("playing");
    t.enabled = false;
    shown("disabled");
    log("size " + v.videoWidth + "x" + v.videoHeight);
    t.enabled = true;
    shown("enabled");
    t.stop();
    shown("stopped");
  });
}).catch(function (e) { log("failed " + err(e)); });"#,
        r#"Item {
        id: v
        objectName: "v"
        readonly property var eldurPlayer: vPlayer
        readonly property var eldurVideoOutput: vOut
        readonly property bool eldurAutoplay: false
        VideoOutput { id: vOut }
        MediaPlayer { id: vPlayer; videoOutput: vOut }
    }
    Item {
        id: w
        objectName: "w"
        readonly property var eldurPlayer: wPlayer
        readonly property var eldurVideoOutput: wOut
        readonly property bool eldurAutoplay: false
        VideoOutput { id: wOut }
        MediaPlayer { id: wPlayer; videoOutput: wOut }
    }"#,
        FAKE_QT_MULTIMEDIA,
    );
    assert_eq!(
        said,
        [
            "playing camera true v true 0 w true 0",
            "disabled camera true v false 1 w true 0",
            "size 640x480",
            "enabled camera true v true 1 w true 0",
            "stopped camera true v false 1 w true 0",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A device's source holds its live tracks only: a stopped track, one its
/// failing device ended, and a clone of an ended track are no members, so
/// cloning and stopping again and again leaves the source as it was.
#[test]
fn qml6_an_ended_track_leaves_its_devices_source() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, out) = file_api_trace_importing(
        &FakeResolver::default(),
        "",
        r#"navigator.mediaDevices.getUserMedia({ video: true }).then(function (s) {
  var t = s.getVideoTracks()[0], src = t._source, cam = t._qml;
  for (var i = 0; i < 5; i++) {
    t.clone().stop();
  }
  log("clones stopped " + src.tracks.length + " " + cam.active);
  var c = t.clone();
  t.stop();
  log("original stopped " + src.tracks.length + " " + (src.tracks[0].id === c.id) + " " + cam.active);
  var e = t.clone();
  log("clone of ended " + e.readyState + " " + src.tracks.length);
  cam.errorOccurred(1, "unplugged");
  log("device failed " + c.readyState + " " + src.tracks.length + " " + cam.active);
});"#,
        "",
        FAKE_QT_MULTIMEDIA,
    );
    assert_eq!(
        said,
        [
            "clones stopped 1 true",
            "original stopped 1 true true",
            "clone of ended ended 1",
            "device failed ended 0 false",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A page's camera and microphone are its own: they run on while it is
/// covered by another page of the engine, and go with it when it goes,
/// though it never stopped their tracks.
#[test]
fn qml6_a_pages_capture_devices_go_with_it() {
    if !has_binary("qml6") {
        return;
    }
    let script = r#"function log(s) { console.log("FAPI " + s); }
var cam, mic;
function open() {
  navigator.mediaDevices.getUserMedia({ audio: true, video: true }).then(function (s) {
    cam = s.getVideoTracks()[0];
    mic = s.getAudioTracks()[0];
    log("opened " + cam._qml.active);
  });
}
function state(when) {
  log(when + " " + [cam, mic].map(function (t) { return typeof t._qml.objectName === "string"; }).join(" ")
    + " " + (typeof cam._qml.active === "boolean" ? cam._qml.active : "-"));
}
"#;
    let main = r#"Item {
    id: root
    property var a
    Component { id: pageMaker; Item {} }
    Component.onCompleted: {
        a = pageMaker.createObject(root, { objectName: "A" });
        (Page.__eldur_init || Eldur.init)(a);
        Page.open();
        step.start();
    }
    Timer {
        id: step
        interval: 150
        repeat: true
        property int at: 0
        onTriggered: {
            switch (at++) {
            case 0:
                (Page.__eldur_init || Eldur.init)(pageMaker.createObject(root, { objectName: "B" }));
                Page.state("covered");
                root.a.destroy();
                break;
            case 1: Page.state("gone"); Qt.quit(); break;
            }
        }
    }
}"#;
    let (output, out) = run_page_with_modules(
        &FakeResolver::default(),
        script,
        &format!("import QtMultimedia\n{main}"),
        FAKE_QT_MULTIMEDIA,
    );
    assert_eq!(
        fapi_lines(&output),
        [
            "opened true",
            "covered true true true",
            "gone false false -"
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// WebRTC's peerconnection/pc1 sample, as its `call()` does it: the camera
/// and microphone added to one connection, offered to a second, answered.
/// The second hears both tracks in one stream, then the call is hung up.
///
/// Chromium 158.0.8127.18 (Playwright's, `--disable-gpu`, fake devices) ran
/// the same script and logged these lines, but for one: its remote audio
/// track unmuted (`audio muted false`). Ljós cannot capture a microphone,
/// so Eldur sends a microphone track as no media, as Chromium sends a track
/// that makes none, and says so once: the far end's track stays muted.
#[test]
fn qml6_a_call_sends_the_camera_and_the_far_end_hears_its_tracks() {
    if !has_binary("qml6") {
        return;
    }
    let modules = [FAKE_LJOS_WEBRTC, FAKE_QT_MULTIMEDIA].concat();
    let (said, output, out) = file_api_trace(
        &FakeResolver::default(),
        r#"var pc1, pc2, local, a, v, first = null;
function tx(pc) { return pc.getTransceivers().map(function (t) { return t.mid + "/" + t.direction + "/" + t.currentDirection; }).join(" "); }
var unmuted = new Promise(function (resolve) {
  navigator.mediaDevices.getUserMedia({ audio: true, video: true }).then(function (stream) {
    local = stream;
    a = stream.getAudioTracks()[0];
    v = stream.getVideoTracks()[0];
    pc1 = new RTCPeerConnection({});
    pc2 = new RTCPeerConnection({});
    pc1.onicecandidate = function (e) { pc2.addIceCandidate(e.candidate); };
    pc2.onicecandidate = function (e) { pc1.addIceCandidate(e.candidate); };
    pc2.addEventListener("signalingstatechange", function () { log("pc2 signaling " + pc2.signalingState); });
    pc2.ontrack = function (e) {
      var s = e.streams[0];
      if (first === null) {
        first = s;
      }
      log("track " + [e.track.kind, e instanceof RTCTrackEvent, e instanceof Event, e.type, e.target === pc2, e.bubbles,
        e.cancelable, e.track.id === (e.track.kind === "audio" ? a : v).id, e.streams.length, s.id === local.id, s === first,
        s.getTracks().length, e.transceiver.mid, e.receiver === e.transceiver.receiver, e.track === e.receiver.track,
        e.track.muted, e.track.readyState, e.track.label, pc2.signalingState].join(" "));
      if (e.track.kind === "video") {
        e.track.onunmute = function () { resolve(); };
      }
    };
    stream.getTracks().forEach(function (t) { pc1.addTrack(t, stream); });
    log("added " + tx(pc1));
    return pc1.createOffer({ offerToReceiveAudio: 1, offerToReceiveVideo: 1 });
  }).then(function (offer) {
    log("offer " + offer.type + " " + tx(pc1));
    return pc1.setLocalDescription(offer).then(function () {
      log("pc1 local " + tx(pc1));
      return pc2.setRemoteDescription(offer);
    });
  }).then(function () {
    log("pc2 remote " + tx(pc2));
    return pc2.createAnswer();
  }).then(function (answer) {
    log("answer " + answer.type + " " + tx(pc2));
    return pc2.setLocalDescription(answer).then(function () {
      log("pc2 local " + tx(pc2));
      return pc1.setRemoteDescription(answer);
    });
  }).then(function () {
    log("pc1 remote " + tx(pc1));
    log("pc2 sends " + pc2.getTransceivers().map(function (t) { return t.sender.track; }).join(" "));
    log("pc1 hears " + pc1.getReceivers().map(function (r) { return r.track.kind + " " + r.track.muted + " " + r.track.label; }).join(", "));
  }).catch(function (e) { log("failed " + err(e)); });
});
unmuted.then(function () {
  var s = pc2.getReceivers().map(function (r) { return r.track; });
  log("video unmuted; audio muted " + s[0].muted);
  s.forEach(function (t) { t.onended = function (e) { log(t.kind + " ended " + t.readyState + " " + (e instanceof Event)); }; });
  pc2.close();
  log("closed " + s.map(function (t) { return t.readyState; }).join(" ") + " " + first.active + " " + tx(pc2));
  log("lists " + [pc2.getTransceivers().length, pc2.getSenders().length, pc2.getReceivers().length].join(" "));
  setTimeout(function () { log("later " + first.active); }, 0);
});"#,
        "",
        &modules,
    );
    assert_eq!(
        said,
        [
            "added null/sendrecv/null null/sendrecv/null",
            "offer offer null/sendrecv/null null/sendrecv/null",
            "pc1 local 0/sendrecv/null 1/sendrecv/null",
            "pc2 signaling have-remote-offer",
            "track audio true true track true false false true 1 true true 2 0 true true true live remote audio have-remote-offer",
            "track video true true track true false false true 1 true true 2 1 true true true live remote video have-remote-offer",
            "pc2 remote 0/recvonly/null 1/recvonly/null",
            "answer answer 0/recvonly/null 1/recvonly/null",
            "pc2 signaling stable",
            "pc2 local 0/recvonly/recvonly 1/recvonly/recvonly",
            "pc1 remote 0/sendrecv/sendonly 1/sendrecv/sendonly",
            "pc2 sends",
            "pc1 hears audio true remote audio, video true remote video",
            "video unmuted; audio muted true",
            "closed live live true null/stopped/stopped null/stopped/stopped",
            "lists 2 2 2",
            "audio ended ended true",
            "video ended ended true",
            "later false",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
    assert_eq!(
        output
            .matches("Ljos.WebRtc cannot send a microphone")
            .count(),
        1,
        "{output}"
    );
}

/// Senders, receivers and transceivers are the same objects however they
/// are reached, and `addTrack`, `addTransceiver` and the direction refuse
/// what Chromium refuses, with its words.
///
/// Chromium 158.0.8127.18 (Playwright's, `--disable-gpu`, fake devices) ran
/// the same script and logged these lines, but for one: it removed the track
/// (`removeTrack ok`), which Eldur does not do yet.
#[test]
fn qml6_rtp_senders_receivers_and_transceivers_keep_their_identity() {
    if !has_binary("qml6") {
        return;
    }
    let modules = [FAKE_LJOS_WEBRTC, FAKE_QT_MULTIMEDIA].concat();
    let (said, output, out) = file_api_trace(
        &FakeResolver::default(),
        r#"function t(name, f) { try { log(name + " " + f()); } catch (e) { log(name + " threw " + err(e)); } }
var pc = new RTCPeerConnection({});
t("ctor sender", function () { return new RTCRtpSender(); });
t("ctor receiver", function () { return new RTCRtpReceiver(); });
t("ctor transceiver", function () { return new RTCRtpTransceiver(); });
t("event none", function () { return new RTCTrackEvent("track"); });
t("event empty", function () { return new RTCTrackEvent("track", {}); });
t("addTrack none", function () { return pc.addTrack(); });
t("addTrack object", function () { return pc.addTrack({}); });
t("kind", function () { return pc.addTransceiver("bogus"); });
t("direction", function () { return pc.addTransceiver("audio", { direction: "nope" }); });
var at = pc.addTransceiver("audio", { direction: "sendonly" });
t("audio", function () { return [at.direction, at.mid, at.currentDirection, at.sender.track, at.receiver.track.kind, at.receiver.track.muted, at.receiver.track.readyState, at.receiver.track.label].join(" "); });
t("names", function () { return [at.constructor.name, at.sender.constructor.name, at.receiver.constructor.name, at.sender instanceof RTCRtpSender, at.receiver instanceof RTCRtpReceiver, at instanceof RTCRtpTransceiver].join(" "); });
t("same", function () { return [pc.getTransceivers()[0] === at, pc.getSenders()[0] === at.sender, pc.getReceivers()[0] === at.receiver, pc.getReceivers()[0].track === at.receiver.track].join(" "); });
at.direction = "nonsense";
t("bad direction set", function () { return at.direction; });
t("stopped set", function () { at.direction = "stopped"; return at.direction; });
at.direction = "inactive";
t("inactive set", function () { return at.direction; });
navigator.mediaDevices.getUserMedia({ audio: true, video: true }).then(function (s) {
  var v = s.getVideoTracks()[0], a = s.getAudioTracks()[0];
  var sender = pc.addTrack(v, s);
  t("added", function () { return [sender instanceof RTCRtpSender, sender.track === v, pc.getSenders()[1] === sender, pc.getTransceivers()[1].sender === sender, pc.getTransceivers().length, pc.getTransceivers()[1].direction].join(" "); });
  t("again", function () { return pc.addTrack(v, s); });
  t("streams", function () { return pc.addTrack(a, "x"); });
  var as = pc.addTrack(a);
  t("audio reuse", function () { return [pc.getTransceivers().length, pc.getTransceivers()[0].sender === as, as.track === a, at.direction].join(" "); });
  t("removeTrack", function () { pc.removeTrack(sender); return "ok"; });
  pc.close();
  t("closed addTrack", function () { return pc.addTrack(v, s); });
  t("closed addTransceiver", function () { return pc.addTransceiver("audio"); });
  t("closed lists", function () { return [pc.getTransceivers().length, pc.getSenders().length, pc.getReceivers().length, pc.getTransceivers()[0] === at, at.direction, at.currentDirection, at.mid].join(" "); });
  t("closed set", function () { at.direction = "sendrecv"; return at.direction; });
});"#,
        "",
        &modules,
    );
    assert_eq!(
        said,
        [
            "ctor sender threw TypeError: Failed to construct 'RTCRtpSender': Illegal constructor",
            "ctor receiver threw TypeError: Failed to construct 'RTCRtpReceiver': Illegal constructor",
            "ctor transceiver threw TypeError: Failed to construct 'RTCRtpTransceiver': Illegal constructor",
            "event none threw TypeError: Failed to construct 'RTCTrackEvent': 2 arguments required, but only 1 present.",
            "event empty threw TypeError: Failed to construct 'RTCTrackEvent': Failed to read the 'receiver' property from 'RTCTrackEventInit': Required member is undefined.",
            "addTrack none threw TypeError: Failed to execute 'addTrack' on 'RTCPeerConnection': 1 argument required, but only 0 present.",
            "addTrack object threw TypeError: Failed to execute 'addTrack' on 'RTCPeerConnection': parameter 1 is not of type 'MediaStreamTrack'.",
            "kind threw TypeError: Failed to execute 'addTransceiver' on 'RTCPeerConnection': The argument provided as parameter 1 is not a valid MediaStreamTrack kind ('audio' or 'video').",
            "direction threw TypeError: Failed to execute 'addTransceiver' on 'RTCPeerConnection': Failed to read the 'direction' property from 'RTCRtpTransceiverInit': The provided value 'nope' is not a valid enum value of type RTCRtpTransceiverDirection.",
            "audio sendonly    audio true live remote audio",
            "names RTCRtpTransceiver RTCRtpSender RTCRtpReceiver true true true",
            "same true true true true",
            "bad direction set sendonly",
            "stopped set threw TypeError: Failed to set the 'direction' property on 'RTCRtpTransceiver': Invalid RTCRtpTransceiverDirection.",
            "inactive set inactive",
            "added true true true true 2 sendrecv",
            "again threw InvalidAccessError: Failed to execute 'addTrack' on 'RTCPeerConnection': A sender already exists for the track.",
            "streams threw TypeError: Failed to execute 'addTrack' on 'RTCPeerConnection': parameter 2 is not of type 'MediaStream'.",
            "audio reuse 2 true true sendonly",
            "removeTrack threw NotSupportedError: RTCPeerConnection.removeTrack is not supported by Ljos.WebRtc yet",
            "closed addTrack threw InvalidStateError: Failed to execute 'addTrack' on 'RTCPeerConnection': The RTCPeerConnection's signalingState is 'closed'.",
            "closed addTransceiver threw InvalidStateError: Failed to execute 'addTransceiver' on 'RTCPeerConnection': The RTCPeerConnection's signalingState is 'closed'.",
            "closed lists 2 2 2 true stopped stopped",
            "closed set threw InvalidStateError: Failed to set the 'direction' property on 'RTCRtpTransceiver': The peer connection is closed.",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// `createOffer`'s legacy `offerToReceiveAudio`/`offerToReceiveVideo`, as
/// Chromium handles them: each is a `long`; 1 adds a receiving transceiver
/// of its kind when none receives, 0 or less stops the kind's receiving,
/// and more than 1 rejects the offer before anything changes.
///
/// Chromium 158.0.8127.18 (Playwright's, `--disable-gpu`) ran the same
/// script and logged these lines.
#[test]
fn qml6_legacy_offer_options_add_and_turn_transceivers() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, out) = file_api_trace(
        &FakeResolver::default(),
        r#"function tx(pc) { return pc.getTransceivers().map(function (t) { return t.receiver.track.kind + ":" + t.direction; }).join(" "); }
function run(name, setup, options) {
  var pc = new RTCPeerConnection({});
  setup(pc);
  return pc.createOffer(options).then(function (o) {
    log(name + " " + tx(pc) + " m=" + (o.sdp.match(/^m=/mg) || []).length);
  }, function (e) { log(name + " rejected " + err(e) + " " + tx(pc)); });
}
var steps = [
  ["none", function () {}, { offerToReceiveAudio: 1, offerToReceiveVideo: true }],
  ["undefined", function () {}, undefined],
  ["negative", function (pc) { pc.addTransceiver("audio"); }, { offerToReceiveAudio: -1 }],
  ["false", function (pc) { pc.addTransceiver("audio"); pc.addTransceiver("video", { direction: "recvonly" }); }, { offerToReceiveAudio: false, offerToReceiveVideo: 0 }],
  ["sendonly", function (pc) { pc.addTransceiver("audio", { direction: "sendonly" }); pc.addTransceiver("video", { direction: "inactive" }); }, { offerToReceiveAudio: 1, offerToReceiveVideo: 1 }],
  ["receives", function (pc) { pc.addTransceiver("audio", { direction: "recvonly" }); pc.addTransceiver("video"); }, { offerToReceiveAudio: 1, offerToReceiveVideo: 1 }],
  ["stopped", function (pc) { pc.addTransceiver("audio").stop(); }, { offerToReceiveAudio: 1 }],
  ["two", function (pc) { pc.addTransceiver("audio"); }, { offerToReceiveAudio: 2, offerToReceiveVideo: 1 }]
];
[-1, 0.5, 1.9, "1", "", null, NaN, Infinity, true, 3].forEach(function (v) {
  steps.push([String(v), function (pc) { pc.addTransceiver("audio"); pc.addTransceiver("video", { direction: "inactive" }); },
    { offerToReceiveAudio: v, offerToReceiveVideo: v }]);
});
steps.reduce(function (p, s) { return p.then(function () { return run(s[0], s[1], s[2]); }); }, Promise.resolve());"#,
        "",
        FAKE_LJOS_WEBRTC,
    );
    assert_eq!(
        said,
        [
            "none audio:recvonly video:recvonly m=2",
            "undefined  m=0",
            "negative audio:sendonly m=1",
            "false audio:sendonly video:inactive m=2",
            "sendonly audio:sendonly video:inactive audio:recvonly video:recvonly m=4",
            "receives audio:recvonly video:sendrecv m=2",
            "stopped audio:stopped audio:recvonly m=1",
            "two rejected InvalidAccessError: Failed to execute 'createOffer' on 'RTCPeerConnection': CreateOffer called with invalid options. audio:sendrecv",
            "-1 audio:sendonly video:inactive m=2",
            "0.5 audio:sendonly video:inactive m=2",
            "1.9 audio:sendrecv video:inactive video:recvonly m=3",
            "1 audio:sendrecv video:inactive video:recvonly m=3",
            " audio:sendonly video:inactive m=2",
            "null audio:sendonly video:inactive m=2",
            "NaN audio:sendonly video:inactive m=2",
            "Infinity audio:sendonly video:inactive m=2",
            "true audio:sendrecv video:inactive video:recvonly m=3",
            "3 rejected InvalidAccessError: Failed to execute 'createOffer' on 'RTCPeerConnection': CreateOffer called with invalid options. audio:sendrecv video:inactive",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A connection's and a channel's `on<type>` handler runs where it was
/// first set among the listeners, and one set again after `null` runs
/// after them, as Chromium logged for the same script.
#[test]
fn qml6_peer_connection_handlers_run_in_their_place_among_listeners() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, out) = file_api_trace(
        &FakeResolver::default(),
        r#"var pc1 = new RTCPeerConnection({}), pc2 = new RTCPeerConnection({});
var seen = { nn: [], signal: [], track: [], open: [] }, left = 2;
function L(t, s) { return function (e) { seen[t].push(s + (e && e.track ? " " + e.track.kind : "")); }; }
function finish() {
  if (--left > 0) return;
  log("handler is " + (typeof dc.onopen));
  ["nn", "signal", "track", "open"].forEach(function (t) { log(t + ": " + seen[t].join(", ")); });
  pc1.close(); pc2.close();
}
pc1.onicecandidate = function (e) { pc2.addIceCandidate(e.candidate); };
pc2.onicecandidate = function (e) { pc1.addIceCandidate(e.candidate); };
pc2.addEventListener("track", L("track", "listener"));
pc2.ontrack = L("track", "handler");
pc2.onsignalingstatechange = L("signal", "first");
pc2.addEventListener("signalingstatechange", L("signal", "listener"));
pc2.onsignalingstatechange = L("signal", "replaced");
pc1.onnegotiationneeded = L("nn", "handler");
pc1.onnegotiationneeded = null;
pc1.addEventListener("negotiationneeded", L("nn", "listener"));
pc1.onnegotiationneeded = L("nn", "again");
var dc = pc1.createDataChannel("x");
dc.addEventListener("open", L("open", "listener"));
dc.onopen = function (e) { L("open", "handler")(e); finish(); };
pc1.addTransceiver("video");
setTimeout(function () {
  pc1.createOffer().then(function (o) { return pc1.setLocalDescription(o); })
    .then(function () { return pc2.setRemoteDescription(pc1.localDescription); })
    .then(function () { return pc2.createAnswer(); })
    .then(function (a) { return pc2.setLocalDescription(a); })
    .then(function () { return pc1.setRemoteDescription(pc2.localDescription); })
    .then(function () { setTimeout(finish, 0); });
}, 0);"#,
        "",
        FAKE_LJOS_WEBRTC,
    );
    assert_eq!(
        said,
        [
            "handler is function",
            "nn: listener, again",
            "signal: replaced, listener, replaced, listener",
            "track: listener video, handler video",
            "open: listener, handler",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A stopped transceiver, and `RTCTrackEvent` made by a script.
///
/// Chromium 158.0.8127.18 (Playwright's, `--disable-gpu`) ran the same
/// script and logged these lines, but for one: it still listed the stopped
/// transceiver's sender and receiver (`1 1 1`) until a negotiation ends, where
/// Ljós drops them at once.
#[test]
fn qml6_a_stopped_transceiver_ends_its_track_and_track_events_are_made() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, out) = file_api_trace(
        &FakeResolver::default(),
        r#"function t(name, f) { try { log(name + " " + f()); } catch (e) { log(name + " threw " + err(e)); } }
var pc = new RTCPeerConnection({});
var x = pc.addTransceiver("video");
var r = x.receiver.track;
r.onended = function () { log("ended event"); };
r.onmute = function () { log("mute event"); };
x.stop();
t("stopped", function () { return [x.direction, x.currentDirection, x.mid, r.readyState, pc.getTransceivers().length, pc.getSenders().length, pc.getReceivers().length].join(" "); });
t("set", function () { x.direction = "sendrecv"; return x.direction; });
t("stop again", function () { x.stop(); return x.direction; });
var y = pc.addTransceiver("audio");
var e = new RTCTrackEvent("track", { receiver: y.receiver, track: y.receiver.track, transceiver: y });
t("event", function () { return [e instanceof RTCTrackEvent, e instanceof Event, e.type, e.streams.length, Array.isArray(e.streams), Object.isFrozen(e.streams), e.track === y.receiver.track, e.bubbles, e.receiver === y.receiver, e.transceiver === y].join(" "); });
t("event no track", function () { return new RTCTrackEvent("track", { receiver: y.receiver, transceiver: y }); });
t("event no transceiver", function () { return new RTCTrackEvent("track", { receiver: y.receiver, track: y.receiver.track }); });
t("event bad", function () { return new RTCTrackEvent("track", { receiver: {}, track: y.receiver.track, transceiver: y }); });
t("protos", function () { return [typeof RTCRtpTransceiver.prototype.setCodecPreferences, typeof RTCRtpSender.prototype.replaceTrack, typeof RTCRtpSender.getCapabilities, Object.getPrototypeOf(RTCTrackEvent.prototype) === Event.prototype, y.sender.transport, y.receiver.transport, typeof y.receiver.getContributingSources].join(" "); });
setTimeout(function () { log("later " + r.readyState); }, 50);"#,
        "",
        FAKE_LJOS_WEBRTC,
    );
    assert_eq!(
        said,
        [
            "stopped stopped   live 1 0 0",
            "set threw InvalidStateError: Failed to set the 'direction' property on 'RTCRtpTransceiver': The transceiver is stopping.",
            "stop again stopped",
            "event true true track 0 true true true false true true",
            "event no track threw TypeError: Failed to construct 'RTCTrackEvent': Failed to read the 'track' property from 'RTCTrackEventInit': Required member is undefined.",
            "event no transceiver threw TypeError: Failed to construct 'RTCTrackEvent': Failed to read the 'transceiver' property from 'RTCTrackEventInit': Required member is undefined.",
            "event bad threw TypeError: Failed to construct 'RTCTrackEvent': Failed to read the 'receiver' property from 'RTCTrackEventInit': Failed to convert value to 'RTCRtpReceiver'.",
            "protos function function function true   function",
            "ended event",
            "later ended",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// `video.srcObject = remoteStream` shows the received video track in the
/// element's `VideoOutput`, through Ljós's `videoOutput` of that track, and
/// `srcObject = null` takes it away. A received audio track is not played,
/// and the page is told so once.
///
/// Chromium 158.0.8127.18 (Playwright's, `--disable-gpu`) ran the same
/// script and logged these lines but the fake module's two `fake
/// videoOutput` ones, which show where Eldur put the track's pictures.
#[test]
fn qml6_a_received_stream_shows_in_a_video_element() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, out) = file_api_trace_importing(
        &FakeResolver::default().with_id("remote", 1, "remoteVideo", TargetKind::Media),
        "import QtMultimedia\n",
        r#"var pc1 = new RTCPeerConnection({}), pc2 = new RTCPeerConnection({});
var video = document.getElementById("remote");
var s = new MediaStream();
pc1.addTransceiver("video", { streams: [s] });
pc1.addTransceiver("audio", { streams: [s] });
pc2.ontrack = function (e) {
  log("track " + e.track.kind + " " + e.streams.length + " " + (e.streams[0].id === s.id) + " " + e.streams[0].getTracks().length);
  if (video.srcObject !== e.streams[0]) {
    video.srcObject = e.streams[0];
    log("set " + (video.srcObject === e.streams[0]));
  }
};
pc1.createOffer().then(function (o) {
  return pc1.setLocalDescription(o).then(function () { return pc2.setRemoteDescription(o); });
}).then(function () { return pc2.createAnswer(); }).then(function (a) {
  return pc2.setLocalDescription(a).then(function () { return pc1.setRemoteDescription(a); });
}).then(function () {
  log("done " + video.srcObject.getTracks().length + " " + video.srcObject.getVideoTracks()[0].muted);
  video.srcObject = null;
  log("cleared " + video.srcObject);
}).catch(function (e) { log("failed " + err(e)); });"#,
        r#"Item {
        id: remoteVideo
        objectName: "remote"
        width: 320
        height: 240
        readonly property var eldurPlayer: remotePlayer
        readonly property var eldurVideoOutput: remoteOut
        readonly property bool eldurAutoplay: true
        VideoOutput {
            id: remoteOut
            objectName: "remoteOut"
            anchors.fill: parent
        }
        MediaPlayer {
            id: remotePlayer
            audioOutput: AudioOutput {}
            videoOutput: remoteOut
        }
    }"#,
        &[FAKE_LJOS_WEBRTC, FAKE_QT_MULTIMEDIA].concat(),
    );
    assert_eq!(
        said,
        [
            "track video 1 true 2",
            "fake videoOutput remoteOut",
            "set true",
            "track audio 1 true 2",
            "done 2 true",
            "fake videoOutput null",
            "cleared null",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
    assert_eq!(
        output
            .matches("Ljos.WebRtc does not play a received audio track")
            .count(),
        1,
        "{output}"
    );
}

/// A classic script runs sloppy in a browser, where `"\02"`, `"\8"` and `010`
/// are valid; QML compiles `page.js` as strict code, which refuses all three.
/// They reach QML as the same values. Chromium: `49,2`, `65`, `56,57`, `8`,
/// `8`, `false` (the regular expression's `\0` is NUL, not octal 2).
#[test]
fn qml6_legacy_octal_escapes_and_numbers_keep_their_values() {
    if !has_binary("qml6") {
        return;
    }
    let (output, _) = run_page(
        &FakeResolver::default(),
        r#"
function verify() {
    const codes = s => Array.from(s).map(c => c.charCodeAt(0)).join(",");
    return [codes("1\02"), codes('\101'), codes("\8\9"), 010, 08,
            /(1)\0(2)/.test("1\02")].join(" ");
}
"#,
        r#"Item {
    id: root
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_OCTAL", Page.verify());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains("ELDUR_OK_OCTAL 49,2 65 56,57 8 8 false"),
        "{output}"
    );
}

/// A named function expression's name is a read-only binding inside it: a
/// sloppy classic script's write to it does nothing, and the assignment has
/// its right side's value. QML compiles `page.js` as strict code, where the
/// write throws. Chromium: `1 function:5 4 function` (Acid3 test 93).
#[test]
fn qml6_a_write_to_a_function_expressions_own_name_does_nothing() {
    if !has_binary("qml6") {
        return;
    }
    let (output, _) = run_page(
        &FakeResolver::default(),
        r#"
function verify() {
    var out = [];
    out.push((function f(arg) { if (arg) return 1; f = function () { return 2; }; return f(true); })(false));
    var g = function h() { var r = (h = 5); h += 1; h ||= 7; return [typeof h, r].join(":"); };
    out.push(g());
    out.push((function k() { var k = 3; k = 4; return k; })());
    out.push((function m() { return function () { m =
        9; return typeof m; }; })()());
    return out.join(" ");
}
"#,
        r#"Item {
    id: root
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_OK_FNAME", Page.verify());
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains("ELDUR_OK_FNAME 1 function:5 4 function"),
        "{output}"
    );
}

/// The margin of what follows an item the layout holds at a height (a
/// script's new inline element shut to no height, a box sized by its rules)
/// passes on that height's rounding, whatever the item holds. Read through
/// the item's lines, the margin followed a height the layout itself gives
/// them, which Ljós reports as a binding loop when the item's implicit
/// height comes after the binding (Acid3's test 26 before its buckets).
#[test]
fn qml6_a_margin_after_an_item_held_at_a_height_does_not_follow_what_it_holds() {
    if !has_binary("qml6") {
        return;
    }
    let (output, _) = run_page(
        &FakeResolver::default(),
        "function verify() {}",
        r#"import QtQuick.Layouts

Item {
    id: root
    width: 400; height: 300
    ColumnLayout {
        width: 400
        spacing: 0
        Item {
            id: shut
            implicitHeight: 0
            Layout.topMargin: 13.4
            Layout.preferredHeight: 0
            Layout.maximumHeight: 0
            ColumnLayout {
                spacing: 0
                Item { id: line; implicitWidth: 10; implicitHeight: 10.5 }
            }
        }
        Item { id: after; implicitHeight: 20; Layout.fillWidth: true }
    }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        Eldur._gMarginTool().hold(after, 16, 0, shut);
        var first = after.Layout.topMargin;
        line.implicitHeight = 10.25;
        console.log("ELDUR_OK_HELD", first.toFixed(6), after.Layout.topMargin.toFixed(6));
        Qt.quit();
    }
}"#,
    );
    // 13.4 above a height of 0 ends at 13.4: the 0.6 to the next pixel is
    // taken from the next item's 16.
    assert!(
        output.contains("ELDUR_OK_HELD 15.399999 15.399999"),
        "{output}"
    );
}

/// A host that is only the port (docs/spec/script-worker.md, § The port): the
/// realm's helpers, its promises and its microtask queue run against it, as
/// they will in a worker, where the host's code is not there to call.
const PORT_ONLY_HOST: &str = r#".pragma library
var _receive = null;
var said = [];
function portConnect(receive) { _receive = receive; }
function portPage() { return 0; }
function portEnter(page) { said.push("enter " + page); return true; }
function portLeave() { said.push("leave"); }
function init(rootItem) {}
function post(message) { _receive(message); }
"#;

// Expected values recorded from headless Chromium (Playwright) running the
// same script in a page: the order of promise reactions, microtasks and an
// async function's steps, a stable sort with undefined last, an object rest's
// own enumerable keys, and a structured clone's deep copy.
#[test]
fn qml6_realm_helpers_run_against_a_host_that_is_only_the_port() {
    if !has_binary("qml6") {
        return;
    }
    let dir = TempQmlDir::new("realm");
    let scripts = [ScriptInput {
        source: r#"
var log = [];
function start() {
    Promise.resolve().then(function() { log.push("p1"); }).then(function() { log.push("p3"); });
    queueMicrotask(function() { log.push("q2"); });
    (async function() { log.push("a0"); await null; log.push("a1"); })();
    log.push("sync");
    console.log("S before=" + log.join());
    var rows = [{ k: 2, n: "a" }, { k: 1, n: "b" }, { k: 2, n: "c" }, { k: 1, n: "d" }];
    rows.sort(function(x, y) { return x.k - y.k; });
    console.log("S sorted=" + rows.map(function(r) { return r.n; }).join());
    console.log("S undefinedLast=" + [3, undefined, 1].sort().map(String).join());
    const { a, ...rest } = { a: 1, b: 2, c: 3 };
    console.log("S rest=" + a + ":" + Object.keys(rest).join());
    var src = { list: [1, { deep: 2 }] };
    var copy = structuredClone(src);
    console.log("S clone=" + (copy !== src) + ":" + (copy.list[1] !== src.list[1]) + ":" + copy.list[1].deep);
    console.log("S promise=" + (Promise.resolve(1) instanceof Promise) + ":" + typeof Promise.allSettled + ":" + typeof Promise.any);
}
function after() {
    console.log("S after=" + log.join());
}
"#
        .to_string(),
        name: "inline script #1".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
    }];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &FakeResolver::default());
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    dir.write_file("eldur_runtime.js", PORT_ONLY_HOST);
    dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "page.js" as Page
import "eldur_runtime.js" as Host

Item {
    id: root
    Component.onCompleted: {
        try {
            if (Page.__eldur_init) {
                Page.__eldur_init(root);
            }
            Page.start();
            // The host's checkpoint: a message, which the realm drains its queue for.
            Host.post({ kind: "microtasks" });
            Page.after();
            console.log("S host=" + Host.said.join());
            console.log("ELDUR_DONE");
        } finally {
            Qt.quit();
        }
    }
}
"#,
    );
    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(output.contains("ELDUR_DONE"), "{output}");
    for line in [
        "S before=a0,sync",
        "S sorted=b,d,a,c",
        "S undefinedLast=1,3,undefined",
        "S rest=1:b,c",
        "S clone=true:true:2",
        "S promise=true:function:function",
        "S after=a0,sync,p1,q2,a1,p3",
        // A job no page asked for runs where it is.
        "S host=",
    ] {
        assert!(output.contains(line), "{line} missing:\n{output}");
    }
    assert!(!output.contains("Error"), "{output}");
}

// A host that is only the port and the timer and frame wake-ups: it records
// when the realm asks to be woken, and the test wakes it.
const PORT_AND_CLOCK_HOST: &str = r#".pragma library
var _receive = null;
var said = [];
function portConnect(receive) { _receive = receive; }
function portPage() { return 0; }
function portLive(page) { return true; }
function portEnter(page) { said.push("enter " + page); return true; }
function portLeave() { said.push("leave"); }
function timerWake(due) { said.push(due < 0 ? "wake none" : "wake"); }
function timerTurn() { said.push("turn"); }
function frameWanted(wanted) { said.push("frame " + wanted); }
function init(rootItem) {}
function post(message) { _receive(message); }
"#;

// Expected values recorded from headless Chromium (Playwright) running the
// same script: timers in the order they are due and were set, with the
// microtasks each queues run before the next; an interval's turns; frame
// callbacks of one frame sharing its timestamp, and one requested in a frame
// called in the next.
#[test]
fn qml6_realm_timers_and_frames_run_when_the_host_wakes_them() {
    if !has_binary("qml6") {
        return;
    }
    let dir = TempQmlDir::new("realm-clock");
    let scripts = [ScriptInput {
        source: r#"
var tlog = [];
var flog = [];
var stamps = [];
function start() {
    setTimeout(function(x) {
        tlog.push("t1:" + x);
        Promise.resolve().then(function() { tlog.push("t1-micro"); });
    }, 0, "arg");
    var gone = setTimeout(function() { tlog.push("cleared"); }, 0);
    setTimeout(function() { tlog.push("t2"); }, 0);
    clearTimeout(gone);
    var n = 0;
    var iv = setInterval(function() {
        tlog.push("i" + (++n));
        if (n === 2) {
            clearInterval(iv);
        }
    }, 0);
    requestAnimationFrame(function(ts) {
        flog.push("f1");
        stamps.push(ts);
        requestAnimationFrame(function(ts2) { flog.push("f3"); stamps.push(ts2); });
        Promise.resolve().then(function() { flog.push("f1-micro"); });
    });
    var dropped = requestAnimationFrame(function() { flog.push("dropped"); });
    requestAnimationFrame(function(ts) { flog.push("f2"); stamps.push(ts); });
    cancelAnimationFrame(dropped);
}
function show() {
    console.log("S timers=" + tlog.join());
    console.log("S frames=" + flog.join());
    console.log("S sameStamp=" + (stamps[0] === stamps[1]) + " later=" + (stamps[2] > stamps[0]));
}
"#
        .to_string(),
        name: "inline script #1".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
    }];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &FakeResolver::default());
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    dir.write_file("eldur_runtime.js", PORT_AND_CLOCK_HOST);
    dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "page.js" as Page
import "eldur_runtime.js" as Host

Item {
    id: root
    Component.onCompleted: {
        try {
            if (Page.__eldur_init) {
                Page.__eldur_init(root);
            }
            Page.start();
            for (var i = 0; i < 5; ++i) {
                Host.post({ kind: "timer" });
            }
            console.log("S lastWake=" + Host.said.filter(function(s) { return s.indexOf("wake") === 0; }).pop());
            Host.post({ kind: "frame", timestamp: 5 });
            Host.post({ kind: "frame", timestamp: 21 });
            Page.show();
            console.log("S frameAsks=" + Host.said.filter(function(s) { return s.indexOf("frame") === 0; }).join());
            console.log("ELDUR_DONE");
        } finally {
            Qt.quit();
        }
    }
}
"#,
    );
    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(output.contains("ELDUR_DONE"), "{output}");
    for line in [
        "S timers=t1:arg,t1-micro,t2,i1,i2",
        "S frames=f1,f1-micro,f2,f3",
        "S sameStamp=true later=true",
        // Every timer has run: nothing left to wake the realm for.
        "S lastWake=wake none",
        // Asked for a frame each time a callback is queued, and no more once
        // the last queued is cancelled or run.
        "S frameAsks=frame true,frame true,frame true,frame true",
    ] {
        assert!(output.contains(line), "{line} missing:\n{output}");
    }
    assert!(!output.contains("Error"), "{output}");
}

// A host that is the port and the event calls (docs/spec/script-worker.md,
// § Events): nodes are records with a parent, the host makes each event and
// its path and asks the realm to dispatch it, and records what the realm tells
// it of each node's listeners.
// What crosses into the realm is copied as structured clone copies it (HTML,
// StructuredSerializeInternal), and so is what a page clones: a view keeps
// its type, offset and length over a copy of its whole buffer, the views of
// one buffer share one copy, and an array keeps its holes. Expected values
// are V8's (`structuredClone` in node, run on the same `made()`).
#[test]
fn qml6_realm_copies_views_buffers_and_holes_as_structured_clone_does() {
    if !has_binary("qml6") {
        return;
    }
    let dir = TempQmlDir::new("realm-copies");
    let scripts = [ScriptInput {
        source: r#"
function describe(c, src) {
    return [c.dv instanceof DataView, c.dv.byteOffset, c.dv.byteLength, c.dv.getUint8(0),
            c.dv.buffer !== src.buf, c.dv.buffer.byteLength,
            c.u16 instanceof Uint16Array, c.u16.byteOffset, c.u16.length, c.u16[0],
            c.u16.buffer === c.dv.buffer, c.buf === c.dv.buffer,
            c.holes.length, 1 in c.holes, c.holes[2]].join();
}
function made() {
    var buf = new ArrayBuffer(8);
    new Uint8Array(buf).set([1, 2, 3, 4, 5, 6, 7, 8]);
    return { dv: new DataView(buf, 2, 4), u16: new Uint16Array(buf, 4, 2), buf: buf, holes: [1, , 3] };
}
function cloned() {
    var src = made();
    console.log("S clone=" + describe(structuredClone(src), src));
}
function crossed(c, src) {
    console.log("S toRealm=" + describe(c, src));
}
"#
        .to_string(),
        name: "inline script #1".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
    }];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &FakeResolver::default());
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    dir.write_file(
        "eldur_runtime.js",
        r#".pragma library
var _receive = null;
function portConnect(receive) { _receive = receive; }
function portPage() { return 0; }
function portEnter(page) { return true; }
function portLeave() {}
function portDescribe(v) {
    if (typeof v === "function") { return "function"; }
    if (Array.isArray(v)) { return "array"; }
    return "copy";
}
function init(rootItem) {}
function post(message) { _receive(message); }
"#,
    );
    dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "page.js" as Page
import "eldur_realm.js" as Realm
import "eldur_runtime.js" as Host

Item {
    id: root
    Component.onCompleted: {
        try {
            if (Page.__eldur_init) {
                Page.__eldur_init(root);
            }
            Page.cloned();
            var src = Page.made();
            Page.crossed(Realm.toRealm(src), src);
            var back = Realm.toHost([1, , 3]);
            console.log("S toHost=" + back.length + "," + (1 in back) + "," + back[2]);
            console.log("ELDUR_DONE");
        } finally {
            Qt.quit();
        }
    }
}
"#,
    );
    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(output.contains("ELDUR_DONE"), "{output}");
    for line in [
        "S clone=true,2,4,3,true,8,true,4,2,1541,true,true,3,false,3",
        "S toRealm=true,2,4,3,true,8,true,4,2,1541,true,true,3,false,3",
        "S toHost=3,false,3",
    ] {
        assert!(output.contains(line), "{line} missing:\n{output}");
    }
    assert!(!output.contains("Error"), "{output}");
}

const PORT_AND_EVENTS_HOST: &str = r#".pragma library
var PORT_SHELL = Symbol("shell");
var PORT_HOME = Symbol("home");
var PORT_IFACE = Symbol("iface");
var _receive = null;
var heard = {};
function portConnect(receive) { _receive = receive; }
function portPage() { return 0; }
function portLive(page) { return true; }
function portIsItem(v) { return false; }
function portNames() { return {}; }
function portDescribe(v) {
    if (typeof v === "function") { return "function"; }
    if (Array.isArray(v)) { return "array"; }
    if (v.isHome) { return "shell"; }
    if (v.isNode) { return "node:HTMLElement"; }
    if (typeof v.preventDefault === "function") { return "node:Event"; }
    return "copy";
}
function init(rootItem) {}
function isEventHome(item) { return true; }
function listenerHome(item, type) { return item.home; }
function listenerAdded(home, type) {}
function listenerConnect(home, type) { return true; }
function listenersHeard(home, key, counts) {
    heard[home.name + " " + key] = counts.n + "/" + counts.quiet + "/" + counts.active;
}
function eventHeard(gen, target, paged) { return true; }
function eventDone(ev) {}
function post(message) { _receive(message); }
function node(name, parent) {
    var n = { isNode: true, name: name, parent: parent };
    n.home = { isHome: true, raw: n, name: name };
    return n;
}
function dispatch(target, type, bubbles, native) {
    var path = [];
    for (var n = target; n; n = n.parent) {
        path.push(n);
    }
    var ev = {
        type: type, bubbles: bubbles, cancelable: true, defaultPrevented: false,
        eventPhase: 0, currentTarget: null, target: target, _passive: false,
        preventDefault: function() { if (this.cancelable && !this._passive) { this.defaultPrevented = true; } },
        stopPropagation: function() { this._propagationStopped = true; },
        stopImmediatePropagation: function() { this._propagationStopped = true; this._immediateStopped = true; }
    };
    post({
        kind: "event", event: ev, path: path,
        homes: path.map(function(p) { return p.home; }),
        paged: path.map(function() { return 0; }),
        passiveByDefault: path.map(function() { return false; }),
        gen: 1, native: native
    });
    return !ev.defaultPrevented;
}
"#;

// Expected values recorded from headless Chromium (Playwright) running the
// same listeners on three nested divs: a scripted `dispatchEvent` of a
// cancelable click (microtasks wait for the script), the same again not
// bubbling once the `once` listener and the `onclick` handler's place are
// gone, and a native click (microtasks run after each listener). The handler
// keeps its first place when replaced, gives it up when set to null, and
// returning false cancels; a passive listener cannot cancel.
#[test]
fn qml6_realm_dispatches_events_the_host_makes() {
    if !has_binary("qml6") {
        return;
    }
    let dir = TempQmlDir::new("realm-events");
    let scripts = [ScriptInput {
        source: r#"
var log = [];
function start(n) {
    n.root.addEventListener("click", function(e) { log.push("root-capture:" + e.eventPhase); }, true);
    n.mid.addEventListener("click", function(e) { log.push("mid-bubble:" + e.eventPhase + ":" + (this === n.mid)); });
    n.leaf.addEventListener("click", function() { log.push("leaf-once"); }, { once: true });
    n.leaf.addEventListener("click", function(e) { log.push("leaf-quiet"); e.preventDefault(); }, { passive: true });
    n.leaf.addEventListener("click", function(e) {
        log.push("leaf-3:" + e.eventPhase);
        Promise.resolve().then(function() { log.push("leaf-3-micro"); });
    });
    var gone = function() { log.push("removed"); };
    n.leaf.addEventListener("click", gone);
    n.leaf.removeEventListener("click", gone);
    n.leaf.addEventListener("click", function() { log.push("leaf-capture-at-target"); }, true);
    n.root.addEventListener("click", function(e) { log.push("root-bubble:" + e.defaultPrevented); });
}
function afterOn(n) {
    n.mid.addEventListener("click", function() { log.push("mid-after-on"); });
}
function onFirst() { log.push("mid-on1"); }
function onSecond() { log.push("mid-on2"); return false; }
function note(what) { log.push(what); }
function show(label, go) {
    console.log("S " + label + "=" + log.join() + " go=" + go);
    log = [];
}
"#
        .to_string(),
        name: "inline script #1".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
    }];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &FakeResolver::default());
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    dir.write_file("eldur_runtime.js", PORT_AND_EVENTS_HOST);
    dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "page.js" as Page
import "eldur_realm.js" as Realm
import "eldur_runtime.js" as Host

Item {
    id: root
    Component.onCompleted: {
        try {
            if (Page.__eldur_init) {
                Page.__eldur_init(root);
            }
            var top = Host.node("root", null);
            var mid = Host.node("mid", top);
            var leaf = Host.node("leaf", mid);
            // The page holds the realm's shells of the host's nodes.
            var n = { root: Realm.toRealm(top), mid: Realm.toRealm(mid), leaf: Realm.toRealm(leaf) };
            Page.start(n);
            Realm.setOn(n.mid, "click", Page.onFirst);
            Page.afterOn(n);
            Realm.setOn(n.mid, "click", Page.onSecond);
            var go = Host.dispatch(leaf, "click", true, false);
            Page.note("after");
            Host.post({ kind: "microtasks" });
            Page.show("scripted", go);
            Realm.setOn(n.mid, "click", null);
            Realm.setOn(n.mid, "click", Page.onFirst);
            var go2 = Host.dispatch(leaf, "click", false, false);
            Page.show("again", go2);
            Host.post({ kind: "microtasks" });
            Host.dispatch(leaf, "click", true, true);
            Page.show("native", "-");
            console.log("S heard=" + Object.keys(Host.heard).sort().map(function(k) {
                return k + " " + Host.heard[k];
            }).join());
            console.log("ELDUR_DONE");
        } finally {
            Qt.quit();
        }
    }
}
"#,
    );
    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(output.contains("ELDUR_DONE"), "{output}");
    for line in [
        "S scripted=root-capture:1,leaf-capture-at-target,leaf-once,leaf-quiet,leaf-3:2,\
         mid-bubble:3:true,mid-on2,mid-after-on,root-bubble:true,after,leaf-3-micro go=false",
        "S again=root-capture:1,leaf-capture-at-target,leaf-quiet,leaf-3:2 go=true",
        "S native=leaf-3-micro,root-capture:1,leaf-capture-at-target,leaf-quiet,leaf-3:2,\
         leaf-3-micro,mid-bubble:3:true,mid-after-on,mid-on1,root-bubble:false go=-",
        // What the host is told: how many listen, how many of them said
        // passive true and false. The `once` listener and the removed one
        // are gone; the `onclick` handler is one listener, between `mid`'s two.
        "S heard=leaf capture:click 1/0/0,leaf click 2/1/0,mid click 3/0/0,\
         root capture:click 1/0/0,root click 1/0/0",
    ] {
        assert!(output.contains(line), "{line} missing:\n{output}");
    }
    assert!(!output.contains("Error"), "{output}");
}

// Main.qml sets a page's handler attributes by name, from the table its
// page.js handed the realm, so no function crosses from the host
// (docs/spec/script-worker.md, The membrane). A frame's page.js can load
// between a page's own and its Main.qml's `handlerAttributes`, so a table is
// found by its number; it is used once. An `on…` attribute a script sets is
// named by its text, which page.js compiled beforehand.
#[test]
fn qml6_realm_sets_handler_attributes_by_name() {
    if !has_binary("qml6") {
        return;
    }
    let dir = TempQmlDir::new("realm-handler-names");
    dir.write_file("eldur_runtime.js", PORT_AND_EVENTS_HOST);
    dir.write_file(
        "page.js",
        r#".import "eldur_realm.js" as Eldur
var log = [];
var first = Eldur.handlerTable({ onHit: function(e) { log.push("first:" + e.type); } });
var second = Eldur.handlerTable({ onHit: function(e) { log.push("second:" + e.type); } });
Eldur.handlerSource("log()", function(event) { log.push("text:" + event.type); });
function show(label) {
    console.log("S " + label + "=" + log.join());
    log = [];
}
"#,
    );
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "page.js" as Page
import "eldur_runtime.js" as Host

Item {
    Component.onCompleted: {
        try {
            var a = Host.node("a", null);
            var b = Host.node("b", null);
            Host.post({ kind: "handlerAttributes", table: Page.first, attributes: [
                { item: a, type: "click", name: "onHit", bound: false },
                { item: a, type: "click", name: "nothing", bound: false }] });
            Host.post({ kind: "handlerAttributes", table: Page.second, attributes: [
                { item: b, type: "click", name: "onHit", bound: true }] });
            Host.post({ kind: "handlerAttributes", table: Page.first, attributes: [
                { item: b, type: "click", name: "onHit", bound: false }] });
            Host.post({ kind: "attribute", item: a, type: "keyup", source: "log()" });
            Host.post({ kind: "attribute", item: b, type: "keyup", source: "never compiled" });
            Host.dispatch(a, "click", false, false);
            Host.dispatch(b, "click", false, false);
            Host.dispatch(a, "keyup", false, false);
            Host.dispatch(b, "keyup", false, false);
            Page.show("heard");
            console.log("ELDUR_DONE");
        } finally {
            Qt.quit();
        }
    }
}
"#,
    );
    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(output.contains("ELDUR_DONE"), "{output}");
    assert!(
        output.contains("S heard=first:click,second:click,text:keyup"),
        "{output}"
    );
    // A name its table lacks, and a table already used.
    assert_eq!(
        output.matches("eldur: page.js names no handler ").count(),
        2,
        "{output}"
    );
    assert!(output.contains("names no handler nothing"), "{output}");
    assert!(!output.contains("Error"), "{output}");
}

// A host that is only the port and what custom elements ask of it
// (docs/spec/script-worker.md, Host→page call sites): it is told each
// definition's name and observed attributes, makes the element `new X()`
// asks for, and asks the realm to run a constructor (`upgrade`, answered
// with whether it made the element) and a reaction (`reaction`).
const PORT_AND_ELEMENTS_HOST: &str = r#".pragma library
var PORT_SHELL = Symbol("shell");
var PORT_HOME = Symbol("home");
var PORT_IFACE = Symbol("iface");
var _receive = null;
var said = [];
var _upgraded = {};
function portConnect(receive) { _receive = receive; }
function portPage() { return 0; }
function portIsItem(v) { return false; }
function portNames() { return {}; }
function portDescribe(v) {
    if (typeof v === "function") { return "function"; }
    if (Array.isArray(v)) { return "array"; }
    if (v.__eldurWrapper) { return "node:HTMLElement"; }
    return "copy";
}
function init(rootItem) {}
function post(message) { _receive(message); }
function _ceReport(err) { said.push("report " + err.message); }
function element(name) { return { __eldurWrapper: true, nodeType: 1, tagName: name.toUpperCase(), title: "own" }; }
function ceDefine(name, observed) { said.push("define " + name + " " + observed.join("/")); }
function ceMake(name) { said.push("make " + name); return element(name); }
function ceUpgraded(element, ok) { element.upgraded = ok; }
function upgrade(element, name) {
    post({ kind: "upgrade", element: element, name: name });
    return element.upgraded;
}
"#;

// The registry, the constructors and the reactions are the realm's: the
// host holds no page function. The page's own lines are Chromium's for the
// same calls (`custom_elements/registry.html`, recorded by its gen.mjs).
#[test]
fn qml6_realm_runs_custom_element_constructors_and_reactions() {
    if !has_binary("qml6") {
        return;
    }
    let dir = TempQmlDir::new("realm-elements");
    let scripts = [ScriptInput {
        source: r#"
var log = [];
class XFoo extends HTMLElement {
    static get observedAttributes() { return ["Data-A", 5]; }
    constructor() { super(); this.made = true; log.push("ctor " + this.tagName); }
    connectedCallback() { log.push("connected " + this.made); }
    attributeChangedCallback(n, o, v) { log.push("attr " + n + " " + o + " " + v); }
    disconnectedCallback() { throw new Error("gone"); }
    get title() { return "class"; }
}
class XBad extends HTMLElement { constructor() { super(); throw new Error("bad"); } }
function start() {
    customElements.define("x-foo", XFoo);
    customElements.define("x-bad", XBad);
    console.log("S get=" + (customElements.get("x-foo") === XFoo) + " name=" + customElements.getName(XFoo) + " none=" + customElements.get("x-none"));
    try { customElements.define("x-foo", class extends HTMLElement {}); } catch (e) { console.log("S again=" + e.name); }
    try { customElements.define("x-foo2", XFoo); } catch (e) { console.log("S ctorAgain=" + e.name); }
    try { customElements.define("nodash", class extends HTMLElement {}); } catch (e) { console.log("S bad=" + e.name); }
    try { customElements.define("x-fn", 5); } catch (e) { console.log("S notFn=" + e.name); }
    try { HTMLElement(); } catch (e) { console.log("S call=" + e.name); }
    try { new (class extends HTMLElement {})(); } catch (e) { console.log("S undefined=" + e.name); }
    var made = new XFoo();
    console.log("S made=" + (made instanceof XFoo) + ":" + (made instanceof HTMLElement) + ":" + made.title + ":" + made.made + ":" + made.tagName);
    customElements.whenDefined("x-foo").then(function(c) { log.push("defined " + (c === XFoo)); });
}
function isFoo(el) { return el instanceof XFoo; }
function show() { console.log("S log=" + log.join()); }
"#
        .to_string(),
        name: "inline script #1".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
    }];
    let analysis = analyze(&scripts);
    let out = rewrite(&scripts, &analysis, &FakeResolver::default());
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    dir.write_file("eldur_runtime.js", PORT_AND_ELEMENTS_HOST);
    dir.write_file("page.js", &out.page_js);
    let main_qml = dir.write_file(
        "Main.qml",
        r#"import QtQuick
import "page.js" as Page
import "eldur_realm.js" as Realm
import "eldur_runtime.js" as Host

Item {
    id: root
    Component.onCompleted: {
        try {
            if (Page.__eldur_init) {
                Page.__eldur_init(root);
            }
            Page.start();
            Host.post({ kind: "microtasks" });
            var el = Host.element("x-foo");
            var ok = Host.upgrade(el, "x-foo");
            // The element as the page holds it: the realm's shell.
            var shell = Realm.toRealm(el);
            console.log("S upgraded=" + ok + ":" + Page.isFoo(shell) + ":" + shell.title + ":" + shell.made);
            Host.post({ kind: "reaction", element: el, method: "attributeChangedCallback", args: ["data-a", null, "1"] });
            Host.post({ kind: "reaction", element: el, method: "connectedCallback", args: [] });
            Host.post({ kind: "reaction", element: el, method: "disconnectedCallback", args: [] });
            Host.post({ kind: "reaction", element: el, method: "adoptedCallback", args: [] });
            var bad = Host.element("x-bad");
            console.log("S failed=" + Host.upgrade(bad, "x-bad"));
            Page.show();
            console.log("S host=" + Host.said.join());
            console.log("ELDUR_DONE");
        } finally {
            Qt.quit();
        }
    }
}
"#,
    );
    let output = run_qml6_offscreen(&main_qml, QML6_DEADLINE);
    assert!(output.contains("ELDUR_DONE"), "{output}");
    for line in [
        "S get=true name=x-foo none=undefined",
        "S again=NotSupportedError",
        "S ctorAgain=NotSupportedError",
        "S bad=SyntaxError",
        "S notFn=TypeError",
        "S call=TypeError",
        "S undefined=TypeError",
        "S made=true:true:class:true:X-FOO",
        // The class's getter wins over the element's own property.
        "S upgraded=true:true:class:true",
        "S failed=false",
        "S log=ctor X-FOO,defined true,ctor X-FOO,attr data-a null 1,connected true",
        // A callback that throws is reported, and the page goes on.
        "S host=define x-foo data-a/5,define x-bad ,make x-foo,report gone,report bad",
    ] {
        assert!(output.contains(line), "{line} missing:\n{output}");
    }
}

/// A connection's events and settled operations are its page's: they run in
/// the page that made it, whichever page is on top when Ljós tells of them,
/// and one made by a page that is still up settles though the page on top
/// when Ljós told of it has gone since.
#[test]
fn qml6_a_peer_connections_callbacks_run_in_its_page() {
    if !has_binary("qml6") {
        return;
    }
    let script = r#"function log(s) { console.log("FAPI " + s); }
function begin(r) { Eldur.init(r); }
var pcs = [];
function offer(tag, kill) {
  var pc = new RTCPeerConnection();
  pcs.push(pc);
  var dc = pc.createDataChannel("x");
  if (!kill) {
    dc.onopen = function () { log(tag + " open " + Eldur._root.objectName); };
  }
  if (kill) {
    // Told while `kill` is on top; it goes before the task runs, which the
    // trace shows: `C gone` comes before the offer settles.
    var seen = Qt.createQmlObject("import QtQml; QtObject { property var seen; Component.onDestruction: seen() }", kill, "seen");
    seen.seen = function () { log("C gone"); };
    pc._rtc.q.resolved.connect(function () { kill.destroy(); });
  }
  pc.createOffer().then(function (o) { log(tag + " offer " + o.type + " " + Eldur._root.objectName); },
    function (e) { log(tag + " failed " + e.name); });
}
// From a task of A's, once B has gone; `up` puts `c` on top.
function later(c, up) {
  setTimeout(function () { offer("second", c); up(c); }, 450);
}
"#;
    let main = r#"Item {
    id: root
    property var b
    Component { id: pageMaker; Item {} }
    function up(c) { (Page.__eldur_init || Page.begin)(c); }
    Component.onCompleted: {
        (Page.__eldur_init || Page.begin)(pageMaker.createObject(root, { objectName: "A" }));
        Page.offer("first", null);
        // A's, told while C is on top.
        Page.later(pageMaker.createObject(root, { objectName: "C" }), root.up);
        root.b = pageMaker.createObject(root, { objectName: "B" });
        (Page.__eldur_init || Page.begin)(root.b);
        step.start();
    }
    Timer {
        id: step
        interval: 300
        repeat: true
        property int at: 0
        onTriggered: {
            switch (at++) {
            case 0:
                root.b.destroy();
                break;
            case 2: Qt.quit(); break;
            }
        }
    }
}"#;
    let (output, out) =
        run_page_with_modules(&FakeResolver::default(), script, main, FAKE_LJOS_WEBRTC);
    let mut lines = fapi_lines(&output);
    let at = |line: &str| lines.iter().position(|l| l == line).unwrap_or(usize::MAX);
    assert!(
        at("C gone") < at("second offer offer A") && at("second offer offer A") != usize::MAX,
        "C must be gone before its offer settles: {lines:?}\n{output}"
    );
    lines.sort();
    assert_eq!(
        lines,
        [
            "C gone",
            "first offer offer A",
            "first open A",
            "second offer offer A",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A task the host queued for a page that has gone before it came up runs
/// none of the page's code, and the host lets go of it (and of the
/// connection it holds) though another page is still up: held once queued,
/// none held once the page is gone, and the offer never settles.
#[test]
fn qml6_a_gone_pages_host_task_is_let_go() {
    if !has_binary("qml6") {
        return;
    }
    let script = r#"function log(s) { console.log("FAPI " + s); }
function begin(r) { Eldur.init(r); }
var pcs = [];
function offer(kill) {
  var pc = new RTCPeerConnection();
  pcs.push(pc);
  // Told while `kill` is up, after the connection's own handler has queued
  // the task Ljós's answer makes: `kill` goes before that task comes up.
  pc._rtc.q.resolved.connect(function () {
    log("queued " + (Eldur._portTasksHeld() >= 1));
    kill.destroy();
  });
  pc.createOffer().then(function () { log("settled"); }, function () { log("failed"); });
}
function held(kill) { log("gone " + (!kill || typeof kill.objectName !== "string") + " held " + Eldur._portTasksHeld()); }
"#;
    let main = r#"Item {
    id: root
    property var c
    Component { id: pageMaker; Item {} }
    Component.onCompleted: {
        (Page.__eldur_init || Page.begin)(pageMaker.createObject(root, { objectName: "A" }));
        root.c = pageMaker.createObject(root, { objectName: "C" });
        (Page.__eldur_init || Page.begin)(root.c);
        Page.offer(root.c);
        step.start();
    }
    Timer {
        id: step
        interval: 300
        onTriggered: { Page.held(root.c); Qt.quit(); }
    }
}"#;
    let (output, out) =
        run_page_with_modules(&FakeResolver::default(), script, main, FAKE_LJOS_WEBRTC);
    assert_eq!(
        fapi_lines(&output),
        ["queued true", "gone true held 0"],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// What a listener throws while the page on top has gone, with nothing
/// ticking since, is that gone page's: the page under it, the document once
/// the gone one is let go, does not hear it at its window (and so cannot
/// cancel it), and the console has it.
#[test]
fn qml6_a_gone_roots_listener_error_is_not_the_page_unders() {
    if !has_binary("qml6") {
        return;
    }
    let script = r#"function log(s) { console.log("FAPI " + s); }
function hear() {
  window.addEventListener("error", function (e) { log("A heard " + e.message); e.preventDefault(); });
}
function fire() {
  var t = new EventTarget();
  t.addEventListener("x", function () { throw new Error("boom"); });
  t.addEventListener("x", function () { log("next listener"); });
  log("dispatched " + t.dispatchEvent(new Event("x")));
}
"#;
    let main = r#"Item {
    id: root
    property var c
    Component { id: pageMaker; Item {} }
    Component.onCompleted: {
        (Page.__eldur_init || Page.begin)(pageMaker.createObject(root, { objectName: "A" }));
        Page.hear();
        root.c = pageMaker.createObject(root, { objectName: "C" });
        (Page.__eldur_init || Page.begin)(root.c);
        step.start();
    }
    Timer {
        id: step
        interval: 200
        repeat: true
        property int at: 0
        onTriggered: {
            switch (at++) {
            case 0: root.c.destroy(); break;
            case 1: Page.fire(); break;
            case 2: Qt.quit(); break;
            }
        }
    }
}"#;
    let (output, out) =
        run_page_with_modules(&FakeResolver::default(), script, main, FAKE_LJOS_WEBRTC);
    assert_eq!(
        fapi_lines(&output),
        ["Uncaught Error: boom", "next listener", "dispatched true"],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A page's peer connections and the tracks they send are its own, as its
/// camera and microphone are: they stay up while it is covered by another
/// page of the engine, and go with it when it goes, though it never closed
/// them.
#[test]
fn qml6_a_pages_peer_connections_go_with_it() {
    if !has_binary("qml6") {
        return;
    }
    let script = r#"function log(s) { console.log("FAPI " + s); }
var q, send;
function open() {
  navigator.mediaDevices.getUserMedia({ video: true }).then(function (s) {
    var pc = new RTCPeerConnection();
    var track = s.getVideoTracks()[0];
    pc.addTrack(track, s);
    q = pc._rtc.q;
    send = track._send;
    log("opened " + q.connectionState + " " + send.kind);
  });
}
function state(when) {
  log(when + " " + [q, send].map(function (o) { return typeof o.objectName === "string"; }).join(" "));
}
"#;
    let main = r#"Item {
    id: root
    property var a
    Component { id: pageMaker; Item {} }
    Component.onCompleted: {
        a = pageMaker.createObject(root, { objectName: "A" });
        (Page.__eldur_init || Eldur.init)(a);
        Page.open();
        step.start();
    }
    Timer {
        id: step
        interval: 150
        repeat: true
        property int at: 0
        onTriggered: {
            switch (at++) {
            case 0:
                (Page.__eldur_init || Eldur.init)(pageMaker.createObject(root, { objectName: "B" }));
                Page.state("covered");
                root.a.destroy();
                break;
            case 1: Page.state("gone"); Qt.quit(); break;
            }
        }
    }
}"#;
    let (output, out) = run_page_with_modules(
        &FakeResolver::default(),
        script,
        &format!("import QtMultimedia\n{main}"),
        &[FAKE_LJOS_WEBRTC, FAKE_QT_MULTIMEDIA].concat(),
    );
    assert_eq!(
        fapi_lines(&output),
        ["opened new video", "covered true true", "gone false false"],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A paused element shows no new pictures of its stream and plays none of
/// its sound: its output is taken off the capture session at `pause()` and
/// put back at `play()`, while the tracks go on for whatever else has them
/// (HTML §4.8.11.8: a paused element's playback position does not advance).
/// Before it has played, it keeps the session's pictures until the first
/// frame, which tells it the video's size, and shows that one.
#[test]
fn qml6_a_paused_element_shows_and_plays_none_of_its_stream() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, out) = file_api_trace_importing(
        &FakeResolver::default().with_id("v", 1, "v", TargetKind::Media),
        "import QtMultimedia\n",
        r#"var video = document.getElementById("v");
navigator.mediaDevices.getUserMedia({ audio: true, video: true }).then(function (s) {
  var raw = video._item, st = Eldur._mediaState(raw), out = raw.eldurVideoOutput;
  function where(tag) {
    log(tag + " " + video.paused + " video " + (st.session.videoOutput === out) + " audio "
      + (st.session.audioOutput === st.sessionAudio) + " " + s.getTracks().map(function (t) { return t.readyState; }).join(","));
  }
  video.srcObject = s;
  where("set");
  out.sourceRect = Qt.rect(0, 0, 640, 480);
  where("first frame");
  video.play().then(function () {
    where("playing");
    video.pause();
    where("paused");
    return video.play();
  }).then(function () { where("again"); }).catch(function (e) { log("failed " + err(e)); });
});"#,
        r#"Item {
        id: v
        objectName: "v"
        width: 320
        height: 240
        readonly property var eldurPlayer: player
        readonly property var eldurVideoOutput: vOut
        readonly property bool eldurAutoplay: false
        VideoOutput {
            id: vOut
            anchors.fill: parent
        }
        MediaPlayer {
            id: player
            audioOutput: AudioOutput {}
            videoOutput: vOut
        }
    }"#,
        FAKE_QT_MULTIMEDIA,
    );
    assert_eq!(
        said,
        [
            "set true video true audio false live,live",
            "first frame true video false audio false live,live",
            "playing false video true audio true live,live",
            "paused true video false audio false live,live",
            "again false video true audio true live,live",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// `setAttribute("src")` on a media element loads what it names, as setting
/// `src` does, and setting `src` writes the attribute; while `srcObject` is
/// set the stream stays what plays, and the source waits for it to be
/// cleared (HTML §4.8.11.2, §4.8.11.5).
///
/// Chromium 158.0.8127.18 (Playwright's, `--disable-gpu`, fake devices)
/// ran the same steps on two short videos: the attribute write fired
/// `emptied` and loaded `b.mp4`, `src = "a.mp4"` set the attribute to
/// `a.mp4`, and with a stream set a `src` attribute left `currentSrc` empty
/// and the camera playing.
#[test]
fn qml6_a_media_elements_src_attribute_loads_its_source() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, out) = file_api_trace_importing(
        &FakeResolver::default()
            .with_id("v", 1, "v", TargetKind::Media)
            .with_id("w", 2, "w", TargetKind::Media),
        "import QtMultimedia\n",
        r#"function tail(s) { s = String(s); return s.slice(s.lastIndexOf("/") + 1); }
var v = document.getElementById("v"), w = document.getElementById("w");
var events = [];
v.addEventListener("emptied", function () { events.push("emptied"); });
v.setAttribute("src", "b.mp4");
log("attr " + tail(v.src) + " " + v.getAttribute("src") + " " + tail(v._item.eldurPlayer.source));
v.src = "a.mp4";
log("prop " + v.getAttribute("src") + " " + tail(v.currentSrc));
navigator.mediaDevices.getUserMedia({ video: true }).then(function (s) {
  w.srcObject = s;
  w.setAttribute("src", "b.mp4");
  var st = Eldur._mediaState(w._item);
  log("stream [" + w.currentSrc + "] " + (w.srcObject === s) + " " + (st.session.videoOutput === w._item.eldurVideoOutput)
    + " " + w._item.eldurPlayer.playbackState + " " + w.getAttribute("src"));
  w.srcObject = null;
  log("unset " + tail(w.currentSrc) + " " + w._item.eldurPlayer.playbackState);
  setTimeout(function () { log("events " + events.join(",")); }, 50);
});"#,
        r#"Item {
        id: v
        objectName: "v"
        readonly property var eldurPlayer: vPlayer
        readonly property var eldurVideoOutput: vOut
        readonly property bool eldurAutoplay: false
        VideoOutput { id: vOut }
        MediaPlayer { id: vPlayer; source: "a.mp4"; videoOutput: vOut }
    }
    Item {
        id: w
        objectName: "w"
        readonly property var eldurPlayer: wPlayer
        readonly property var eldurVideoOutput: wOut
        readonly property bool eldurAutoplay: true
        VideoOutput { id: wOut }
        MediaPlayer { id: wPlayer; videoOutput: wOut }
    }"#,
        FAKE_QT_MULTIMEDIA,
    );
    assert_eq!(
        said,
        [
            "attr b.mp4 b.mp4 b.mp4",
            "prop a.mp4 a.mp4",
            "stream [] true true 0 b.mp4",
            "unset b.mp4 1",
            "events emptied,emptied",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// An `<img>` with no `src` is converted to an empty box, which has nothing
/// to draw a source with: its first `src` gives it an `Image` filling it,
/// as `object-fit`'s initial `fill` does. A box nothing sized, as the
/// converter writes an unsized, sourceless `<img>` (0×0), takes the
/// image's natural size, as Chromium gives an unsized `<img>` (a 3×2 PNG
/// from an object URL lays out at 3×2); one CSS sized keeps its size.
#[test]
fn qml6_an_image_without_a_source_shows_the_one_it_is_given() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("preview", 1, "preview", TargetKind::Image)
        .with_id("sized", 2, "sized", TargetKind::Image);
    let (said, output, out) = file_api_trace_with(
        &resolver,
        // A deadline only: the page quits once both images are loaded.
        &TraceRun {
            settle_ms: 5000,
            ..TraceRun::default()
        },
        r#"var png = atob("iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAIAAAASFvFNAAAAEklEQVR4nGP4z8AAQVDqPwMDAEHSBfsl0XwmAAAAAElFTkSuQmCC");
var arr = new Uint8Array(png.length);
for (var i = 0; i < png.length; i++) { arr[i] = png.charCodeAt(i); }
var url = URL.createObjectURL(new Blob([arr], { type: "image/png" }));
document.getElementById("preview").src = url;
document.getElementById("sized").setAttribute("src", url);
log("src " + (document.getElementById("preview").src === url) + " " + (document.getElementById("sized").getAttribute("src") === url));"#,
        r#"Item { id: preview; objectName: "preview"; property string eldurTag: "img"; implicitWidth: 0; implicitHeight: 0 }
    Item { id: sized; objectName: "sized"; property string eldurTag: "img"; implicitWidth: 100; implicitHeight: 80 }
    function shown(box) {
        var im = box.children[0];
        return box.children.length + " " + (im ? im.status + " " + im.sourceSize.width + "x" + im.sourceSize.height + " " + im.width + "x" + im.height : "-")
            + " " + box.width + "x" + box.height;
    }
    // An object URL loads asynchronously; a box is told once its image is
    // Ready (1) or in Error (3), whenever that is.
    function settled(box) {
        var im = box.children[0];
        return im !== undefined && (im.status === 1 || im.status === 3);
    }
    Timer {
        running: true; repeat: true; interval: 10
        onTriggered: if (settled(preview) && settled(sized)) {
            stop();
            console.log("FAPI shown " + shown(preview) + " | " + shown(sized));
            Qt.quit();
        }
    }"#,
        &[],
    );
    assert_eq!(
        said,
        [
            "src true true",
            "shown 1 1 3x2 3x2 3x2 | 1 1 3x2 100x80 100x80"
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// Whether a rule could see a progress bar's numbers is asked of the page's
/// own rules: a page whose rule names `[value` restyles for a write to one,
/// though a page under it, whose rules do not, asked first; and a callback
/// of the covered page still asks that page's.
#[test]
fn qml6_whether_a_rule_sees_a_bars_value_is_the_pages_own() {
    if !has_binary("qml6") {
        return;
    }
    let script = r#"function seen(tag, bar) { console.log("FAPI " + tag + " " + !Eldur._gAttrUnseen(bar, "value")); }
function begin(r) { Eldur.init(r); }
"#;
    let main = r#"Item {
    id: root
    Component {
        id: pageMaker
        Item {
            property string eldurCascadeRules
            Item { property string eldurTag: "progress" }
        }
    }
    Component.onCompleted: {
        var a = pageMaker.createObject(root, { objectName: "A",
            eldurCascadeRules: '[{"sel":"span","spec":[0,0,1],"ua":false,"layer":0,"decls":[["color","blue"]]}]' });
        (Page.__eldur_init || Page.begin)(a);
        Page.seen("A", a.children[0]);
        var b = pageMaker.createObject(root, { objectName: "B",
            eldurCascadeRules: '[{"sel":"progress[value=3] + span","spec":[0,1,2],"ua":false,"layer":0,"decls":[["color","red"]]}]' });
        (Page.__eldur_init || Page.begin)(b);
        Page.seen("B", b.children[0]);
        Eldur._asPage(a, function () { Page.seen("A covered", a.children[0]); });
        Page.seen("B again", b.children[0]);
        Qt.quit();
    }
}"#;
    let (output, out) = run_page_with_modules(&FakeResolver::default(), script, main, &[]);
    assert_eq!(
        fapi_lines(&output),
        ["A false", "B true", "A covered false", "B again true"],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// HTML §4.12.1.1: a connected script a script made, that had nothing to run,
/// is prepared when it is given a `src` (its file fails to load here, as
/// every file a script asks for does). One already started, by its `src` or
/// its text, ignores a later `src`, and one not in the document waits for it.
/// As Chromium has it.
#[test]
fn qml6_a_script_given_a_src_in_the_document_is_prepared() {
    if !has_binary("qml6") {
        return;
    }
    let body = r#"var errors = [];
function make(name, text) {
  var s = document.createElement("script");
  if (text) { s.text = text; }
  s.onerror = function () { errors.push(name); };
  return s;
}
var a = make("a");
document.body.appendChild(a);
a.src = "missing-a.js";
var b = make("b");
b.src = "missing-b.js";
document.body.appendChild(b);
b.src = "missing-b2.js";
var c = make("c", "void 0;");
document.body.appendChild(c);
log("c text " + c.text);
c.src = "missing-c.js";
var d = make("d");
d.src = "missing-d.js";
var e = make("e");
document.body.appendChild(e);
e.setAttribute("src", "missing-e.js");
var g = make("g");
document.body.appendChild(g);
g.setAttribute("src", "missing-g.js");
g.setAttribute("src", "missing-g2.js");
setTimeout(function () { log("errors " + errors.sort().join(",")); }, 100);"#;
    let (said, output, out) = file_api_trace(&FakeResolver::default(), body, "", &[]);
    assert_eq!(
        said,
        ["c text void 0;", "errors a,b,e,g"],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A player that loaded before the page first asked of its element is ready:
/// its `readyState` is what the player's status says, and the events of the
/// load it had before anyone listened are not fired again. One still loading
/// is not ready, and says so when it loads.
#[test]
fn qml6_a_media_element_loaded_before_it_is_read_is_ready() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, out) = file_api_trace_importing(
        &FakeResolver::default()
            .with_id("v", 1, "v", TargetKind::Media)
            .with_id("w", 2, "w", TargetKind::Media),
        "import QtMultimedia\n",
        r#"var v = document.getElementById("v"), w = document.getElementById("w");
var events = [];
["loadedmetadata", "canplay"].forEach(function (t) {
  v.addEventListener(t, function () { events.push("v " + t); });
  w.addEventListener(t, function () { events.push("w " + t); });
});
log("first " + v.readyState + " " + w.readyState);
w._item.eldurPlayer.mediaStatus = 2;
log("loaded " + v.readyState + " " + w.readyState);
setTimeout(function () { log("events " + events.join(",")); }, 50);"#,
        r#"Item {
        id: v
        objectName: "v"
        readonly property var eldurPlayer: vPlayer
        readonly property bool eldurAutoplay: false
        MediaPlayer { id: vPlayer; source: "a.mp4"; mediaStatus: 2 }
    }
    Item {
        id: w
        objectName: "w"
        readonly property var eldurPlayer: wPlayer
        readonly property bool eldurAutoplay: false
        MediaPlayer { id: wPlayer; source: "b.mp4"; mediaStatus: 1 }
    }"#,
        FAKE_QT_MULTIMEDIA,
    );
    assert_eq!(
        said,
        [
            "first 4 0",
            "loaded 4 4",
            "events w loadedmetadata,w canplay"
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A `<progress max=20 value=10>` that loses its `max` has the default
/// maximum again, 1, and its value clamped to it, as Chromium 158 has it
/// (`max` 1, `value` 1, `position` 1). The bar's `to` stands for a `max`
/// only until the page writes or removes one: a bar converted without its
/// attributes (`d`) reads its `to` before that, and the default after. A
/// `max` of 20 again gives back the value of 10 the attribute still says.
#[test]
fn qml6_a_progress_bar_without_its_max_has_the_default_again() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("b", 1, "progB", TargetKind::Progress)
        .with_id("d", 2, "progD", TargetKind::Progress);
    let (output, _) = run_page(
        &resolver,
        r##"
function verify() {
    var b = document.getElementById("b"), d = document.getElementById("d");
    var lines = ["init " + b.max + " " + b.value + " " + d.max + " " + d.value];
    b.removeAttribute("max");
    d.removeAttribute("max");
    lines.push("removed " + b.max + " " + b.value + " " + b.position + " " + d.max + " " + d.value + " " + d.position);
    b.setAttribute("max", "20");
    d.setAttribute("max", "20");
    lines.push("restored " + b.max + " " + b.value + " " + d.max + " " + d.value);
    return lines.join("\n");
}
"##,
        r#"Item {
    id: root
    ProgressBar { id: progB; objectName: "b"; property string eldurTag: "progress"; property var eldurAttrs: ({ "max": "20", "value": "10" }); from: 0; to: 20; value: 10 }
    ProgressBar { id: progD; objectName: "d"; property string eldurTag: "progress"; from: 0; to: 20; value: 10 }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_PROGRESS\n" + Page.verify());
        console.log("ELDUR_PROGRESS_RAW", progB.to, progB.value, progD.to, progD.value);
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains(
            "ELDUR_PROGRESS\ninit 20 10 20 10\nremoved 1 1 1 1 1 1\nrestored 20 10 20 10"
        ),
        "{output}"
    );
    assert!(
        output.contains("ELDUR_PROGRESS_RAW 20 10 20 10"),
        "{output}"
    );
}

/// The read of a compound assignment to a progress bar's or a meter's value
/// converts it to a number, which a script's own binding named `Number` may
/// not change: Chromium 158 gives `1 1` for a bar and a meter at 2 lowered by
/// one in a function whose parameter `Number` returns 100.
#[test]
fn qml6_a_progress_compound_assignment_ignores_a_local_number() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("p", 1, "progP", TargetKind::Progress)
        .with_id("m", 2, "meterM", TargetKind::Progress);
    let (output, _) = run_page(
        &resolver,
        r##"
var p = document.getElementById("p"), m = document.getElementById("m");
function bump(Number) { p.value -= 1; m.value -= 1; return [p.value, m.value].join(" "); }
function verify() { return bump(function() { return 100; }); }
"##,
        r#"Item {
    id: root
    ProgressBar { id: progP; objectName: "p"; property string eldurTag: "progress"; property var eldurAttrs: ({ "max": "100", "value": "2" }); from: 0; to: 100; value: 2 }
    ProgressBar { id: meterM; objectName: "m"; property string eldurTag: "meter"; property var eldurAttrs: ({ "max": "100", "value": "2" }); from: 0; to: 100; value: 2 }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_BUMP " + Page.verify());
        Qt.quit();
    }
}"#,
    );
    assert!(output.contains("ELDUR_BUMP 1 1"), "{output}");
}

/// A binding declared at the top of its scope because a closure names it
/// first stays uninitialized until its own declaration runs: a closure
/// reading, `typeof`-ing or writing it before then throws `ReferenceError`,
/// each loop iteration's binding starts uninitialized again, and after its
/// declaration it holds what it was given, `undefined` too. Expected:
/// Playwright's Chromium 158.0.8127.18, launched with `--disable-gpu`,
/// calling `[run(), more()].join(" | ")` on the same script.
#[test]
fn qml6_a_binding_declared_early_is_uninitialized_until_its_declaration() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("button", 1, "buttonItem", TargetKind::Button);
    let (output, out) = run_page(
        &resolver,
        r##"
function run() {
  const button = document.getElementById("button");
  const read = () => x;
  try { return read(); } catch (e) { return e.name; }
  const x = 1;
}
function more() {
  var out = [];
  const read = () => x;
  const kind = () => typeof x;
  const write = v => { y = v; };
  const bump = () => { y += 1; };
  try { out.push(read()); } catch (e) { out.push("read " + e.name); }
  try { out.push(kind()); } catch (e) { out.push("typeof " + e.name); }
  try { write(5); } catch (e) { out.push("write " + e.name); }
  try { bump(); } catch (e) { out.push("bump " + e.name); }
  const x = undefined;
  let y = 2;
  out.push(read(), kind());
  write(7); bump(); out.push(y);
  for (let i = 0; i < 2; i++) {
    const show = () => step;
    try { out.push(show()); } catch (e) { out.push("loop " + e.name); }
    const step = "s" + i;
    out.push(show());
  }
  return out.join(",");
}
"##,
        r#"Item {
    id: root
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_TDZ " + [Page.run(), Page.more()].join(" | "));
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains(
            "ELDUR_TDZ ReferenceError | read ReferenceError,typeof ReferenceError,\
             write ReferenceError,bump ReferenceError,,undefined,8,loop ReferenceError,s0,\
             loop ReferenceError,s1"
        ),
        "{output}\npage.js:\n{}",
        out.page_js
    );
    assert!(!output.contains("is used before"), "{output}");
}

/// A meter's numbers come from its attributes, or the converter's values
/// where it has none: never from the range the bar was last given to draw
/// in, which a `min` above the `max` stretches and a clamped value fills.
/// Chromium 158.0.8127.18 (`--disable-gpu`), the same script:
/// `2 2 2 0 1 0 6 10 6 0 10 4`.
#[test]
fn qml6_a_meters_defaults_are_not_the_range_it_draws() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("k", 1, "meterK", TargetKind::Progress)
        .with_id("w", 2, "meterW", TargetKind::Progress);
    let (output, _) = run_page(
        &resolver,
        r##"
function verify() {
  var k = document.getElementById("k"), w = document.getElementById("w"), out = [];
  k.min = 2; out.push(k.min, k.max, k.value);
  k.min = 0; out.push(k.min, k.max, k.value);
  w.min = 6; out.push(w.min, w.max, w.value);
  w.min = 0; out.push(w.min, w.max, w.value);
  return out.join(" ");
}
"##,
        r#"Item {
    id: root
    ProgressBar { id: meterK; objectName: "k"; property string eldurTag: "meter"; property var eldurAttrs: ({}); from: 0; to: 1; value: 0 }
    ProgressBar { id: meterW; objectName: "w"; property string eldurTag: "meter"; property var eldurAttrs: ({ "max": "10", "value": "4" }); from: 0; to: 10; value: 4 }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        console.log("ELDUR_METER " + Page.verify());
        console.log("ELDUR_METER_RAW", meterK.from, meterK.to, meterK.value, meterW.from, meterW.to, meterW.value);
        Qt.quit();
    }
}"#,
    );
    assert!(
        output.contains("ELDUR_METER 2 2 2 0 1 0 6 10 6 0 10 4"),
        "{output}"
    );
    assert!(output.contains("ELDUR_METER_RAW 0 1 0 0 10 4"), "{output}");
}

/// A sourceless `<img>` CSS sized on one axis is written with the other as
/// 0 and its size following it: the first `src` derives that axis from the
/// image's ratio, as Chromium lays out a 3×2 PNG given only `width: 100px`
/// at 100×66.7 and given only `height: 50px` at 75×50. One sized on both
/// (`width: 30px; height: 0`) keeps both: 30×0.
#[test]
fn qml6_an_image_sized_on_one_axis_takes_the_other_from_its_ratio() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("w", 1, "w", TargetKind::Image)
        .with_id("h", 2, "h", TargetKind::Image)
        .with_id("z", 3, "z", TargetKind::Image);
    let (said, output, out) = file_api_trace_with(
        &resolver,
        // A deadline only: the page quits once every image is loaded.
        &TraceRun {
            settle_ms: 5000,
            ..TraceRun::default()
        },
        r#"var png = atob("iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAIAAAASFvFNAAAAEklEQVR4nGP4z8AAQVDqPwMDAEHSBfsl0XwmAAAAAElFTkSuQmCC");
var arr = new Uint8Array(png.length);
for (var i = 0; i < png.length; i++) { arr[i] = png.charCodeAt(i); }
var url = URL.createObjectURL(new Blob([arr], { type: "image/png" }));
["w", "h", "z"].forEach(function(id) { document.getElementById(id).src = url; });
log("set");"#,
        r#"Item { id: w; objectName: "w"; property string eldurTag: "img"; implicitWidth: 100; implicitHeight: 0; width: 100 }
    Item { id: h; objectName: "h"; property string eldurTag: "img"; implicitWidth: 0; implicitHeight: 50; width: implicitWidth; height: 50 }
    Item { id: z; objectName: "z"; property string eldurTag: "img"; implicitWidth: 30; implicitHeight: 0; width: 30; height: 0 }
    function shown(box) { return box.objectName + " " + box.width.toFixed(1) + "x" + box.height.toFixed(1); }
    // An object URL loads asynchronously; the sizes are told once every
    // box's image is Ready (1) or in Error (3), whenever that is.
    function settled(box) {
        var im = box.children[0];
        return im !== undefined && (im.status === 1 || im.status === 3);
    }
    Timer {
        running: true; repeat: true; interval: 10
        onTriggered: if ([w, h, z].every(settled)) {
            stop();
            console.log("FAPI shown " + [w, h, z].map(shown).join(" | "));
            Qt.quit();
        }
    }"#,
        &[],
    );
    assert_eq!(
        said,
        ["set", "shown w 100.0x66.7 | h 75.0x50.0 | z 30.0x0.0"],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A sourceless `<img>` with a relative CSS width is written 0 wide with a
/// width of its own, which its implicit size cannot tell from an unsized
/// one: `eldurAutoAxes` names the axis CSS left auto, and the first `src`
/// derives it from the image's ratio. Chromium lays out a 3×2 PNG with
/// `width: 50%` in a 200px box at 100×66.7; an unsized one named so at 3×2.
/// An axis a script sized before the `src` is no longer auto: one given
/// `style.width = "30px"` is 30×20, one given `style.height = "10px"` 15×10,
/// one given `style.width = "0"` 0×0. A CSS-wide keyword that computes to
/// `auto` sizes nothing: `style.width = "initial"` and
/// `style.height = "unset"` leave the image at 3×2, as Chromium does. A
/// `width` attribute the page wrote sizes that axis too: `img.width = 30` is
/// 30×20. A 100×100 box converted with `object-fit: contain` draws it
/// 100×66.7.
#[test]
fn qml6_an_image_names_the_axes_its_css_left_auto() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("w", 1, "w", TargetKind::Image)
        .with_id("a", 2, "a", TargetKind::Image)
        .with_id("sw", 3, "sw", TargetKind::Image)
        .with_id("sh", 4, "sh", TargetKind::Image)
        .with_id("si", 5, "si", TargetKind::Image)
        .with_id("su", 6, "su", TargetKind::Image)
        .with_id("s0", 7, "s0", TargetKind::Image)
        .with_id("aw", 8, "aw", TargetKind::Image)
        .with_id("fit", 9, "fit", TargetKind::Image);
    let (said, output, out) = file_api_trace_with(
        &resolver,
        // A deadline only: the page quits once both images are loaded.
        &TraceRun {
            settle_ms: 5000,
            ..TraceRun::default()
        },
        r#"var png = atob("iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAIAAAASFvFNAAAAEklEQVR4nGP4z8AAQVDqPwMDAEHSBfsl0XwmAAAAAElFTkSuQmCC");
var arr = new Uint8Array(png.length);
for (var i = 0; i < png.length; i++) { arr[i] = png.charCodeAt(i); }
var url = URL.createObjectURL(new Blob([arr], { type: "image/png" }));
document.getElementById("sw").style.width = "30px";
document.getElementById("sh").style.height = "10px";
document.getElementById("si").style.width = "initial";
document.getElementById("su").style.height = "unset";
document.getElementById("s0").style.width = "0";
document.getElementById("aw").width = 30;
["w", "a", "sw", "sh", "si", "su", "s0", "aw", "fit"].forEach(function(id) { document.getElementById(id).src = url; });
log("set");"#,
        r#"Item {
        width: 200
        Item { id: w; objectName: "w"; property string eldurTag: "img"; property string eldurAutoAxes: "height"; implicitWidth: 0; implicitHeight: 0; width: parent.width * 0.5 }
    }
    Item { id: a; objectName: "a"; property string eldurTag: "img"; property string eldurAutoAxes: "width height"; implicitWidth: 0; implicitHeight: 0 }
    Item { id: sw; objectName: "sw"; property string eldurTag: "img"; property string eldurAutoAxes: "width height"; implicitWidth: 0; implicitHeight: 0 }
    Item { id: sh; objectName: "sh"; property string eldurTag: "img"; property string eldurAutoAxes: "width height"; implicitWidth: 0; implicitHeight: 0 }
    Item { id: si; objectName: "si"; property string eldurTag: "img"; property string eldurAutoAxes: "width height"; implicitWidth: 0; implicitHeight: 0 }
    Item { id: su; objectName: "su"; property string eldurTag: "img"; property string eldurAutoAxes: "width height"; implicitWidth: 0; implicitHeight: 0 }
    Item { id: s0; objectName: "s0"; property string eldurTag: "img"; property string eldurAutoAxes: "width height"; implicitWidth: 0; implicitHeight: 0 }
    Item { id: aw; objectName: "aw"; property string eldurTag: "img"; property string eldurAutoAxes: "width height"; implicitWidth: 0; implicitHeight: 0 }
    Item { id: fit; objectName: "fit"; property string eldurTag: "img"; property string eldurAutoAxes: ""; readonly property string eldurImageFit: "PreserveAspectFit"; implicitWidth: 100; implicitHeight: 100 }
    function shown(box) { return box.objectName + " " + box.width.toFixed(1) + "x" + box.height.toFixed(1); }
    // An object URL loads asynchronously; the sizes are told once every
    // box's image is Ready (1) or in Error (3), whenever that is.
    function settled(box) {
        var im = box.children[0];
        return im !== undefined && (im.status === 1 || im.status === 3);
    }
    Timer {
        running: true; repeat: true; interval: 10
        onTriggered: if ([w, a, sw, sh, si, su, s0, aw, fit].every(settled)) {
            stop();
            console.log("FAPI shown " + [w, a, sw, sh, si, su, s0, aw].map(shown).join(" | ")
                + " | fit " + fit.children[0].paintedWidth.toFixed(1) + "x" + fit.children[0].paintedHeight.toFixed(1));
            Qt.quit();
        }
    }"#,
        &[],
    );
    assert_eq!(
        said,
        [
            "set",
            "shown w 100.0x66.7 | a 3.0x2.0 | sw 30.0x20.0 | sh 15.0x10.0 | si 3.0x2.0 | su 3.0x2.0 | s0 0.0x0.0 | aw 30.0x20.0 | fit 100.0x66.7"
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A page of source-less `<img>` boxes, each written as an unsized `<img>`
/// is (both axes auto, 0×0), named `ids`. What `script` logged, then the
/// boxes' sizes once every image has loaded (`loaded …`), then again after
/// each of the page's functions in `then` has run (`<name> …`).
fn image_boxes_trace(ids: &[&str], script: &str, then: &[&str]) -> (Vec<String>, String, JsOutput) {
    let boxes: String = ids
        .iter()
        .map(|id| format!("    {}\n", image_box(id)))
        .collect();
    image_boxes_trace_in(ids, &boxes, script, then)
}

/// A source-less `<img>` box as [`image_boxes_trace`] writes it.
fn image_box(id: &str) -> String {
    format!(
        "Item {{ id: {id}; objectName: \"{id}\"; property string eldurTag: \"img\"; property string eldurAutoAxes: \"width height\"; implicitWidth: 0; implicitHeight: 0 }}"
    )
}

/// [`image_boxes_trace`], the boxes placed as `boxes` (QML) places them.
fn image_boxes_trace_in(
    ids: &[&str],
    boxes: &str,
    script: &str,
    then: &[&str],
) -> (Vec<String>, String, JsOutput) {
    let resolver = ids
        .iter()
        .zip(1..)
        .fold(FakeResolver::default(), |r, (id, n)| {
            r.with_id(id, n, id, TargetKind::Image)
        });
    let steps: String = then
        .iter()
        .map(|f| format!("            Page.{f}(); console.log(\"FAPI {f} \" + root.sizes());\n"))
        .collect();
    let main = format!(
        r#"Item {{
    id: root
{boxes}    property var boxes: [{list}]
    function sizes() {{
        return boxes.map(function(box) {{ return box.objectName + " " + box.width.toFixed(1) + "x" + box.height.toFixed(1); }}).join(" | ");
    }}
    // An object URL loads asynchronously: the sizes are told once every
    // box's image is Ready (1) or in Error (3), whenever that is.
    function settled(box) {{
        var im = box.children[0];
        return im !== undefined && (im.status === 1 || im.status === 3);
    }}
    Component.onCompleted: {{
        done.start();
        (Page.__eldur_init || Page.begin)(root);
        Page.start();
    }}
    // A deadline only.
    Timer {{ id: done; interval: 5000; onTriggered: Qt.quit() }}
    Timer {{
        running: true; repeat: true; interval: 10
        onTriggered: if (root.boxes.every(root.settled)) {{
            stop();
            console.log("FAPI loaded " + root.sizes());
{steps}            Qt.quit();
        }}
    }}
}}"#,
        list = ids.join(", "),
    );
    let script = format!(
        r#"{FILE_API_PRELUDE}function el(id) {{ return document.getElementById(id); }}
function png(b64) {{
  var s = atob(b64);
  var arr = new Uint8Array(s.length);
  for (var i = 0; i < s.length; i++) {{ arr[i] = s.charCodeAt(i); }}
  return URL.createObjectURL(new Blob([arr], {{ type: "image/png" }}));
}}
// 20×10 and 3×2.
var WIDE = "iVBORw0KGgoAAAANSUhEUgAAABQAAAAKCAIAAAA7N+mxAAAAFklEQVR4nGP4z8BANiJf56hmhpESYAAxRMc5y8Uc2AAAAABJRU5ErkJggg==";
var SMALL = "iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAIAAAASFvFNAAAAEklEQVR4nGP4z8AAQVDqPwMDAEHSBfsl0XwmAAAAAElFTkSuQmCC";
{script}"#
    );
    let (output, out) = run_page_with_env(&resolver, &script, &main, &[], &[]);
    (fapi_lines(&output), output, out)
}

/// A `width` or `height` attribute sizes a source-less image as CSS does:
/// the image's ratio scales it into the other axis, an explicit 0 is a size,
/// and a box given neither keeps the image's natural size. An attribute is a
/// presentational hint, so an inline CSS-wide keyword that computes to `auto`
/// overrides it, and `revert-layer` goes back to it. Chromium 159.0.8154.6,
/// a 20×10 PNG: `img.width = 100` 100×50, `img.height = 5` 10×5,
/// `img.width = 0` 0×0, `setAttribute("width", "40")` 40×20; a 3×2 PNG with
/// `width="60"` and `style.width` `auto`, `initial`, `unset`, `revert` 3×2,
/// `revert-layer` 60×40; `width="junk"` 3×2, `height=" 12.5px"` 18.8×12.5,
/// none 3×2.
#[test]
fn qml6_an_images_width_attribute_sizes_it() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, out) = image_boxes_trace(
        &[
            "a", "b", "c", "d", "ka", "ki", "ku", "kr", "kl", "j", "p", "n",
        ],
        r#"function start() {
  var wide = png(WIDE), small = png(SMALL);
  el("a").width = 100;
  el("b").height = 5;
  el("c").width = 0;
  el("d").setAttribute("width", "40");
  ["ka", "ki", "ku", "kr", "kl"].forEach(function(id) { el(id).setAttribute("width", "60"); });
  el("ka").style.width = "auto";
  el("ki").style.width = "initial";
  el("ku").style.width = "unset";
  el("kr").style.width = "revert";
  el("kl").style.width = "revert-layer";
  el("j").setAttribute("width", "junk");
  el("p").setAttribute("height", " 12.5px");
  ["a", "b", "c", "d"].forEach(function(id) { el(id).src = wide; });
  ["ka", "ki", "ku", "kr", "kl", "j", "p", "n"].forEach(function(id) { el(id).src = small; });
  log("set");
}"#,
        &[],
    );
    assert_eq!(
        said,
        [
            "set",
            "loaded a 100.0x50.0 | b 10.0x5.0 | c 0.0x0.0 | d 40.0x20.0 | ka 3.0x2.0 | ki 3.0x2.0 | ku 3.0x2.0 | kr 3.0x2.0 | kl 60.0x40.0 | j 3.0x2.0 | p 18.8x12.5 | n 3.0x2.0"
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A box a margin puts in an item of its own (`eldurPlacesBox`) is its new
/// parent's child once a script moves it off its line, though the item
/// placing it goes with it: the parent's `children` and `childNodes` list
/// the box, not that item, and sibling traversal finds it there, as its
/// `parentNode` already says. Chromium: `dest.children` is `[k, j]` after
/// `dest.appendChild(j)`.
#[test]
fn qml6_a_moved_placed_box_is_its_new_parents_child() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("line", 1, "line", TargetKind::Box)
        .with_id("j", 2, "j", TargetKind::Box)
        .with_id("after", 3, "after", TargetKind::Box)
        .with_id("dest", 4, "dest", TargetKind::Box)
        .with_id("k", 5, "k", TargetKind::Box);
    let (said, output, out) = file_api_trace(
        &resolver,
        r#"function el(id) { return document.getElementById(id); }
function ids(list) { return Array.prototype.map.call(list, function (n) { return n.id || n.nodeName; }).join(","); }
var j = el("j"), dest = el("dest"), k = el("k"), line = el("line");
log("before " + ids(line.children) + " " + (j.parentNode === line));
dest.appendChild(j);
log("moved " + (j.parentNode === dest) + " " + ids(dest.children) + " " + ids(dest.childNodes) + " " + ids(line.children));
log("siblings " + (k.nextElementSibling === j) + " " + (j.previousElementSibling === k) + " " + (dest.lastElementChild === j)
  + " " + (dest.lastChild === j) + " " + dest.childElementCount + " " + dest.contains(j));"#,
        r#"Item {
        id: line
        objectName: "line"
        property string eldurTag: "p"
        property real firstBaseline: 16
        width: 300
        height: 20
        Item {
            property bool eldurPlacesBox: true
            width: 100
            height: 20
            Item { id: j; objectName: "j"; property string eldurTag: "input"; x: 10; width: 80; height: 20 }
        }
        Item { id: after; objectName: "after"; property string eldurTag: "span"; x: 100; width: 10; height: 20 }
    }
    Item {
        id: dest
        objectName: "dest"
        property string eldurTag: "div"
        y: 40
        width: 300
        height: 20
        Item { id: k; objectName: "k"; property string eldurTag: "span"; width: 10; height: 20 }
    }"#,
        &[],
    );
    assert_eq!(
        said,
        [
            "before j,after true",
            "moved true k,j k,j after",
            "siblings true true true true 2 true",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// Lines a box is on hear whether a script's `display` makes it a
/// formatting context's root (`flow-root`, `flex`, `grid`, `table`), which
/// no margin collapses through however empty it is (CSS 2.2 §8.3.1), as
/// well as whether it is block-level: `block` and `list-item` are not one,
/// and an inline-level display is neither. `none` tells them nothing.
#[test]
fn qml6_lines_hear_whether_a_block_level_box_is_a_context_root() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("b", 1, "b", TargetKind::Box);
    let (said, output, out) = file_api_trace(
        &resolver,
        r#"var b = document.getElementById("b");
["flow-root", "block", "flex", "grid", "table", "list-item", "inline-block", "none", "block flow-root", "inline"]
  .forEach(function (d) { log("display " + d); b.style.display = d; });"#,
        r#"Item {
        id: lines
        objectName: "lines"
        property string eldurTag: "p"
        width: 300
        height: 20
        function setBlockLevel(item, on, root) { console.log("FAPI lines " + item.objectName + " " + on + " " + root); }
        Item { id: b; objectName: "b"; property string eldurTag: "span"; width: 10; height: 20 }
    }"#,
        &[],
    );
    assert_eq!(
        said,
        [
            "display flow-root",
            "lines b true true",
            "display block",
            "lines b true false",
            "display flex",
            "lines b true true",
            "display grid",
            "lines b true true",
            "display table",
            "lines b true true",
            "display list-item",
            "lines b true false",
            "display inline-block",
            "lines b false false",
            "display none",
            "display block flow-root",
            "lines b true true",
            "display inline",
            "lines b false false",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A declaration's priority is no part of its value: `width: auto
/// !important` leaves the axis to the image, as `auto` does, whether it is
/// written before the `src` or after the image loaded. `width: inherit`
/// takes the parent's width, which sizes the axis when the parent declares
/// a length, and is `auto` when it declares none. Chromium 159.0.8154.6
/// (Playwright's), a 20×10 PNG: `cssText = "width: auto !important"` 20×10
/// before the `src` and after the load; `style.width = "inherit"` in a
/// `<div style="width:120px">` 120×60, in a `<div>` 20×10.
#[test]
fn qml6_an_images_width_keyword_is_read_without_its_priority() {
    if !has_binary("qml6") {
        return;
    }
    let boxes = format!(
        "    {}\n    {}\n    Item {{ objectName: \"sized\"; property string eldurTag: \"div\"; property string eldurStyle: \"width: 120px\"; width: 120; height: 100\n        {}\n    }}\n    Item {{ objectName: \"open\"; property string eldurTag: \"div\"; width: 300; height: 100\n        {}\n    }}\n",
        image_box("ab"),
        image_box("aa"),
        image_box("ih"),
        image_box("ia"),
    );
    let (said, output, out) = image_boxes_trace_in(
        &["ab", "aa", "ih", "ia"],
        &boxes,
        r#"function start() {
  var wide = png(WIDE);
  el("ab").style.cssText = "width: auto !important";
  el("ih").style.width = "inherit";
  el("ia").style.width = "inherit";
  ["ab", "aa", "ih", "ia"].forEach(function(id) { el(id).src = wide; });
  log("set");
}
function after() {
  el("aa").style.cssText = "width: auto !important";
}"#,
        &["after"],
    );
    assert_eq!(
        said,
        [
            "set",
            "loaded ab 20.0x10.0 | aa 20.0x10.0 | ih 120.0x60.0 | ia 20.0x10.0",
            "after ab 20.0x10.0 | aa 20.0x10.0 | ih 120.0x60.0 | ia 20.0x10.0",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A source-less image's axes follow what sizes them now, not what did at
/// its first `src`: an inline size cleared gives an axis back to the image,
/// or to the attribute under it, and a removed attribute to the image.
/// Chromium 159.0.8154.6, a 3×2 PNG: `style.width = "30px"` 30×20, then
/// cleared 3×2, then `"6px"` 6×4; `style.height = "10px"` 15×10, cleared
/// 3×2; `img.width = 60` under `style.width = "30px"` 30×20, cleared 60×40;
/// `height="4"` under `style.height = "10px"` 15×10, cleared 6×4;
/// `width="60"` 60×40, removed 3×2, then `img.width = 9` 9×6.
#[test]
fn qml6_an_images_cleared_size_gives_its_axis_back() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, out) = image_boxes_trace(
        &["e", "f", "g", "h", "r"],
        r#"function start() {
  el("e").style.width = "30px";
  el("f").style.height = "10px";
  el("g").width = 60;
  el("g").style.width = "30px";
  el("h").setAttribute("height", "4");
  el("h").style.height = "10px";
  el("r").setAttribute("width", "60");
  var small = png(SMALL);
  ["e", "f", "g", "h", "r"].forEach(function(id) { el(id).src = small; });
  log("set");
}
function cleared() {
  el("e").style.width = "";
  el("f").style.height = "";
  el("g").style.width = "";
  el("h").style.height = "";
  el("r").removeAttribute("width");
}
function again() {
  el("e").style.width = "6px";
  el("r").width = 9;
}"#,
        &["cleared", "again"],
    );
    assert_eq!(
        said,
        [
            "set",
            "loaded e 30.0x20.0 | f 15.0x10.0 | g 30.0x20.0 | h 15.0x10.0 | r 60.0x40.0",
            "cleared e 3.0x2.0 | f 3.0x2.0 | g 60.0x40.0 | h 6.0x4.0 | r 3.0x2.0",
            "again e 6.0x4.0 | f 3.0x2.0 | g 60.0x40.0 | h 6.0x4.0 | r 9.0x6.0",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A paused stream keeps the size of the last frame it showed, though a
/// pause takes the output off the capture session, which on some backends
/// clears its `sourceRect` (the fake session does, so the size must have
/// been kept before the pause); a new frame's size replaces it, and a new
/// `srcObject` forgets it. Chromium 158.0.8127.18 (Playwright's,
/// `--disable-gpu`, a fake 640×480 camera): `640x480` at
/// `loadedmetadata`, `640x480` paused, `0x0` once `srcObject = null`.
#[test]
fn qml6_a_paused_stream_keeps_its_frames_size() {
    if !has_binary("qml6") {
        return;
    }
    let (said, output, out) = file_api_trace_importing(
        &FakeResolver::default().with_id("v", 1, "v", TargetKind::Media),
        "import QtMultimedia\n",
        r#"var video = document.getElementById("v");
navigator.mediaDevices.getUserMedia({ video: true }).then(function (s) {
  var out = video._item.eldurVideoOutput;
  function size(tag) { log(tag + " " + video.videoWidth + "x" + video.videoHeight); }
  video.srcObject = s;
  out.sourceRect = Qt.rect(0, 0, 640, 480);
  size("meta");
  return video.play().then(function () {
    video.pause();
    size("paused");
    return video.play();
  }).then(function () {
    out.sourceRect = Qt.rect(0, 0, 320, 240);
    video.pause();
    size("resized");
    video.srcObject = null;
    size("cleared");
  });
}).catch(function (e) { log("failed " + err(e)); });"#,
        r#"Item {
        id: v
        objectName: "v"
        width: 320
        height: 240
        readonly property var eldurPlayer: player
        readonly property var eldurVideoOutput: vOut
        readonly property bool eldurAutoplay: false
        VideoOutput {
            id: vOut
            anchors.fill: parent
        }
        MediaPlayer {
            id: player
            audioOutput: AudioOutput {}
            videoOutput: vOut
        }
    }"#,
        FAKE_QT_MULTIMEDIA,
    );
    assert_eq!(
        said,
        [
            "meta 640x480",
            "paused 640x480",
            "resized 320x240",
            "cleared 0x0"
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// The fake media module, but with an output that keeps the last frame's
/// `sourceRect` when its session lets it go or is destroyed, as Qt 6.11's
/// FFmpeg backend can, and a `videoSink` whose `videoFrameChanged` a case
/// fires for a frame the size of the one before. The output's `session` is
/// the session that has it, for a case to see whether it is shown.
fn fake_qt_multimedia_keeping_frames() -> Vec<(&'static str, &'static str)> {
    let mut modules: Vec<(&str, &str)> = FAKE_QT_MULTIMEDIA
        .iter()
        .copied()
        .filter(|(path, _)| {
            *path != "QtMultimedia/VideoOutput.qml" && *path != "QtMultimedia/CaptureSession.qml"
        })
        .collect();
    modules.push((
        "QtMultimedia/VideoOutput.qml",
        r#"import QtQuick
Item {
    property rect sourceRect: Qt.rect(0, 0, 0, 0)
    property var session: null
    readonly property QtObject videoSink: QtObject {
        property size videoSize: Qt.size(0, 0)
        signal videoFrameChanged(var frame)
    }
}
"#,
    ));
    modules.push((
        "QtMultimedia/CaptureSession.qml",
        r#"import QtQuick
QtObject {
    id: session
    property var camera: null
    property var videoOutput: null
    property var audioInput: null
    property var audioOutput: null
    property var shown: null
    function letGo() {
        if (shown && shown.session === session) {
            shown.session = null;
        }
    }
    onVideoOutputChanged: {
        letGo();
        shown = videoOutput;
        if (shown) {
            shown.session = session;
        }
    }
    Component.onDestruction: letGo()
}
"#,
    ));
    modules
}

/// A new `srcObject` has no size until its own first frame, though the
/// output still holds the last stream's: a paused element keeps the new
/// stream's pictures coming until then, and its first frame is told by a
/// new `sourceRect` or, the size the last one was, by the sink's next
/// frame. Chromium 159.0.8154.6 (Playwright's, `--disable-gpu`, fake
/// cameras of 640×480, 320×240 and 320×240): `loadedmetadata 640x480
/// playing`, `a paused 640x480 paused`, `b set 0x0 paused`,
/// `loadedmetadata 320x240 paused`, `b frame 320x240 paused`, `c set 0x0
/// paused`, `loadedmetadata 320x240 paused`, `c frame 320x240 paused`.
/// Whether the output is on a session is Eldur's own, the last word; so is
/// `c empty`, a sink told of an empty frame, which is no first frame.
#[test]
fn qml6_a_new_stream_waits_for_its_own_first_frame() {
    if !has_binary("qml6") {
        return;
    }
    let modules = fake_qt_multimedia_keeping_frames();
    let (said, output, out) = file_api_trace_importing(
        &FakeResolver::default().with_id("v", 1, "v", TargetKind::Media),
        "import QtMultimedia\n",
        r#"var video = document.getElementById("v");
var out = video._item.eldurVideoOutput;
function size(tag) {
  log(tag + " " + video.videoWidth + "x" + video.videoHeight + (video.paused ? " paused" : " playing")
    + (out.session ? " shown" : " hidden"));
}
var told = null;
video.addEventListener("loadedmetadata", function () {
  size("loadedmetadata");
  if (told) { var t = told; told = null; t(); }
});
// The event is a task: each step goes on once its frame's has run.
function metadata() { return new Promise(function (resolve) { told = resolve; }); }
var md = navigator.mediaDevices;
Promise.all([md.getUserMedia({ video: true }), md.getUserMedia({ video: true }), md.getUserMedia({ video: true })]).then(function (s) {
  video.srcObject = s[0];
  var played = video.play();
  out.sourceRect = Qt.rect(0, 0, 640, 480);
  return played.then(function () {
    video.pause();
    size("a paused");
    video.srcObject = s[1];
    size("b set");
    var b = metadata();
    out.sourceRect = Qt.rect(0, 0, 320, 240);
    return b;
  }).then(function () {
    size("b frame");
    video.srcObject = s[2];
    size("c set");
    var c = metadata();
    // An empty frame (Qt's FFmpeg renderer sends one for a frame it could
    // not decode, or as it hands the sink over): no frame of the new
    // stream, though the output still holds the last one's size.
    out.videoSink.videoSize = Qt.size(-1, -1);
    out.videoSink.videoFrameChanged(null);
    size("c empty");
    out.videoSink.videoSize = Qt.size(320, 240);
    out.videoSink.videoFrameChanged(null);
    return c;
  }).then(function () {
    size("c frame");
  });
}).catch(function (e) { log("failed " + err(e)); });"#,
        r#"Item {
        id: v
        objectName: "v"
        width: 320
        height: 240
        readonly property var eldurPlayer: player
        readonly property var eldurVideoOutput: vOut
        readonly property bool eldurAutoplay: false
        VideoOutput {
            id: vOut
            anchors.fill: parent
        }
        MediaPlayer {
            id: player
            audioOutput: AudioOutput {}
            videoOutput: vOut
        }
    }"#,
        &modules,
    );
    assert_eq!(
        said,
        [
            "loadedmetadata 640x480 playing shown",
            "a paused 640x480 paused hidden",
            "b set 0x0 paused shown",
            "loadedmetadata 320x240 paused hidden",
            "b frame 320x240 paused hidden",
            "c set 0x0 paused shown",
            "c empty 0x0 paused shown",
            "loadedmetadata 320x240 paused hidden",
            "c frame 320x240 paused hidden",
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A page's object URLs are let go when the page is destroyed, though the
/// page left up does nothing after (FileAPI §8.3: a document's blob URL
/// store entries are revoked when it unloads); that page's own stay.
#[test]
fn qml6_a_destroyed_pages_object_urls_go_at_once() {
    if !has_binary("qml6") {
        return;
    }
    let script = r#"function make(text) { return URL.createObjectURL(new Blob([text])); }
"#;
    let main = r#"Item {
    id: root
    property var a
    property string urlB
    Component { id: pageMaker; Item {} }
    Component.onCompleted: {
        a = pageMaker.createObject(root, { objectName: "A" });
        // Told by the runtime as soon as A's going has let A's URLs go, in
        // that deletion: what it sees is the table as that left it, before
        // any later task could empty it. A handler of its own on A could
        // not tell, as Qt runs sibling `onDestruction`s in no set order.
        // Only A's going is heard: B goes as the window closes.
        var pageA = a;
        Eldur._whenPageUrlsGone(function (page) {
            Eldur._whenPageUrlsGone(null);
            console.log("FAPI gone " + (page === pageA ? "A " : "other ") + Object.keys(Eldur._blobUrls).join(",").replace(root.urlB, "b"));
        });
        (Page.__eldur_init || Eldur.init)(a);
        Page.make("a");
        var b = pageMaker.createObject(root, { objectName: "B" });
        (Page.__eldur_init || Eldur.init)(b);
        urlB = Page.make("b");
        console.log("FAPI made " + Object.keys(Eldur._blobUrls).length);
        step.start();
    }
    Timer {
        id: step
        interval: 150
        repeat: true
        property int at: 0
        onTriggered: {
            switch (at++) {
            case 0: root.a.destroy(); break;
            case 1:
                console.log("FAPI kept " + Object.keys(Eldur._blobUrls).join(",").replace(root.urlB, "b"));
                Qt.quit();
                break;
            }
        }
    }
}"#;
    let (output, out) = run_page_with_modules(&FakeResolver::default(), script, main, &[]);
    assert_eq!(
        fapi_lines(&output),
        ["made 2", "gone A b", "kept b"],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A click listener that throws on a file input is reported, and the rest
/// of the click goes on: the next listener runs and the chooser opens; a
/// cancelled `error` event keeps the report off the console (DOM §2.10:
/// inner invoke reports a listener's exception; HTML §8.1.4.6). Chromium
/// 158.0.8127.18 (Playwright's, `--disable-gpu`) on `<input type=file>`
/// with the same listeners logged `first | error true Uncaught Error: boom
/// boom | second` and opened the chooser, and reported `boom` to the
/// console but never `cancelled`; a dispatched `ping` whose first listener
/// throws logged `error true Uncaught Error: ping ping | pinged | returned
/// true`.
#[test]
fn qml6_a_throwing_click_listener_still_opens_the_chooser() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default()
        .with_id("up", 1, "fileIn", TargetKind::File)
        .with_id("b", 2, "btn", TargetKind::Button);
    let script = r#"function log(s) { console.log("FAPI " + s); }
function start() {
  var up = document.getElementById("up"), b = document.getElementById("b");
  window.addEventListener("error", function (e) {
    log("error " + e.cancelable + " " + e.message + " " + (e.error && e.error.message));
    if (e.message.indexOf("cancelled") !== -1) { e.preventDefault(); }
  });
  up.addEventListener("click", function () { log("first"); throw new Error("boom"); });
  up.addEventListener("click", function () { log("second"); });
  up.addEventListener("ping", function () { throw new Error("ping"); });
  up.addEventListener("ping", function () { log("pinged"); });
  b.addEventListener("click", function () { throw new Error("cancelled"); });
}
function dispatched() {
  log("returned " + document.getElementById("up").dispatchEvent(new Event("ping")));
}
"#;
    let main = r#"Item {
    id: root
    Button {
        id: fileIn
        objectName: "up"
        property string eldurTag: "input"
        property var eldurAttrs: ({ "type": "file" })
        property var eldurChosen: []
        function eldurChoose(urls) { Eldur.chooseFiles(fileIn, urls); }
        function eldurOpen() { console.log("FAPI opened"); }
        Component.onCompleted: Eldur.opensOnClick(fileIn)
    }
    Button { id: btn; objectName: "b"; property string eldurTag: "button" }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        Page.start();
        fileIn.clicked();
        Page.dispatched();
        btn.clicked();
        console.log("FAPI done");
        Qt.quit();
    }
}"#;
    let (output, out) = run_page_with_modules(&resolver, script, main, &[]);
    assert_eq!(
        fapi_lines(&output),
        [
            "first",
            "error true Uncaught Error: boom boom",
            "Uncaught Error: boom",
            "second",
            "opened",
            "error true Uncaught Error: ping ping",
            "Uncaught Error: ping",
            "pinged",
            "returned true",
            "error true Uncaught Error: cancelled cancelled",
            "done"
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// The `error` event a listener's exception is reported with is fired at
/// the window alone (HTML §8.1.4.6): its target, `this` and its one path
/// entry are `window`, its capture and other listeners are both at the
/// target, the document hears none of it, and `window.onerror` is called
/// with the error's parts, where `true` cancels the event (HTML §8.1.8.1).
/// Chromium 158.0.8127.18 (Playwright's, `--disable-gpu`), the same
/// listeners on a `<div>`'s throwing `ping`: `window capture 2 true |
/// window true true true 2 false 1 true string number number Uncaught
/// Error: boom boom true | onerror 5 Uncaught Error: boom boom string
/// number | after true`, and nothing on the console.
#[test]
fn qml6_a_listeners_exception_is_an_error_event_at_the_window_alone() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("d", 1, "box", TargetKind::Box);
    let script = r#"function log(s) { console.log("FAPI " + s); }
function start() {
  document.addEventListener("error", function (e) { log("document " + e.eventPhase); }, true);
  document.addEventListener("error", function () { log("document bubble"); });
  window.addEventListener("error", function (e) { log("window capture " + e.eventPhase + " " + (this === window)); }, true);
  window.addEventListener("error", function (e) {
    var path = e.composedPath();
    log("window " + (this === window) + " " + (e.target === window) + " " + (e.currentTarget === window)
      + " " + e.eventPhase + " " + e.bubbles + " " + path.length + " " + (path[0] === window)
      + " " + typeof e.filename + " " + typeof e.lineno + " " + typeof e.colno
      + " " + e.message + " " + e.error.message + " " + e.isTrusted);
  });
  window.onerror = function (m, f, l, c, err) {
    log("onerror " + arguments.length + " " + m + " " + (err && err.message) + " " + typeof f + " " + typeof l);
    return true;
  };
  window.addEventListener("error", function (e) { log("after " + e.defaultPrevented); });
  document.getElementById("d").addEventListener("ping", function () { throw new Error("boom"); });
}
function fire() {
  document.getElementById("d").dispatchEvent(new Event("ping"));
}
"#;
    let main = r#"Item {
    id: root
    Rectangle { id: box; objectName: "d"; property string eldurTag: "div" }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        Page.start();
        Page.fire();
        console.log("FAPI done");
        Qt.quit();
    }
}"#;
    let (output, out) = run_page_with_modules(&resolver, script, main, &[]);
    assert_eq!(
        fapi_lines(&output),
        [
            "window capture 2 true",
            "window true true true 2 false 1 true string number number Uncaught Error: boom boom true",
            "onerror 5 Uncaught Error: boom boom string number",
            "after true",
            "done"
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// The value a listener throws is the reported `error` event's `error` and
/// `window.onerror`'s fifth argument, itself and not a copy, though it is an
/// array or a plain object; its message is formatted from it. Chromium
/// 159.0.8154.6 (Playwright's, `--disable-gpu`), the same listeners on a
/// `<div>`: `listener true Uncaught 1,2 | onerror true Uncaught 1,2 |
/// listener true Uncaught [object Object] | onerror true Uncaught [object
/// Object] | done`.
#[test]
fn qml6_a_thrown_array_or_object_is_the_reported_error_itself() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("d", 1, "box", TargetKind::Box);
    let script = r#"function log(s) { console.log("FAPI " + s); }
var thrown;
function start() {
  window.addEventListener("error", function (e) { log("listener " + (e.error === thrown) + " " + e.message); e.preventDefault(); });
  window.onerror = function (m, f, l, c, err) { log("onerror " + (err === thrown) + " " + m); };
  var d = document.getElementById("d");
  d.addEventListener("ping", function () { thrown = [1, 2]; throw thrown; });
  d.addEventListener("pong", function () { thrown = { a: 1 }; throw thrown; });
}
function fire() {
  var d = document.getElementById("d");
  d.dispatchEvent(new Event("ping"));
  d.dispatchEvent(new Event("pong"));
}
"#;
    let main = r#"Item {
    id: root
    Rectangle { id: box; objectName: "d"; property string eldurTag: "div" }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        Page.start();
        Page.fire();
        console.log("FAPI done");
        Qt.quit();
    }
}"#;
    let (output, out) = run_page_with_modules(&resolver, script, main, &[]);
    assert_eq!(
        fapi_lines(&output),
        [
            "listener true Uncaught 1,2",
            "onerror true Uncaught 1,2",
            "listener true Uncaught [object Object]",
            "onerror true Uncaught [object Object]",
            "done"
        ],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A listener that throws a revoked proxy, whose every property read throws,
/// is reported as any other, and the dispatch goes on: the next listener
/// runs and `dispatchEvent` returns. Chromium 159.0.8154.6 (Playwright's,
/// `--disable-gpu`), the same listeners on a `<div>`: `listener true Uncaught
/// null | next | dispatched true` (the message Eldur formats is its own).
#[test]
fn qml6_a_thrown_revoked_proxy_does_not_stop_the_dispatch() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("d", 1, "box", TargetKind::Box);
    let script = r#"function log(s) { console.log("FAPI " + s); }
var thrown;
function fire() {
  window.addEventListener("error", function (e) { log("listener " + (e.error === thrown)); e.preventDefault(); });
  var d = document.getElementById("d");
  d.addEventListener("ping", function () { var r = Proxy.revocable({}, {}); r.revoke(); thrown = r.proxy; throw thrown; });
  d.addEventListener("ping", function () { log("next"); });
  log("dispatched " + d.dispatchEvent(new Event("ping")));
}
"#;
    let main = r#"Item {
    id: root
    Rectangle { id: box; objectName: "d"; property string eldurTag: "div" }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        try { Page.fire(); } catch (e) { console.log("FAPI escaped " + e); }
        console.log("FAPI done");
        Qt.quit();
    }
}"#;
    let (output, out) = run_page_with_modules(&resolver, script, main, &[]);
    assert_eq!(
        fapi_lines(&output),
        ["listener true", "next", "dispatched true", "done"],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}

/// A listener's exception is reported to the window of the page it ran in,
/// though the listener made another page the document before it threw (HTML
/// §8.1.4.6: report an exception is the global's of the script that threw):
/// A's `error` listener hears it and cancels it, and B's hears nothing.
#[test]
fn qml6_a_listener_that_makes_a_page_and_throws_is_reported_in_its_own() {
    if !has_binary("qml6") {
        return;
    }
    let resolver = FakeResolver::default().with_id("d", 1, "box", TargetKind::Box);
    let script = r#"function log(s) { console.log("FAPI " + s); }
var d;
function start(makeB) {
  d = document.getElementById("d");
  window.addEventListener("error", function (e) { log("A heard " + e.error.message); e.preventDefault(); });
  d.addEventListener("ping", function () {
    makeB();
    window.addEventListener("error", function (e) { log("B heard " + e.error.message); });
    throw new Error("boom");
  });
}
function fire() { d.dispatchEvent(new Event("ping")); log("on top " + Eldur._root.objectName); }
"#;
    let main = r#"Item {
    id: root
    objectName: "A"
    Rectangle { id: box; objectName: "d"; property string eldurTag: "div" }
    Component { id: pageMaker; Item {} }
    function makeB() {
        (Page.__eldur_init || Eldur.init)(pageMaker.createObject(root, { objectName: "B" }));
    }
    Component.onCompleted: {
        (Page.__eldur_init || Eldur.init)(root);
        Page.start(root.makeB);
        Page.fire();
        console.log("FAPI done");
        Qt.quit();
    }
}"#;
    let (output, out) = run_page_with_modules(&resolver, script, main, &[]);
    assert_eq!(
        fapi_lines(&output),
        ["A heard boom", "on top B", "done"],
        "{output}\npage.js:\n{}",
        out.page_js
    );
    assert!(!output.contains("Uncaught Error: boom"), "{output}");
}

/// `Eldur.resetFiles`, what a reset button's generated handler calls on a
/// page with scripts, empties a file input as `form.reset()` does: its
/// files, the `FileList` a script kept, and the names it shows, with no
/// `input` or `change` a script hears. Chromium 158.0.8127.18 (Playwright's,
/// `--disable-gpu`) on `<form><input type=file id=up><button type=reset>`,
/// `a.txt` set as the files and `up.files` kept before the button is
/// clicked: `0 true []` after, and no event. That the converted button calls
/// it is `eldur_convert`'s `file_input_e2e::a_reset_forgets_the_files`,
/// which clicks one.
#[test]
fn qml6_reset_files_empties_a_kept_file_list_silently() {
    if !has_binary("qml6") {
        return;
    }
    let files = TempQmlDir::new("reset_files");
    let a = files.write_file("a.txt", "hello");
    let resolver = FakeResolver::default().with_id("up", 1, "fileIn", TargetKind::File);
    let script = r#"function log(s) { console.log("FAPI " + s); }
var up, list;
function keep() {
  up = document.getElementById("up");
  list = up.files;
  log("kept " + list.length);
  up.addEventListener("input", function () { log("heard input"); });
  up.addEventListener("change", function () { log("heard change"); });
}
function after() { log("after " + list.length + " " + (list === up.files) + " [" + up.value + "]"); }
"#;
    let main = format!(
        r#"Item {{
    id: root
    property int at: 0
    Button {{
        id: fileIn
        objectName: "up"
        property string eldurTag: "input"
        property var eldurAttrs: ({{ "type": "file", "name": "up" }})
        property var eldurChosen: []
        function eldurChoose(urls) {{ Eldur.chooseFiles(fileIn, urls); }}
    }}
    Component.onCompleted: {{
        (Page.__eldur_init || Eldur.init)(root);
        fileIn.eldurChoose(["{a}"]);
        step.start();
        deadline.start();
    }}
    // The file is read asynchronously: its list is kept once the input
    // names it, however long the read takes, then reset a step later.
    Timer {{
        id: step
        interval: 10
        repeat: true
        onTriggered: {{
            if (root.at === 0 && fileIn.eldurChosen.length === 1) {{
                root.at = 1;
                Page.keep();
            }} else if (root.at === 1) {{
                stop();
                deadline.stop();
                Eldur.resetFiles(fileIn);
                Page.after();
                console.log("FAPI label " + fileIn.eldurChosen.length);
                Qt.quit();
            }}
        }}
    }}
    Timer {{
        id: deadline
        interval: 5000
        onTriggered: {{
            console.log("FAPI no file chosen in 5 s");
            Qt.quit();
        }}
    }}
}}"#,
        a = file_url(&a),
    );
    let (output, out) = run_page_with_env(
        &resolver,
        script,
        &main,
        &[],
        &[("QML_XHR_ALLOW_FILE_READ", "1")],
    );
    assert_eq!(
        fapi_lines(&output),
        ["kept 1", "after 0 true []", "label 0"],
        "{output}\npage.js:\n{}",
        out.page_js
    );
}
