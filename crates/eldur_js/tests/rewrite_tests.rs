use std::collections::HashMap;

use eldur_js::{
    DomQuery, DomResolver, ElementKey, EventBinding, JsOutput, QmlTarget, ScriptInput, ScriptKind,
    Severity, TargetKind, analyze, free_runtime_name, resolve_named_elements, rewrite,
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

fn classic(name: &str, source: &str) -> ScriptInput {
    ScriptInput {
        source: source.to_string(),
        name: name.to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
    }
}

fn module_script(name: &str, source: &str) -> ScriptInput {
    ScriptInput {
        source: source.to_string(),
        name: name.to_string(),
        kind: ScriptKind::Module,
        line_offset: 1,
        imports: Vec::new(),
    }
}

fn handler(key: u32, event: &str, source: &str) -> ScriptInput {
    ScriptInput {
        source: source.to_string(),
        name: format!("{event} of element #{key}"),
        kind: ScriptKind::HandlerAttribute {
            element: ElementKey(key),
            event: event.to_string(),
        },
        line_offset: 1,
        imports: Vec::new(),
    }
}

fn run_rewrite(scripts: &[ScriptInput], resolver: &FakeResolver) -> JsOutput {
    let analysis = analyze(scripts);
    rewrite(scripts, &analysis, resolver)
}

/// The resolved lowering, which these tests pin, on a page whose writes would
/// otherwise send its lookups to the runtime. `live_lookups_*` below pin that
/// decision for the same kinds of write.
fn run_rewrite_resolved(scripts: &[ScriptInput], resolver: &FakeResolver) -> JsOutput {
    let mut analysis = analyze(scripts);
    analysis.live_queries.clear();
    rewrite(scripts, &analysis, resolver)
}

#[test]
fn maps_properties_by_target_kind_for_text_box_and_controls() {
    let resolver = FakeResolver::default()
        .with_id("title", 1, "titleLabel", TargetKind::Text)
        .with_id("card", 2, "cardBox", TargetKind::Box)
        .with_id("name", 3, "nameInput", TargetKind::TextField)
        .with_id("notes", 4, "notesArea", TargetKind::TextArea)
        .with_id("agree", 5, "agreeCheck", TargetKind::CheckBox)
        .with_id("opt-a", 6, "optRadio", TargetKind::RadioButton)
        .with_id("role", 7, "roleCombo", TargetKind::ComboBox)
        .with_id("vol", 8, "volSlider", TargetKind::Range)
        .with_id("prog", 9, "loadBar", TargetKind::Progress)
        .with_id("avatar", 10, "avatarImg", TargetKind::Image)
        .with_id("save", 11, "saveBtn", TargetKind::Button);

    let script = classic(
        "controls.js",
        r#"
function syncForm() {
    const title = document.getElementById("title");
    const card = document.getElementById("card");
    const name = document.getElementById("name");
    const notes = document.getElementById("notes");
    const agree = document.getElementById("agree");
    const radio = document.getElementById("opt-a");
    const role = document.getElementById("role");
    const vol = document.getElementById("vol");
    const prog = document.getElementById("prog");
    const avatar = document.getElementById("avatar");
    const save = document.getElementById("save");

    title.textContent = name.value;
    card.innerText = title.textContent;
    notes.placeholder = "Enter notes";
    notes.readOnly = !agree.checked;
    radio.checked = true;
    const prevRole = role.value;
    role.value = "Admin";
    role.selectedIndex = 1;
    vol.value = 75;
    vol.value++;
    prog.value = vol.value;
    avatar.src = "icon.png";
    save.disabled = true;
    save.hidden = false;
    const isOff = (save.disabled).toString();
    name.focus();
    notes.blur();
    return [prevRole, isOff];
}
"#,
    );

    let out = run_rewrite(&[script], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(out.init_function, None);
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

function syncForm() {

    titleLabel.text = nameInput.text;
    cardBoxText.text = titleLabel.text;
    notesArea.placeholderText = "Enter notes";
    notesArea.readOnly = !agreeCheck.checked;
    optRadio.checked = true;
    const prevRole = roleCombo.currentValue;
    0, ((__v) => (roleCombo.currentIndex = roleCombo.indexOfValue(__v), __v))("Admin");
    roleCombo.currentIndex = 1;
    volSlider.value = 75;
    volSlider.value++;
    Eldur.wrap(loadBar).value = String(volSlider.value);
    avatarImg.source = "icon.png";
    !(saveBtn.enabled = false);
    Eldur.wrap(saveBtn).hidden = false;
    const isOff = ((!saveBtn.enabled)).toString();
    nameInput.forceActiveFocus();
    notesArea.focus = false;
    return [prevRole, isOff];
}
"###);
}

#[test]
fn a_page_that_keeps_attributes_reads_disabled_from_them() {
    let resolver = FakeResolver::default().with_id("save", 1, "save", TargetKind::Button);
    let scripts = [classic(
        "app.js",
        "function f() { return document.getElementById(\"save\").disabled; }",
    )];
    let mut analysis = analyze(&scripts);
    analysis.reads_attributes = true;
    analysis.live_queries.clear();
    let out = rewrite(&scripts, &analysis, &resolver);
    assert!(
        out.page_js.contains("Eldur.wrap(save).disabled"),
        "{}",
        out.page_js
    );
}

#[test]
fn maps_style_classlist_dataset_attributes_and_innerhtml() {
    let resolver = FakeResolver::default()
        .with_id("panel", 1, "panel", TargetKind::Box)
        .with_selector(
            ".chip",
            vec![
                FakeResolver::target(2, "chip0", TargetKind::Button),
                FakeResolver::target(3, "chip1", TargetKind::Button),
            ],
        );

    let script = classic(
        "dom_helpers.js",
        r##"
const panel = document.getElementById("panel");
panel.style.display = "none";
panel.style.display = "flex";
panel.style.color = "#ff0000";
panel.style["backgroundColor"] = "navy";
const col = panel.style.color;
const disp = panel.style.display;
panel.classList.add("open");
panel.classList.toggle("active");
panel.dataset.tabId = "settings";
delete panel.dataset.oldKey;
panel.setAttribute("aria-expanded", "true");
const expanded = panel.getAttribute("aria-expanded");
panel.innerHTML = "<b>Hello</b>";
const chips = document.querySelectorAll(".chip");
"##,
    );

    let out = run_rewrite_resolved(&[script], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(out.init_function.as_deref(), Some("__eldur_init"));
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

let panel;
let col;
let disp;
let expanded;
let chips;

function __eldur_init(rootItem) {
    Eldur.init(rootItem || (typeof root !== "undefined" ? root : null));
    panel = Eldur.document.getElementById("panel");
    panel.style.display = "none";
    panel.style.display = "flex";
    panel.style.color = "#ff0000";
    panel.style["backgroundColor"] = "navy";
    col = panel.style.color;
    disp = panel.style.display;
    Eldur.classList(panel).add("open");
    Eldur.classList(panel).toggle("active");
    Eldur.dataset(panel).tabId = "settings";
    delete Eldur.dataset(panel).oldKey;
    Eldur.setAttribute(panel, "aria-expanded", "true");
    expanded = Eldur.getAttribute(panel, "aria-expanded");
    0, ((__v) => (Eldur.setInnerHTML(panel, __v), __v))("<b>Hello</b>");
    chips = Eldur.document.querySelectorAll(".chip");
}
"###);
}

#[test]
fn avoids_shadowing_or_tdz_when_js_var_matches_qml_id() {
    let resolver = FakeResolver::default().with_id("btn", 1, "btn", TargetKind::Button);

    let s1 = classic(
        "s1.js",
        r#"
const btn = document.getElementById("btn");
btn.textContent = "Top";
"#,
    );
    let s2 = classic(
        "s2.js",
        r#"
function relabel() {
    const btn = document.getElementById("btn");
    btn.textContent = "Clicked";
}
"#,
    );

    let out = run_rewrite(&[s1, s2], &resolver);
    assert!(out.diagnostics.is_empty());
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

function relabel() {
    btn.text = "Clicked";
}

function __eldur_init(rootItem) {
    Eldur.init(rootItem || (typeof root !== "undefined" ? root : null));
    btn.text = "Top";
}
"###);
}

#[test]
fn falls_back_to_runtime_for_unresolved_queries_and_unknown_receivers() {
    let resolver = FakeResolver::default();
    let script = classic(
        "dynamic.js",
        r#"
function updateDynamic(id, node) {
    const el = document.getElementById(id);
    const missing = document.getElementById("missing");
    node.textContent = "updated";
    node.innerHTML += "!";
    node.addEventListener("click", onHit);
    return [el, missing, node.textContent, node.classList, node.dataset];
}
"#,
    );

    let out = run_rewrite(&[script], &resolver);
    assert!(out.diagnostics.is_empty());
    assert_eq!(out.init_function, None);
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

function updateDynamic(id, node) {
    const el = Eldur.document.getElementById(id);
    const missing = Eldur.document.getElementById("missing");
    0, ((__v) => (Eldur.setText(node, __v), __v))("updated");
    0, ((__v) => (Eldur.setInnerHTML(node, __v), __v))(Eldur.getInnerHTML(node) + ("!"));
    Eldur.listen(node, "click", onHit);
    return [el, missing, Eldur.getText(node), Eldur.classList(node), Eldur.dataset(node)];
}
"###);
}

#[test]
fn hoists_side_effect_initializers_and_orders_lifecycle_hooks_in_init() {
    let resolver = FakeResolver::default().with_id("out", 1, "outLabel", TargetKind::Text);

    let s1 = classic(
        "s1.js",
        r#"
const APP_NAME = "Demo";
let counter = 0;
const saved = localStorage.getItem("saved") ?? "none";
const { a, b } = parsePair(saved);
document.addEventListener("DOMContentLoaded", () => {
    counter += 1;
});
window.onload = function() {
    counter += 100;
};
"#,
    );
    let s2 = classic(
        "s2.js",
        r#"
window.addEventListener("load", onReady);
window.onload = function() {
    document.getElementById("out").textContent = APP_NAME + ":" + counter;
};
console.log("top-level tail", a, b);
function onReady() {
    counter += 10;
}
"#,
    );

    let out = run_rewrite(&[s1, s2], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(out.init_function.as_deref(), Some("__eldur_init"));
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

const APP_NAME = "Demo";
let counter = 0;
let saved;
let a, b;
var __eldur_ready_listeners = [];
var __eldur_load_listeners = [];
function __eldur_call_window_onload() {
    var handler = __eldur_call_window_onload.handler;
    if (typeof handler === "function") {
        handler.call(Eldur.window, Eldur.event("load", Eldur.window, null));
    }
}
function onReady() {
    counter += 10;
}

function __eldur_init(rootItem) {
    Eldur.init(rootItem || (typeof root !== "undefined" ? root : null));
    Eldur.declareWindowNames({
        onReady: function (__eldurValue) { if (arguments.length) { onReady = __eldurValue; } return onReady; }
    });
    saved = Eldur.localStorage.getItem("saved") ?? "none";
    ({ a, b } = parsePair(saved));
    Eldur.queueListener(__eldur_ready_listeners, Eldur.document, "DOMContentLoaded", () => {
        counter += 1;
    });
    Eldur.setOnload(__eldur_load_listeners, __eldur_call_window_onload, function() {
        counter += 100;
    });
    Eldur.queueListener(__eldur_load_listeners, Eldur.window, "load", onReady);
    Eldur.setOnload(__eldur_load_listeners, __eldur_call_window_onload, function() {
        outLabel.text = APP_NAME + ":" + counter;
    });
    console.log("top-level tail", a, b);
    Eldur.fireListeners(__eldur_ready_listeners);
    Eldur.fireListeners(__eldur_load_listeners);
}
"###);
}

#[test]
fn handles_classic_script_var_and_function_clashes_and_rejects_let_clash() {
    let resolver = FakeResolver::default();

    // Pure declarations with no intervening statements: later wins cleanly at top level.
    let pure1 = classic(
        "p1.js",
        r#"
var theme = "light";
function version() { return 1; }
"#,
    );
    let pure2 = classic(
        "p2.js",
        r#"
var theme = "dark";
function version() { return 2; }
"#,
    );
    let pure_out = run_rewrite(&[pure1, pure2], &resolver);
    assert!(pure_out.diagnostics.is_empty());
    assert_eq!(pure_out.init_function, None);
    insta::assert_snapshot!(pure_out.page_js, @r###"
.import "eldur_realm.js" as Eldur

var theme = "dark";
function version() { return 2; }
"###);

    // `let` redeclaration across classic scripts reports Error and skips offending script.
    let l1 = classic("l1.js", "let limit = 5;");
    let l2 = classic("l2.js", "let limit = 10;\nconsole.log(limit);");
    let lex_out = run_rewrite(&[l1, l2], &resolver);
    assert_eq!(lex_out.diagnostics.len(), 1);
    assert_eq!(lex_out.diagnostics[0].severity, Severity::Error);
    assert_eq!(lex_out.diagnostics[0].source, "l2.js");
    assert_eq!(lex_out.init_function, None);
    insta::assert_snapshot!(lex_out.page_js, @r###"
.import "eldur_realm.js" as Eldur

let limit = 5;
"###);
}

#[test]
fn rewrites_inline_handler_attributes_and_static_event_bindings() {
    let resolver = FakeResolver::default()
        .with_id("go", 1, "goBtn", TargetKind::Button)
        .with_id("once", 2, "onceBtn", TargetKind::Button)
        .with_element(3, "linkItem", TargetKind::Text);

    let main_js = classic(
        "events.js",
        r#"
function handleGo(e) {
    console.log(e.type);
}
const go = document.getElementById("go");
go.addEventListener("click", handleGo);
go.onmouseenter = function(e) {
    this.textContent = e.type;
};
document.getElementById("once").addEventListener("click", () => {
    go.disabled = false;
}, { once: true });
"#,
    );
    let attr = handler(
        3,
        "onclick",
        "if (!ready) return false;\nnavigate(this, event);\nreturn false;",
    );

    let out = run_rewrite_resolved(&[main_js, attr], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(out.init_function, None);
    assert_eq!(
        out.bindings,
        vec![
            EventBinding {
                target: FakeResolver::target(1, "goBtn", TargetKind::Button),
                event: "click".to_string(),
                function: "__eldur_on_click_goBtn".to_string(),
            },
            EventBinding {
                target: FakeResolver::target(1, "goBtn", TargetKind::Button),
                event: "mouseenter".to_string(),
                function: "__eldur_on_mouseenter_goBtn".to_string(),
            },
            EventBinding {
                target: FakeResolver::target(2, "onceBtn", TargetKind::Button),
                event: "click".to_string(),
                function: "__eldur_on_click_onceBtn".to_string(),
            },
            EventBinding {
                target: FakeResolver::target(3, "linkItem", TargetKind::Text),
                event: "click".to_string(),
                function: "__eldur_on_click_linkItem".to_string(),
            },
        ]
    );
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

function handleGo(e) {
    console.log(e.type);
}

var __eldur_once_0 = false;

function __eldur_on_click_goBtn(event) {
    event = Eldur.toRealm(event);
    handleGo.call(Eldur.wrap(goBtn), event);
}

function __eldur_on_mouseenter_goBtn(event) {
    event = Eldur.toRealm(event);
    (function(e) {
        goBtn.text = e.type;
    })(event);
}

function __eldur_on_click_onceBtn(event) {
    event = Eldur.toRealm(event);
    if (__eldur_once_0) {
        return;
    }
    __eldur_once_0 = true;
    (() => {
        !(goBtn.enabled = true);
    })(event);
}

function __eldur_on_click_linkItem(event) {
    event = Eldur.toRealm(event);
    if (!ready) { event.preventDefault(); return; }
    navigate(Eldur.wrap(linkItem), event);
    event.preventDefault();
}
"###);
}

#[test]
fn supports_reassigned_on_property_handlers_via_slot() {
    let resolver = FakeResolver::default().with_id("btn", 1, "btn", TargetKind::Button);
    let script = classic(
        "reassign.js",
        r#"
const btn = document.getElementById("btn");
btn.onclick = () => console.log("first");
function disableClick() {
    btn.onclick = null;
}
"#,
    );

    let out = run_rewrite(&[script], &resolver);
    assert!(out.diagnostics.is_empty());
    assert_eq!(out.bindings.len(), 1);
    assert_eq!(out.bindings[0].event, "click");
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

function disableClick() {
    __eldur_prop_click_btn = null;
}

var __eldur_prop_click_btn = null;
function __eldur_on_click_btn_prop(event) {
    event = Eldur.toRealm(event);
    if (__eldur_prop_click_btn) {
        __eldur_prop_click_btn.call(Eldur.wrap(btn), event);
    }
}

function __eldur_init(rootItem) {
    Eldur.init(rootItem || (typeof root !== "undefined" ? root : null));
    __eldur_prop_click_btn = () => console.log("first");
}
"###);
}

#[test]
fn preserves_shadowed_globals_and_shadowed_dom_variables() {
    let resolver = FakeResolver::default().with_id("hdr", 1, "hdrText", TargetKind::Text);
    let script = classic(
        "shadow.js",
        r#"
const hdr = document.getElementById("hdr");
function isolated(document, window, setTimeout, localStorage, fetch, hdr) {
    setTimeout(() => {}, 10);
    localStorage.setItem("k", "v");
    fetch("/api");
    hdr.textContent = "local";
    return [document.title, window.innerWidth];
}
function realAccess() {
    hdr.textContent = "global";
}
"#,
    );

    let out = run_rewrite_resolved(&[script], &resolver);
    assert!(out.diagnostics.is_empty());
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

function isolated(document, window, setTimeout, localStorage, fetch, hdr) {
    setTimeout(() => {}, 10);
    localStorage.setItem("k", "v");
    fetch("/api");
    0, ((__v) => (Eldur.setText(hdr, __v), __v))("local");
    return [document.title, window.innerWidth];
}
function realAccess() {
    hdrText.text = "global";
}
"###);
}

#[test]
fn rewrites_browser_globals_timers_storage_fetch_title_and_stubs() {
    let resolver = FakeResolver::default();
    let script = classic(
        "globals.js",
        r#"
function runGlobals() {
    const id = setTimeout(() => alert("tick"), 50);
    clearTimeout(id);
    const raf = requestAnimationFrame(() => {});
    cancelAnimationFrame(raf);
    localStorage.setItem("a", "1");
    sessionStorage.setItem("b", "2");
    document.title = "Dashboard";
    const t = document.title;
    const size = [window.innerWidth, window.innerHeight];
    console.table([{ t }]);
    const href = location.href;
    return fetch("/status.json").then((r) => r.json()).then((d) => [d, size, href]);
}
"#,
    );

    let out = run_rewrite(&[script], &resolver);
    assert_eq!(out.diagnostics.len(), 1);
    assert_eq!(out.diagnostics[0].severity, Severity::Unsupported);
    assert!(out.diagnostics[0].message.contains("location"));
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

function runGlobals() {
    const id = Eldur.setTimeout(() => Eldur.alert("tick"), 50);
    Eldur.clearTimeout(id);
    const raf = Eldur.requestAnimationFrame(() => {});
    Eldur.cancelAnimationFrame(raf);
    Eldur.localStorage.setItem("a", "1");
    Eldur.sessionStorage.setItem("b", "2");
    0, ((__v) => (Eldur.setTitle(__v), __v))("Dashboard");
    const t = Eldur.getTitle();
    const size = [Eldur.window.innerWidth, Eldur.window.innerHeight];
    Eldur.consoleTable([{ t }]);
    const href = Eldur.location.href;
    return Eldur.fetch("/status.json").then((r) => r.json()).then((d) => [d, size, href]);
}

function __eldur_init(rootItem) {
    Eldur.init(rootItem || (typeof root !== "undefined" ? root : null));
    Eldur.declareWindowNames({
        runGlobals: function (__eldurValue) { if (arguments.length) { runGlobals = __eldurValue; } return runGlobals; }
    });
}
"###);
}

#[test]
fn rewrites_dom_interface_globals_to_the_runtime() {
    let resolver = FakeResolver::default();
    let script = classic(
        "dom.js",
        r#"
function kinds(e) {
    return [e instanceof DOMException, Node.ELEMENT_NODE, NodeFilter.SHOW_ALL, new Range()];
}
"#,
    );

    let out = run_rewrite(&[script], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

function kinds(e) {
    return [e instanceof Eldur.DOMException, Eldur.Node.ELEMENT_NODE, Eldur.NodeFilter.SHOW_ALL, new Eldur.Range()];
}
"###);
}

#[test]
fn lowers_missing_qt611_syntax_spread_rest_logical_assign_catch_classes_and_async() {
    let resolver = FakeResolver::default().with_id("msg", 1, "msgText", TargetKind::Text);
    let script = classic(
        "modern.js",
        r#"
class Base {
    kind = "base";
}

class Counter extends Base {
    count = 0;
    static label = "clicks";

    constructor(start) {
        super();
        this.count = start;
    }

    async bump(step) {
        const delta = await Promise.resolve(step);
        this.count += delta;
        return this.count;
    }
}

async function loadGreeting(raw) {
    const merged = { ...raw, extra: true };
    const { extra, ...rest } = merged;
    let status = rest.status;
    status ??= "ok";
    try {
        JSON.parse(status);
    } catch {
        status = "fallback";
    }
    const compute = async (x) => (await Promise.resolve(x)) + 1;
    const n = await compute(2);
    document.getElementById("msg").textContent = status + ":" + n + ":" + extra;
}
"#,
    );

    let out = run_rewrite(&[script], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(out.init_function, None);
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

class Base {
    constructor() { this.kind = "base"; }
}
class Counter extends Base {

    constructor(start) {
        super(); this.count = 0;
        this.count = start;
    }

    bump(step) {
    return Eldur.asyncRun(this, function*() {
        const delta = (yield (Eldur.Promise.resolve(step)));
        this.count += delta;
        return this.count;
    });
}
}
Counter.label = "clicks";
function loadGreeting(raw) {
    return Eldur.asyncRun(this, function*() {
    const merged = Object.assign({}, raw, { extra: true });
    const __eldur_obj_0 = merged, { extra } = __eldur_obj_0, rest = Eldur.objectRest(__eldur_obj_0, ["extra"]);
    let status = rest.status;
    status ?? (status = "ok");
    try {
        JSON.parse(status);
    } catch (__eldur_err) {
        status = "fallback";
    }
    const compute = (x) => Eldur.asyncRun(this, function*() { return ((yield (Eldur.Promise.resolve(x)))) + 1; });
    const n = (yield (compute(2)));
    msgText.text = status + ":" + n + ":" + extra;
});
}
"###);
}

#[test]
fn inlines_local_es_modules_strips_exports_and_diagnoses_external_imports() {
    let resolver = FakeResolver::default().with_id("out", 1, "outText", TargetKind::Text);

    let math_mod = module_script(
        "js/math.js",
        r#"
export const UNIT = "px";
export function double(n) {
    return n * 2;
}
export default function formatPx(n) {
    return double(n) + UNIT;
}
"#,
    );
    let main_mod = module_script(
        "js/app.js",
        r#"
import fmt, { double as mul2 } from "./math.js";
import * as MathNs from "./math.js";
import { externalThing } from "https://example.com/ext.js";

export const VERSION = 1;
document.getElementById("out").textContent = fmt(mul2(3)) + ":" + MathNs.UNIT;
"#,
    );

    // Pass `main_mod` before `math_mod` to verify dependency-first single inlining!
    let out = run_rewrite(&[main_mod, math_mod], &resolver);
    assert_eq!(out.diagnostics.len(), 1);
    assert_eq!(out.diagnostics[0].severity, Severity::Unsupported);
    assert!(
        out.diagnostics[0]
            .message
            .contains("https://example.com/ext.js")
    );
    assert_eq!(out.init_function.as_deref(), Some("__eldur_init"));
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

const UNIT = "px";
function double(n) {
    return n * 2;
}
function formatPx(n) {
    return double(n) + UNIT;
}
const fmt = formatPx;
const mul2 = double;
const MathNs = { get UNIT() { return UNIT; }, get default() { return formatPx; }, get double() { return double; } };
const VERSION = 1;

function __eldur_run_m0() {
    if (__eldur_run_m0.state === 2) throw __eldur_run_m0.error;
    if (__eldur_run_m0.state) return;
    __eldur_run_m0.state = 3;
    try {
        outText.text = fmt(mul2(3)) + ":" + MathNs.UNIT;
    } catch (err) {
        __eldur_run_m0.state = 2;
        __eldur_run_m0.error = err;
        throw err;
    }
    __eldur_run_m0.state = 1;
}

function __eldur_init(rootItem) {
    Eldur.init(rootItem || (typeof root !== "undefined" ? root : null));
    try {
        __eldur_run_m0();
    } catch (err) {
        Eldur.reportError(err);
    }
}
"###);
}

#[test]
fn preserves_execution_order_when_var_or_function_clashes_follow_statements() {
    let resolver = FakeResolver::default();
    let s1 = classic(
        "s1.js",
        r#"
var stage = 1;
function current() { return "one"; }
console.log(stage, current());
"#,
    );
    let s2 = classic(
        "s2.js",
        r#"
var stage = 2;
function current() { return "two"; }
console.log(stage, current());
"#,
    );

    let out = run_rewrite(&[s1, s2], &resolver);
    assert!(out.diagnostics.is_empty());
    assert_eq!(out.init_function.as_deref(), Some("__eldur_init"));
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

var stage = 1;
var current = function current() { return "one"; };

function __eldur_init(rootItem) {
    Eldur.init(rootItem || (typeof root !== "undefined" ? root : null));
    console.log(stage, current());
    stage = 2;
    current = function current() { return "two"; };
    console.log(stage, current());
}
"###);
}

#[test]
fn hoists_top_level_object_rest_destructuring_into_init() {
    let resolver = FakeResolver::default();
    let script = classic(
        "rest_top.js",
        r#"
const { mode, ...extra } = getSettings();
"#,
    );

    let out = run_rewrite(&[script], &resolver);
    assert!(out.diagnostics.is_empty());
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

let mode, extra;

function __eldur_init(rootItem) {
    Eldur.init(rootItem || (typeof root !== "undefined" ? root : null));
    { const __eldur_obj_0 = getSettings(); ({ mode } = __eldur_obj_0); extra = Eldur.objectRest(__eldur_obj_0, ["mode"]); }
}
"###);
}

#[test]
fn wires_nested_add_event_listener_and_dom_methods_on_resolved_targets() {
    let resolver = FakeResolver::default().with_id("box", 1, "boxItem", TargetKind::Box);
    let script = classic(
        "nested_listen.js",
        r#"
function setup(cb) {
    const box = document.getElementById("box");
    box.addEventListener("click", cb);
    box.removeEventListener("click", cb);
    box.dispatchEvent(new CustomEvent("ping"));
    return box.getBoundingClientRect();
}
"#,
    );

    let out = run_rewrite(&[script], &resolver);
    assert!(out.diagnostics.is_empty());
    assert_eq!(out.bindings.len(), 1);
    assert_eq!(out.bindings[0].function, "__eldur_on_click_boxItem_0");
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

function setup(cb) {
    Eldur.listen(boxItem, "click", cb);
    Eldur.unlisten(boxItem, "click", cb);
    Eldur.dispatchEvent(boxItem, new Eldur.CustomEvent("ping"));
    return Eldur.getBoundingClientRect(boxItem);
}

function __eldur_on_click_boxItem_0(event) {
    event = Eldur.toRealm(event);
    Eldur.dispatchEvent(boxItem, event);
}
"###);
}

#[test]
fn unifies_resolved_target_add_remove_dispatch_and_duplicate_listeners() {
    let resolver = FakeResolver::default().with_id("box", 1, "boxItem", TargetKind::Box);
    let script = classic(
        "unified_listeners.js",
        r#"
const topBox = document.getElementById("box");
topBox.addEventListener("click", onTop);
topBox.addEventListener("click", onOnce, { once: true });

function bindAndExercise(cb) {
    const box = document.getElementById("box");
    box.addEventListener("click", cb);
    box.addEventListener("click", cb);
    box.dispatchEvent(new CustomEvent("click"));
    box.removeEventListener("click", cb);
    box.dispatchEvent(new CustomEvent("click"));
}
"#,
    );

    let out = run_rewrite(&[script], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(out.bindings.len(), 1);
    assert_eq!(out.bindings[0].event, "click");
    assert_eq!(out.bindings[0].function, "__eldur_on_click_boxItem_0");
    assert_eq!(out.init_function.as_deref(), Some("__eldur_init"));
    assert!(!out.page_js.contains("__eldur_listeners_"));
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

function bindAndExercise(cb) {
    Eldur.listen(boxItem, "click", cb);
    Eldur.listen(boxItem, "click", cb);
    Eldur.dispatchEvent(boxItem, new Eldur.CustomEvent("click"));
    Eldur.unlisten(boxItem, "click", cb);
    Eldur.dispatchEvent(boxItem, new Eldur.CustomEvent("click"));
}

function __eldur_on_click_boxItem_0(event) {
    event = Eldur.toRealm(event);
    Eldur.dispatchEvent(boxItem, event);
}

function __eldur_init(rootItem) {
    Eldur.init(rootItem || (typeof root !== "undefined" ? root : null));
    Eldur.listen(boxItem, "click", onTop);
    Eldur.listen(boxItem, "click", onOnce, { once: true });
}
"###);
}

#[test]
fn retains_uninitialized_top_level_let_after_init_stmts_with_reset_semantics() {
    let resolver = FakeResolver::default();
    let script = classic(
        "top_let.js",
        r#"
console.log("boot");
let state;
function setState(v) { state = v; }
"#,
    );

    let out = run_rewrite(&[script], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(out.init_function.as_deref(), Some("__eldur_init"));
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

let state;
function setState(v) { state = v; }

function __eldur_init(rootItem) {
    Eldur.init(rootItem || (typeof root !== "undefined" ? root : null));
    console.log("boot");
    state = undefined;
}
"###);
}

#[test]
fn resolves_document_body_and_document_element_when_mapped() {
    let resolver = FakeResolver::default()
        .with_selector(
            "body",
            vec![FakeResolver::target(1, "bodyBox", TargetKind::Box)],
        )
        .with_selector(
            "html",
            vec![FakeResolver::target(2, "htmlRoot", TargetKind::Box)],
        );

    let script = classic(
        "doc_roots.js",
        r#"
document.body.classList.add("dark");
document.documentElement.dataset.theme = "night";
"#,
    );

    let out = run_rewrite(&[script], &resolver);
    assert!(out.diagnostics.is_empty());
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

function __eldur_init(rootItem) {
    Eldur.init(rootItem || (typeof root !== "undefined" ? root : null));
    Eldur.classList(bodyBox).add("dark");
    Eldur.dataset(htmlRoot).theme = "night";
}
"###);
}

#[test]
fn reports_unresolved_handler_attribute_and_unlowerable_async_arguments() {
    let resolver = FakeResolver::default();
    let orphan_handler = handler(999, "onclick", "doThing(this);");
    let bad_async = classic(
        "bad_async.js",
        r#"
async function usesArguments() {
    return await Promise.resolve(arguments.length);
}
"#,
    );

    let out = run_rewrite(&[orphan_handler, bad_async], &resolver);
    let severities: Vec<_> = out.diagnostics.iter().map(|d| d.severity).collect();
    assert_eq!(severities, [Severity::Unsupported, Severity::Error]);
    assert!(out.diagnostics[0].message.contains("ElementKey(999)"));
    assert!(out.diagnostics[1].message.contains("arguments"));
}

#[test]
fn empty_scripts_slice_produces_minimal_valid_header_with_no_init() {
    let resolver = FakeResolver::default();
    let out = run_rewrite(&[], &resolver);
    assert!(out.diagnostics.is_empty());
    assert!(out.bindings.is_empty());
    assert_eq!(out.init_function, None);
    assert_eq!(out.page_js, ".import \"eldur_realm.js\" as Eldur\n");
}

#[test]
fn rewrites_compound_and_logical_assignments_across_resolved_dom_properties() {
    let resolver = FakeResolver::default()
        .with_id("title", 1, "titleLabel", TargetKind::Text)
        .with_id("card", 2, "cardBox", TargetKind::Box)
        .with_id("name", 3, "nameInput", TargetKind::TextField)
        .with_id("vol", 4, "volSlider", TargetKind::Range)
        .with_id("agree", 5, "agreeCheck", TargetKind::CheckBox)
        .with_id("role", 6, "roleCombo", TargetKind::ComboBox)
        .with_id("avatar", 7, "avatarImg", TargetKind::Image)
        .with_id("save", 8, "saveBtn", TargetKind::Button);

    let script = classic(
        "compound_logical_dom.js",
        r##"
function updateDom(suffix, extraClass, htmlChunk, fallbackRole, node, state) {
    const title = document.getElementById("title");
    const card = document.getElementById("card");
    const name = document.getElementById("name");
    const vol = document.getElementById("vol");
    const agree = document.getElementById("agree");
    const role = document.getElementById("role");
    const avatar = document.getElementById("avatar");
    const save = document.getElementById("save");

    document.title += suffix;
    document.title ||= "Untitled";
    document.title &&= "Prefixed: " + suffix;
    document.title ??= "DefaultTitle";

    save.disabled ||= true;
    save.disabled &&= false;
    save.disabled ??= true;
    save.hidden &&= false;
    save.hidden ||= true;
    save.hidden ??= false;
    save.disabled |= true;
    save.hidden &= false;

    role.value ||= fallbackRole;
    role.value &&= "Admin";
    role.value ??= "Viewer";
    role.value += suffix;

    card.className += extraClass;
    card.className ||= "card-default";
    card.className &&= "card-active";
    card.className ??= "card-fallback";

    card.innerHTML += htmlChunk;
    card.innerHTML ||= "<b>empty</b>";
    card.innerHTML &&= "<i>ready</i>";
    card.innerHTML ??= "<u>init</u>";

    title.textContent += suffix;
    title.textContent ||= "N/A";
    card.textContent += suffix;
    name.value += suffix;
    name.value ||= "anon";
    name.placeholder ??= "Enter name";
    vol.value -= 5;
    agree.checked &&= true;
    avatar.src ||= "qrc:/fallback.png";

    card.style.color += "00";
    card.style.color ||= "#112233";
    card.style.color &&= "#445566";
    card.style.color ??= "#778899";
    card.style.display ||= "none";
    card.style.display &&= "flex";

    node.innerHTML += htmlChunk;
    node.innerHTML ||= "<span>node</span>";
    node.textContent ||= "plain";

    state.count += 1;
    state.label ||= "default";
    state.active &&= false;
    state.meta ??= "none";
}
"##,
    );

    let out = run_rewrite_resolved(&[script], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert!(
        !out.page_js.contains(".innerHTML"),
        "raw .innerHTML access leaked into page_js:\n{}",
        out.page_js
    );
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

function updateDom(suffix, extraClass, htmlChunk, fallbackRole, node, state) {

    0, ((__v) => (Eldur.setTitle(__v), __v))(Eldur.getTitle() + (suffix));
    Eldur.getTitle() || ((__v) => (Eldur.setTitle(__v), __v))("Untitled");
    Eldur.getTitle() && ((__v) => (Eldur.setTitle(__v), __v))("Prefixed: " + suffix);
    Eldur.getTitle() ?? ((__v) => (Eldur.setTitle(__v), __v))("DefaultTitle");

    !saveBtn.enabled || !(saveBtn.enabled = false);
    !saveBtn.enabled && !(saveBtn.enabled = true);
    0, (!saveBtn.enabled) ?? !(saveBtn.enabled = false);
    Eldur.wrap(saveBtn).hidden && (Eldur.wrap(saveBtn).hidden = false);
    Eldur.wrap(saveBtn).hidden || (Eldur.wrap(saveBtn).hidden = true);
    Eldur.wrap(saveBtn).hidden ?? (Eldur.wrap(saveBtn).hidden = false);
    !(saveBtn.enabled = !((!saveBtn.enabled) | (true)));
    Eldur.wrap(saveBtn).hidden &= false;

    roleCombo.currentValue || ((__v) => (roleCombo.currentIndex = roleCombo.indexOfValue(__v), __v))(fallbackRole);
    roleCombo.currentValue && ((__v) => (roleCombo.currentIndex = roleCombo.indexOfValue(__v), __v))("Admin");
    roleCombo.currentValue ?? ((__v) => (roleCombo.currentIndex = roleCombo.indexOfValue(__v), __v))("Viewer");
    0, ((__v) => (roleCombo.currentIndex = roleCombo.indexOfValue(__v), __v))(roleCombo.currentValue + (suffix));

    0, ((__v) => (Eldur.setClassName(cardBox, __v), __v))(Eldur.getClassName(cardBox) + (extraClass));
    Eldur.getClassName(cardBox) || ((__v) => (Eldur.setClassName(cardBox, __v), __v))("card-default");
    Eldur.getClassName(cardBox) && ((__v) => (Eldur.setClassName(cardBox, __v), __v))("card-active");
    Eldur.getClassName(cardBox) ?? ((__v) => (Eldur.setClassName(cardBox, __v), __v))("card-fallback");

    0, ((__v) => (Eldur.setInnerHTML(cardBox, __v), __v))(Eldur.getInnerHTML(cardBox) + (htmlChunk));
    Eldur.getInnerHTML(cardBox) || ((__v) => (Eldur.setInnerHTML(cardBox, __v), __v))("<b>empty</b>");
    Eldur.getInnerHTML(cardBox) && ((__v) => (Eldur.setInnerHTML(cardBox, __v), __v))("<i>ready</i>");
    Eldur.getInnerHTML(cardBox) ?? ((__v) => (Eldur.setInnerHTML(cardBox, __v), __v))("<u>init</u>");

    titleLabel.text += suffix;
    titleLabel.text || (titleLabel.text = "N/A");
    cardBoxText.text += suffix;
    nameInput.text += suffix;
    nameInput.text || (nameInput.text = "anon");
    nameInput.placeholderText ?? (nameInput.placeholderText = "Enter name");
    volSlider.value -= 5;
    agreeCheck.checked && (agreeCheck.checked = true);
    avatarImg.source || (avatarImg.source = "qrc:/fallback.png");

    0, ((__v) => (Eldur.setStyle(cardBox, "color", __v), __v))(Eldur.getStyle(cardBox, "color") + ("00"));
    Eldur.getStyle(cardBox, "color") || ((__v) => (Eldur.setStyle(cardBox, "color", __v), __v))("#112233");
    Eldur.getStyle(cardBox, "color") && ((__v) => (Eldur.setStyle(cardBox, "color", __v), __v))("#445566");
    Eldur.getStyle(cardBox, "color") ?? ((__v) => (Eldur.setStyle(cardBox, "color", __v), __v))("#778899");
    Eldur.getStyle(cardBox, "display") || ((__v) => (Eldur.setStyle(cardBox, "display", __v), __v))("none");
    Eldur.getStyle(cardBox, "display") && ((__v) => (Eldur.setStyle(cardBox, "display", __v), __v))("flex");

    0, ((__v) => (Eldur.setInnerHTML(node, __v), __v))(Eldur.getInnerHTML(node) + (htmlChunk));
    Eldur.getInnerHTML(node) || ((__v) => (Eldur.setInnerHTML(node, __v), __v))("<span>node</span>");
    Eldur.getText(node) || ((__v) => (Eldur.setText(node, __v), __v))("plain");

    state.count += 1;
    state.label || (state.label = "default");
    state.active && (state.active = false);
    state.meta ?? (state.meta = "none");
}
"###);
}

#[test]
fn rewrites_assignment_expressions_and_dynamic_receivers_with_dom_values() {
    let resolver = FakeResolver::default()
        .with_id("save", 1, "saveBtn", TargetKind::Button)
        .with_id("role", 2, "roleCombo", TargetKind::ComboBox)
        .with_id("card", 3, "cardBox", TargetKind::Box);

    let script = classic(
        "assign_exprs.js",
        r#"
function captureAssigned(rhs, pickNode) {
    const save = document.getElementById("save");
    const role = document.getElementById("role");
    const card = document.getElementById("card");

    const a = (document.title ||= "default");
    const b = (document.title += rhs());
    const c = (save.hidden &&= false);
    const d = (role.value ||= rhs());
    const e = (card.style.display = "none");
    const f = (pickNode(0).textContent = rhs());
    const g = (pickNode(1).textContent += rhs());
    const h = (pickNode(2).innerHTML ||= rhs());
    return [a, b, c, d, e, f, g, h];
}
"#,
    );

    let out = run_rewrite_resolved(&[script], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(out.init_function, None);
    insta::assert_snapshot!(out.page_js, @r###"
.import "eldur_realm.js" as Eldur

function captureAssigned(rhs, pickNode) {

    const a = (Eldur.getTitle() || ((__v) => (Eldur.setTitle(__v), __v))("default"));
    const b = (((__v) => (Eldur.setTitle(__v), __v))(Eldur.getTitle() + (rhs())));
    const c = (Eldur.wrap(saveBtn).hidden && (Eldur.wrap(saveBtn).hidden = false));
    const d = (roleCombo.currentValue || ((__v) => (roleCombo.currentIndex = roleCombo.indexOfValue(__v), __v))(rhs()));
    const e = (((__v) => (Eldur.setStyle(cardBox, "display", __v), __v))("none"));
    const f = (((__o, __v) => (Eldur.setText(__o, __v), __v))(pickNode(0), rhs()));
    const g = (((__o) => ((__v) => (Eldur.setText(__o, __v), __v))(Eldur.getText(__o) + (rhs())))(pickNode(1)));
    const h = (((__o) => Eldur.getInnerHTML(__o) || ((__v) => (Eldur.setInnerHTML(__o, __v), __v))(rhs()))(pickNode(2)));
    return [a, b, c, d, e, f, g, h];
}
"###);
}

#[test]
fn rejects_cross_script_block_nested_var_conflict_with_lexical_binding() {
    let resolver = FakeResolver::default();
    let s1 = classic("s1.js", "let x = 1;");
    let s2 = classic("s2.js", "if (true) { var x = 2; }\nconsole.log(x);");
    let out1 = run_rewrite(&[s1, s2], &resolver);
    assert_eq!(out1.diagnostics.len(), 1);
    assert_eq!(out1.diagnostics[0].severity, Severity::Error);
    assert_eq!(out1.diagnostics[0].source, "s2.js");
    assert_eq!(out1.init_function, None);
    assert_eq!(
        out1.page_js,
        ".import \"eldur_realm.js\" as Eldur\n\nlet x = 1;\n"
    );

    let s3 = classic("s3.js", "if (true) { var y = 1; }");
    let s4 = classic("s4.js", "let y = 2;");
    let out2 = run_rewrite(&[s3, s4], &resolver);
    assert_eq!(out2.diagnostics.len(), 1);
    assert_eq!(out2.diagnostics[0].severity, Severity::Error);
    assert_eq!(out2.diagnostics[0].source, "s4.js");
    assert_eq!(out2.init_function.as_deref(), Some("__eldur_init"));
}

#[test]
fn hoists_classic_block_nested_var_and_preserves_function_local_var() {
    let resolver = FakeResolver::default().with_id("out", 1, "outText", TargetKind::Text);

    let s1 = classic(
        "s1.js",
        r#"
if (false) {
    var falseBranch = "never";
}
var seenBeforeTrue = (trueBranch === undefined);
if (true) {
    var trueBranch = "ready", uninitVar;
}
for (var i = 0; i < 3; i++) {
    trueBranch += ":" + i;
}
for (var item of ["a", "b"]) {}
function readFromTopFn() {
    return [falseBranch === undefined, seenBeforeTrue, trueBranch, i, item, uninitVar === undefined].join("|");
}
function keepLocal() {
    if (true) {
        var fnLocalOnly = "local";
    }
    for (var j = 0; j < 2; j++) {}
    return fnLocalOnly + ":" + j;
}
"#,
    );
    let s2 = classic(
        "s2.js",
        r#"
document.getElementById("out").textContent = readFromTopFn() + "|" + trueBranch + "|" + i + "|" + item + "|" + keepLocal();
"#,
    );

    let out = run_rewrite(&[s1, s2], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(out.init_function.as_deref(), Some("__eldur_init"));
    for hoisted in [
        "var falseBranch;",
        "var trueBranch;",
        "var uninitVar;",
        "var i;",
        "var item;",
    ] {
        assert!(
            out.page_js.contains(hoisted),
            "expected `{hoisted}` at file scope in page_js:\n{}",
            out.page_js
        );
    }
    assert!(
        !out.page_js.contains("var fnLocalOnly;") && !out.page_js.contains("var j;"),
        "function-local `var` should not be hoisted to file scope:\n{}",
        out.page_js
    );
    assert!(
        out.page_js.contains("var fnLocalOnly = \"local\";")
            && out.page_js.contains("for (var j = 0; j < 2; j++)"),
        "function-local `var` should remain inside its function:\n{}",
        out.page_js
    );
    assert!(
        out.page_js.contains("seenBeforeTrue = (trueBranch === undefined);\n    if (true) {\n        trueBranch = \"ready\";\n    }"),
        "true-branch assignment order inside __eldur_init was not preserved:\n{}",
        out.page_js
    );
    assert!(
        !out.page_js.contains("    var trueBranch")
            && !out.page_js.contains("for (var i")
            && !out.page_js.contains("for (var item"),
        "`var` keyword remained inside __eldur_init, shadowing file-scope var:\n{}",
        out.page_js
    );
}

#[test]
fn diagnoses_window_qualified_unsupported_features_without_duplicates_and_keeps_supported_window_clean()
 {
    let resolver = FakeResolver::default();
    let unsupported_script = classic(
        "win_unsupported.js",
        r#"
function runUnsupported() {
    const a = window.BigInt(1);
    const b = window.eval("1 + 1");
    const c = window.confirm("ok?");
    const d = window.prompt("name?");
    const obs = new window.MutationObserver(() => {});
    const ro = new window.ResizeObserver(() => {});
    const worker = new window.Worker("w.js");
    const fnRef = window.eval;
    window.setTimeout(() => window.location.href, 10);
    return [a, b, c, d, obs, ro, worker, fnRef];
}
"#,
    );
    let out = run_rewrite(&[unsupported_script], &resolver);
    // The two observers are supported, so they make no diagnostic.
    assert_eq!(
        out.diagnostics.len(),
        7,
        "expected 7 unsupported diagnostics without duplicates, got: {:#?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics
            .iter()
            .all(|d| d.severity == Severity::Unsupported)
    );

    let clean_script = classic(
        "win_clean.js",
        r#"
function shadowed(window) {
    return [
        window.BigInt(1),
        window.eval("1"),
        window.confirm("ok"),
        new window.MutationObserver(() => {}),
        new window.ResizeObserver(() => {}),
        new window.Worker("w.js"),
        window.location.href,
    ];
}
function supported() {
    const id = window.setTimeout(() => window.alert("hi"), 10);
    window.clearTimeout(id);
    window.localStorage.setItem("k", "v");
    return [window.innerWidth, window.performance.now()];
}
"#,
    );
    let clean_out = run_rewrite(&[clean_script], &resolver);
    assert!(
        clean_out.diagnostics.is_empty(),
        "expected no diagnostics for shadowed or supported window uses, got: {:#?}",
        clean_out.diagnostics
    );
}

#[test]
fn isolates_colliding_module_private_const_let_function_and_class_bindings() {
    let resolver = FakeResolver::default().with_id("out", 1, "outText", TargetKind::Text);

    let mod_a = module_script(
        "js/a.js",
        r#"
const factor = 2;
let offset = 10;
function helper(n) {
    return n * factor + offset;
}
class Box {
    static tag = "A";
    constructor(v) {
        this.value = helper(v);
    }
    describe() {
        return Box.tag + ":" + this.value;
    }
}
export function computeA(x) {
    offset += 1;
    return new Box(x).describe();
}
"#,
    );

    let mod_b = module_script(
        "js/b.js",
        r#"
const factor = 3;
let offset = 100;
function helper(n) {
    return n * factor + offset;
}
class Box {
    static tag = "B";
    constructor(v) {
        this.value = helper(v);
    }
    describe() {
        return Box.tag + ":" + this.value;
    }
}
export function computeB(x) {
    offset += 5;
    return new Box(x).describe();
}
"#,
    );

    let main_mod = module_script(
        "js/main.js",
        r#"
import { computeA } from "./a.js";
import { computeB } from "./b.js";
document.getElementById("out").textContent = computeA(4) + "|" + computeB(4);
"#,
    );

    let out = run_rewrite(&[main_mod, mod_a, mod_b], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert!(
        !out.page_js.contains("const factor =")
            && !out.page_js.contains("let offset =")
            && !out.page_js.contains("function helper(")
            && !out.page_js.contains("class Box {"),
        "module-private bindings should be hygienically renamed:\n{}",
        out.page_js
    );
    assert!(
        out.page_js.contains("const __eldur_m1_factor = 2;")
            && out.page_js.contains("const __eldur_m2_factor = 3;")
            && out.page_js.contains("let __eldur_m1_offset = 10;")
            && out.page_js.contains("let __eldur_m2_offset = 100;")
            && out.page_js.contains("function __eldur_m1_helper(n)")
            && out.page_js.contains("function __eldur_m2_helper(n)")
            && out.page_js.contains("class __eldur_m1_Box")
            && out.page_js.contains("class __eldur_m2_Box")
            && out.page_js.contains("__eldur_m1_Box.tag = \"A\";")
            && out.page_js.contains("__eldur_m2_Box.tag = \"B\";"),
        "expected isolated module-private bindings for both modules:\n{}",
        out.page_js
    );
}

#[test]
fn isolates_module_private_bindings_from_classic_script_declarations() {
    let resolver = FakeResolver::default().with_id("out", 1, "outText", TargetKind::Text);

    let widget_mod = module_script(
        "js/widget.js",
        r#"
const factor = 2;
let offset = 3;
var sharedState = "module";
function helper(v) {
    return v * factor + offset;
}
class Box {
    read(v) {
        return sharedState + ":" + helper(v);
    }
}
export function readWidget(v) {
    return new Box().read(v);
}
"#,
    );

    let classic_before = classic(
        "js/classic_before.js",
        r#"
const factor = 100;
let offset = 50;
"#,
    );

    let classic_after = classic(
        "js/classic_after.js",
        r#"
var sharedState = "classic";
function helper(v) {
    return v + factor + offset;
}
class Box {
    read(v) {
        return sharedState + ":" + helper(v);
    }
}
document.getElementById("out").textContent = new Box().read(1);
"#,
    );

    let out = run_rewrite(&[widget_mod, classic_before, classic_after], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(
        out.page_js.matches("const factor =").count(),
        1,
        "{}",
        out.page_js
    );
    assert_eq!(
        out.page_js.matches("let offset =").count(),
        1,
        "{}",
        out.page_js
    );
    assert_eq!(
        out.page_js.matches("var sharedState =").count(),
        1,
        "{}",
        out.page_js
    );
    assert_eq!(
        out.page_js.matches("function helper(").count(),
        1,
        "{}",
        out.page_js
    );
    assert_eq!(
        out.page_js.matches("class Box ").count(),
        1,
        "{}",
        out.page_js
    );
    assert!(
        out.page_js.contains("const factor = 100;")
            && out.page_js.contains("let offset = 50;")
            && out.page_js.contains("var sharedState = \"classic\";")
            && out.page_js.contains("const __eldur_m0_factor = 2;")
            && out.page_js.contains("let __eldur_m0_offset = 3;")
            && out
                .page_js
                .contains("var __eldur_m0_sharedState = \"module\";")
            && out.page_js.contains("function __eldur_m0_helper(v)")
            && out.page_js.contains("class __eldur_m0_Box"),
        "expected classic declarations to keep global names and module-private declarations to be isolated:\n{}",
        out.page_js
    );
}

#[test]
fn connects_imported_bindings_and_references_to_correct_exporter_under_collisions() {
    let resolver = FakeResolver::default().with_id("out", 1, "outText", TargetKind::Text);

    let exp_a = module_script(
        "js/exp_a.js",
        r#"
const secret = 10;
const alias = 999;
export const token = secret + 1;
export function compute(x) {
    return x + token + (alias - 999);
}
"#,
    );

    let exp_b = module_script(
        "js/exp_b.js",
        r#"
const secret = 20;
export const token = secret + 2;
export function compute(x) {
    return x * token;
}
"#,
    );

    let use_a = module_script(
        "js/use_a.js",
        r#"
import { token, compute as alias } from "./exp_a.js";
const localBias = 1;
export function fromA(v) {
    return alias(v) + token + localBias;
}
"#,
    );

    let use_b = module_script(
        "js/use_b.js",
        r#"
import { token, compute as alias } from "./exp_b.js";
const localBias = 2;
export function fromB(v) {
    return alias(v) + token + localBias;
}
"#,
    );

    let main_mod = module_script(
        "js/main.js",
        r#"
import { fromA } from "./use_a.js";
import { fromB } from "./use_b.js";
document.getElementById("out").textContent = fromA(5) + ":" + fromB(5);
"#,
    );

    let out = run_rewrite(&[main_mod, use_a, use_b, exp_a, exp_b], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(
        out.page_js.matches("const token =").count(),
        1,
        "{}",
        out.page_js
    );
    assert_eq!(
        out.page_js.matches("function compute(").count(),
        1,
        "{}",
        out.page_js
    );
    assert_eq!(
        out.page_js.matches("const alias =").count(),
        1,
        "{}",
        out.page_js
    );
    assert!(
        out.page_js.contains("function __eldur_m4_compute(x)")
            && out
                .page_js
                .contains("const __eldur_m4_token = __eldur_m4_secret + 2;")
            && out.page_js.contains(
                "return __eldur_m4_compute(v) + __eldur_m4_token + __eldur_m2_localBias;"
            ),
        "expected second importer to stay connected to second exporter's renamed bindings:\n{}",
        out.page_js
    );
}

#[test]
fn preserves_execution_order_and_single_evaluation_for_repeated_shared_imports_and_keeps_function_shadowing_untouched()
 {
    let resolver = FakeResolver::default();

    let shared_mod = module_script(
        "js/shared.js",
        r#"
const step = 2;
export let ticks = 0;
export function record(tag) {
    ticks += step;
    return tag + "@" + ticks;
}
console.log("init:shared:" + record("S"));
"#,
    );

    let left_mod = module_script(
        "js/left.js",
        r#"
import { record, ticks as seenTicks } from "./shared.js";
const label = "L";
export function checkShadow(label, step) {
    const ticks = 100;
    {
        const label = "block";
        console.log(label);
    }
    return [label, step, ticks, seenTicks, record("call")].join(":");
}
console.log("init:left:" + record(label) + ":" + seenTicks);
"#,
    );

    let right_mod = module_script(
        "js/right.js",
        r#"
import { record, ticks as seenTicks } from "./shared.js";
const label = "R";
console.log("init:right:" + record(label) + ":" + seenTicks);
"#,
    );

    let main_mod = module_script(
        "js/main.js",
        r#"
import { checkShadow } from "./left.js";
import "./right.js";
import { record, ticks as seenTicks } from "./shared.js";
console.log("init:main:" + record("M") + ":" + seenTicks + ":" + checkShadow("arg", 7));
"#,
    );

    let out = run_rewrite(&[main_mod, left_mod, right_mod, shared_mod], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);

    // 1. Shared module side effect is emitted exactly once and before left, right, main.
    assert_eq!(
        out.page_js.matches("init:shared:").count(),
        1,
        "{}",
        out.page_js
    );
    let pos_shared = out.page_js.find("init:shared:").expect("shared init");
    let pos_left = out.page_js.find("init:left:").expect("left init");
    let pos_right = out.page_js.find("init:right:").expect("right init");
    let pos_main = out.page_js.find("init:main:").expect("main init");
    assert!(
        pos_shared < pos_left && pos_left < pos_right && pos_right < pos_main,
        "expected shared -> left -> right -> main execution order in page_js:\n{}",
        out.page_js
    );

    // 2. Lexical shadowing inside `checkShadow` remains untouched while module-scope `seenTicks` and `record` resolve to `shared.js`.
    assert!(
        out.page_js.contains("function checkShadow(label, step)")
            && out.page_js.contains("const ticks = 100;")
            && out.page_js.contains("const label = \"block\";")
            && out
                .page_js
                .contains("return [label, step, ticks, ticks, record(\"call\")].join(\":\");"),
        "expected function-scoped shadowed bindings to remain untouched and imported live binding to resolve to exporter:\n{}",
        out.page_js
    );
}

#[test]
fn deduplicates_top_level_destructured_var_slots_and_preserves_init_order() {
    let resolver = FakeResolver::default().with_id("out", 1, "outText", TargetKind::Text);

    let s1 = classic(
        "s1.js",
        r#"
var log = [];
var a = 1;
function sideEffect(tag) {
    log.push(tag + ":" + a + ":" + typeof b + ":" + b + ":" + typeof c + ":" + c);
    a = 99;
}
sideEffect("before");
var { a, b: [c, { d = 4 }] } = { a: 2, b: [3, {}] };
sideEffect("mid");
var [a, e] = [5, 6];
"#,
    );
    let s2 = classic(
        "s2.js",
        r#"
var a = 7;
sideEffect("s2-after-scalar");
var { c, e } = { c: 8, e: 9 };
var [d, f] = [10, 11];
document.getElementById("out").textContent = log.join("|") + "|" + [a, c, d, e, f].join(",");
"#,
    );

    let out = run_rewrite(&[s1, s2], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);

    let init_pos = out.page_js.find("function __eldur_init").expect("init fn");
    let top_scope = &out.page_js[..init_pos];
    let init_scope = &out.page_js[init_pos..];

    assert_eq!(
        top_scope.matches("var a").count(),
        1,
        "expected a single top-level `var a` declaration:\n{}",
        out.page_js
    );
    for name in ["c", "d", "e", "f"] {
        let pat = format!("var {name};");
        assert_eq!(
            top_scope.matches(&pat).count(),
            1,
            "expected a single `{pat}` in top_scope:\n{}",
            out.page_js
        );
    }
    assert!(
        !top_scope.contains("var {") && !top_scope.contains("var ["),
        "destructured `var` should not be emitted directly in top_decls:\n{}",
        out.page_js
    );

    let p_before = init_scope
        .find("sideEffect(\"before\");")
        .expect("before call");
    let p_obj1 = init_scope
        .find("({ a, b: [c, { d = 4 }] } = { a: 2, b: [3, {}] });")
        .expect("first object destructuring in init_stmts");
    let p_mid = init_scope.find("sideEffect(\"mid\");").expect("mid call");
    let p_arr1 = init_scope
        .find("[a, e] = [5, 6];")
        .expect("first array destructuring in init_stmts");
    let p_scalar = init_scope
        .find("a = 7;")
        .expect("later-script scalar var reuse in init_stmts");
    let p_s2_call = init_scope
        .find("sideEffect(\"s2-after-scalar\");")
        .expect("s2 call");
    let p_obj2 = init_scope
        .find("({ c, e } = { c: 8, e: 9 });")
        .expect("second object destructuring in init_stmts");
    let p_arr2 = init_scope
        .find("[d, f] = [10, 11];")
        .expect("second array destructuring in init_stmts");

    assert!(
        p_before < p_obj1
            && p_obj1 < p_mid
            && p_mid < p_arr1
            && p_arr1 < p_scalar
            && p_scalar < p_s2_call
            && p_s2_call < p_obj2
            && p_obj2 < p_arr2,
        "expected destructuring and intervening statements to preserve execution order:\n{}",
        out.page_js
    );
}

#[test]
fn preserves_empty_statement_for_hoisted_uninitialized_nested_var_and_for_headers() {
    let resolver = FakeResolver::default().with_id("out", 1, "outText", TargetKind::Text);

    let s1 = classic(
        "s1.js",
        r#"
var log = [];
if (false) var branchSingle;
log.push("after-single");
if (false)
    var branchNewline;
log.push("after-newline");
if (true) var thenOnly; else var elseOnly;
while (false) var whileOnly;
do var doOnly; while (false);
for (var forHdr; false; ) var forBody;
for (var forOfHdr of ["x", "y"]) var forOfBody;
if (true) {
    var blockOnly;
}
function keepLocal() {
    var localUninit;
    if (false) var localBranch;
    for (var localIdx = 0; localIdx < 2; localIdx++) {}
    return [typeof localUninit, typeof localBranch, localIdx].join(":");
}
document.getElementById("out").textContent = log.join("|") + "|" + forOfHdr + "|" + keepLocal();
"#,
    );

    let out = run_rewrite(&[s1], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);

    let init_pos = out.page_js.find("function __eldur_init").expect("init fn");
    let top_scope = &out.page_js[..init_pos];
    let init_scope = &out.page_js[init_pos..];

    for name in [
        "branchSingle",
        "branchNewline",
        "thenOnly",
        "elseOnly",
        "whileOnly",
        "doOnly",
        "forHdr",
        "forBody",
        "forOfHdr",
        "forOfBody",
        "blockOnly",
    ] {
        let decl = format!("var {name};");
        assert!(
            top_scope.contains(&decl),
            "expected `{decl}` hoisted to file scope:\n{}",
            out.page_js
        );
    }
    let keep_local_pos = top_scope
        .find("function keepLocal()")
        .expect("keepLocal fn");
    let file_var_scope = &top_scope[..keep_local_pos];
    for local_name in ["localUninit", "localBranch", "localIdx"] {
        let decl = format!("var {local_name}");
        assert!(
            !file_var_scope.contains(&decl),
            "function-local `{decl}` should not be hoisted to file scope:\n{}",
            out.page_js
        );
    }
    assert!(
        top_scope.contains("var localUninit;")
            && top_scope.contains("if (false) var localBranch;")
            && top_scope.contains("for (var localIdx = 0; localIdx < 2; localIdx++)"),
        "function-local vars should remain untouched inside keepLocal:\n{}",
        out.page_js
    );
    assert!(
        !init_scope.contains("var "),
        "no `var` keyword should remain inside __eldur_init:\n{}",
        out.page_js
    );
    assert!(
        init_scope.contains("if (false) ;")
            && init_scope.contains("if (true) ; else ;")
            && init_scope.contains("while (false) ;")
            && init_scope.contains("do ; while (false);")
            && init_scope.contains("for (; false; ) ;")
            && init_scope.contains("for (forOfHdr of [\"x\", \"y\"]) ;"),
        "expected valid empty statements and for-header handling in __eldur_init:\n{}",
        out.page_js
    );
}

#[test]
fn unifies_mixed_on_property_and_add_event_listener_onto_dynamic_event_path() {
    let resolver = FakeResolver::default()
        .with_id("btn", 1, "btn", TargetKind::Button)
        .with_id("solo", 2, "solo", TargetKind::Button);

    let s = classic(
        "s.js",
        r#"
function f1(ev) {
    if (ev.defaultPrevented) return;
}
function f2(ev) {
    ev.stopImmediatePropagation();
}
const btn = document.getElementById("btn");
btn.onclick = f1;
btn.addEventListener("click", f2);

const solo = document.getElementById("solo");
solo.onclick = f1;

function trigger() {
    btn.dispatchEvent(new Event("click"));
}
"#,
    );

    let out = run_rewrite(&[s], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);

    // `btn` has both `onclick` and `addEventListener("click")` (plus `dispatchEvent`),
    // so both must share the dynamic `Eldur.setOn` / `Eldur.listen` / `Eldur.dispatchEvent` path
    // with a single forwarding `EventBinding` (`__eldur_on_click_btn_0`), while `solo` stays
    // on the static fast path (`__eldur_on_click_solo`).
    assert_eq!(
        out.bindings,
        vec![
            EventBinding {
                target: FakeResolver::target(1, "btn", TargetKind::Button),
                event: "click".to_string(),
                function: "__eldur_on_click_btn_0".to_string(),
            },
            EventBinding {
                target: FakeResolver::target(2, "solo", TargetKind::Button),
                event: "click".to_string(),
                function: "__eldur_on_click_solo".to_string(),
            },
        ]
    );
    assert!(
        out.page_js.contains("Eldur.setOn(btn, \"click\", f1);")
            && out.page_js.contains("Eldur.listen(btn, \"click\", f2);")
            && out.page_js.contains(
                "function __eldur_on_click_btn_0(event) {\n    event = Eldur.toRealm(event);\n    Eldur.dispatchEvent(btn, event);\n}"
            ),
        "expected unified dynamic Eldur.setOn + Eldur.listen + Eldur.dispatchEvent path for btn:\n{}",
        out.page_js
    );
    assert!(
        !out.page_js.contains("function __eldur_on_click_btn(")
            && !out.page_js.contains("__eldur_prop_click_btn"),
        "btn.onclick must not stay on a separate static or prop-slot EventBinding:\n{}",
        out.page_js
    );
}

#[test]
fn preserves_shorthand_property_keys_for_elided_dom_bindings_and_module_renames() {
    let resolver = FakeResolver::default()
        .with_id("save-btn", 1, "save_btn", TargetKind::Button)
        .with_id("hdr", 2, "main_hdr", TargetKind::Text);

    let s1 = classic(
        "s1.js",
        r#"
const btn = document.getElementById("save-btn");
const hdr = document.getElementById("hdr");
const count = 5;
const state = { btn, count, explicit: btn };
const { picked = btn, count: renamedCount = 0, ...restTop } = { count: 7, keep: 9 };
let assigned;
let plainAssign;
({ assigned = btn, plainAssign } = { plainAssign: 11 });

function buildSnapshot(extra) {
    const { localPick = hdr, plainLocal, ...restLocal } = extra;
    let fnAssigned;
    ({ fnAssigned = btn } = extra);
    return { btn, hdr, count, localPick, plainLocal, fnAssigned, explicitHdr: hdr, ...restLocal };
}
"#,
    );

    let m1 = module_script(
        "m1.js",
        r#"
export const shared = 10;
"#,
    );

    let m2 = module_script(
        "m2.js",
        r#"
const btn = document.getElementById("save-btn");
const shared = 20;
const plainMod = 30;
const { modPick = btn, shared: modShared = 0, ...modRest } = { extraMod: 1 };
export const modState = { btn, shared, plainMod, explicitBtn: btn };
export function readMod(src) {
    const { shared: aliased = btn, fallback = btn, ...restMod } = src;
    return { btn, shared, aliased, fallback, restMod, modPick, modShared, modRest };
}
let modTarget = 0;
({ modTarget = btn } = {});
"#,
    );

    let out = run_rewrite_resolved(&[s1, m1, m2], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);

    // 1. Elided DOM binding shorthand in classic top-level and function scope preserves `btn: save_btn` and `hdr: main_hdr`
    assert!(
        out.page_js.contains(
            "state = { btn: Eldur.wrap(save_btn), count, explicit: Eldur.wrap(save_btn) };"
        ),
        "expected classic top-level shorthand `{{ btn }}` to preserve key `btn: save_btn` and leave `count` / `explicit: save_btn` intact:\n{}",
        out.page_js
    );
    assert!(
        !out.page_js.contains("{ save_btn") && !out.page_js.contains(", Eldur.wrap(save_btn),"),
        "elided DOM shorthand must not collapse `{{ btn }}` into `{{ save_btn }}`:\n{}",
        out.page_js
    );
    assert!(
        out.page_js.contains(
            "Object.assign({ btn: Eldur.wrap(save_btn), hdr: Eldur.wrap(main_hdr), count, localPick, plainLocal, fnAssigned, explicitHdr: Eldur.wrap(main_hdr) }, restLocal)"
        ),
        "expected function-scope object literal with spread to preserve shorthand keys for `btn` and `hdr` while keeping ordinary shorthand unchanged:\n{}",
        out.page_js
    );

    // 2. Shorthand binding declarations + rest + defaults with elided DOM bindings
    assert!(
        out.page_js.contains("({ picked = Eldur.wrap(save_btn), count: renamedCount = 0 } = __eldur_obj_0); restTop = Eldur.objectRest(__eldur_obj_0, [\"picked\", \"count\"]);"),
        "expected top-level destructuring with default and object rest to preserve shorthand key `picked = save_btn`:\n{}",
        out.page_js
    );
    assert!(
        out.page_js.contains("{ localPick = Eldur.wrap(main_hdr), plainLocal } = __eldur_obj_1, restLocal = Eldur.objectRest(__eldur_obj_1, [\"localPick\", \"plainLocal\"])"),
        "expected function-local destructuring with default and object rest to preserve `localPick = main_hdr` and `plainLocal`:\n{}",
        out.page_js
    );

    // 3. Shorthand destructuring assignment with default referencing elided DOM binding
    assert!(
        out.page_js
            .contains("({ assigned = Eldur.wrap(save_btn), plainAssign } = { plainAssign: 11 });")
            && out
                .page_js
                .contains("({ fnAssigned = Eldur.wrap(save_btn) } = extra);"),
        "expected shorthand destructuring assignments to preserve key and rewrite default to `save_btn`:\n{}",
        out.page_js
    );

    // 4. Module symbol_renames alongside elided DOM bindings in m2.js
    assert!(
        out.page_js.contains("modState = { btn: Eldur.wrap(save_btn), shared: __eldur_m2_shared, plainMod: __eldur_m2_plainMod, explicitBtn: Eldur.wrap(save_btn) };"),
        "expected module object literal to preserve keys for both elided DOM `btn: save_btn` and renamed module symbols:\n{}",
        out.page_js
    );
    assert!(
        out.page_js.contains("({ modPick: __eldur_m2_modPick = Eldur.wrap(save_btn), shared: __eldur_m2_modShared = 0 } = __eldur_obj_2); __eldur_m2_modRest = Eldur.objectRest(__eldur_obj_2, [\"modPick\", \"shared\"]);") && out.page_js.contains("return { btn: Eldur.wrap(save_btn), shared: __eldur_m2_shared, aliased, fallback, restMod, modPick: __eldur_m2_modPick, modShared: __eldur_m2_modShared, modRest: __eldur_m2_modRest };"),
        "expected module function return object to preserve `btn: save_btn` and `shared: __eldur_m2_shared` while keeping local shorthand unchanged:\n{}",
        out.page_js
    );
    assert!(
        out.page_js
            .contains("({ modTarget: __eldur_m2_modTarget = Eldur.wrap(save_btn) } = {});"),
        "expected module destructuring assignment to preserve `modTarget: __eldur_m2_modTarget = save_btn`:\n{}",
        out.page_js
    );
}

#[test]
fn registers_block_nested_module_var_in_exports_with_hygienic_rename() {
    let resolver = FakeResolver::default();
    let classic_script = classic("c.js", "var count = 1;\n");
    let a = module_script(
        "a.js",
        r#"
{ var count = 10; }
if (false) { var skipped = 1; }
function local() { if (true) { var inner = 1; } return inner; }
export { count, skipped as renamedSkipped };
"#,
    );
    let b = module_script(
        "b.js",
        r#"
import { count, renamedSkipped } from "./a.js";
import * as ns from "./a.js";
console.log(count, renamedSkipped, ns.count);
"#,
    );

    let out = run_rewrite(&[classic_script, a, b], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    let js = &out.page_js;
    assert!(js.contains("var __eldur_m1_count;"), "{js}");
    assert!(js.contains("var __eldur_m1_skipped;"), "{js}");
    assert!(js.contains("__eldur_m1_count = 10;"), "{js}");
    assert!(
        js.contains("renamedSkipped = __eldur_m1_skipped;")
            && js.contains("console.log(__eldur_m1_count, renamedSkipped, ns.count);"),
        "importer must alias the hoisted exports:\n{js}"
    );
    assert!(
        js.contains(
            "get count() { return __eldur_m1_count; }, get renamedSkipped() { return __eldur_m1_skipped; }"
        ),
        "namespace object must read the hoisted exports live:\n{js}"
    );
    assert!(
        js.contains("var inner = 1;"),
        "function-local var untouched:\n{js}"
    );
    assert!(!js.contains("__eldur_m1_inner"), "{js}");
}

#[test]
fn routes_unmapped_dom_members_through_wrapper_and_coerces_range_value_to_string() {
    let resolver = FakeResolver::default()
        .with_id("list", 1, "list_", TargetKind::Box)
        .with_id("vol", 2, "volSlider", TargetKind::Range)
        .with_id("spin", 3, "spinBox", TargetKind::Range)
        .with_id("prog", 4, "loadBar", TargetKind::Progress)
        .with_id("field", 5, "fieldInput", TargetKind::TextField);

    let script = classic(
        "members_and_range.js",
        r#"
function inspectDom() {
    const list = document.getElementById("list");
    const vol = document.getElementById("vol");
    const spin = document.getElementById("spin");
    const prog = document.getElementById("prog");
    const field = document.getElementById("field");

    const len = list.children.length;
    const count = list.childElementCount;
    const first = list.firstElementChild;
    const last = list.lastElementChild;
    const parent = list.parentElement;
    const next = list.nextElementSibling;
    const prev = list.previousElementSibling;
    const curId = list.id;
    const tag = list.tagName;
    const attr = list.getAttribute("data-role");

    list.id = "main-list";
    field.type = "checkbox";
    list.customProp ||= 1;
    list.customProp++;

    const rangeConcat = vol.value + 1;
    const progAdd = prog.value + 1;
    spin.value++;
    --spin.value;
    return [len, count, first, last, parent, next, prev, curId, tag, attr, rangeConcat, progAdd, spin.value];
}
"#,
    );

    let out = run_rewrite_resolved(&[script], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    let js = &out.page_js;
    assert!(
        js.contains("const len = Eldur.wrap(list_).children.length;"),
        "{js}"
    );
    assert!(
        js.contains("const count = Eldur.wrap(list_).childElementCount;"),
        "{js}"
    );
    assert!(
        js.contains("const first = Eldur.wrap(list_).firstElementChild;"),
        "{js}"
    );
    assert!(
        js.contains("const last = Eldur.wrap(list_).lastElementChild;"),
        "{js}"
    );
    assert!(
        js.contains("const parent = Eldur.wrap(list_).parentElement;"),
        "{js}"
    );
    assert!(
        js.contains("const next = Eldur.wrap(list_).nextElementSibling;"),
        "{js}"
    );
    assert!(
        js.contains("const prev = Eldur.wrap(list_).previousElementSibling;"),
        "{js}"
    );
    assert!(js.contains("const curId = Eldur.wrap(list_).id;"), "{js}");
    assert!(
        js.contains("const tag = Eldur.wrap(list_).tagName;"),
        "{js}"
    );
    assert!(
        js.contains("const attr = Eldur.getAttribute(list_, \"data-role\");"),
        "{js}"
    );
    assert!(js.contains("Eldur.wrap(list_).id = \"main-list\";"), "{js}");
    assert!(
        js.contains("Eldur.wrap(fieldInput).type = \"checkbox\";"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.wrap(list_).customProp || (Eldur.wrap(list_).customProp = 1);"),
        "{js}"
    );
    assert!(js.contains("Eldur.wrap(list_).customProp++;"), "{js}");
    assert!(
        js.contains("const rangeConcat = String(volSlider.value) + 1;"),
        "{js}"
    );
    assert!(js.contains("const progAdd = loadBar.value + 1;"), "{js}");
    assert!(js.contains("spinBox.value++;"), "{js}");
    assert!(js.contains("--spinBox.value;"), "{js}");
    assert!(js.contains("String(spinBox.value)]"), "{js}");
}

#[test]
fn rewrites_extended_dom_methods_style_helpers_and_browser_globals() {
    let resolver = FakeResolver::default()
        .with_id("card", 1, "cardBox", TargetKind::Box)
        .with_id("btn", 2, "actBtn", TargetKind::Button);

    let script = classic(
        "extended_dom.js",
        r##"
function testExtended(dynEl) {
    const card = document.getElementById("card");
    const btn = document.getElementById("btn");

    card.toggleAttribute("data-open");
    dynEl.toggleAttribute("data-open", true);

    card.style.setProperty("--gap", "8px");
    const gap = card.style.getPropertyValue("--gap");
    card.style.removeProperty("--gap");
    const cs = getComputedStyle(card);

    const m = btn.matches(".primary");
    const c = btn.closest("#card");
    const has = card.contains(btn);
    const byCls = card.getElementsByClassName("item");
    const byTag = card.getElementsByTagName("button");

    card.insertAdjacentHTML("beforeend", "<span>hi</span>");
    card.insertAdjacentText("afterbegin", "lead");
    card.insertAdjacentElement("beforebegin", btn);
    card.append(btn);
    card.prepend(btn);
    card.before(btn);
    card.after(btn);
    card.replaceWith(btn);
    card.replaceChildren(btn);
    card.replaceChild(btn, dynEl);
    const cloned = card.cloneNode(true);
    card.scrollIntoView();
    card.scrollTo(0, 10);
    card.scrollBy(0, 5);
    btn.click();

    const dynClosest = dynEl.closest(".card");
    const dynMatches = dynEl.matches("div");
    dynEl.insertAdjacentHTML("afterend", "<p>ok</p>");

    scrollTo(10, 20);
    scrollBy(1, 2);
    window.scrollTo(30, 40);
    window.scrollBy(3, 4);
    const bus = new EventTarget();
    const kev = new KeyboardEvent("keydown", { key: "a" });
    const mev = new MouseEvent("click", { clientX: 5 });
    return [gap, cs, m, c, has, byCls, byTag, cloned, dynClosest, dynMatches, bus, kev, mev, pageXOffset, pageYOffset, devicePixelRatio];
}
"##,
    );

    let out = run_rewrite_resolved(&[script], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    let js = &out.page_js;
    assert!(
        js.contains("Eldur.toggleAttribute(cardBox, \"data-open\");"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.toggleAttribute(dynEl, \"data-open\", true);"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.wrap(cardBox).style.setProperty(\"--gap\", \"8px\");"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.wrap(cardBox).style.getPropertyValue(\"--gap\");"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.wrap(cardBox).style.removeProperty(\"--gap\");"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.getComputedStyle(Eldur.wrap(cardBox));"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.wrap(actBtn).matches(\".primary\");"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.wrap(actBtn).closest(\"#card\");"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.wrap(cardBox).contains(Eldur.wrap(actBtn));"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.wrap(cardBox).getElementsByClassName(\"item\");"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.wrap(cardBox).getElementsByTagName(\"button\");"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.wrap(cardBox).insertAdjacentHTML(\"beforeend\", \"<span>hi</span>\");"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.wrap(cardBox).insertAdjacentText(\"afterbegin\", \"lead\");"),
        "{js}"
    );
    assert!(
        js.contains(
            "Eldur.wrap(cardBox).insertAdjacentElement(\"beforebegin\", Eldur.wrap(actBtn));"
        ),
        "{js}"
    );
    assert!(
        js.contains("Eldur.wrap(cardBox).append(Eldur.wrap(actBtn));"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.wrap(cardBox).prepend(Eldur.wrap(actBtn));"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.wrap(cardBox).before(Eldur.wrap(actBtn));"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.wrap(cardBox).after(Eldur.wrap(actBtn));"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.wrap(cardBox).replaceWith(Eldur.wrap(actBtn));"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.wrap(cardBox).replaceChildren(Eldur.wrap(actBtn));"),
        "{js}"
    );
    assert!(
        js.contains("Eldur.wrap(cardBox).replaceChild(Eldur.wrap(actBtn), dynEl);"),
        "{js}"
    );
    assert!(js.contains("Eldur.wrap(cardBox).cloneNode(true);"), "{js}");
    assert!(js.contains("Eldur.wrap(cardBox).scrollIntoView();"), "{js}");
    assert!(js.contains("Eldur.wrap(cardBox).scrollTo(0, 10);"), "{js}");
    assert!(js.contains("Eldur.wrap(cardBox).scrollBy(0, 5);"), "{js}");
    assert!(js.contains("Eldur.wrap(actBtn).click();"), "{js}");
    assert!(js.contains("Eldur.wrap(dynEl).closest(\".card\");"), "{js}");
    assert!(js.contains("Eldur.wrap(dynEl).matches(\"div\");"), "{js}");
    assert!(
        js.contains("Eldur.wrap(dynEl).insertAdjacentHTML(\"afterend\", \"<p>ok</p>\");"),
        "{js}"
    );
    assert!(js.contains("Eldur.scrollTo(10, 20);"), "{js}");
    assert!(js.contains("Eldur.scrollBy(1, 2);"), "{js}");
    assert!(js.contains("Eldur.scrollTo(30, 40);"), "{js}");
    assert!(js.contains("Eldur.scrollBy(3, 4);"), "{js}");
    assert!(js.contains("new Eldur.EventTarget()"), "{js}");
    assert!(js.contains("new Eldur.KeyboardEvent("), "{js}");
    assert!(js.contains("new Eldur.MouseEvent("), "{js}");
    assert!(js.contains("Eldur.window.pageXOffset"), "{js}");
    assert!(js.contains("Eldur.window.pageYOffset"), "{js}");
    assert!(js.contains("Eldur.window.devicePixelRatio"), "{js}");
}

#[test]
fn preserves_user_object_and_class_methods_without_dom_hijacking() {
    let resolver = FakeResolver::default();
    let script = classic(
        "user_objects.js",
        r#"
class CustomModel {
    matches(q) { return "cls-matches:" + q; }
    closest(q) { return "cls-closest:" + q; }
    cloneNode(deep) { return "cls-clone:" + Boolean(deep); }
    toggleAttribute(k, f) { return "cls-toggle:" + k + ":" + Boolean(f); }
    addEventListener(t, fn) { return "cls-listen:" + t + ":" + fn(); }
}

function testUserObjects(dynObj) {
    const model = new CustomModel();
    const plain = {
        textContent: "initial",
        matches(q) { return "obj-matches:" + q; },
        closest(q) { return "obj-closest:" + q; },
        cloneNode(deep) { return "obj-clone:" + Boolean(deep); },
        toggleAttribute(k) { return "obj-toggle:" + k; },
        addEventListener(t, fn) { return "obj-listen:" + t + ":" + fn(); }
    };
    plain.textContent = "updated";
    const r1 = model.matches("a");
    const r2 = model.closest("b");
    const r3 = model.cloneNode(true);
    const r4 = model.toggleAttribute("flag", true);
    const r5 = model.addEventListener("ping", () => "ok");
    const r6 = plain.matches("c");
    const r7 = plain.closest("d");
    const r8 = plain.cloneNode(false);
    const r9 = plain.toggleAttribute("flag");
    const r10 = plain.addEventListener("pong", () => "done");
    const d1 = dynObj.matches("x");
    const d2 = dynObj.toggleAttribute("y", false);
    const d3 = dynObj.addEventListener("z", () => "dyn");
    return [plain.textContent, r1, r2, r3, r4, r5, r6, r7, r8, r9, r10, d1, d2, d3];
}
"#,
    );

    let out = run_rewrite(&[script], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    let js = &out.page_js;
    // Known non-DOM bindings (`model` from `new CustomModel()`, `plain` from `{ ... }`)
    // are not wrapped in `Eldur.wrap(...)` or rewritten to `Eldur.listen` / `Eldur.toggleAttribute`.
    assert!(js.contains("plain.textContent = \"updated\";"), "{js}");
    assert!(js.contains("const r1 = model.matches(\"a\");"), "{js}");
    assert!(js.contains("const r2 = model.closest(\"b\");"), "{js}");
    assert!(js.contains("const r3 = model.cloneNode(true);"), "{js}");
    assert!(
        js.contains("const r4 = model.toggleAttribute(\"flag\", true);"),
        "{js}"
    );
    assert!(
        js.contains("const r5 = model.addEventListener(\"ping\", () => \"ok\");"),
        "{js}"
    );
    assert!(js.contains("const r6 = plain.matches(\"c\");"), "{js}");
    assert!(js.contains("const r7 = plain.closest(\"d\");"), "{js}");
    assert!(js.contains("const r8 = plain.cloneNode(false);"), "{js}");
    assert!(
        js.contains("const r9 = plain.toggleAttribute(\"flag\");"),
        "{js}"
    );
    assert!(
        js.contains("const r10 = plain.addEventListener(\"pong\", () => \"done\");"),
        "{js}"
    );
    // Unknown parameter `dynObj` goes through Eldur helpers (which delegate at runtime for non-DOM objects).
    assert!(
        js.contains("const d1 = Eldur.wrap(dynObj).matches(\"x\");"),
        "{js}"
    );
    assert!(
        js.contains("const d2 = Eldur.toggleAttribute(dynObj, \"y\", false);"),
        "{js}"
    );
    assert!(
        js.contains("const d3 = Eldur.listen(dynObj, \"z\", () => \"dyn\");"),
        "{js}"
    );
}

#[test]
fn compares_a_resolved_element_with_a_dom_read_as_wrappers() {
    let resolver = FakeResolver::default().with_id("host", 1, "hostBox", TargetKind::Box);
    let out = run_rewrite(
        &[classic(
            "a.js",
            "var h = document.getElementById('host'); function f(m) { return m.parentNode === h; }",
        )],
        &resolver,
    );
    assert!(
        out.page_js
            .contains("Eldur.wrap(m.parentNode) === Eldur.wrap(hostBox)"),
        "{}",
        out.page_js
    );
}

fn live_page(source: &str) -> String {
    let resolver = FakeResolver::default()
        .with_id("a", 1, "aBox", TargetKind::Box)
        .with_id("b", 2, "bBox", TargetKind::Box)
        .with_selector(".x", vec![FakeResolver::target(1, "aBox", TargetKind::Box)]);
    run_rewrite(&[classic("live.js", source)], &resolver).page_js
}

#[test]
fn live_lookups_stay_resolved_when_nothing_can_change_their_answer() {
    let js = live_page(
        r#"const a = document.getElementById("a"); a.style.color = "red"; console.log(a.id);"#,
    );
    assert!(!js.contains("getElementById"), "{js}");
    assert!(js.contains("aBox"), "{js}");
}

#[test]
fn live_lookups_go_through_the_runtime_for_each_write_that_can_change_an_id_lookup() {
    for write in [
        r#"a.remove();"#,
        r#"a.id = "b";"#,
        r#"a.setAttribute("id", "b");"#,
        r#"a.innerHTML = "<div id=b></div>";"#,
        r#"a.parentNode.removeChild(a);"#,
        r#"a.parentNode.appendChild(a);"#,
        r#"function w(n) { n.textContent = ""; }"#,
    ] {
        let js = live_page(&format!(
            r#"const a = document.getElementById("a"); {write}"#
        ));
        assert!(
            js.contains(r#"Eldur.document.getElementById("a")"#),
            "{write}: {js}"
        );
    }
}

#[test]
fn live_lookups_keep_an_id_lookup_resolved_when_only_new_idless_elements_arrive() {
    let js = live_page(
        r#"const a = document.getElementById("a");
           a.appendChild(document.createElement("div"));"#,
    );
    assert!(!js.contains("getElementById"), "{js}");
}

#[test]
fn live_lookups_send_selectors_to_the_runtime_when_the_tree_or_their_class_changes() {
    for write in [
        r#"document.body.appendChild(document.createElement("div"));"#,
        r#"document.getElementById("b").classList.add("x");"#,
        r#"document.getElementById("b").className = "y";"#,
    ] {
        let js = live_page(&format!(
            r#"console.log(document.querySelectorAll(".x").length); {write}"#
        ));
        assert!(
            js.contains(r#"Eldur.document.querySelectorAll(".x")"#),
            "{write}: {js}"
        );
    }
    let js = live_page(
        r#"console.log(document.querySelectorAll(".x").length);
           document.getElementById("b").classList.add("other");"#,
    );
    assert!(!js.contains("Eldur.document.querySelectorAll"), "{js}");
}

#[test]
fn live_lookups_hand_scripts_a_wrapper_wherever_a_resolved_element_escapes() {
    let js = live_page(
        r#"const a = document.getElementById("a");
           const o = { a };
           function f(x) { return x; }
           f(a);
           a.onclick = function () { f(this); };"#,
    );
    assert!(js.contains("a: Eldur.wrap(aBox)"), "{js}");
    assert!(js.contains("f(Eldur.wrap(aBox))"), "{js}");
    assert!(
        js.contains("(function () { f(Eldur.wrap(aBox)); })"),
        "{js}"
    );
}

#[test]
fn a_sort_goes_through_the_runtime_as_the_engines_is_not_stable() {
    let script = classic(
        "sort.js",
        "function by(list) { return list.map(f).sort(function (a, b) { return a - b; }).slice(1); }\nvar plain = names.sort();\nvar chosen = maybe?.sort();",
    );
    let js = run_rewrite(&[script], &FakeResolver::default()).page_js;
    assert!(
        js.contains("Eldur.sort(list.map(f), function (a, b) { return a - b; }).slice(1)"),
        "{js}"
    );
    assert!(js.contains("plain = Eldur.sort(names)"), "{js}");
    // Short-circuits on the object, which a plain call would not.
    assert!(js.contains("maybe?.sort()"), "{js}");
}

/// A QML id written into a script means whatever the script's own name of that
/// spelling means there, so an element sharing a name with a page variable or
/// parameter has to be looked up.
#[test]
fn a_page_name_spelled_like_an_id_does_not_stand_for_the_element() {
    let resolver = FakeResolver::default()
        .with_id("order", 1, "order", TargetKind::Text)
        .with_id("total", 2, "total", TargetKind::Text)
        .with_id("plain", 3, "plain", TargetKind::Text);
    let scripts = [classic(
        "page.js",
        "var order = [1, 2];\n\
         var plain = document.getElementById('plain');\n\
         function show(total) {\n\
           document.getElementById('order').title = order.join();\n\
           document.getElementById('total').title = total;\n\
           plain.title = 'x';\n\
         }\n",
    )];
    let out = run_rewrite_resolved(&scripts, &resolver);
    assert!(
        out.page_js.contains("getElementById(\"order\")")
            || out.page_js.contains("getElementById('order')"),
        "{}",
        out.page_js
    );
    assert!(
        out.page_js.contains("getElementById(\"total\")")
            || out.page_js.contains("getElementById('total')"),
        "{}",
        out.page_js
    );
    // Bound to its own element, the name still is the element.
    assert!(
        !out.page_js.contains("getElementById(\"plain\")"),
        "{}",
        out.page_js
    );
    assert!(
        !out.page_js.contains("getElementById('plain')"),
        "{}",
        out.page_js
    );
}

/// A bundler's lazy chunk (`() => import("./chunk.js")`) inside an inlined
/// module and in an inline handler: every `import(` leaves page.js, because
/// QML refuses the whole file at that token, and each call is diagnosed once.
#[test]
fn lowers_dynamic_import_in_modules_and_handlers_and_diagnoses_each_once() {
    let resolver = FakeResolver::default().with_element(1, "btn", TargetKind::Button);
    let lazy = module_script(
        "_astro/page.js",
        r#"
const loaders = { counter: () => import("./counter.js"), named: (n) => import(`./${n}.js`) };
export function load(name) { return loaders[name](); }
"#,
    );
    let main = module_script(
        "_astro/main.js",
        r#"
import { load } from "./page.js";
load("counter").catch(() => {});
"#,
    );
    let click = handler(1, "click", r#"import("./on-click.js")"#);
    let out = run_rewrite(&[lazy, main, click], &resolver);
    assert!(!out.page_js.contains("import("), "{}", out.page_js);
    assert!(
        out.page_js
            .contains(r#"counter: () => Eldur.dynamicImport("./counter.js")"#),
        "{}",
        out.page_js
    );
    assert!(
        out.page_js.contains("Eldur.dynamicImport(`./${n}.js`)"),
        "{}",
        out.page_js
    );
    let messages: Vec<&str> = out
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("dynamic import"))
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(
        messages,
        vec![
            "dynamic import('./counter.js') cannot load a module in QML: the promise rejects as for a missing module",
            "dynamic import() of a computed specifier cannot load a module in QML: the promise rejects as for a missing module",
            "dynamic import('./on-click.js') cannot load a module in QML: the promise rejects as for a missing module",
        ],
        "{:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics
            .iter()
            .all(|d| d.severity == Severity::Unsupported),
        "{:?}",
        out.diagnostics
    );
}

/// A bundler imports a shared chunk statically and lazily. The lazy import of a
/// module this page holds resolves to that module's namespace: no rejection,
/// no "missing module" diagnostic, one namespace for every importer.
#[test]
fn dynamic_import_of_an_inlined_module_resolves_to_its_namespace() {
    let resolver = FakeResolver::default().with_element(1, "btn", TargetKind::Button);
    let chunk = module_script(
        "_astro/chunk.js",
        "export let count = 1;\nexport function bump() { count += 1; return count; }\nexport default \"chunk\";\n",
    );
    let main = module_script(
        "_astro/main.js",
        r#"
import { bump } from "./chunk.js";
bump();
export const lazy = () => import("./chunk.js");
"#,
    );
    // Imported only lazily: it stays at its own place on the page, as
    // `import()` never runs a module ahead of its importer (the order itself
    // is `a_lazily_imported_module_runs_at_its_own_place_on_the_page`).
    let late = module_script("_astro/late.js", "export const late = 1;\n");
    let other = module_script(
        "_astro/other.js",
        r#"
import("./chunk.js").then((m) => m.bump());
import("./late.js");
import("./missing.js");
"#,
    );
    let click = handler(1, "click", r#"import("/_astro/chunk.js")"#);
    let out = run_rewrite(&[chunk, main, other, late, click], &resolver);
    assert!(!out.page_js.contains("import("), "{}", out.page_js);
    assert!(
        !out.page_js.contains(r#"Eldur.dynamicImport("./chunk.js")"#)
            && !out.page_js.contains(r#"Eldur.dynamicImport("./late.js")"#)
            && !out
                .page_js
                .contains(r#"Eldur.dynamicImport("/_astro/chunk.js")"#),
        "{}",
        out.page_js
    );
    assert!(
        out.page_js
            .contains(r#"Eldur.dynamicImport("./missing.js")"#),
        "{}",
        out.page_js
    );
    // Through the module's run function, which records whether it has run;
    // null for one with nothing to run. The runtime makes
    // the page's own promise, which `instanceof Promise` on the page names.
    assert!(
        out.page_js
            .contains("Eldur.importEager(null, __eldur_module_namespace)"),
        "{}",
        out.page_js
    );
    // One namespace object per module, made on the first call, whose getters
    // read the live bindings, keys sorted as a namespace's are.
    let made = out.page_js.matches("get bump()").count();
    assert_eq!(made, 1, "{}", out.page_js);
    let bump = out.page_js.find("get bump()").expect("bump getter");
    let count = out.page_js.find("get count()").expect("count getter");
    let default = out.page_js.find("get default()").expect("default getter");
    assert!(bump < count && count < default, "{}", out.page_js);
    assert_eq!(
        out.page_js.matches("late = 1").count(),
        1,
        "{}",
        out.page_js
    );
    assert!(
        out.page_js
            .contains("Eldur.importEager(__eldur_run_m3, __eldur_module_namespace_2)")
            && out.page_js.contains("get late() { return late; }"),
        "{}",
        out.page_js
    );
    let messages: Vec<&str> = out
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("dynamic import"))
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(
        messages,
        vec![
            "dynamic import('./missing.js') cannot load a module in QML: the promise rejects as for a missing module",
        ],
        "{:?}",
        out.diagnostics
    );
}

/// A module that imports, statically, the module that imports it lazily. The
/// lazy import names a module emitted later on the page, which is fine: its
/// namespace is read when the promise is made, after the page has run.
#[test]
fn dynamic_import_of_a_module_that_imports_this_one_resolves_to_its_namespace() {
    let resolver = FakeResolver::default();
    let a = module_script(
        "a.js",
        "import { b } from \"./b.js\";\nexport const a = b;\n",
    );
    let b = module_script(
        "b.js",
        "export const b = 1;\nexport const back = () => import(\"./a.js\");\n",
    );
    let out = run_rewrite(&[a, b], &resolver);
    assert!(!out.page_js.contains("dynamicImport"), "{}", out.page_js);
    assert!(
        out.page_js
            .contains("Eldur.importEager(__eldur_run_m0, __eldur_module_namespace)"),
        "{}",
        out.page_js
    );
    assert!(out.page_js.contains("get a()"), "{}", out.page_js);
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.message.contains("dynamic import")),
        "{:?}",
        out.diagnostics
    );
}

/// Classic `app.js` holds an `import()` of a page module, then classic
/// `later.js`, then that module. Chromium logs classic, later, chunk: the
/// lazy import leaves the module's top-level code where the page has it.
#[test]
fn a_lazily_imported_module_runs_at_its_own_place_on_the_page() {
    let resolver = FakeResolver::default();
    let app = classic(
        "app.js",
        "var cfg = 7;\nconsole.log('classic');\nfunction go() { return import(\"./chunk.js\"); }\n",
    );
    let later = classic("later.js", "console.log('later');\n");
    let chunk = module_script(
        "chunk.js",
        "console.log('chunk', cfg);\nexport const x = 1;\n",
    );
    let out = run_rewrite(&[app, later, chunk], &resolver);
    let classic_at = out.page_js.find("console.log('classic')").expect("app.js");
    let later_at = out.page_js.find("console.log('later')").expect("later.js");
    // Its code is in its run function, called at its place.
    assert!(
        out.page_js.contains("console.log('chunk'"),
        "{}",
        out.page_js
    );
    let chunk_at = out
        .page_js
        .find("try {\n        __eldur_run_m2();")
        .expect("chunk.js");
    assert!(
        classic_at < later_at && later_at < chunk_at,
        "{}",
        out.page_js
    );
    assert!(
        out.page_js
            .contains("Eldur.importEager(__eldur_run_m2, __eldur_module_namespace)"),
        "{}",
        out.page_js
    );
}

fn imported_module(name: &str, source: &str) -> ScriptInput {
    ScriptInput {
        source: source.to_string(),
        name: name.to_string(),
        kind: ScriptKind::ImportedModule,
        line_offset: 1,
        imports: Vec::new(),
    }
}

/// The modules a page's module script reaches (hal-c2/eldur#22): one it imports
/// statically runs before it, at load, found by the path its specifier makes
/// beside the importer; one only `import()` names runs on that import, in a
/// function of its own, and never at a place on the page.
#[test]
fn an_imported_module_runs_before_its_importer_and_a_lazy_one_on_its_first_import() {
    let resolver = FakeResolver::default();
    let main = module_script(
        "/site/js/main.js",
        "import { label } from \"./lib/../helper.js\";\nconsole.log('main', label(2));\nimport(`./chunk.js`).then((m) => console.log(m.word));\n",
    );
    let helper = imported_module(
        "/site/js/helper.js",
        "console.log('helper');\nexport function label(n) { return 'n=' + n; }\n",
    );
    let decoy = imported_module(
        "/site/js/lib/helper.js",
        "export function label() { return 'no'; }\n",
    );
    let chunk = imported_module(
        "/site/js/chunk.js",
        "console.log('chunk');\nwindow.addEventListener('load', () => console.log('never'));\nexport const word = 'chunk';\n",
    );
    let out = run_rewrite(&[main, helper, decoy, chunk], &resolver);
    let init = out.page_js.find("function __eldur_init").expect("init");
    // Each runs in its own run function: main's runs helper's first, and the
    // page runs main's at its place.
    let helper_fn = out
        .page_js
        .find("function __eldur_run_m1()")
        .expect("helper");
    let helper_at = out.page_js.find("console.log('helper')").expect("helper");
    let main_fn = out.page_js.find("function __eldur_run_m0()").expect("main");
    let helper_call = main_fn
        + out.page_js[main_fn..]
            .find("__eldur_run_m1();")
            .expect("call");
    let main_at = out.page_js.find("console.log('main'").expect("main");
    assert!(
        helper_fn < helper_at && helper_at < main_fn && helper_call < main_at,
        "{}",
        out.page_js
    );
    assert!(
        out.page_js[init..].contains("__eldur_run_m0();"),
        "{}",
        out.page_js
    );
    assert!(!out.page_js.contains("'no'"), "{}", out.page_js);
    let run = out
        .page_js
        .find("function __eldur_run_m3()")
        .expect("chunk's run function");
    let chunk_at = out.page_js.find("console.log('chunk')").expect("chunk");
    assert!(run < chunk_at && chunk_at < init, "{}", out.page_js);
    // Its load listener goes through the runtime, which has fired load by then.
    assert!(!out.page_js[init..].contains("never"), "{}", out.page_js);
    assert!(
        out.page_js
            .contains("Eldur.importModule(__eldur_module_namespace)")
            && out
                .page_js
                .contains("__eldur_run_m3(); return __eldur_module_namespace.value ||"),
        "{}",
        out.page_js
    );
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.message.contains("import") || d.message.contains("module")),
        "{:?}",
        out.diagnostics
    );
}

/// A lazy module's own static imports that are lazy too run, in order, when it
/// does; the module an inline handler's `import()` names is found from the page.
#[test]
fn a_lazy_modules_lazy_dependencies_run_first_and_a_handler_imports_from_the_page() {
    let resolver = FakeResolver::default().with_element(1, "go", TargetKind::Button);
    let main = module_script(
        "/order/main.js",
        "export const later = () => import('./lazy.js');\n",
    );
    let lazy = imported_module(
        "/order/lazy.js",
        "import { only } from './lazydep.js';\nconsole.log('lazy', only);\nexport const word = 'chunk';\n",
    );
    let dep = imported_module(
        "/order/lazydep.js",
        "console.log('lazydep');\nexport const only = 'dep';\n",
    );
    let click = imported_module("/order/click.js", "export const word = 'clicked';\n");
    let go = handler(
        1,
        "click",
        "import('./click.js').then((m) => console.log(m.word))",
    );
    let out = run_rewrite(&[main, lazy, dep, click, go], &resolver);
    let dep_run = out
        .page_js
        .find("function __eldur_run_m2()")
        .expect("lazydep runs");
    let lazy_run = out
        .page_js
        .find("function __eldur_run_m1()")
        .expect("lazy runs");
    let calls_dep = out.page_js[lazy_run..]
        .find("__eldur_run_m2();")
        .expect("lazy runs lazydep")
        + lazy_run;
    let lazy_log = out.page_js.find("console.log('lazy'").expect("lazy");
    assert!(
        dep_run < lazy_run && calls_dep < lazy_log,
        "{}",
        out.page_js
    );
    assert!(
        out.page_js.contains("function __eldur_run_m3()"),
        "{}",
        out.page_js
    );
    assert!(!out.page_js.contains("dynamicImport"), "{}", out.page_js);
}

/// A cycle: `a` imports `b`, which imports `a` back. Chromium runs `b` first,
/// and `b` already sees `a`'s hoisted function; so it does here, through the
/// name `a`'s export ends up with.
#[test]
fn a_module_in_a_cycle_reads_the_bindings_of_the_one_that_imports_it() {
    let resolver = FakeResolver::default();
    let main = module_script(
        "/m/main.js",
        "import { ping } from './a.js';\nconsole.log(ping());\n",
    );
    let a = imported_module(
        "/m/a.js",
        "import { pong } from './b.js';\nexport function ping() { return 'ping' + pong(); }\n",
    );
    let b = imported_module(
        "/m/b.js",
        "import { ping } from './a.js';\nexport { ping as again } from './a.js';\nconsole.log('b', typeof ping);\nexport function pong() { return 'pong'; }\n",
    );
    let out = run_rewrite(&[main, a, b], &resolver);
    assert!(!out.page_js.contains("__eldur_cycle"), "{}", out.page_js);
    assert!(
        out.page_js.contains("console.log('b', typeof ping)"),
        "{}",
        out.page_js
    );
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.message.contains("circular") || d.message.contains("cycle")),
        "{:?}",
        out.diagnostics
    );
}

/// What a cycle cannot give here is said: `export *` from a module further up
/// it re-exports nothing.
#[test]
fn export_star_from_a_module_that_imports_this_one_is_reported() {
    let resolver = FakeResolver::default();
    let a = module_script(
        "/m/a.js",
        "import { b } from './b.js';\nexport const a = 1;\nconsole.log(b);\n",
    );
    let b = imported_module("/m/b.js", "export * from './a.js';\nexport const b = 2;\n");
    let out = run_rewrite(&[a, b], &resolver);
    assert!(
        out.diagnostics.iter().any(|d| d
            .message
            .starts_with("export * from './a.js', a module importing this one")),
        "{:?}",
        out.diagnostics
    );
}

/// In a browser a property set on the window is a global binding: after
/// `window.X = v`, a bare `X` in any script or handler is that property, read
/// or written. A name a classic script declares is its own binding, a
/// parameter is the function's, and a name QML's global object has (`Map`,
/// polyfilled or not) stays what it is.
#[test]
fn a_bare_name_a_script_sets_on_the_window_is_that_window_property() {
    let resolver = FakeResolver::default().with_element(1, "btn", TargetKind::Button);
    let head = classic(
        "head.js",
        r#"
window.Provider = { n: 1 };
globalThis["Other"] = "o";
function later() { return typeof Provider + Late; }
self.Late = "late";
var Local = 1;
window.Local = 2;
window.Map = window.Map || function () {};
"#,
    );
    let body = classic(
        "body.js",
        r#"
Provider.n += 1;
Provider = { n: 10 };
console.log(Other, Local, Missing, { Provider }, new Map());
function shadow(Provider) { return Provider; }
"#,
    );
    let click = handler(1, "click", "Provider.n++");
    let out = run_rewrite(&[head, body, click], &resolver);
    let js = &out.page_js;
    for want in [
        "typeof Eldur.window.Provider + Eldur.window.Late",
        "Eldur.window.Provider.n += 1",
        "Eldur.window.Provider = { n: 10 }",
        "console.log(Eldur.window.Other, Local, Missing, { Provider: Eldur.window.Provider }, new Map())",
        "function shadow(Provider) { return Provider; }",
        "Eldur.window.Provider.n++",
    ] {
        assert!(js.contains(want), "{want} missing:\n{js}");
    }
}

/// The analytics snippet many pages carry sets its queue on the window through
/// the parameters of a function it calls at once, `(window, …, 'ga')`, then
/// calls it bare: a parameter never assigned is its argument. One that is
/// assigned, or a function not called where it is written, says nothing.
#[test]
fn a_name_set_through_an_at_once_functions_parameters_is_the_window_property() {
    let resolver = FakeResolver::default();
    let snippet = classic(
        "ga.js",
        r#"
(function(i, s, o, g, r, a, m) {
  i['GoogleAnalyticsObject'] = r; i[r] = i[r] || function() {
    (i[r].q = i[r].q || []).push(arguments);
  }, i[r].l = 1 * new Date();
})(window, document, 'script', 'https://example.com/analytics.js', 'ga');
(function(w, k) { k = 'Moved'; w[k] = 1; })(window, 'Kept');
var later = function(w, k) { w[k] = 1; };
later(window, 'Called');
ga('create', 'UA-1', 'auto');
console.log(GoogleAnalyticsObject, Kept, Moved, Called);
"#,
    );
    let out = run_rewrite(&[snippet], &resolver);
    let js = &out.page_js;
    for want in [
        "Eldur.window.ga('create', 'UA-1', 'auto')",
        "console.log(Eldur.window.GoogleAnalyticsObject, Kept, Moved, Called)",
    ] {
        assert!(js.contains(want), "{want} missing:\n{js}");
    }
}

/// A spread argument fills an unknown number of parameters, so the ones after
/// it may or may not be the arguments written beside them; and in a sloppy
/// function with simple parameters `arguments[i] = v` writes the parameter
/// itself. Neither parameter is known to be the window: a name written
/// through either may be set on the window or not.
#[test]
fn a_parameter_after_a_spread_or_written_through_arguments_is_not_the_window() {
    let resolver = FakeResolver::default();
    let snippet = classic(
        "probe.js",
        r#"
(function(a, b) { b.Spread = 1; })(...[{}, {}], window);
(function(w) { arguments[0] = {}; w.Mapped = 1; })(window);
(function(w) { var f = () => { arguments[0] = {}; }; f(); w.Arrow = 1; })(window);
(function(w) { 'use strict'; arguments[0] = {}; w.Strict = 1; })(window);
(function(w, x = 1) { arguments[0] = {}; w.Defaulted = 1; })(window);
(function(w) { function inner() { return arguments; } inner(); w.Inner = 1; })(window);
console.log(Spread, Mapped, Arrow, Strict, Defaulted, Inner);
"#,
    );
    let out = run_rewrite(&[snippet], &resolver);
    let js = &out.page_js;
    let want = format!(
        "console.log({spread}, {mapped}, {arrow}, Eldur.window.Strict, \
                Eldur.window.Defaulted, Eldur.window.Inner)",
        spread = maybe_window("Spread"),
        mapped = maybe_window("Mapped"),
        arrow = maybe_window("Arrow"),
    );
    assert!(js.contains(&want), "{want} missing:\n{js}");
}

/// An argument after a spread may fill any parameter from its own place, less
/// one for each spread before it, onwards: the spread may pass nothing or
/// any number of values. A name written through such a parameter, or named
/// by one, may be set on the window; one before the spread is its argument.
#[test]
fn an_argument_after_a_spread_may_fill_a_later_parameter() {
    let resolver = FakeResolver::default();
    let snippet = classic(
        "probe.js",
        r#"
(function (_, w) { w.SpreadAnswer = 42; })(...[0], window);
(function (w, x, y) { w[y] = 1; })(window, ...[], "Shifted");
(function (w, j, k) { w[k] = 1; w.Before = 2; })(window, ...[], "Either", "Or");
(function (a, b) { a.NotWindow = 1; })(...[], {}, window);
console.log(SpreadAnswer, Shifted, Either, Or, Before, NotWindow);
"#,
    );
    let out = run_rewrite(&[snippet], &resolver);
    let js = &out.page_js;
    let want = format!(
        "console.log({spread}, {shifted}, {either}, {or}, Eldur.window.Before, NotWindow)",
        spread = maybe_window("SpreadAnswer"),
        shifted = maybe_window("Shifted"),
        either = maybe_window("Either"),
        or = maybe_window("Or"),
    );
    assert!(js.contains(&want), "{want} missing:\n{js}");
}

/// Code a function runs through a direct `eval`, in its own body or in a
/// function nested in it, can assign its parameters (`eval("w = {}")`,
/// strict or not) or reach them through `arguments`, which the resolver
/// cannot see: a parameter of such a function given the window may no longer
/// be it. `eval?.()` and `(0, eval)()` are indirect: their code sees only
/// globals.
#[test]
fn a_parameter_of_a_function_that_calls_eval_may_not_be_the_window() {
    let resolver = FakeResolver::default();
    let snippet = classic(
        "probe.js",
        r#"
(function (w) { var arguments = eval("arguments"); arguments[0] = {}; w.Aliased = 1; })(window);
(function (w) { eval("arguments[0] = {}"); w.Indexed = 1; })(window);
(function (w) { (eval)("w = {}"); w.Parens = 1; })(window);
(function (w) { function inner() { eval("w = {}"); } inner(); w.Nested = 1; })(window);
((w) => { eval("w = {}"); w.Arrow = 1; })(window);
(function (w) { 'use strict'; eval("w = {}"); w.Strict = 1; })(window);
(function (w) { eval?.("0"); (0, eval)("0"); w.Indirect = 1; })(window);
console.log(Aliased, Indexed, Parens, Nested, Arrow, Strict, Indirect);
"#,
    );
    let out = run_rewrite(&[snippet], &resolver);
    let js = &out.page_js;
    let want = format!(
        "console.log({}, {}, {}, {}, {}, {}, Eldur.window.Indirect)",
        maybe_window("Aliased"),
        maybe_window("Indexed"),
        maybe_window("Parens"),
        maybe_window("Nested"),
        maybe_window("Arrow"),
        maybe_window("Strict"),
    );
    assert!(js.contains(&want), "{want} missing:\n{js}");
}

/// Reading `arguments` (its length, an element as a value) leaves the
/// parameters as passed, so a parameter given the window stays the window.
/// Writing an element, calling through one (which binds `this` to
/// `arguments`) or letting `arguments` itself escape may change them.
#[test]
fn a_parameter_beside_arguments_only_read_is_still_the_window() {
    let resolver = FakeResolver::default();
    let snippet = classic(
        "probe.js",
        r#"
(function(w) { void arguments.length; w.Length = 1; })(window);
(function(w) { var n = arguments[0]; w.Indexed = n; })(window);
(function(w) { var f = () => arguments.length; f(); w.ArrowRead = 1; })(window);
(function(w) { arguments[0].deep = 1; w.Deep = 1; })(window);
(function(w) { keep(arguments); w.Escaped = 1; })(window);
(function(w) { var a = arguments; a[0] = {}; w.Aliased = 1; })(window);
(function(w) { arguments[0]++; w.Bumped = 1; })(window);
(function(w) { [arguments[0]] = [{}]; w.Destructured = 1; })(window);
(function(w) { arguments[1](); w.Called = 1; })(window, function() { this[0] = {}; });
console.log(Length, Indexed, ArrowRead, Deep, Escaped, Aliased, Bumped, Destructured, Called);
"#,
    );
    let out = run_rewrite(&[snippet], &resolver);
    let js = &out.page_js;
    let want = format!(
        "console.log(Eldur.window.Length, Eldur.window.Indexed, \
                Eldur.window.ArrowRead, Eldur.window.Deep, {escaped}, {aliased}, {bumped}, \
                {destructured}, {called})",
        escaped = maybe_window("Escaped"),
        aliased = maybe_window("Aliased"),
        bumped = maybe_window("Bumped"),
        destructured = maybe_window("Destructured"),
        called = maybe_window("Called"),
    );
    assert!(js.contains(&want), "{want} missing:\n{js}");
}

/// A read of a property `arguments` does not own (a name it lacks, an element
/// the call did not pass, an index not known until run time) may run a getter
/// on `Object.prototype` with `this` bound to `arguments`, and the getter can
/// write an element; `length`, `callee` and passed elements are its own data.
#[test]
fn a_parameter_beside_a_read_that_may_run_a_getter_is_not_the_window() {
    let resolver = FakeResolver::default();
    let snippet = classic(
        "probe.js",
        r#"
(function(w) { void arguments.swap; w.Getter = 1; })(window);
(function(w) { void arguments[1]; w.Unpassed = 1; })(window);
(function(w) { var i = 0; void arguments[i]; w.Indexed = 1; })(window);
(function(w) { void arguments["swap"]; w.Keyed = 1; })(window);
(function(w) { void arguments.callee; void arguments["length"]; w.Own = 1; })(window);
console.log(Getter, Unpassed, Indexed, Keyed, Own);
"#,
    );
    let out = run_rewrite(&[snippet], &resolver);
    let js = &out.page_js;
    let want = format!(
        "console.log({getter}, {unpassed}, {indexed}, {keyed}, Eldur.window.Own)",
        getter = maybe_window("Getter"),
        unpassed = maybe_window("Unpassed"),
        indexed = maybe_window("Indexed"),
        keyed = maybe_window("Keyed"),
    );
    assert!(js.contains(&want), "{want} missing:\n{js}");
}

/// A parameter named `arguments` is an ordinary binding, not the mapped
/// object, so writing its elements leaves the other parameters as passed. A
/// `var arguments` adds no binding of its own: it is the mapped object
/// (ECMA-262 FunctionDeclarationInstantiation) until its initializer runs.
/// After a `var arguments = []` at the top of the body nothing names the
/// mapped object again: what follows runs after it, a nested function has
/// its own, and an arrow is not hoisted. A write before it, in its own
/// initializer, in an arrow called before it, or one behind a declarator in
/// a branch that may not run, may still change `w`.
#[test]
fn a_binding_named_arguments_does_not_map_the_parameters() {
    let resolver = FakeResolver::default();
    let snippet = classic(
        "probe.js",
        r#"
(function(w, arguments) { arguments[0] = {}; w.Answer = 42; })(window, []);
(function(w) { var arguments = []; arguments[0] = {}; w.Declared = 1; })(window);
(function(w) { arguments[0] = {}; var arguments = []; w.Before = 1; })(window);
(function(w) { if (c) { var arguments = []; } arguments[0] = {}; w.Branch = 1; })(window);
(function(w) { var arguments = arguments; arguments[0] = {}; w.Itself = 1; })(window);
(function(w) { var f = () => { arguments[0] = {}; }; f(); var arguments = []; w.Earlier = 1; })(window);
(function(w) { arguments[0] = {}; w.Mapped = 1; })(window);
console.log(Answer, Declared, Before, Branch, Itself, Earlier, Mapped);
"#,
    );
    let out = run_rewrite(&[snippet], &resolver);
    let js = &out.page_js;
    let want = format!(
        "console.log(Eldur.window.Answer, Eldur.window.Declared, {before}, {branch}, \
                {itself}, {earlier}, {mapped})",
        before = maybe_window("Before"),
        branch = maybe_window("Branch"),
        itself = maybe_window("Itself"),
        earlier = maybe_window("Earlier"),
        mapped = maybe_window("Mapped"),
    );
    assert!(js.contains(&want), "{want} missing:\n{js}");
}

/// `arguments` is the function's mapped object only where no other binding
/// of that name is in scope: a parameter, a top-level `let` or function
/// declaration named `arguments` leaves the function none (ECMA-262
/// FunctionDeclarationInstantiation), and one declared in a block or an
/// arrow's parameters hides it there. A `var arguments` is the mapped object
/// itself, and a function's own name or a binding outside it is hidden by it.
#[test]
fn a_parameter_beside_another_binding_named_arguments_is_still_the_window() {
    let resolver = FakeResolver::default();
    let snippet = classic(
        "probe.js",
        r#"
var arguments = [];
(function(w, arguments) { arguments[0] = {}; w.Answer = 42; })(window, []);
(function(w) { let arguments = []; arguments[0] = {}; w.Lexical = 1; })(window);
(function(w) { function arguments() {} arguments[0] = {}; w.Declared = 1; })(window);
(function(w) { { let arguments = []; arguments[0] = {}; } w.Block = 1; })(window);
(function(w) { var f = (arguments) => { arguments[0] = {}; }; f([]); w.ArrowParam = 1; })(window);
(function(w) { var arguments; arguments[0] = {}; w.VarMapped = 1; })(window);
(function arguments(w) { arguments[0] = {}; w.Named = 1; })(window);
(function(w) { arguments[0] = {}; w.Outer = 1; })(window);
(function(w) { { let arguments = []; } arguments[0] = {}; w.BesideBlock = 1; })(window);
console.log(Answer, Lexical, Declared, Block, ArrowParam, VarMapped, Named, Outer, BesideBlock);
"#,
    );
    let out = run_rewrite(&[snippet], &resolver);
    let js = &out.page_js;
    let want = format!(
        "console.log(Eldur.window.Answer, Eldur.window.Lexical, \
                Eldur.window.Declared, Eldur.window.Block, Eldur.window.ArrowParam, \
                {varmapped}, {named}, {outer}, {besideblock})",
        varmapped = maybe_window("VarMapped"),
        named = maybe_window("Named"),
        outer = maybe_window("Outer"),
        besideblock = maybe_window("BesideBlock"),
    );
    assert!(js.contains(&want), "{want} missing:\n{js}");
}

/// A member of `arguments` that is not its own data property is read from
/// its prototype, where a getter gets `arguments` as `this` and can replace
/// a mapped parameter. Its `length`, `callee` and the elements passed are
/// its own; any other name, an element past those passed, a key not known
/// until run time, or one deleted first may be a getter's.
#[test]
fn a_parameter_beside_an_inherited_arguments_member_is_not_the_window() {
    let resolver = FakeResolver::default();
    let snippet = classic(
        "probe.js",
        r#"
Object.defineProperty(Object.prototype, "swap", {
  configurable: true,
  get: function() { this[0] = {}; }
});
(function(w) { void arguments.swap; w.Phantom = 42; })(window);
(function(w) { void arguments["swap"]; w.Keyed = 1; })(window);
(function(w, k) { void arguments[k]; w.Computed = 1; })(window, "swap");
(function(w) { void arguments[1]; w.Beyond = 1; })(window);
(function(w) { delete arguments.length; void arguments.length; w.Deleted = 1; })(window);
(function(w) { void arguments?.swap; w.Optional = 1; })(window);
(function(w) { void arguments.callee; w.Callee = 1; })(window);
(function(w) { void arguments["length"]; w.KeyedLength = 1; })(window);
(function(w, x) { void arguments[1]; w.Second = 1; })(window, 2);
(function(w) { void arguments["0"]; w.KeyedElement = 1; })(window);
delete Object.prototype.swap;
console.log(Phantom, Keyed, Computed, Beyond, Deleted, Optional, Callee, KeyedLength, Second, KeyedElement);
"#,
    );
    let out = run_rewrite(&[snippet], &resolver);
    let js = &out.page_js;
    let want = format!(
        "console.log({phantom}, {keyed}, {computed}, {beyond}, {deleted}, {optional}, \
                Eldur.window.Callee, Eldur.window.KeyedLength, Eldur.window.Second, \
                Eldur.window.KeyedElement)",
        phantom = maybe_window("Phantom"),
        keyed = maybe_window("Keyed"),
        computed = maybe_window("Computed"),
        beyond = maybe_window("Beyond"),
        deleted = maybe_window("Deleted"),
        optional = maybe_window("Optional"),
    );
    assert!(js.contains(&want), "{want} missing:\n{js}");
}

/// An optional member of `arguments` called or used as a tag through
/// parentheses, `(arguments?.[1])()`, still binds `this` to `arguments`, so
/// the callee may change a parameter; read as a value, it changes none.
#[test]
fn a_parameter_beside_an_optional_arguments_call_is_not_the_window() {
    let resolver = FakeResolver::default();
    let snippet = classic(
        "probe.js",
        r#"
(function(w) { (arguments?.[1])(); w.Phantom = 42; })(window, function() { this[0] = {}; });
(function(w) { (arguments?.cb)(); w.Named = 1; })(window);
(function(w) { ((arguments?.[1]))`t`; w.Tagged = 1; })(window, function() { this[0] = {}; });
(function(w) { void arguments?.length; w.OptLength = 1; })(window);
(function(w) { var n = arguments?.[0]; w.OptElement = n; })(window);
(function(w) { (arguments?.[0].f)(); w.Deeper = 1; })(window);
console.log(Phantom, Named, Tagged, OptLength, OptElement, Deeper);
"#,
    );
    let out = run_rewrite(&[snippet], &resolver);
    let js = &out.page_js;
    let want = format!(
        "console.log({phantom}, {named}, {tagged}, Eldur.window.OptLength, \
                Eldur.window.OptElement, Eldur.window.Deeper)",
        phantom = maybe_window("Phantom"),
        named = maybe_window("Named"),
        tagged = maybe_window("Tagged"),
    );
    assert!(js.contains(&want), "{want} missing:\n{js}");
}

/// Whether the window answers to `name`: its own property, or an element by
/// that id, which named access finds and `in` does not.
fn maybe_window_has(name: &str) -> String {
    format!("\"{name}\" in Eldur.window || Eldur.window.{name} !== undefined")
}

/// What a bare read of `name` becomes when a script may have set it on the
/// window: what the window answers to it, the bare name otherwise.
fn maybe_window(name: &str) -> String {
    let has = maybe_window_has(name);
    format!("({has} ? Eldur.window.{name} : {name})")
}

/// What a bare call of `name` is made on when a script may have set it on
/// the window: the window, as for a name a script surely set there.
fn maybe_window_callee(name: &str) -> String {
    let has = maybe_window_has(name);
    format!("({has} ? Eldur.window : {{ {name}: {name} }}).{name}")
}

/// A name written through a parameter that may no longer be the window, as
/// its function reads an element of `arguments` the call did not pass, may
/// be a window property or not. A bare read of it is the window's property
/// when the window has one, as in a browser, and the bare name otherwise,
/// which throws ReferenceError as a name nothing declares does. `typeof` and
/// `delete` name the window property, `undefined` or absent when not set; a
/// call is made on the window and a write sets the window property, as for a
/// name a script surely set there. A name a classic script declares, or
/// QML's global object has, stays its own binding. A guard that starts a
/// statement is not taken for the call of a line without a semicolon.
#[test]
fn a_bare_name_a_script_may_set_on_the_window_is_read_from_it_when_set() {
    let resolver = FakeResolver::default();
    let snippet = classic(
        "probe.js",
        r#"
(function(w, k) {
  void arguments[2];
  w.Answer = 42; w.Fn = function() { return this; }; w[k] = 1;
  w.Local = 2; w.Map = 3; w.Proved = 4;
})(window, "Keyed");
window.Proved = 5;
var Local = 1;
var observed = Answer;
console.log(typeof Answer, Fn(), (Fn)(), Fn?.(), Keyed, Local, new Map(), Proved, { Answer });
Fn`t`;
Answer = 1;
Answer++;
delete Answer;
function later() {
  var gap = function() {}
  Fn().x = Answer
  if (gap) Answer.y = 1
}
"#,
    );
    let out = run_rewrite(&[snippet], &resolver);
    let js = &out.page_js;
    let answer = maybe_window("Answer");
    let fn_ = maybe_window_callee("Fn");
    let keyed = maybe_window("Keyed");
    for want in [
        format!("observed = {answer};"),
        format!(
            "console.log(typeof Eldur.window.Answer, {fn_}(), ({fn_})(), {fn_}?.(), {keyed}, \
             Local, new Map(), Eldur.window.Proved, {{ Answer: {answer} }})"
        ),
        format!("{fn_}`t`;"),
        "Eldur.window.Answer = 1;".to_string(),
        format!("0, {}++;", maybe_window_place("Answer")),
        "delete Eldur.window.Answer;".to_string(),
        format!(
            "var gap = function() {{}}\n  0, {fn_}().x = {answer}\n  if (gap) 0, {answer}.y = 1\n"
        ),
    ] {
        assert!(js.contains(&want), "{want} missing:\n{js}");
    }
}

/// A bare call of a name a script may have set on the window is made on the
/// window even when the function it finds is strict. A browser calls it with
/// `this` undefined (ECMA-262 EvaluateCall: a global binding has no base
/// object), which a sloppy function replaces with the window and a strict
/// one keeps. Qt replaces it with QML's global object rather than the
/// window, and a strict function cannot be told from a sloppy one at run
/// time (they have the same own properties, and strictness can come from an
/// enclosing scope), so the window is passed to both: a sloppy callee sees
/// `this === window` as in a browser, a strict one sees the window where a
/// browser gives `undefined`. This records that deviation.
#[test]
fn a_bare_call_of_a_strict_function_the_window_may_have_is_made_on_the_window() {
    let resolver = FakeResolver::default();
    let snippet = classic(
        "probe.js",
        r#"
(function(w) {
  void arguments[1];
  w.Strict = function() { "use strict"; return this; };
})(window);
var seen = Strict();
"#,
    );
    let out = run_rewrite(&[snippet], &resolver);
    let js = &out.page_js;
    let want = format!("seen = {}();", maybe_window_callee("Strict"));
    assert!(js.contains(&want), "{want} missing:\n{js}");
}

/// What a write of `name` that reads it first, or must find it, names when a
/// script may have set it on the window: the window's property when the
/// window answers to it, else accessors that use the bare name, which
/// throws ReferenceError.
fn maybe_window_place(name: &str) -> String {
    let has = maybe_window_has(name);
    format!(
        "({has} ? Eldur.window : \
         {{ get {name}() {{ return {name}; }}, set {name}({name}_) {{ {name}; }} }}).{name}"
    )
}

/// An update or a compound assignment of a name a script may have set on the
/// window reads it before it writes: when the window has no such property, it
/// throws ReferenceError, as the bare name does in a browser, before its
/// right-hand side runs and without setting the property. A logical
/// assignment reads it first too. A simple assignment in sloppy code, which
/// reads nothing, sets the window property, as one to a name nothing
/// declares does.
#[test]
fn an_update_of_a_name_a_script_may_set_on_the_window_reads_it_first() {
    let resolver = FakeResolver::default();
    let snippet = classic(
        "probe.js",
        r#"
(function(w) { void arguments[1]; w.Never = 1; })(window);
Never++;
--Never;
Never += f();
Never ||= 2;
Never = 3;
[Never] = [4];
"#,
    );
    let out = run_rewrite(&[snippet], &resolver);
    let js = &out.page_js;
    let place = maybe_window_place("Never");
    for want in [
        format!("0, {place}++;"),
        format!("--{place};"),
        format!("0, {place} += f();"),
        format!(
            "0, ({} || (Eldur.window.Never = 2));",
            maybe_window("Never")
        ),
        "Eldur.window.Never = 3;".to_string(),
        "[Eldur.window.Never] = [4];".to_string(),
    ] {
        assert!(js.contains(&want), "{want} missing:\n{js}");
    }
}

/// A sloppy logical assignment chooses its window place once whatever its
/// right-hand side holds: a name that spells `await` or `yield`, a property
/// of that name, a nested function's `await`, and its own function's `await`
/// all write the window the read found the name on, with no second choice.
#[test]
fn a_logical_assignment_chooses_its_window_place_once_whatever_its_right_side_holds() {
    let resolver = FakeResolver::default();
    let snippet = classic(
        "probe.js",
        r#"
(function(w) { void arguments[1]; w.Never = 1; })(window);
Never ||= yieldValue + awaitCount + o.yield + o.await;
Never ||= async () => await p;
async function later() { Never ||= await p; }
"#,
    );
    let out = run_rewrite(&[snippet], &resolver);
    let js = &out.page_js;
    let read = maybe_window("Never");
    for want in [
        format!("({read} || (Eldur.window.Never = yieldValue + awaitCount + o.yield + o.await))"),
        format!(
            "({read} || (Eldur.window.Never = () => Eldur.asyncRun(this, function*() {{ return (yield (p)); }})))"
        ),
        format!("({read} || (Eldur.window.Never = (yield (p))))"),
    ] {
        assert!(js.contains(&want), "{want} missing:\n{js}");
    }
    assert!(
        !js.contains("__eldurPlace"),
        "a logical assignment chose its window place twice:\n{js}"
    );
}

/// Where a strict write of `name` goes when a script may have set it on the
/// window: the window's own property, and only that; an element by that id
/// does not make the name resolvable, and Chromium throws ReferenceError.
fn strict_maybe_window_place(name: &str) -> String {
    format!(
        "(\"{name}\" in Eldur.window ? Eldur.window : \
         {{ get {name}() {{ return {name}; }}, set {name}({name}_) {{ {name}; }} }}).{name}"
    )
}

/// A simple assignment of a name a script may have set on the window, in
/// strict code (a `"use strict"` function, a module), throws ReferenceError
/// when the window has no such property, after its value is evaluated
/// (ECMA-262 PutValue), where a sloppy one sets it; so does a strict write
/// through a pattern or a `for` head. When the window has it, it is set.
#[test]
fn a_strict_write_of_a_name_a_script_may_set_on_the_window_finds_it_first() {
    let resolver = FakeResolver::default();
    let snippet = classic(
        "probe.js",
        r#"
(function(w) { void arguments[1]; w.Never = 1; })(window);
function strict() {
  "use strict";
  Never = 5;
  [Never] = [6];
  ({ Never } = { Never: 7 });
  for (Never of [8]) {}
}
function sloppy() {
  Never = 10;
}
"#,
    );
    let module = module_script("probe.mjs", "Never = 9;\n");
    let out = run_rewrite(&[snippet, module], &resolver);
    let js = &out.page_js;
    let place = strict_maybe_window_place("Never");
    for want in [
        format!("0, {place} = 5;"),
        format!("[{place}] = [6];"),
        format!("({{ Never: {place} }} = {{ Never: 7 }});"),
        format!("for ({place} of [8]) {{}}"),
        format!("{place} = 9;"),
        "Eldur.window.Never = 10;".to_string(),
    ] {
        assert!(js.contains(&want), "{want} missing:\n{js}");
    }
}

/// A statement the lowering rewrites into text that starts with a
/// parenthesis, a bracket or a template follows `0, `: after a line without
/// a semicolon it would otherwise continue that line's expression, as a call,
/// a member or a tag. One already written that way is left as it was, and so
/// is the same text inside a larger expression. A guard the statement's first
/// name becomes takes the `0, ` once, before the whole statement, and not as
/// an argument of the call the statement is lowered to.
#[test]
fn a_lowered_statement_that_starts_with_a_parenthesis_does_not_continue_the_line_before() {
    let resolver = FakeResolver::default().with_id("role", 2, "roleCombo", TargetKind::ComboBox);
    let snippet = classic(
        "probe.js",
        r#"
(function(w) { void arguments[1]; w.Answer = 1; })(window);
var r = document.getElementById("role");
function prepare() {}
function run() {
  prepare()
  r.value += "a"
  prepare()
  r.value ||= "b"
  prepare()
  Answer.textContent = "t"
  prepare()
  var kept = (r.value += "c")
  ;(r.value += "d")
}
"#,
    );
    let out = run_rewrite_resolved(&[snippet], &resolver);
    let js = &out.page_js;
    let answer = maybe_window("Answer");
    for want in [
        "prepare()\n  0, ((__v) => (roleCombo.currentIndex = roleCombo.indexOfValue(__v), __v))(roleCombo.currentValue + (\"a\"))\n".to_string(),
        "prepare()\n  roleCombo.currentValue || ((__v) =>".to_string(),
        format!("prepare()\n  0, ((__v) => (Eldur.setText({answer}, __v), __v))(\"t\")\n"),
        "var kept = (((__v) => (roleCombo.currentIndex = roleCombo.indexOfValue(__v), __v))(roleCombo.currentValue + (\"c\")))\n".to_string(),
        "  ;(((__v) =>".to_string(),
    ] {
        assert!(js.contains(&want), "{want} missing:\n{js}");
    }
}

/// A polyfill sets a browser name the QML global object lacks, then calls it
/// bare: the bare name is that window property, or it throws ReferenceError.
/// A name QML's global object has (`JSON`) keeps its own binding.
#[test]
fn a_polyfilled_browser_global_called_bare_is_the_window_property() {
    let resolver = FakeResolver::default();
    let head = classic(
        "polyfill.js",
        r#"
window.requestIdleCallback = window.requestIdleCallback || function (cb) { return setTimeout(cb, 1); };
window.Intl = window.Intl || {};
window.JSON = window.JSON || {};
"#,
    );
    let body = classic(
        "app.js",
        "requestIdleCallback(function () {});\nconsole.log(typeof Intl, JSON.stringify([1]));\n",
    );
    let out = run_rewrite(&[head, body], &resolver);
    let js = &out.page_js;
    for want in [
        "Eldur.window.requestIdleCallback(function () {})",
        "console.log(typeof Eldur.window.Intl, JSON.stringify([1]))",
    ] {
        assert!(js.contains(want), "{want} missing:\n{js}");
    }
}

/// HTML's named access comes after the window's own properties: a name a
/// script sets on the window is that property, not the element with that id.
#[test]
fn a_name_set_on_the_window_is_not_the_element_with_that_id() {
    let mut scripts = [
        classic("a.js", "window.panel = { open: true };\n"),
        classic("b.js", "console.log(panel.open, card.id);\n"),
    ];
    let ids = ["panel", "card"].map(str::to_owned).into_iter().collect();
    let analysis = analyze(&scripts);
    assert!(resolve_named_elements(&mut scripts, &ids, &analysis));
    assert_eq!(
        scripts[1].source,
        "console.log(panel.open, document.getElementById(\"card\").id);\n"
    );
}

/// A name a script may have set on the window, through a parameter its
/// function may have replaced, is that window property when the script did
/// set it and the element with that id when it did not: a use of it reads
/// the window first. A call is made on the window, as a bare call of a window
/// property is; a guard that starts a statement is not taken for a call on
/// the line before. Where `window` is a local binding, `globalThis` names
/// the window, and where all three of its names are, the runtime's; where
/// `document` is one, the element is the runtime's document's. A `delete`
/// of it deletes the window's property, leaving the element.
#[test]
fn a_name_the_window_may_have_is_the_element_with_that_id_only_when_unset() {
    let mut scripts = [
        classic(
            "a.js",
            "(function(w) { void arguments[1]; w.AliasProbe = 1; })(window);\n",
        ),
        classic(
            "b.js",
            "prepare()\nAliasProbe.hidden = true\n\
             console.log(AliasProbe, typeof AliasProbe, { AliasProbe });\n\
             AliasProbe();\nfunction f(window) { return AliasProbe; }\n\
             function g(window, globalThis, self) { return AliasProbe; }\n\
             function h(document) { return AliasProbe; }\n\
             delete AliasProbe;\ndelete(AliasProbe);\n\
             function k(window) { return delete (AliasProbe); }\n",
        ),
    ];
    let ids = ["AliasProbe"].map(str::to_owned).into_iter().collect();
    let analysis = analyze(&scripts);
    assert!(resolve_named_elements(&mut scripts, &ids, &analysis));
    let el = "document.getElementById(\"AliasProbe\")";
    let read = format!("(\"AliasProbe\" in window ? window.AliasProbe : {el})");
    assert_eq!(
        scripts[1].source,
        format!(
            "prepare()\n0, {read}.hidden = true\n\
             console.log({read}, typeof (\"AliasProbe\" in window ? window.AliasProbe : \
             ({el} || undefined)), {{ AliasProbe: {read} }});\n\
             0, (\"AliasProbe\" in window ? window : {{ AliasProbe: {el} }}).AliasProbe();\n\
             function f(window) {{ return (\"AliasProbe\" in globalThis ? \
             globalThis.AliasProbe : {el}); }}\n\
             function g(window, globalThis, self) {{ return (\"AliasProbe\" in Eldur.window ? \
             Eldur.window.AliasProbe : {el}); }}\n\
             function h(document) {{ return (\"AliasProbe\" in window ? window.AliasProbe : \
             Eldur.document.getElementById(\"AliasProbe\")); }}\n\
             delete window.AliasProbe;\ndelete(window.AliasProbe);\n\
             function k(window) {{ return delete (globalThis.AliasProbe); }}\n"
        )
    );
}

/// An argument repeated after a spread may fill a parameter twice; it is one
/// candidate for it, so calls nested through such parameters stay as cheap
/// as one, however deep, and what may be the window still is.
#[test]
fn a_repeated_argument_after_a_spread_is_one_candidate() {
    let depth = 40;
    let mut setter = "var s = [];\n".to_owned();
    setter.push_str(&"(function(p, q) {\n".repeat(depth));
    setter.push_str("q.Deep = 1;\n");
    setter.push_str(&"})(...s, q, q);\n".repeat(depth - 1));
    setter.push_str("})(...s, window, window);\n");
    let mut scripts = [classic("a.js", &setter), classic("b.js", "log(Deep);\n")];
    let ids = ["Deep"].map(str::to_owned).into_iter().collect();
    let analysis = analyze(&scripts);
    assert!(resolve_named_elements(&mut scripts, &ids, &analysis));
    assert_eq!(
        scripts[1].source,
        "log((\"Deep\" in window ? window.Deep : document.getElementById(\"Deep\")));\n"
    );
}

/// When a script computes ids, any undeclared name could be an element's, but
/// not one the browser's window has: bundles use streams and channels that
/// the hand-kept list of globals never named.
#[test]
fn a_browser_global_is_not_an_element_when_a_script_computes_ids() {
    let mut scripts = [classic(
        "a.js",
        "var n = 1;\ndocument.body.firstChild.id = \"x\" + n;\n\
         new ReadableStream({});\nnew MessageChannel();\nconsole.log(card);\n",
    )];
    let analysis = analyze(&scripts);
    assert!(analysis.writes_computed_id);
    assert!(resolve_named_elements(
        &mut scripts,
        &Default::default(),
        &analysis
    ));
    assert_eq!(
        scripts[0].source,
        "var n = 1;\ndocument.body.firstChild.id = \"x\" + n;\n\
         new ReadableStream({});\nnew MessageChannel();\n\
         console.log(document.getElementById(\"card\"));\n"
    );
}

/// A lazily imported module's `let`, `const` and `class` bindings hold a
/// sentinel until their declarations run: a read of one checks it and throws
/// a `ReferenceError`, a write to a `const` throws a `TypeError`, and a
/// destructuring target is a setter that checks as an assignment does. Code at the
/// module's top level after a declaration reads it unchecked, as it always
/// finds it initialized.
#[test]
fn a_lazy_modules_lexical_bindings_are_checked_until_initialized() {
    let resolver = FakeResolver::default();
    let main = module_script("main.js", "import(\"./lazy.js\");\n");
    let lazy = imported_module(
        "lazy.js",
        "export const K = 1;\nexport let n = 2;\nexport class Box {}\n\
         export function read() { return K + n; }\n\
         export function write() { K = 3; n = 4; }\n\
         export function destructure(v) { [n] = [v]; ({ K } = { K: v }); }\n\
         export const after = K;\n",
    );
    let out = run_rewrite(&[main, lazy], &resolver);
    let js = &out.page_js;
    for decl in [
        "var K = __eldur_tdz;",
        "var n = __eldur_tdz;",
        "var Box = __eldur_tdz;",
        "var after = __eldur_tdz;",
        "function __eldur_tdz() {}",
    ] {
        assert!(js.contains(decl), "{decl}\n{js}");
    }
    for checked in [
        r#"return (K === __eldur_tdz ? __eldur_tdz_error("K") : K) + (n === __eldur_tdz ? __eldur_tdz_error("n") : n);"#,
        r#"(3, __eldur_const_write(K === __eldur_tdz, "K"));"#,
        r#"n = __eldur_tdz_set(4, n, "n");"#,
        "after = K;",
        r#"[({ set v(__eldur_value) { n = __eldur_tdz_set(__eldur_value, n, "n"); } }).v] = [v];"#,
        r#"({ K: ({ set v(__eldur_value) { (__eldur_value, __eldur_const_write(K === __eldur_tdz, "K")); } }).v } = { K: v });"#,
    ] {
        assert!(js.contains(checked), "{checked}\n{js}");
    }
}

/// A module run as the page loads keeps its `let` and `const` bindings as
/// they are: no sentinel, no check.
#[test]
fn an_eager_modules_lexical_bindings_are_not_checked() {
    let resolver = FakeResolver::default();
    let main = module_script(
        "main.js",
        "import { n } from \"./dep.js\";\nexport const K = n + 1;\nexport function read() { return K + n; }\n",
    );
    let dep = module_script("dep.js", "export let n = 1;\nexport class Box {}\n");
    let out = run_rewrite(&[main, dep], &resolver);
    assert!(!out.page_js.contains("__eldur_tdz"), "{}", out.page_js);
    assert!(out.page_js.contains("return K + n;"), "{}", out.page_js);
}

/// In a lazily imported module a write that must throw first does what a
/// browser does before it throws: a compound assignment to a `const` runs
/// its operation, an update coerces as `++` does (a BigInt too). Every
/// import is read-only, a live one to a `var` included. A destructuring
/// setter's parameter never hides the binding it writes, a name outside
/// ASCII gets its sentinel too, and an import's copy exists before the
/// module's first statement runs.
#[test]
fn a_lazy_modules_writes_and_imports_behave_as_a_browsers() {
    let resolver = FakeResolver::default();
    let main = module_script("main.js", "import(\"./lazy.js\");\n");
    let dep = imported_module(
        "dep.js",
        "export var v = 1;\nexport const x = 1;\nexport function bump() { v++; }\n",
    );
    let lazy = imported_module(
        "lazy.js",
        "console.log(y, café);\n\
         import { v, x as y, bump } from \"./dep.js\";\n\
         export const B = 1;\n\
         export let __eldur_value = 0;\n\
         export let café = 1;\n\
         export function compound() { B -= 1; }\n\
         export function update() { B++; }\n\
         export function destructure() { [__eldur_value] = [7]; }\n\
         export function writeImport() { v = 2; bump(); }\n",
    );
    let out = run_rewrite(&[main, lazy, dep], &resolver);
    let js = &out.page_js;
    for expected in [
        r#"(B === __eldur_tdz ? __eldur_tdz_error("B") : B) - (1), __eldur_const_write(false, "B"));"#,
        r#"(((__eldur_value) => __eldur_value++)((B === __eldur_tdz ? __eldur_tdz_error("B") : B)), __eldur_const_write(false, "B"));"#,
        r#"({ set v(__eldur_value_2) { __eldur_value = __eldur_tdz_set(__eldur_value_2, __eldur_value, "__eldur_value"); } }).v] = [7];"#,
        r#"(2, __eldur_const_write(false, "v"));"#,
        "café = __eldur_tdz",
    ] {
        assert!(js.contains(expected), "{expected}\n{js}");
    }
    let copy = js
        .find("y = (x === __eldur_tdz")
        .or_else(|| js.find("y = x;"))
        .unwrap_or_else(|| panic!("the copy of x\n{js}"));
    let first = js
        .find("console.log(y, ")
        .unwrap_or_else(|| panic!("console.log\n{js}"));
    assert!(copy < first, "{js}");
}

/// A lazy module's `const` bound to an element is looked up when the module
/// runs, as in a browser: it is a variable, checked until its declaration
/// runs, not the element wired in while converting.
#[test]
fn a_lazy_modules_element_const_is_looked_up_when_it_runs() {
    let resolver = FakeResolver::default().with_id("save", 1, "save", TargetKind::Button);
    let main = module_script("main.js", "import(\"./lazy.js\");\n");
    let lazy = imported_module(
        "lazy.js",
        "function early() { return btn.disabled; }\n\
         early();\n\
         const btn = document.getElementById(\"save\");\n\
         function late() { const copy = btn; return copy.disabled; }\n",
    );
    let out = run_rewrite(&[main, lazy], &resolver);
    let js = &out.page_js;
    let checked = r#"(__eldur_m1_btn === __eldur_tdz ? __eldur_tdz_error("btn") : __eldur_m1_btn)"#;
    for expected in [
        "var __eldur_m1_btn = __eldur_tdz;".to_string(),
        format!("{checked}.disabled"),
        format!("const copy = {checked};"),
    ] {
        assert!(js.contains(&expected), "{expected}\n{js}");
    }
    // The lookup itself runs inside the module, after the call that reads
    // too early.
    let run = js.find("function __eldur_run_m1()").expect("run function");
    let early = js[run..].find("__eldur_m1_early();").expect("early call") + run;
    let lookup = js[run..]
        .find("__eldur_m1_btn = Eldur.wrap(save);")
        .unwrap_or_else(|| panic!("lookup inside the run function\n{js}"))
        + run;
    assert!(early < lookup, "{js}");
}

/// A module that runs at load records whether it threw. The scripts after it
/// go on; a module importing it throws the same error; a module script whose
/// graph threw reports it; `import()` of it reads the record.
#[test]
fn an_eager_modules_error_stops_its_importers_only() {
    let resolver = FakeResolver::default();
    let first = module_script("first.js", "import(\"./boom.js\");\n");
    let boom = module_script(
        "boom.js",
        "export const x = 1;\nthrow new Error(\"boom\");\n",
    );
    let after = module_script(
        "after.js",
        "import { x } from \"./boom.js\";\nconsole.log(x);\n",
    );
    let out = run_rewrite(&[first, boom, after], &resolver);
    let js = &out.page_js;
    let run = "__eldur_run_m1";
    for expected in [
        format!("Eldur.importEager({run}, "),
        format!("function {run}() {{\n    if ({run}.state === 2) throw {run}.error;\n    if ({run}.state) return;\n    {run}.state = 3;"),
        format!("{run}.state = 2;\n        {run}.error = err;"),
        format!("try {{\n        {run}();\n    }} catch (err) {{\n        Eldur.reportError(err);\n    }}"),
        "try {\n        __eldur_run_m2();\n    } catch (err) {\n        Eldur.reportError(err);\n    }".to_string(),
    ] {
        assert!(js.contains(&expected), "{expected}\n{js}");
    }
    // Its importer runs it first, and never runs again once it has thrown.
    let importer = js.find("function __eldur_run_m2()").expect("after");
    let call = importer + js[importer..].find(&format!("{run}();")).expect("call");
    let logged = js.find("console.log(x)").expect("logged");
    assert!(call < logged, "{js}");
}

#[test]
fn a_throwing_module_fails_every_module_of_its_cycle() {
    let resolver = FakeResolver::default();
    let ca = module_script(
        "ca.js",
        "import { b } from \"./cb.js\";\nconsole.log(b);\nthrow new Error(\"ca\");\n",
    );
    let cb = module_script(
        "cb.js",
        "import \"./ca.js\";\nexport const b = \"b\";\nconsole.log(\"cb\");\n",
    );
    let out = run_rewrite(&[ca, cb], &resolver);
    let js = &out.page_js;
    let ca_run = js.find("function __eldur_run_m0()").expect("ca");
    let marked = ca_run
        + js[ca_run..]
            .find("__eldur_run_m1.state = 2; __eldur_run_m1.error = err;")
            .expect("cb failed with ca");
    let rethrown = ca_run + js[ca_run..].find("throw err;").expect("rethrown");
    assert!(marked < rethrown, "{js}");
    assert!(js.contains("function __eldur_run_m1()"), "{js}");
}

/// The body of the function `name` declares in `js`.
fn function_body<'s>(js: &'s str, name: &str) -> &'s str {
    let start = js
        .find(&format!("function {name}("))
        .unwrap_or_else(|| panic!("no {name}:\n{js}"));
    let end = start + js[start..].find("\n}").expect("closed");
    &js[start..end]
}

/// A module of a cycle that ran to its end is done only once its cycle is: an
/// `import()` of it before then waits, and rejects if the cycle fails. Which
/// module ends the cycle is known only at runtime: the cycle may be entered at
/// either module, as an importer that stopped at an earlier throw leaves it to
/// the other module's script.
#[test]
fn a_cycle_member_is_done_only_with_its_cycle() {
    let resolver = FakeResolver::default();
    let wa = module_script(
        "wa.js",
        "import { b } from \"./wb.js\";\nimport(\"./wb.js\");\nthrow new Error(\"wa\");\n",
    );
    let wb = module_script(
        "wb.js",
        "import \"./wa.js\";\nexport const b = \"b\";\nconsole.log(\"wb\");\n",
    );
    let out = run_rewrite(&[wa, wb], &resolver);
    let js = &out.page_js;
    for (me, other) in [
        ("__eldur_run_m0", "__eldur_run_m1"),
        ("__eldur_run_m1", "__eldur_run_m0"),
    ] {
        let run = function_body(js, me);
        assert!(run.contains(&format!("{me}.state = 3;")), "{js}");
        let done = format!(
            "if ({other}.state === 3) {{ {me}.state = 4; }} else {{ {me}.state = 1; if ({other}.state === 4) {other}.state = 1; }}"
        );
        assert!(run.contains(&done), "{me} waits for {other}:\n{js}");
        assert!(!run.contains(&format!("\n    {me}.state = 1;")), "{js}");
    }
}

/// The namespace an `import()` resolves to is handed out only after the
/// module's run, so a module that failed rejects each time.
#[test]
fn a_namespace_runs_its_module_first() {
    let resolver = FakeResolver::default();
    let first = module_script(
        "first.js",
        "import(\"./late.js\").then(() => {}, () => {});\n",
    );
    let late = module_script("late.js", "export const x = 1;\nconsole.log(x);\n");
    let out = run_rewrite(&[first, late], &resolver);
    let js = &out.page_js;
    let ns = js
        .find("function __eldur_module_namespace")
        .unwrap_or_else(|| panic!("no namespace:\n{js}"));
    let line = js[ns..].lines().next().expect("namespace line");
    assert!(line.contains("() { __eldur_run_m1(); return "), "{line}");
}

#[test]
fn a_module_reaching_a_running_cycle_joins_it() {
    // xa → xb → xa is a cycle; xc imports xb after xb ran, while xa still runs.
    let resolver = FakeResolver::default();
    let xa = module_script(
        "xa.js",
        "import { b } from \"./xb.js\";\nimport { c } from \"./xc.js\";\nconsole.log(b + c);\nthrow new Error(\"xa\");\n",
    );
    let xb = module_script(
        "xb.js",
        "import \"./xa.js\";\nexport const b = \"b\";\nconsole.log(\"xb\");\n",
    );
    let xc = module_script(
        "xc.js",
        "import { b } from \"./xb.js\";\nexport const c = \"c\";\nconsole.log(b);\n",
    );
    let out = run_rewrite(&[xa, xb, xc], &resolver);
    let js = &out.page_js;
    let xa_run = js.find("function __eldur_run_m0()").expect("xa");
    let rethrown = xa_run + js[xa_run..].find("throw err;").expect("rethrown");
    for other in ["__eldur_run_m1", "__eldur_run_m2"] {
        let marked = xa_run
            + js[xa_run..]
                .find(&format!("{other}.state = 2; {other}.error = err;"))
                .unwrap_or_else(|| panic!("{other} failed with xa:\n{js}"));
        assert!(marked < rethrown, "{js}");
    }
}

#[test]
fn a_module_reaching_a_finished_cycle_keeps_its_own_state() {
    // ya ⇄ yb finish before yc, a later script, imports yb.
    let resolver = FakeResolver::default();
    let ya = module_script("ya.js", "import \"./yb.js\";\nconsole.log(\"ya\");\n");
    let yb = module_script("yb.js", "import \"./ya.js\";\nconsole.log(\"yb\");\n");
    let yc = module_script(
        "yc.js",
        "import \"./yb.js\";\nconsole.log(\"yc\");\nthrow new Error(\"yc\");\n",
    );
    let out = run_rewrite(&[ya, yb, yc], &resolver);
    let js = &out.page_js;
    let yc_run = js.find("function __eldur_run_m2()").expect("yc");
    let yc_fn = &js[yc_run..yc_run + js[yc_run..].find("\n}\n").expect("end")];
    assert!(!yc_fn.contains("__eldur_run_m0.state = 2"), "{yc_fn}");
    assert!(!yc_fn.contains("__eldur_run_m1.state = 2"), "{yc_fn}");
}

#[test]
fn an_initializer_that_may_throw_runs_inside_its_module() {
    let resolver = FakeResolver::default();
    // Each source, and what of its last initializer must be worked out inside
    // the module's run function.
    let cases = [
        (
            "const shown = { toString() { throw new Error(\"shown\"); } };\nexport const q = `${shown}`;\n",
            "`${",
        ),
        (
            "const shown = { valueOf() { throw new Error(\"shown\"); } };\nexport const q = shown * 2;\n",
            "shown * 2",
        ),
        ("const n = 5;\nexport const q = [...n];\n", "[..."),
        (
            "const nothing = null;\nexport const { q } = nothing;\n",
            "q } = ",
        ),
        (
            "const f = function () {};\nexport const q = f < 1;\n",
            "f < 1",
        ),
        // Destructuring a class or a function reads its own properties, and a
        // static getter, or `caller` of a strict function, may throw.
        (
            "class C { static get a() { throw new Error(\"g\"); } }\nexport const { a: q } = C;\n",
            "{ a: ",
        ),
        (
            "function f() {}\nexport const { caller: q } = f;\n",
            "{ caller: ",
        ),
        (
            "const g = () => 1;\nexport const { caller: q } = g;\n",
            "{ caller: ",
        ),
        // `__proto__:` makes the class the literal's prototype.
        (
            "class C { static get a() { throw new Error(\"g\"); } }\nconst o = { __proto__: C };\nexport const { a: q } = o;\n",
            "{ a: ",
        ),
        // A statement that ran first may have changed what a binding holds.
        (
            "const source = {};\nObject.defineProperty(source, \"x\", { get() { throw new Error(\"g\"); } });\nexport const { x: q } = source;\n",
            "{ x: ",
        ),
        (
            "const list = [1];\nlist.push(2);\nexport const q = [...list];\n",
            "[...",
        ),
        // A name that is not the literal's own is read from its prototype,
        // whose accessors the page may define; an object bound earlier may be
        // changed by then.
        ("export const { b: q } = { a: 1 };\n", "{ b: "),
        (
            "const o = { a: 1 };\nexport const { a: q } = o;\n",
            "{ a: q }",
        ),
        // An array pattern runs `Array.prototype[Symbol.iterator]`.
        ("export const [q] = [1];\n", "] = [1]"),
    ];
    for (src, init) in cases {
        let m = module_script("m.js", &format!("{src}console.log(\"m\");\n"));
        let out = run_rewrite(&[m], &resolver);
        let js = &out.page_js;
        let run = js
            .find("function __eldur_run_m0()")
            .unwrap_or_else(|| panic!("no run function for {src}:\n{js}"));
        let at = js
            .find(init)
            .unwrap_or_else(|| panic!("{init} missing:\n{js}"));
        assert!(at > run, "{src} worked out outside its run:\n{js}");
    }
}

#[test]
fn an_initializer_that_cannot_throw_stays_hoisted() {
    let resolver = FakeResolver::default();
    let m = module_script(
        "m.js",
        "const a = 2;\nconst b = a * 3 + 1;\nconst s = `n${b}`;\nconst list = [...[a, b]];\nconst o = { a, ...{ b } };\nexport const all = [s, list, o, typeof o, !o, o === a];\n",
    );
    let out = run_rewrite(&[m], &resolver);
    let js = &out.page_js;
    assert!(!js.contains("function __eldur_run_m0()"), "{js}");
    assert!(
        js.contains("const __eldur_m0_b = __eldur_m0_a * 3 + 1;"),
        "{js}"
    );

    // Each name the pattern reads is one of the literal's own data properties.
    let m = module_script(
        "m.js",
        "const b = 2;\nexport const { a: one, b: two = 3 } = { a: 1, b };\n",
    );
    let js = run_rewrite(&[m], &resolver).page_js;
    assert!(!js.contains("function __eldur_run_m0()"), "{js}");
    assert!(js.contains("{ a: 1, b: __eldur_m0_b }"), "{js}");
}

/// A listener a module wires to an element at conversion is heard only once
/// its module reaches the call that adds it, so not after the module threw.
#[test]
fn an_element_listener_waits_for_its_module_to_reach_it() {
    let resolver = FakeResolver::default().with_id("go", 1, "goBtn", TargetKind::Button);
    for adds in [
        "btn.addEventListener(\"click\", () => console.log(\"heard\"));",
        "btn.addEventListener(\"click\", () => console.log(\"heard\"), { once: true });",
        "btn.onclick = () => console.log(\"onclick\");",
    ] {
        let m = module_script(
            "m.js",
            &format!(
                "const btn = document.getElementById(\"go\");\nfail();\n{adds}\nfunction fail() {{ throw new Error(\"bad\"); }}\n"
            ),
        );
        let out = run_rewrite(&[m], &resolver);
        let js = &out.page_js;
        assert_eq!(out.bindings.len(), 1, "{adds}:\n{js}");
        let body = function_body(js, &out.bindings[0].function);
        let flag = body
            .split_once("{\n")
            .map(|(_, inner)| inner.trim_start())
            .and_then(|inner| inner.strip_prefix("if (!"))
            .and_then(|rest| rest.split_once(')'))
            .map(|(flag, _)| flag)
            .unwrap_or_else(|| panic!("{adds}: no guard first:\n{js}"));
        let run = function_body(js, "__eldur_run_m0");
        let set = run
            .find(&format!("{flag} = true;"))
            .unwrap_or_else(|| panic!("{flag} never set:\n{js}"));
        assert!(
            set > run.find("fail()").expect("fail call"),
            "{flag} set before the throw:\n{js}"
        );
    }
}

/// `window.onload` is a slot each assignment sets where it runs, `null`
/// included, and the slot's value is called at load.
#[test]
fn window_onload_is_set_where_it_runs() {
    let resolver = FakeResolver::default();
    let first = classic(
        "first.js",
        "window.onload = function () { console.log(\"first\"); };\n",
    );
    let m = module_script(
        "m.js",
        "fail();\nwindow.onload = null;\nfunction fail() { throw new Error(\"bad\"); }\n",
    );
    let out = run_rewrite(&[first, m], &resolver);
    let js = &out.page_js;
    let run = function_body(js, "__eldur_run_m1");
    assert!(
        run.find("Eldur.setOnload(__eldur_load_listeners, __eldur_call_window_onload, null);")
            .expect("null set in its module")
            > run.find("fail()").expect("fail call"),
        "{js}"
    );
    let init = function_body(js, "__eldur_init");
    assert!(
        init.contains(
            "Eldur.setOnload(__eldur_load_listeners, __eldur_call_window_onload, function () {"
        ),
        "{js}"
    );
    assert!(
        function_body(js, "__eldur_call_window_onload")
            .contains("var handler = __eldur_call_window_onload.handler;"),
        "{js}"
    );
}

/// A read of `window.onload` at load is what `Eldur.setOnload` kept, at the
/// top level and in a function alike, so a value that is not an object reads
/// as `null`. The function that calls the handler is declared for a read alone.
#[test]
fn window_onload_reads_what_set_onload_kept() {
    let resolver = FakeResolver::default();
    let first = classic(
        "first.js",
        "console.log(window.onload);\nfunction later() { return window.onload; }\nwindow.onload = \"x\";\n",
    );
    let out = run_rewrite(&[first], &resolver);
    let js = &out.page_js;
    assert_eq!(
        js.matches("Eldur.getOnload(__eldur_call_window_onload)")
            .count(),
        2,
        "{js}"
    );
    assert!(!js.contains("Eldur.window.onload"), "{js}");
    assert!(js.contains("function __eldur_call_window_onload()"), "{js}");
}

/// `window.onload` as the target of a compound or logical assignment, `++`,
/// a pattern or a `for … of` head is read through `Eldur.getOnload` and set
/// through `Eldur.setOnload`, never left as a call to assign to. A logical
/// assignment sets only when it does not short-circuit.
#[test]
fn window_onload_as_any_assignment_target_is_read_then_set() {
    let resolver = FakeResolver::default();
    let first = classic(
        "first.js",
        "window.onload ||= f;\nwindow.onload += \"\";\nfunction later() { window.onload ??= f; }\nwindow.onload++;\n[window.onload] = [f];\nfor (window.onload of [f]) {}\nfunction f() {}\n",
    );
    let out = run_rewrite(&[first], &resolver);
    let js = &out.page_js;
    let get = "Eldur.getOnload(__eldur_call_window_onload)";
    let set = "Eldur.setOnload(__eldur_load_listeners, __eldur_call_window_onload, ";
    let place = "Eldur.onloadRef(__eldur_load_listeners, __eldur_call_window_onload).value";
    assert!(js.contains(&format!("({get} || {set}f))")), "{js}");
    assert!(js.contains(&format!("{set}{get} + (\"\"))")), "{js}");
    assert!(js.contains(&format!("({get} ?? {set}f))")), "{js}");
    assert!(js.contains(&format!("{place}++")), "{js}");
    assert!(js.contains(&format!("[{place}] = [f]")), "{js}");
    assert!(js.contains(&format!("for ({place} of [f])")), "{js}");
    assert!(!js.contains(&format!("{get} =")), "{js}");
    assert!(!js.contains(&format!("{get} +=")), "{js}");
    assert!(!js.contains(&format!("{get}++")), "{js}");
    assert!(!js.contains("Eldur.window.onload"), "{js}");
}

/// `delete window.onload` at load deletes the page's handler property
/// through `Eldur.deleteOnload`, for `window["onload"]` too, rather than
/// deleting a call's value.
#[test]
fn delete_window_onload_goes_through_the_runtime() {
    let resolver = FakeResolver::default();
    let first = classic(
        "first.js",
        "console.log(delete window.onload);\nfunction later() { return delete window[\"onload\"]; }\n",
    );
    let out = run_rewrite(&[first], &resolver);
    let js = &out.page_js;
    assert_eq!(
        js.matches("Eldur.deleteOnload(__eldur_call_window_onload)")
            .count(),
        2,
        "{js}"
    );
    assert!(!js.contains("delete Eldur."), "{js}");
}

/// An optional chain on `window` is the same property: `delete
/// window?.onload` deletes the page's handler, and `window?.onload` and
/// `window?.["onload"]` read what it kept. (Assigning through an optional
/// chain is a syntax error, so there is no assignment form.)
#[test]
fn window_onload_through_an_optional_chain_goes_through_the_runtime() {
    let resolver = FakeResolver::default();
    let first = classic(
        "first.js",
        "console.log(delete window?.onload, delete (window?.[\"onload\"]));\nconsole.log(window?.onload, window?.[\"onload\"]);\n",
    );
    let out = run_rewrite(&[first], &resolver);
    let js = &out.page_js;
    assert_eq!(
        js.matches("Eldur.deleteOnload(__eldur_call_window_onload)")
            .count(),
        2,
        "{js}"
    );
    assert_eq!(
        js.matches("Eldur.getOnload(__eldur_call_window_onload)")
            .count(),
        2,
        "{js}"
    );
    assert!(!js.contains("delete window"), "{js}");
    assert!(!js.contains("delete Eldur."), "{js}");
    assert!(!js.contains("delete ("), "{js}");
    assert!(!js.contains("window?."), "{js}");
}

/// A `load` listener and `window.onload` each take their place among the
/// `load` listeners where they run: the listener is queued where its module
/// adds it, and each assignment goes through `Eldur.setOnload`, which adds the
/// handler at the end, keeps its place while replaced, and takes it out on
/// `null`. Nothing is put in place at conversion.
#[test]
fn load_listeners_take_their_place_where_they_run() {
    let resolver = FakeResolver::default();
    let handler = module_script(
        "handler.js",
        "fail();\nwindow.onload = () => console.log(\"h1\");\nfunction fail() { throw new Error(\"bad\"); }\n",
    );
    let listen = module_script(
        "listen.js",
        "window.addEventListener(\"load\", () => console.log(\"l\"));\n",
    );
    let reset = module_script(
        "reset.js",
        "window.onload = null;\nwindow.onload = () => console.log(\"h2\");\n",
    );
    let out = run_rewrite(&[handler, listen, reset], &resolver);
    let js = &out.page_js;
    let set = "Eldur.setOnload(__eldur_load_listeners, __eldur_call_window_onload, ";
    let run0 = function_body(js, "__eldur_run_m0");
    assert!(
        run0.find(set).expect("h1 set in its module") > run0.find("fail()").expect("fail call"),
        "{js}"
    );
    let run1 = function_body(js, "__eldur_run_m1");
    assert!(
        run1.contains("Eldur.queueListener(__eldur_load_listeners, Eldur.window, \"load\", () =>"),
        "{js}"
    );
    let run2 = function_body(js, "__eldur_run_m2");
    let null_at = run2.find(&format!("{set}null);")).expect("null set");
    assert!(run2[null_at + 1..].contains(set), "{js}");
    let init = function_body(js, "__eldur_init");
    assert!(
        init.trim_end()
            .ends_with("Eldur.fireListeners(__eldur_load_listeners);"),
        "{js}"
    );
    assert!(!init.contains("Eldur.setOnload("), "{js}");
}

/// A `DOMContentLoaded` or `load` listener given by name is the value the
/// name holds where `addEventListener` runs, as a browser takes it, so a later
/// assignment to the name changes nothing.
#[test]
fn a_lifecycle_listener_is_the_value_at_the_call() {
    let resolver = FakeResolver::default();
    let m = module_script(
        "m.js",
        "let h = () => console.log(\"a\");\nwindow.addEventListener(\"load\", h);\ndocument.addEventListener(\"DOMContentLoaded\", h);\nh = () => console.log(\"b\");\n",
    );
    let out = run_rewrite(&[m], &resolver);
    let js = &out.page_js;
    let run = function_body(js, "__eldur_run_m0");
    let load = run
        .find("Eldur.queueListener(__eldur_load_listeners, Eldur.window, \"load\", __eldur_m0_h);")
        .expect("load listener queued with its value");
    let ready = run
        .find("Eldur.queueListener(__eldur_ready_listeners, Eldur.document, \"DOMContentLoaded\", __eldur_m0_h);")
        .expect("ready listener queued with its value");
    let reassigned = run.find("__eldur_m0_h = () =>").expect("reassigned");
    assert!(load < reassigned && ready < reassigned, "{js}");
    let init = function_body(js, "__eldur_init");
    let fire_ready = init
        .find("Eldur.fireListeners(__eldur_ready_listeners);")
        .expect("ready fired");
    let fire_load = init
        .find("Eldur.fireListeners(__eldur_load_listeners);")
        .expect("load fired");
    assert!(fire_ready < fire_load, "{js}");
}

/// A lifecycle listener's options are passed where the call runs, so the
/// runtime can tell a listener added again (same callback and capture) from
/// a capture listener of the same callback.
#[test]
fn a_lifecycle_listener_keeps_its_options() {
    let resolver = FakeResolver::default();
    let m = module_script(
        "m.js",
        "const h = () => console.log(\"a\");\nwindow.addEventListener(\"load\", h);\nwindow.addEventListener(\"load\", h, { capture: true });\ndocument.addEventListener(\"DOMContentLoaded\", h, true);\n",
    );
    let out = run_rewrite(&[m], &resolver);
    let js = &out.page_js;
    let run = function_body(js, "__eldur_run_m0");
    let plain = run
        .find("Eldur.queueListener(__eldur_load_listeners, Eldur.window, \"load\", __eldur_m0_h);")
        .expect("load listener without options");
    let capture = run
        .find("Eldur.queueListener(__eldur_load_listeners, Eldur.window, \"load\", __eldur_m0_h, { capture: true });")
        .expect("load listener with its options");
    let ready = run
        .find("Eldur.queueListener(__eldur_ready_listeners, Eldur.document, \"DOMContentLoaded\", __eldur_m0_h, true);")
        .expect("ready listener with its capture flag");
    assert!(plain < capture && capture < ready, "{js}");
}

/// Whatever runs at load, inside `__eldur_init` or a module's run function,
/// only assigns: each top-level binding is declared at the top of page.js, so
/// it is not local to the function. The rewrite asserts this in debug builds;
/// this page has every kind of top-level declaration, run where it can throw.
#[test]
fn no_declaration_is_local_to_the_code_run_at_load() {
    let resolver = FakeResolver::default();
    let decls = "var v = f();\nlet l = f();\nconst c = f();\nconst { d } = f();\nlet [e] = f();\nvar { g } = f(), [h] = f();\nfunction fn1() {}\nfunction* gen() {}\nasync function af() {}\nclass K { static s = f(); }\nlet u;\nfor (let i = 0; i < 1; i++) { const inner = i; }\nif (v) { let scoped = 1; }\n";
    let module = module_script(
        "m.js",
        &format!(
            "function f() {{ return [1]; }}\n{decls}export const ex = f();\nexport let el = f();\nexport class EK {{ static s = f(); }}\nexport default f();\n"
        ),
    );
    let lazy = module_script(
        "lazy.js",
        &format!("function f() {{ return [1]; }}\n{decls}export const lx = f();\n"),
    );
    let importer = module_script("i.js", "import(\"./lazy.js\");\n");
    let classic = ScriptInput {
        source: format!("function f() {{ return [1]; }}\n{decls}"),
        name: "classic.js".to_string(),
        kind: ScriptKind::Classic,
        line_offset: 1,
        imports: Vec::new(),
    };
    let out = run_rewrite(&[module, importer, lazy, classic], &resolver);
    let js = &out.page_js;
    for name in ["__eldur_run_m0", "__eldur_init"] {
        let at = js
            .find(&format!("function {name}("))
            .unwrap_or_else(|| panic!("{name}:\n{js}"));
        let body = &js[at..at + js[at..].find("\n}\n").expect("end")];
        for line in body.lines() {
            let t = line.trim_start();
            let depth = line.len() - t.len();
            // The function's own statements, and those of its `try`.
            if depth == 4 || depth == 8 {
                for kw in [
                    "var ",
                    "let ",
                    "const ",
                    "function ",
                    "function*",
                    "async function",
                    "class ",
                ] {
                    assert!(!t.starts_with(kw), "{name} declares `{t}`:\n{js}");
                }
            }
        }
    }
}

/// In an inline handler `this` is the element, but a class's static block
/// and field initializers inside it have the class (or instance) as `this`.
#[test]
fn a_static_block_in_an_inline_handler_keeps_the_class_as_this() {
    let resolver = FakeResolver::default().with_element(3, "linkItem", TargetKind::Text);
    let attr = handler(
        3,
        "onclick",
        "const C = class { static x = this; static { this.y = 1; } };\nthis.title = C.y;",
    );
    let out = run_rewrite_resolved(&[attr], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(
        out.page_js.matches("Eldur.wrap(linkItem)").count(),
        1,
        "{}",
        out.page_js
    );
    assert!(out.page_js.contains("this.y = 1;"), "{}", out.page_js);
    assert!(
        out.page_js
            .contains(".x = (function() { return (this); }).call("),
        "{}",
        out.page_js
    );
}

#[test]
fn reports_a_class_static_block_that_uses_super() {
    let script = classic(
        "static.js",
        "class A { static x = 1; }\nclass B extends A {\n    static { this.y = super.x; }\n}\n",
    );
    let out = run_rewrite(&[script], &FakeResolver::default());
    let messages: Vec<_> = out
        .diagnostics
        .iter()
        .map(|d| (d.line, d.message.as_str()))
        .collect();
    assert_eq!(
        messages,
        [(
            Some(3),
            "a class static block using 'super', which cannot be lowered: \
             QML cannot parse it, so this script is left out"
        )]
    );
}

/// page.js is one script to QML: syntax its engine cannot parse, and Eldur
/// does not lower, would leave every script out. As in a browser that lacks
/// the syntax, only the script holding it fails.
#[test]
fn a_script_qml_cannot_parse_is_left_out_alone() {
    let scripts = [
        classic("big.js", "var big = 1n;\n"),
        classic(
            "rest.js",
            "function pick({ a, ...rest }) { return rest; }\n",
        ),
        classic("flags.js", "var dotAll = /a.b/s;\n"),
        classic(
            "ok.js",
            "var fine = { ...{ a: 1 } };\nvar { b, ...more } = { b: 2 };\n",
        ),
    ];
    let out = run_rewrite(&scripts, &FakeResolver::default());
    let errors: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.source.as_str())
        .collect();
    assert_eq!(
        errors,
        ["big.js", "rest.js", "flags.js"],
        "{:?}",
        out.diagnostics
    );
    let js = &out.page_js;
    for gone in ["1n", "pick", "dotAll"] {
        assert!(!js.contains(gone), "{gone} kept:\n{js}");
    }
    for kept in ["fine", "more"] {
        assert!(js.contains(kept), "{kept} missing:\n{js}");
    }
}

/// A script QML cannot parse still runs in a browser: its top-level names
/// come before named access, so another script's use of one is not the
/// element with that id.
#[test]
fn a_left_out_scripts_names_still_come_before_named_access() {
    let mut scripts = [
        classic("big.js", "var big = 1n;\n"),
        classic("ok.js", "console.log(big, card.id);\n"),
    ];
    let ids = ["big", "card"].map(str::to_owned).into_iter().collect();
    let analysis = analyze(&scripts);
    assert!(resolve_named_elements(&mut scripts, &ids, &analysis));
    assert_eq!(
        scripts[1].source,
        "console.log(big, document.getElementById(\"card\").id);\n"
    );
}

/// A module left out runs nothing where a browser runs it: a module that
/// imports it is told so, as one that imports it with `import()` is.
#[test]
fn importing_a_left_out_module_is_reported() {
    let scripts = [
        module_script("bad.js", "export const huge = 2n;\n"),
        module_script("main.js", "import \"./bad.js\";\nvar after = 1;\n"),
    ];
    let out = run_rewrite(&scripts, &FakeResolver::default());
    let told: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.source == "main.js")
        .map(|d| (d.line, d.message.as_str()))
        .collect();
    assert_eq!(
        told,
        [(
            Some(1),
            "import of './bad.js', a module that could not be converted, runs nothing: \
             its bindings are undefined"
        )],
        "{:?}",
        out.diagnostics
    );
    assert!(out.page_js.contains("after"), "{}", out.page_js);
}

/// A `<video>`'s properties are the runtime's media element's: a script
/// reaches them through its wrapper, and the media globals are the runtime's.
#[test]
fn media_elements_and_globals_go_to_the_runtime() {
    let resolver = FakeResolver::default().with_id("cam", 1, "cam", TargetKind::Media);
    let script = classic(
        "media.js",
        r#"
const video = document.getElementById("cam");
video.src = "clip.webm";
video.muted = true;
const later = video.play();
const both = [video.paused, video.videoWidth, 'sinkId' in HTMLMediaElement.prototype];
const ok = video instanceof HTMLVideoElement;
navigator.mediaDevices.getUserMedia({ video: true }).then((s) => { video.srcObject = new MediaStream(s.getTracks()); });
const e = new DOMException("x", "NotFoundError");
"#,
    );

    let out = run_rewrite_resolved(&[script], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    insta::assert_snapshot!(out.page_js, @r#"
    .import "eldur_realm.js" as Eldur

    let later;
    let both;
    let ok;
    let e;

    function __eldur_init(rootItem) {
        Eldur.init(rootItem || (typeof root !== "undefined" ? root : null));
        Eldur.wrap(cam).src = "clip.webm";
        Eldur.wrap(cam).muted = true;
        later = Eldur.wrap(cam).play();
        both = [Eldur.wrap(cam).paused, Eldur.wrap(cam).videoWidth, 'sinkId' in Eldur.HTMLMediaElement.prototype];
        ok = Eldur.wrap(cam) instanceof Eldur.HTMLVideoElement;
        Eldur.navigator.mediaDevices.getUserMedia({ video: true }).then((s) => { Eldur.wrap(cam).srcObject = new Eldur.MediaStream(s.getTracks()); });
        e = new Eldur.DOMException("x", "NotFoundError");
    }
    "#);
}

#[test]
fn peer_connection_globals_go_to_the_runtime() {
    let resolver = FakeResolver::default();
    let script = classic(
        "rtc.js",
        r#"
const supported = !!window.RTCPeerConnection;
const pc = new RTCPeerConnection(null);
const ch = pc.createDataChannel("chat");
pc.onicecandidate = (e) => pc.addIceCandidate(e.candidate);
const d = new RTCSessionDescription({ type: "offer", sdp: "" });
const c = new RTCIceCandidate({ candidate: "", sdpMid: "0" });
const kinds = [RTCDataChannel, RTCPeerConnectionIceEvent, RTCDataChannelEvent, RTCSctpTransport, RTCError];
"#,
    );

    let out = run_rewrite_resolved(&[script], &resolver);
    insta::assert_snapshot!(out.page_js, @r#"
    .import "eldur_realm.js" as Eldur

    let supported;
    let pc;
    let ch;
    let d;
    let c;
    let kinds;

    function __eldur_init(rootItem) {
        Eldur.init(rootItem || (typeof root !== "undefined" ? root : null));
        supported = !!Eldur.window.RTCPeerConnection;
        pc = new Eldur.RTCPeerConnection(null);
        ch = pc.createDataChannel("chat");
        pc.onicecandidate = (e) => pc.addIceCandidate(e.candidate);
        d = new Eldur.RTCSessionDescription({ type: "offer", sdp: "" });
        c = new Eldur.RTCIceCandidate({ candidate: "", sdpMid: "0" });
        kinds = [Eldur.RTCDataChannel, Eldur.RTCPeerConnectionIceEvent, Eldur.RTCDataChannelEvent, Eldur.RTCSctpTransport, Eldur.RTCError];
    }
    "#);
}

/// The media part of WebRTC is the runtime's too: the classes a page tests
/// (`e instanceof RTCTrackEvent`), makes (`new RTCTrackEvent`) or asks
/// (`RTCRtpSender.getCapabilities`).
#[test]
fn rtp_globals_go_to_the_runtime() {
    let resolver = FakeResolver::default();
    let script = classic(
        "rtp.js",
        r#"
const pc = new RTCPeerConnection();
pc.ontrack = (e) => e instanceof RTCTrackEvent && e.transceiver instanceof RTCRtpTransceiver;
const caps = RTCRtpSender.getCapabilities("video");
const kinds = [RTCRtpSender, RTCRtpReceiver, RTCRtpTransceiver, RTCTrackEvent];
"#,
    );

    let out = run_rewrite_resolved(&[script], &resolver);
    insta::assert_snapshot!(out.page_js, @r#"
    .import "eldur_realm.js" as Eldur

    let pc;
    let caps;
    let kinds;

    function __eldur_init(rootItem) {
        Eldur.init(rootItem || (typeof root !== "undefined" ? root : null));
        pc = new Eldur.RTCPeerConnection();
        pc.ontrack = (e) => e instanceof Eldur.RTCTrackEvent && e.transceiver instanceof Eldur.RTCRtpTransceiver;
        caps = Eldur.RTCRtpSender.getCapabilities("video");
        kinds = [Eldur.RTCRtpSender, Eldur.RTCRtpReceiver, Eldur.RTCRtpTransceiver, Eldur.RTCTrackEvent];
    }
    "#);
}

/// The File API is the runtime's: `Blob`, `File`, `FileReader` and
/// `ProgressEvent`, and `URL`, the engine's with `createObjectURL` and
/// `revokeObjectURL`, from the runtime's window. An `<img>`'s `src` written
/// with what may be an object URL goes through the runtime, which shows the
/// Blob; a literal URL that is no object URL is still the Image's `source`.
#[test]
fn file_api_and_object_urls_go_to_the_runtime() {
    let resolver = FakeResolver::default().with_id("pic", 1, "picImg", TargetKind::Image);
    let script = classic(
        "files.js",
        r#"
const blob = new Blob(["hi"], { type: "text/plain" });
const file = new File([blob], "a.txt");
const reader = new FileReader();
reader.onload = (e) => e instanceof ProgressEvent;
reader.readAsText(file);
const url = URL.createObjectURL(blob);
const parsed = new URL("https://example.org/");
const pic = document.getElementById("pic");
pic.src = url;
pic.src = "blob:null/x";
pic.src = "icon.png";
URL.revokeObjectURL(url);
"#,
    );

    let out = run_rewrite_resolved(&[script], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    insta::assert_snapshot!(out.page_js, @r#"
    .import "eldur_realm.js" as Eldur

    let blob;
    let file;
    let reader;
    let url;
    let parsed;

    function __eldur_init(rootItem) {
        Eldur.init(rootItem || (typeof root !== "undefined" ? root : null));
        blob = new Eldur.Blob(["hi"], { type: "text/plain" });
        file = new Eldur.File([blob], "a.txt");
        reader = new Eldur.FileReader();
        reader.onload = (e) => e instanceof Eldur.ProgressEvent;
        reader.readAsText(file);
        url = Eldur.window.URL.createObjectURL(blob);
        parsed = new Eldur.window.URL("https://example.org/");
        Eldur.wrap(picImg).src = url;
        Eldur.wrap(picImg).src = "blob:null/x";
        picImg.source = "icon.png";
        Eldur.window.URL.revokeObjectURL(url);
    }
    "#);
}

/// An `<img>` is converted to a box that keeps its CSS size, holding the
/// `Image` that draws it, or nothing when it has no `src`. A box has no
/// `source`: any `src` written on one goes through the runtime, which gives
/// the box an `Image` when it has none.
#[test]
fn a_boxs_src_goes_to_the_runtime() {
    let resolver = FakeResolver::default().with_id("preview", 1, "preview", TargetKind::Box);
    let script = classic(
        "preview.js",
        r#"
const preview = document.getElementById("preview");
preview.src = "photo.png";
preview.src += "?v=2";
"#,
    );

    let out = run_rewrite_resolved(&[script], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    insta::assert_snapshot!(out.page_js, @r#"
    .import "eldur_realm.js" as Eldur

    function __eldur_init(rootItem) {
        Eldur.init(rootItem || (typeof root !== "undefined" ? root : null));
        Eldur.wrap(preview).src = "photo.png";
        Eldur.wrap(preview).src += "?v=2";
    }
    "#);
}

/// `PromiseRejectionEvent` is the runtime's, as the window's other event
/// constructors are; `window.onunhandledrejection = f` stays an assignment,
/// which the runtime's window takes as its handler.
#[test]
fn promise_rejection_event_goes_to_the_runtime() {
    let resolver = FakeResolver::default();
    let script = classic(
        "rej.js",
        r#"
window.onunhandledrejection = (e) => e.preventDefault();
const ev = new PromiseRejectionEvent("unhandledrejection", { promise: Promise.resolve(1) });
const is = ev instanceof PromiseRejectionEvent;
"#,
    );

    let out = run_rewrite_resolved(&[script], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    insta::assert_snapshot!(out.page_js, @r#"
    .import "eldur_realm.js" as Eldur

    let ev;
    let is;

    function __eldur_init(rootItem) {
        Eldur.init(rootItem || (typeof root !== "undefined" ? root : null));
        Eldur.window.onunhandledrejection = (e) => e.preventDefault();
        ev = new Eldur.PromiseRejectionEvent("unhandledrejection", { promise: Eldur.Promise.resolve(1) });
        is = ev instanceof Eldur.PromiseRejectionEvent;
    }
    "#);
}

/// A file input's `value` names its first file, and only the empty string may
/// be written to it: both are the runtime's, which keeps the files. Its
/// `text` is the label of its button.
#[test]
fn a_file_inputs_value_is_the_runtimes() {
    let resolver = FakeResolver::default().with_id("pick", 1, "pickIn", TargetKind::File);
    let script = classic(
        "file_value.js",
        r#"
function forget() {
    const pick = document.getElementById("pick");
    const had = pick.value;
    pick.value = "";
    return had;
}
"#,
    );
    let out = run_rewrite_resolved(&[script], &resolver);
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    let js = &out.page_js;
    assert!(js.contains("const had = Eldur.wrap(pickIn).value;"), "{js}");
    assert!(js.contains("Eldur.wrap(pickIn).value = \"\""), "{js}");
    assert!(!js.contains("pickIn.text"), "{js}");
}

/// Qt 6.12.0's V4 throws after a setter adds a property to its receiver when
/// a strict assignment names the property; a parenthesized key does not take
/// that path. Only names a page declares a setter for are written so, and an
/// element's own properties keep their lowering.
#[test]
fn writes_to_a_name_the_page_has_a_setter_for_go_through_a_parenthesized_key() {
    let resolver = FakeResolver::default().with_id("name", 1, "nameInput", TargetKind::TextField);
    let classes = module_script(
        "sample.js",
        r#"
class Sample {
    constructor() { this.connected = false; this.other = 0; }
    set connected(v) { this._connected = v; }
    set value(v) { this._value = v; }
}
const helper = { set level(v) { this._level = v; } };
window.sample = new Sample();
"#,
    );
    let uses = classic(
        "uses.js",
        r#"
function use(s, o) {
    s.connected = 1;
    s["level"] += 2;
    s.other = 3;
    o.connected.other = 4;
    document.getElementById("name").value = "x";
    window.value = 5;
}
"#,
    );
    let out = run_rewrite_resolved(&[classes, uses], &resolver);
    let js = &out.page_js;
    for expected in [
        r#"this[("connected")] = false"#,
        "this.other = 0",
        r#"s[("connected")] = 1"#,
        r#"s[("level")] += 2"#,
        "s.other = 3",
        "o.connected.other = 4",
        "nameInput.text = ",
    ] {
        assert!(js.contains(expected), "{expected} missing from\n{js}");
    }
    assert!(!js.contains(r#"[("value")]"#), "{js}");
    assert!(!js.contains(r#"[("other")]"#), "{js}");
}

/// A `const` the page writes to keeps its declaration where it was, so the
/// write after initialization still throws `TypeError` rather than changing
/// the binding a closure reads. Expected (Playwright's Chromium, launched with
/// `--disable-gpu`): `written()` returns `"TypeError 1"`.
#[test]
fn a_const_written_to_keeps_its_declaration_where_it_was() {
    let resolver = FakeResolver::default();
    let script = classic(
        "const.js",
        r#"
function written() {
  const read = () => x;
  const x = 1;
  let caught = "none";
  try {
    x = 2;
  } catch (e) {
    caught = e.name;
  }
  return caught + " " + read();
}
"#,
    );
    let out = run_rewrite(&[script], &resolver);
    let js = &out.page_js;
    assert!(js.contains("const x = 1;"), "{js}");
    assert!(!js.contains("let x;"), "{js}");
}

/// A binding a closure names first is declared ahead of the first statement
/// that stays: an elided DOM lookup that opens the body is removed with its
/// line, which must not take the declaration with it.
#[test]
fn a_late_binding_is_declared_when_the_bodys_first_statement_is_elided() {
    let resolver = FakeResolver::default().with_id("button", 1, "button", TargetKind::Button);
    let script = classic(
        "elided.js",
        r#"
function run() {
  "use strict";
  const button = document.getElementById("button");
  const read = () => x;
  let x = 1;
  button.disabled = true;
  return read();
}
function nested(flag) {
  if (flag) {
    const button = document.getElementById("button");
    const show = () => step;
    const step = "s";
    return show();
  }
}
"#,
    );
    let out = run_rewrite(&[script], &resolver);
    let js = &out.page_js;
    for expected in [
        "let x = __eldur_tdz; const read = () => \
         (x === __eldur_tdz ? __eldur_tdz_error(\"x\") : x);",
        "x = 1;",
        "let step = __eldur_tdz; const show = () => \
         (step === __eldur_tdz ? __eldur_tdz_error(\"step\") : step);",
        "step = \"s\";",
    ] {
        assert!(js.contains(expected), "{expected:?} missing from\n{js}");
    }
    assert!(!js.contains("getElementById"), "{js}");
}

/// Qt 6.12.0 warns for a name used before its declaration in the text. A
/// binding only a nested function names first is declared at the top of its
/// scope and assigned where it was declared; a direct use first is the page's
/// own `ReferenceError` and stays, as does the page's top level.
#[test]
fn bindings_a_closure_names_first_are_declared_at_the_top_of_their_scope() {
    let resolver = FakeResolver::default();
    let script = classic(
        "late.js",
        r#"
const top = () => later();
const later = () => 1;
function send(file) {
  "use strict";
  const onLoad = () => readSlice(1);
  const readSlice = o => o;
  const early = () => counter;
  var counter = 1;
  if (file) {
    const show = () => step;
    const step = "s";
  }
  tooSoon();
  const tooSoon = () => 1;
  const plain = 2;
}
async function load() {
  const run = () => after;
  const after = await Promise.resolve(3);
  return run();
}
"#,
    );
    let out = run_rewrite(&[script], &resolver);
    let js = &out.page_js;
    for expected in [
        "\"use strict\";\n  let readSlice = __eldur_tdz; var counter; const onLoad",
        "readSlice = o => o;",
        "counter = 1;",
        "{\n    let step = __eldur_tdz; const show = () => \
         (step === __eldur_tdz ? __eldur_tdz_error(\"step\") : step);\n    step = \"s\";",
        "const tooSoon = () => 1;",
        "const plain = 2;",
        "const later = () => 1;",
        "let after = __eldur_tdz; const run",
    ] {
        assert!(js.contains(expected), "{expected:?} missing from\n{js}");
    }
}

#[test]
fn a_classic_scripts_var_and_function_reach_the_window_when_a_script_names_it() {
    let resolver = FakeResolver::default();
    // Nothing names the window: the bindings are only read by name.
    let quiet = run_rewrite(
        &[classic(
            "a.js",
            "var count = 1;\nfunction bump() { count++; }\n",
        )],
        &resolver,
    );
    assert!(
        !quiet.page_js.contains("declareWindowNames"),
        "{}",
        quiet.page_js
    );
    // A script that names the window (or a frame's `parent`) can read them
    // off it; `let` stays off the window.
    for global in ["window", "self", "top", "parent", "frames", "globalThis"] {
        let out = run_rewrite(
            &[
                classic(
                    "a.js",
                    "var count = 1;\nlet hidden = 2;\nfunction bump() { count++; }\n",
                ),
                classic("b.js", &format!("console.log({global}.count);\n")),
            ],
            &resolver,
        );
        let init = &out.page_js[out
            .page_js
            .find("declareWindowNames")
            .unwrap_or_else(|| panic!("{global}: {}", out.page_js))..];
        assert!(
            init.contains("count: function") && init.contains("bump: function"),
            "{init}"
        );
        assert!(!init.contains("hidden:"), "{init}");
    }
}

#[test]
fn a_pages_parent_top_and_frames_are_its_window() {
    let resolver = FakeResolver::default();
    let out = run_rewrite(
        &[classic(
            "a.js",
            "console.log(parent.q, top.q, frames.length);\nfunction own(parent) { return parent.q; }\n",
        )],
        &resolver,
    );
    assert!(
        out.page_js
            .contains("console.log(Eldur.window.q, Eldur.window.q, Eldur.window.length);"),
        "{}",
        out.page_js
    );
    // A binding of its own is not the window.
    assert!(out.page_js.contains("return parent.q;"), "{}", out.page_js);
}

/// The runtime a converter's own script calls is no element, however a page
/// looks names up.
#[test]
fn the_runtime_is_not_named_access() {
    let mut scripts = [
        classic("frames", "Eldur.frameDocument(\"a.html\", {});\n"),
        classic(
            "page.js",
            "var n = \"x\"; document.getElementById(n + 1).id = n;\n",
        ),
    ];
    let ids = ["Eldur"].map(str::to_owned).into_iter().collect();
    let analysis = analyze(&scripts);
    resolve_named_elements(&mut scripts, &ids, &analysis);
    assert_eq!(scripts[0].source, "Eldur.frameDocument(\"a.html\", {});\n");
}

/// The TDZ helpers' names avoid every name the page declares, a local in a
/// nested scope too: a moved `let __eldur_tdz` would otherwise be declared
/// holding itself, `let __eldur_tdz = __eldur_tdz;`, and throw.
#[test]
fn tdz_helpers_avoid_a_local_named_like_them() {
    let resolver = FakeResolver::default();
    let script = classic(
        "shadow.js",
        r#"
function run() {
  const read = () => __eldur_tdz + __eldur_tdz_error + __eldur_tdz_set + __eldur_const_write;
  let __eldur_tdz = 1;
  let __eldur_tdz_error = 2;
  let __eldur_tdz_set = 3;
  const __eldur_const_write = 4;
  return read();
}
"#,
    );
    let out = run_rewrite(&[script], &resolver);
    let js = &out.page_js;
    for helper in [
        "__eldur_tdz",
        "__eldur_tdz_error",
        "__eldur_tdz_set",
        "__eldur_const_write",
    ] {
        assert!(
            !js.contains(&format!("function {helper}(")),
            "{helper} shadows the page's local\n{js}"
        );
    }
    assert!(!js.contains("__eldur_tdz = __eldur_tdz;"), "{js}");
    assert!(js.contains("function __eldur_tdz_2() {}"), "{js}");
}

/// A global a sloppy script creates by assigning it is the page's name as
/// much as a declared one: the TDZ sentinel must not be that global, which
/// the assignment would overwrite.
#[test]
fn tdz_helpers_avoid_an_implicit_global_named_like_them() {
    let resolver = FakeResolver::default();
    let script = classic(
        "implicit.js",
        r#"
function setup() { __eldur_tdz = "page"; }
function run() {
  const read = () => x;
  let x = 1;
  return read();
}
"#,
    );
    let out = run_rewrite(&[script], &resolver);
    let js = &out.page_js;
    assert!(!js.contains("function __eldur_tdz()"), "{js}");
    assert!(js.contains("function __eldur_tdz_2() {}"), "{js}");
    assert!(js.contains("let x = __eldur_tdz_2;"), "{js}");
}

/// The names lowering gives a param-less `catch`, a derived class's
/// constructor and an object rest's or a class expression's temporary hide
/// none of the page's own bindings.
#[test]
fn lowered_temporaries_avoid_the_pages_names() {
    let resolver = FakeResolver::default();
    let script = classic(
        "temps.js",
        r#"
var __eldur_err = "outer";
var __eldur_args = "args";
var __eldurCls_0 = "c0", __eldurCls_1 = "c1", __eldurCls_2 = "c2";
function risky() {
  try { throw 1; } catch { return __eldur_err; }
}
class A {}
class B extends A { seen = __eldur_args; }
function rest(o) {
  const __eldur_obj_0 = 0, __eldur_obj_1 = 1, __eldur_obj_2 = 2;
  const { a, ...others } = o;
  return __eldur_obj_0 + __eldur_obj_1 + __eldur_obj_2 + a + others;
}
const C = class { static seen = __eldurCls_0 + __eldurCls_1 + __eldurCls_2; };
"#,
    );
    let out = run_rewrite(&[script], &resolver);
    let js = &out.page_js;
    assert!(!js.contains("catch (__eldur_err)"), "{js}");
    assert!(!js.contains("...__eldur_args)"), "{js}");
    // Whichever counter value the temporaries take, none is a page name.
    for n in 0..3 {
        assert!(!js.contains(&format!("__eldur_obj_{n} = o")), "{js}");
        assert!(
            !js.contains(&format!("const __eldurCls_{n} = class")),
            "{js}"
        );
    }
    assert!(js.contains("return __eldur_err;"), "{js}");
}

/// A classic script's top-level `Eldur`, renamed off the runtime's name, is
/// still the window's `Eldur`: the window reads and writes the renamed binding
/// under the name the page gave it.
#[test]
fn a_renamed_global_eldur_is_still_the_windows_eldur() {
    let resolver = FakeResolver::default();
    let mut scripts = vec![classic(
        "a.js",
        "var Eldur = 7; console.log(window.Eldur); window.Eldur = 9; console.log(Eldur);\n",
    )];
    let freed = free_runtime_name(&mut scripts);
    assert_eq!(freed.global.as_deref(), Some("Eldur_"));
    let mut analysis = analyze(&scripts);
    analysis.renamed_runtime_global = freed.global;
    let js = rewrite(&scripts, &analysis, &resolver).page_js;
    let want = "    Eldur: function (__eldurValue) { if (arguments.length) { Eldur_ = __eldurValue; } return Eldur_; }";
    assert!(js.contains(want), "{want} missing:\n{js}");
    assert!(
        !js.contains("    Eldur_: function"),
        "the window has no Eldur_:\n{js}"
    );
}

/// The lowering names the runtime `Eldur`, so a page's own binding of that
/// name would stand in for it wherever it is in scope. Every such binding, in
/// a classic script or a module at any depth, takes a name no script uses,
/// and so does each reference to it: shorthand properties keep their key,
/// imports and exports keep the name the modules share, and a bare name a
/// classic script's top-level `Eldur` answers follows it.
#[test]
fn a_page_binding_named_like_the_runtime_is_renamed() {
    let mut scripts = [
        classic(
            "a.js",
            "var Eldur_ = 0;\nfunction read(window, Eldur) { return [Eldur, { Eldur }, Eldur.x]; }\n\
             function take({ Eldur }, [Eldur2]) { ({ Eldur } = Eldur); }\n\
             function dflt({ Eldur = 1 }) { ({ Eldur = 2 } = {}); return Eldur; }\n\
             try {} catch (Eldur) { Eldur; }\nclass C { Eldur() { return this.Eldur; } }\n",
        ),
        classic("b.js", "var Eldur = 1;\n"),
        classic(
            "c.js",
            "Eldur += 1; console.log(typeof Eldur, window.Eldur);\n",
        ),
        module_script(
            "d.js",
            "const Eldur = 2;\nfunction inner() { let Eldur = 3; return Eldur; }\nexport { Eldur };\n",
        ),
    ];
    let freed = free_runtime_name(&mut scripts);
    assert!(freed.changed);
    assert_eq!(freed.global.as_deref(), Some("Eldur_2"));
    assert_eq!(
        scripts[0].source,
        "var Eldur_ = 0;\nfunction read(window, Eldur_2) { return [Eldur_2, { Eldur: Eldur_2 }, Eldur_2.x]; }\n\
         function take({ Eldur: Eldur_2 }, [Eldur2]) { ({ Eldur: Eldur_2 } = Eldur_2); }\n\
         function dflt({ Eldur: Eldur_2 = 1 }) { ({ Eldur: Eldur_2 = 2 } = {}); return Eldur_2; }\n\
         try {} catch (Eldur_2) { Eldur_2; }\nclass C { Eldur() { return this.Eldur; } }\n"
    );
    assert_eq!(scripts[1].source, "var Eldur_2 = 1;\n");
    assert_eq!(
        scripts[2].source,
        "Eldur_2 += 1; console.log(typeof Eldur_2, window.Eldur);\n"
    );
    assert_eq!(
        scripts[3].source,
        "const Eldur_2 = 2;\nfunction inner() { let Eldur_2 = 3; return Eldur_2; }\n\
         export { Eldur_2 as Eldur };\n"
    );
    // Across modules, the exported and imported name stays `Eldur`: an export
    // list keeps it with `as`, and so does an import; an exported declaration
    // loses its `export` to a list after it, with every name it declares.
    let imported = |name, source| ScriptInput {
        kind: ScriptKind::ImportedModule,
        ..module_script(name, source)
    };
    let mut modules = [
        imported(
            "f.js",
            "export const Eldur = 2, other = 3\nexport function inner(Eldur) { return Eldur; }\n\
             export { Eldur as alias };\nexport { Eldur as y } from \"./g.js\";\n",
        ),
        module_script(
            "h.js",
            "import { Eldur, other } from \"./f.js\";\nexport { Eldur };\nexport default Eldur;\n",
        ),
        imported(
            "i.js",
            "import Eldur from \"./g.js\";\nconsole.log(Eldur);\n",
        ),
        imported(
            "j.js",
            "export default function Eldur() { return Eldur; }\n",
        ),
        imported(
            "k.js",
            "export const { Eldur, b = Eldur } = o;\nexport class C {}\n",
        ),
        imported("l.js", "export class Eldur { m() { return Eldur; } }\n"),
        // A `var` declared again: its first declaration is outside the
        // export, which still exports every name it declares.
        imported("m.js", "var Eldur; export var Eldur = 7, other = 2;\n"),
        imported("n.js", "var other; export var Eldur = 7, other = 2;\n"),
    ];
    let freed = free_runtime_name(&mut modules);
    assert!(freed.changed);
    // No classic script declares one: the window has no `Eldur` of the page's.
    assert_eq!(freed.global, None);
    let sources: Vec<&str> = modules.iter().map(|m| m.source.as_str()).collect();
    assert_eq!(
        sources,
        [
            "const Eldur_ = 2, other = 3; export { Eldur_ as Eldur, other };\n\
             export function inner(Eldur_) { return Eldur_; }\n\
             export { Eldur_ as alias };\nexport { Eldur as y } from \"./g.js\";\n",
            "import { Eldur as Eldur_, other } from \"./f.js\";\nexport { Eldur_ as Eldur };\n\
             export default Eldur_;\n",
            "import Eldur_ from \"./g.js\";\nconsole.log(Eldur_);\n",
            "export default function Eldur_() { return Eldur_; }\n",
            "const { Eldur: Eldur_, b = Eldur_ } = o; export { Eldur_ as Eldur, b };\n\
             export class C {}\n",
            "class Eldur_ { m() { return Eldur_; } } export { Eldur_ as Eldur };\n",
            "var Eldur_; var Eldur_ = 7, other = 2; export { Eldur_ as Eldur, other };\n",
            "var other; var Eldur_ = 7, other = 2; export { Eldur_ as Eldur, other };\n",
        ]
    );
    // Written with an escape, the name is still the runtime's.
    let mut escaped = [classic(
        "g.js",
        "function f(\\u0045ldur) { window.q = 1; return \\u{45}ldur; }\n",
    )];
    assert!(free_runtime_name(&mut escaped).changed);
    assert_eq!(
        escaped[0].source,
        "function f(Eldur_) { window.q = 1; return Eldur_; }\n"
    );
    let mut none = [classic("e.js", "var Eldur2 = 1; window.Eldur = 2;\n")];
    assert!(!free_runtime_name(&mut none).changed);
    assert_eq!(none[0].source, "var Eldur2 = 1; window.Eldur = 2;\n");
}

/// A classic script's `var` that holds an element found by a static lookup
/// leaves page.js, its reads naming the element; the window's property of
/// that name is still the element, as `window.save` is in a browser, and a
/// write through the window gives the name nothing new to read.
#[test]
fn a_window_read_of_an_elided_element_var_is_the_element() {
    let resolver = FakeResolver::default().with_id("save", 1, "saveBtn", TargetKind::Button);
    let s = classic(
        "s.js",
        r#"
var save = document.getElementById("save");
save.textContent = "Kept";
console.log(window.save === save);
"#,
    );
    let out = run_rewrite_resolved(&[s], &resolver);
    assert!(
        !out.page_js.contains("var save"),
        "the lookup is elided: {}",
        out.page_js
    );
    insta::assert_snapshot!(out.page_js, @r#"
    .import "eldur_realm.js" as Eldur

    function __eldur_init(rootItem) {
        Eldur.init(rootItem || (typeof root !== "undefined" ? root : null));
        Eldur.declareWindowNames({
            save: function () { return Eldur.wrap(saveBtn); }
        });
        saveBtn.text = "Kept";
        console.log(Eldur.wrap(Eldur.window.save) === Eldur.wrap(saveBtn));
    }
    "#);
}
