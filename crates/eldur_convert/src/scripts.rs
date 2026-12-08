//! Steps 3 and 6: the page's scripts, the elements they address, and the
//! wiring of `page.js` into `Main.qml`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use eldur_css::StyleMap;
use eldur_dom::{Document, NodeId};
use eldur_js::{
    Analysis, DomQuery, DomResolver, ElementKey, ElementRef, JsOutput, QmlTarget, ScriptInput,
    ScriptKind, TargetKind,
};
use eldur_qml::{Member, Object};

use crate::Resources;
use crate::boxes::{describe, node_line};
use crate::diag::Diagnostics;
use crate::emit::{Form, Target};

mod frames;

/// The scripts of a page and what they refer to. The default is a page
/// without scripts.
#[derive(Default)]
pub(crate) struct Scripts {
    pub inputs: Vec<ScriptInput>,
    pub analysis: Analysis,
    /// `ElementKey` → node (keys are node indices; `NodeId` has no public
    /// constructor).
    keys: HashMap<u32, NodeId>,
    matches: HashMap<DomQuery, Vec<NodeId>>,
    /// Every element a script can reach statically.
    pub wanted: HashSet<NodeId>,
    pub(crate) gains: Gains,
    /// The static tables a script can reach into. See [`live_tables`].
    pub(crate) live_tables: HashSet<NodeId>,
    /// A `<details>` opens and closes by the runtime, script or no script.
    has_details: bool,
    /// Blocks a rule on a written attribute can hide or show: see
    /// `pipeline::displays_by_written_attributes`.
    pub(crate) attribute_displays: HashSet<NodeId>,
    /// Elements a script shows or hides that an author rule still hides with
    /// their own `display` and `hidden` attribute gone: see
    /// `eldur_css::rules_hide`.
    pub(crate) rules_hide: HashSet<NodeId>,
    /// What the stylesheets declare on the elements a script writes the
    /// display of and on their ancestors: see
    /// `eldur_css::sheet_custom_properties`.
    pub(crate) sheet_vars: HashMap<NodeId, BTreeMap<String, Option<String>>>,
}

impl Scripts {
    pub(crate) fn is_empty(&self) -> bool {
        self.inputs.is_empty() && !self.has_details
    }

    /// The elements a literal query finds.
    pub(crate) fn matches(&self, query: &DomQuery) -> &[NodeId] {
        self.matches.get(query).map_or(&[], Vec::as_slice)
    }

    /// The elements whose `style.display` or `hidden` a script writes, and
    /// those a rule on an attribute it writes can hide or show.
    pub(crate) fn display_writes(&self) -> HashSet<NodeId> {
        self.analysis
            .writes
            .iter()
            .filter(|(_, prop)| prop == "style.display" || prop == "hidden")
            .flat_map(|(q, _)| self.matches(q).iter().copied())
            .chain(self.attribute_displays.iter().copied())
            .collect()
    }

    /// The elements a script hears taps on: those a literal query's `click`
    /// listener names, and those with an `onclick` of their own. Under
    /// [`Analysis::dispatch_by_path`] a tap reaches them along the path from
    /// what it landed on, so none of them has a handler to be known by.
    pub(crate) fn tap_heard(&self, doc: &Document) -> HashSet<NodeId> {
        let by_attribute = self.keys.values().copied().filter(|&node| {
            doc.element(node)
                .is_some_and(|e| e.attr("onclick").is_some())
        });
        self.analysis
            .listened
            .iter()
            .filter(|(_, event)| event == "click")
            .flat_map(|(query, _)| self.matches(query).iter().copied())
            .chain(by_attribute)
            .collect()
    }

    /// The node of a key: `keys` holds handler-attribute elements, `wanted`
    /// everything scripts can reach.
    fn keys_to_node(&self, key: ElementKey) -> Option<NodeId> {
        self.wanted.iter().copied().find(|&n| key_of(n) == key)
    }
}

fn note_inline_listeners(doc: &Document, analysis: &mut Analysis) {
    for node in doc.descendants(doc.root()) {
        let Some(element) = doc.element(node) else {
            continue;
        };
        for attr in &element.attrs {
            if let Some(event) = attr.name.local.strip_prefix("on") {
                analysis.heard_events.insert(event.to_owned());
            }
        }
    }
}

/// What a page asks of the browser with no Qt Quick counterpart here. Said once
/// a page, and said plainly: the element itself goes on working as far as it can.
fn warn_of_what_has_no_counterpart(doc: &Document, analysis: &Analysis, diags: &mut Diagnostics) {
    const DRAG: [&str; 7] = [
        "drag",
        "dragend",
        "dragenter",
        "dragleave",
        "dragover",
        "dragstart",
        "drop",
    ];
    const SELECTION: [&str; 2] = ["selectstart", "selectionchange"];
    let hears = |events: &[&str]| events.iter().any(|e| analysis.heard_events.contains(*e));
    let with_attr = |name: &str, off: &str| {
        doc.descendants(doc.root()).find(|&node| {
            doc.element(node)
                .and_then(|e| e.attr(name))
                .is_some_and(|value| !value.eq_ignore_ascii_case(off))
        })
    };
    let draggable = with_attr("draggable", "false");
    if draggable.is_some() || hears(&DRAG) {
        diags.warning(
            "js",
            draggable.and_then(|node| node_line(doc, node)),
            "HTML drag and drop has no counterpart here: no drag starts and no drag event fires; \
             pointer events do work"
                .to_owned(),
        );
    }
    if let Some(node) = with_attr("contenteditable", "false") {
        diags.warning(
            "html",
            node_line(doc, node),
            "contenteditable is not converted: the element shows its content and cannot be edited"
                .to_owned(),
        );
    }
    if analysis.reads_text_selection || hears(&SELECTION) {
        diags.warning(
            "js",
            None,
            "a script reads the text selection, which the converted page does not have outside \
             of its fields"
                .to_owned(),
        );
    }
}

/// Reads the modules the scripts import, and those they import in turn, as a
/// browser fetches a module graph: each specifier that names a path, against
/// the importing file, or against the page for an inline script or a handler.
/// Each file becomes one [`ScriptKind::ImportedModule`] however many import
/// it, and every importer is told what its specifiers named
/// ([`ScriptInput::imports`]), a file that could not be read included, so the
/// rewrite links what was read rather than guessing again.
fn read_imported_modules(
    inputs: &mut Vec<ScriptInput>,
    files: &mut HashSet<String>,
    url: &str,
    resources: &mut dyn Resources,
) {
    let mut asked: HashMap<(String, String), Option<String>> = HashMap::new();
    let mut next = 0;
    while next < inputs.len() {
        let importer = next;
        next += 1;
        let base = if files.contains(&inputs[importer].name) {
            inputs[importer].name.clone()
        } else {
            url.to_owned()
        };
        let mut imports = Vec::new();
        for spec in eldur_js::module_requests(&inputs[importer]) {
            if !eldur_js::is_path_specifier(&spec) {
                continue;
            }
            let key = (base.clone(), spec.clone());
            let resolved = if let Some(found) = asked.get(&key) {
                found.clone()
            } else {
                let found = resources.read(&spec, &base).map(|resource| {
                    if !inputs
                        .iter()
                        .any(|i| i.kind.is_module() && i.name == resource.resolved)
                    {
                        files.insert(resource.resolved.clone());
                        inputs.push(ScriptInput {
                            source: String::from_utf8_lossy(&resource.bytes).into_owned(),
                            name: resource.resolved.clone(),
                            kind: ScriptKind::ImportedModule,
                            line_offset: 1,
                            imports: Vec::new(),
                        });
                    }
                    resource.resolved
                });
                asked.insert(key, found.clone());
                found
            };
            imports.push((spec, resolved));
        }
        inputs[importer].imports = imports;
    }
}

/// Whether `<body on<event>>` sets the window's handler: HTML's
/// window-reflecting body element event handlers and `WindowEventHandlers`.
fn reflects_window(event: &str) -> bool {
    matches!(
        event,
        "blur"
            | "error"
            | "focus"
            | "load"
            | "resize"
            | "scroll"
            | "afterprint"
            | "beforeprint"
            | "beforeunload"
            | "hashchange"
            | "languagechange"
            | "message"
            | "messageerror"
            | "offline"
            | "online"
            | "pagehide"
            | "pageshow"
            | "popstate"
            | "rejectionhandled"
            | "storage"
            | "unhandledrejection"
            | "unload"
    )
}

/// Collects `<script>`s and `on*` attributes in document order, the modules
/// they import, and runs the analysis.
pub(crate) fn collect(
    doc: &Document,
    url: &str,
    resources: &mut dyn Resources,
    diags: &mut Diagnostics,
) -> Scripts {
    let mut inputs = Vec::new();
    // The scripts that are files, whose imports resolve beside them; the rest
    // (inline scripts, handlers) resolve theirs against the page.
    let mut files: HashSet<String> = HashSet::new();
    let mut keys = HashMap::new();
    let mut inline = 0;
    // A `src` resolves against `<base href>` as a style sheet's does.
    let base_href = eldur_css::document_base_href(doc);
    for node in doc.descendants(doc.root()) {
        let Some(element) = doc.element(node) else {
            continue;
        };
        let line = node_line(doc, node);
        for attr in &element.attrs {
            let name: &str = &attr.name.local;
            if let Some(event) = name.strip_prefix("on")
                && !event.is_empty()
                && element.is_html()
            {
                let kind = if matches!(element.local_name(), "body" | "frameset")
                    && reflects_window(event)
                {
                    ScriptKind::WindowHandlerAttribute {
                        event: event.to_owned(),
                    }
                } else {
                    let key = key_of(node);
                    keys.insert(key.0, node);
                    ScriptKind::HandlerAttribute {
                        element: key,
                        event: event.to_owned(),
                    }
                };
                inputs.push(ScriptInput {
                    source: attr.value.clone(),
                    name: format!("{name} of {}", describe(doc, node)),
                    kind,
                    line_offset: line.unwrap_or(1),
                    imports: Vec::new(),
                });
            }
        }
        if element.local_name() != "script" || !element.is_html() {
            continue;
        }
        let kind = match element.attr("type").map(|t| t.trim().to_ascii_lowercase()) {
            None => ScriptKind::Classic,
            Some(t) if t.is_empty() || is_javascript_mime(&t) => ScriptKind::Classic,
            Some(t) if t == "module" => ScriptKind::Module,
            // Data blocks (`application/json`, templates) are not run.
            Some(_) => continue,
        };
        match element.attr("src") {
            Some(src) => {
                match resources.read(&eldur_css::resolve_url(base_href.as_deref(), src), url) {
                    Some(resource) => {
                        files.insert(resource.resolved.clone());
                        inputs.push(ScriptInput {
                            source: String::from_utf8_lossy(&resource.bytes).into_owned(),
                            name: resource.resolved,
                            kind,
                            line_offset: 1,
                            imports: Vec::new(),
                        });
                    }
                    None => diags.error(
                        "js",
                        line,
                        format!(
                            "script `{}` could not be read; it is skipped",
                            eldur_css::quoted_reference(src)
                        ),
                    ),
                }
            }
            None => {
                inline += 1;
                let source = doc.text_content(node);
                // What it writes was parsed with the page
                // (`expand_document_writes`, which this test matches).
                if kind == ScriptKind::Classic && eldur_js::written_markup(&source).is_some() {
                    continue;
                }
                inputs.push(ScriptInput {
                    source,
                    name: format!("inline script #{inline}"),
                    kind,
                    line_offset: line.unwrap_or(1),
                    imports: Vec::new(),
                });
            }
        }
    }

    // What the page's frames can load is handed to the runtime first.
    let frame_inputs = frames::inputs(doc, url, base_href.as_deref(), resources, &inputs);
    inputs.splice(0..0, frame_inputs);

    read_imported_modules(&mut inputs, &mut files, url, resources);

    // Before anything is read off the scripts: each pass after writes the
    // runtime's name into them.
    let freed = eldur_js::free_runtime_name(&mut inputs);
    let mut analysis = eldur_js::analyze(&inputs);
    let ids: std::collections::BTreeSet<String> = doc
        .descendants(doc.root())
        .filter_map(|n| doc.element(n)?.attr("id").map(str::to_owned))
        .collect();
    if eldur_js::resolve_named_elements(&mut inputs, &ids, &analysis) {
        analysis = eldur_js::analyze(&inputs);
    }
    analysis.renamed_runtime_global = freed.global;
    note_inline_listeners(doc, &mut analysis);
    // Its controls are held by the attribute, which only the runtime turns back.
    if doc.descendants(doc.root()).any(|node| {
        doc.element(node)
            .is_some_and(|e| e.local_name() == "fieldset" && e.attr("disabled").is_some())
    }) {
        analysis.reads_attributes = true;
        analysis.runtime_dom = true;
    }
    let has_details = doc.descendants(doc.root()).any(|node| {
        doc.element(node)
            .is_some_and(|e| e.local_name() == "details")
    });
    if has_details {
        analysis.runtime_dom = true;
    }
    warn_of_what_has_no_counterpart(doc, &analysis, diags);
    let mut matches = HashMap::new();
    let mut wanted: HashSet<NodeId> = keys.values().copied().collect();
    // A query by id for every name a script assigns, most matching nothing:
    // one walk answers them all.
    let by_id = doc.elements_by_id();
    for query in &analysis.queries {
        let found = resolve(doc, &by_id, query, diags);
        wanted.extend(found.iter().copied());
        matches.insert(query.clone(), found);
    }
    // Assigning text removes what was inside, and with it what lookups find.
    let empties_elements = analysis.text_writes.iter().any(|write| match write {
        ElementRef::Query(query) => matches.get(query).is_some_and(|found: &Vec<NodeId>| {
            found
                .iter()
                .any(|&n| doc.element_children(n).next().is_some())
        }),
        _ => false,
    });
    if empties_elements {
        analysis.mark_all_queries_live();
    }
    // An image's box holds no `Text` a static write could name; the runtime
    // keeps the text an `<img>` is given, as a node it never draws.
    let writes_into_images = analysis.text_writes.iter().any(|write| match write {
        ElementRef::Query(query) => matches.get(query).is_some_and(|found: &Vec<NodeId>| {
            found
                .iter()
                .any(|&n| doc.element(n).is_some_and(|e| e.local_name() == "img"))
        }),
        _ => false,
    });
    if writes_into_images {
        analysis.runtime_dom = true;
    }
    // Page code reaches the document only through the realm
    // (`docs/spec/script-worker.md`): every query is the runtime's to answer,
    // and every listener hears its events through the realm's dispatch. What
    // the elements carry for the runtime (`runtime_dom`) still follows what the
    // scripts do with them.
    if !inputs.is_empty() {
        analysis.send_all_queries_to_runtime();
        analysis.dispatch_by_path = true;
        if can_hear_another_element(doc, &analysis, &matches, &keys) {
            analysis.runtime_dom = true;
        }
    }
    if analysis.walks_document {
        wanted.extend(
            doc.descendants(doc.root())
                .filter(|&n| doc.element(n).is_some()),
        );
    }
    if analysis.reads_style_sheets {
        // A sheet is the element's only while its `type` is CSS's, and
        // carries its `media` and `title`.
        analysis.reads_attributes = true;
        wanted.extend(doc.descendants(doc.root()).filter(|&n| {
            doc.element(n)
                .is_some_and(|e| e.is_html() && e.local_name() == "style")
        }));
    }
    let live_tables = live_tables(doc, &inputs, &wanted);
    for &table in &live_tables {
        wanted.extend(doc.descendants(table).filter(|&n| {
            doc.element(n)
                .is_some_and(|e| is_table_part(e.local_name()))
        }));
    }
    if !live_tables.is_empty() {
        analysis.runtime_dom = true;
        analysis.static_tables = true;
    }
    // A listener anywhere hears a textarea's keys and focus: its TextArea has to
    // be what holds the name, not a ScrollView around it, which keys never reach.
    if analysis.hears_unnamed_events || !analysis.heard_events.is_empty() {
        wanted.extend(text_areas(doc));
    }
    let gains = Gains::of(doc, &analysis, &matches, &wanted);
    // The margins around what a `<details>` folds follow its `visible` (#70),
    // so each has an item of its own. A script or style it holds never
    // renders, so it needs none.
    if has_details {
        wanted.extend(
            doc.descendants(doc.root())
                .filter(|&n| details_fold(doc, n).is_some() && crate::boxes::renders_ever(doc, n)),
        );
    }
    Scripts {
        inputs,
        analysis,
        keys,
        matches,
        wanted,
        gains,
        live_tables,
        has_details,
        attribute_displays: HashSet::new(),
        rules_hide: HashSet::new(),
        sheet_vars: HashMap::new(),
    }
}

/// Whether `node` is one of the blocks a `<details>` folds away while it is
/// closed, and if so whether that `<details>` is open as the page loads: every
/// child element but its first `<summary>`, which the runtime shows and hides
/// as it opens and closes.
pub(crate) fn details_fold(doc: &Document, node: NodeId) -> Option<bool> {
    let element = doc.element(node)?;
    let parent = doc.parent(node)?;
    let details = doc.element(parent)?;
    if details.local_name() != "details" || !details.is_html() {
        return None;
    }
    if element.local_name() == "summary"
        && doc
            .element_children(parent)
            .find(|&k| doc.element(k).is_some_and(|e| e.local_name() == "summary"))
            == Some(node)
    {
        return None;
    }
    Some(details.attr("open").is_some())
}

fn is_table_part(tag: &str) -> bool {
    matches!(
        tag,
        "caption" | "colgroup" | "col" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th"
    )
}

/// The tables whose structure is made of objects, for scripts to walk and
/// move: those a query finds, or finds something in, and on a page whose
/// scripts talk about table parts at all, every one, since walking the tree or
/// an event's target reaches them with no query to see. The rest stay one
/// `GridLayout`, as a page that leaves its tables alone needs nothing more.
fn live_tables(
    doc: &Document,
    inputs: &[ScriptInput],
    wanted: &HashSet<NodeId>,
) -> HashSet<NodeId> {
    const WORDS: &[&str] = &[
        "tr",
        "td",
        "th",
        "tbody",
        "thead",
        "tfoot",
        "TR",
        "TD",
        "TH",
        "TBODY",
        "THEAD",
        "TFOOT",
        "rows",
        "cells",
        "tBodies",
        "tHead",
        "tFoot",
        "insertRow",
        "deleteRow",
        "insertCell",
        "deleteCell",
        "rowIndex",
        "sectionRowIndex",
        "cellIndex",
        "createTBody",
        "createTHead",
    ];
    let named = inputs.iter().any(|input| {
        input
            .source
            .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '$')
            .any(|word| WORDS.contains(&word))
    });
    doc.descendants(doc.root())
        .filter(|&n| {
            doc.element(n).is_some_and(|e| e.local_name() == "table")
                && (named || doc.descendants(n).any(|d| wanted.contains(&d)))
        })
        .collect()
}

/// The boxes a script may put block children in. An element's form follows
/// what it holds in the document, so one that holds no blocks there needs a
/// layout of its own for them.
#[derive(Debug, Default)]
pub(crate) struct Gains {
    /// Named by a script's query, or looked up and handed on where analysis
    /// cannot follow.
    pub(crate) nodes: HashSet<NodeId>,
    /// A script inserts into something it finds at run time, which may be
    /// any empty element.
    pub(crate) any_empty: bool,
}

impl Gains {
    fn of(
        doc: &Document,
        analysis: &eldur_js::Analysis,
        matches: &HashMap<DomQuery, Vec<NodeId>>,
        wanted: &HashSet<NodeId>,
    ) -> Self {
        let mut receivers: Vec<&ElementRef> = analysis
            .created
            .iter()
            .filter(|e| !crate::emit::templates::stays_inline(&e.tag))
            .flat_map(|e| &e.parents)
            .collect();
        receivers.extend(&analysis.opaque_inserts);
        let mut gains = Self::default();
        for receiver in receivers {
            match receiver {
                ElementRef::Query(query) => {
                    gains
                        .nodes
                        .extend(matches.get(query).into_iter().flatten().copied());
                }
                ElementRef::Unknown => gains.any_empty = true,
                ElementRef::Created(_) => {}
            }
        }
        if gains.any_empty {
            gains.nodes.extend(
                wanted
                    .iter()
                    .copied()
                    .filter(|&n| doc.element_children(n).next().is_none()),
            );
        }
        gains
    }
}

/// What a person does that no signal of a QML item says, or says in the wrong
/// order: only the runtime's input layer can tell these, and it reaches the
/// listeners by path.
fn heard_at_the_layer(event: &str) -> bool {
    event.starts_with("pointer")
        || event.starts_with("mouse")
        || event.starts_with("drag")
        || matches!(
            event,
            "auxclick"
                | "beforeinput"
                | "beforetoggle"
                | "cancel"
                | "close"
                | "contextmenu"
                | "dblclick"
                | "focusin"
                | "focusout"
                | "gotpointercapture"
                | "invalid"
                | "keypress"
                | "lostpointercapture"
                | "reset"
                | "select"
                | "toggle"
                | "wheel"
        )
}

/// A listener on an element with elements inside hears events that started on
/// them; `submit` starts at the form that has the listener. A listener no query
/// names may be anywhere. A page with neither keeps its handlers in QML.
fn can_hear_another_element(
    doc: &Document,
    analysis: &eldur_js::Analysis,
    matches: &HashMap<DomQuery, Vec<NodeId>>,
    keys: &HashMap<u32, NodeId>,
) -> bool {
    let nests = |node: &NodeId| doc.element_children(*node).next().is_some();
    let delegates = |event: &str| event != "submit" && eldur_js::bubbles(event);
    analysis.listens_unresolved
        || analysis
            .listened
            .iter()
            .any(|(_, event)| heard_at_the_layer(event))
        || analysis.listened.iter().any(|(query, event)| {
            delegates(event) && matches.get(query).is_some_and(|f| f.iter().any(nests))
        })
        || keys.values().any(|node| {
            nests(node)
                && doc.element(*node).is_some_and(|e| {
                    e.attrs.iter().any(|a| {
                        let name: &str = &a.name.local;
                        name.strip_prefix("on").is_some_and(delegates)
                    })
                })
        })
}

fn key_of(node: NodeId) -> ElementKey {
    ElementKey(u32::try_from(node.index()).unwrap_or(u32::MAX))
}

/// The JavaScript MIME type essence strings (HTML §8.1.1 "JavaScript MIME
/// type"), the only `type`s a browser runs as classic scripts.
fn is_javascript_mime(t: &str) -> bool {
    let essence = t.split(';').next().unwrap_or("").trim();
    matches!(
        essence,
        "text/javascript"
            | "application/javascript"
            | "application/ecmascript"
            | "application/x-ecmascript"
            | "application/x-javascript"
            | "text/ecmascript"
            | "text/javascript1.0"
            | "text/javascript1.1"
            | "text/javascript1.2"
            | "text/javascript1.3"
            | "text/javascript1.4"
            | "text/javascript1.5"
            | "text/jscript"
            | "text/livescript"
            | "text/x-ecmascript"
            | "text/x-javascript"
    )
}

/// Elements whose content the HTML tokenizer reads as text, so a `<script`
/// in it starts no script.
const RAW_TEXT: &[&str] = &[
    "script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes", "noscript",
];

/// The page with what each of its classic scripts that only writes fixed
/// markup (`document.write('…')`) writes, put right after that script's end
/// tag, where the browser's parser reads it. The script keeps its text;
/// [`collect`] does not run it again. `None` when no script does that.
pub(crate) fn expand_document_writes(html: &str) -> Option<String> {
    // ASCII lowering keeps every byte offset.
    let lower = html.to_ascii_lowercase();
    let mut out = String::new();
    let mut copied = 0usize;
    let mut at = 0usize;
    while let Some(found) = lower[at..].find('<') {
        let lt = at + found;
        if lower[lt..].starts_with("<!--") {
            at = lower[lt + 4..]
                .find("-->")
                .map_or(html.len(), |e| lt + 4 + e + 3);
            continue;
        }
        let name_len = lower[lt + 1..]
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
            .count();
        let name = &lower[lt + 1..lt + 1 + name_len];
        at = lt + 1;
        let Some(&raw) = RAW_TEXT.iter().find(|&&t| t == name) else {
            continue;
        };
        let Some(tag_end) = start_tag_end(html, lt + 1 + name_len) else {
            break;
        };
        let close = format!("</{raw}");
        let content_end = lower[tag_end..]
            .match_indices(&close)
            .map(|(i, _)| tag_end + i)
            .find(|&i| {
                lower[i + close.len()..]
                    .bytes()
                    .next()
                    .is_none_or(|b| b.is_ascii_whitespace() || b == b'/' || b == b'>')
            })
            .unwrap_or(html.len());
        let end_tag_end = lower[content_end..]
            .find('>')
            .map_or(html.len(), |e| content_end + e + 1);
        at = end_tag_end;
        if raw != "script" || !runs_as_classic_script(&html[lt + 1 + name_len..tag_end]) {
            continue;
        }
        if let Some(markup) = eldur_js::written_markup(&html[tag_end..content_end]) {
            out.push_str(&html[copied..end_tag_end]);
            out.push_str(&markup);
            copied = end_tag_end;
        }
    }
    if copied == 0 {
        return None;
    }
    out.push_str(&html[copied..]);
    Some(out)
}

/// Where the start tag whose attributes begin at `from` ends, past its `>`:
/// a `>` in a quoted value is part of the value.
fn start_tag_end(html: &str, from: usize) -> Option<usize> {
    let mut quote = None;
    for (i, c) in html[from..].char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '>') => return Some(from + i + 1),
            _ => {}
        }
    }
    None
}

/// Whether a `<script>` with these attributes runs inline as a classic
/// script: no `src`, and no `type` or a JavaScript one.
fn runs_as_classic_script(attrs: &str) -> bool {
    let mut src = false;
    let mut ty = None;
    let bytes = attrs.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() || bytes[i] == b'/' || bytes[i] == b'>' {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && !matches!(bytes[i], b'=' | b'>' | b'/')
        {
            i += 1;
        }
        let name = attrs[start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                let vstart = i + 1;
                i = vstart;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                value = attrs[vstart..i.min(bytes.len())].to_owned();
                i += 1;
            } else {
                let vstart = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                value = attrs[vstart..i].to_owned();
            }
        }
        match name.as_str() {
            "src" => src = true,
            "type" if ty.is_none() => ty = Some(value),
            _ => {}
        }
    }
    !src && ty.is_none_or(|t| {
        let t = t.trim().to_ascii_lowercase();
        t.is_empty() || is_javascript_mime(&t)
    })
}

fn resolve(
    doc: &Document,
    by_id: &HashMap<&str, NodeId>,
    query: &DomQuery,
    diags: &mut Diagnostics,
) -> Vec<NodeId> {
    let (text, first_only) = match query {
        DomQuery::ById(id) => return by_id.get(id.as_str()).copied().into_iter().collect(),
        DomQuery::Selector(s) => (s, true),
        DomQuery::SelectorAll(s) => (s, false),
    };
    let Some(mut found) = eldur_css::query_selector_all(doc, text) else {
        diags.warning(
            "js",
            None,
            format!("selector `{text}` does not parse; a browser would throw here"),
        );
        return Vec::new();
    };
    if first_only {
        found.truncate(1);
    }
    found
}

/// Maps queries to the ids the emitter gave their elements.
pub(crate) struct Resolver<'a> {
    scripts: &'a Scripts,
    targets: &'a BTreeMap<NodeId, Target>,
    inline_covered: &'a std::collections::BTreeSet<NodeId>,
    generated_text: bool,
}

/// The root property that holds an inline node with a handler attribute.
const INLINE_NODE_PREFIX: &str = "eldurNode";

impl<'a> Resolver<'a> {
    pub(crate) fn new(
        scripts: &'a Scripts,
        targets: &'a BTreeMap<NodeId, Target>,
        inline_covered: &'a std::collections::BTreeSet<NodeId>,
    ) -> Self {
        Self {
            scripts,
            targets,
            inline_covered,
            generated_text: false,
        }
    }

    /// The page has `::before` or `::after` text the runtime follows.
    pub(crate) fn with_generated_text(mut self, generated_text: bool) -> Self {
        self.generated_text = generated_text;
        self
    }

    fn target(&self, node: NodeId) -> Option<QmlTarget> {
        self.targets.get(&node).map(|t| QmlTarget {
            key: key_of(node),
            qml_id: t.qml_id.clone(),
            kind: t.kind,
        })
    }
}

impl DomResolver for Resolver<'_> {
    fn text_has_generated_parts(&self) -> bool {
        self.generated_text
    }

    // Page code is the realm's (`docs/spec/script-worker.md`).
    fn names_items(&self) -> bool {
        false
    }

    fn resolve(&self, query: &DomQuery) -> Vec<QmlTarget> {
        if self.scripts.analysis.live_queries.contains(query) {
            return Vec::new();
        }
        let Some(nodes) = self.scripts.matches.get(query) else {
            return Vec::new();
        };
        // An inline element has no object to name, only a node the runtime makes.
        // A list without it would be a wrong answer, so the runtime's query answers.
        if nodes
            .iter()
            .any(|n| !self.targets.contains_key(n) && self.inline_covered.contains(n))
        {
            return Vec::new();
        }
        nodes.iter().filter_map(|&n| self.target(n)).collect()
    }

    fn element(&self, key: ElementKey) -> Option<QmlTarget> {
        let node = *self.scripts.keys.get(&key.0)?;
        self.target(node).or_else(|| {
            // No object of its own: its node is found when the page starts.
            (self.scripts.analysis.dispatch_by_path && self.inline_covered.contains(&node)).then(
                || QmlTarget {
                    key,
                    qml_id: format!("{INLINE_NODE_PREFIX}{}", key.0),
                    kind: TargetKind::Box,
                },
            )
        })
    }
}

/// Reports elements scripts refer to that got no QML object.
pub(crate) fn report_missing(
    doc: &Document,
    scripts: &Scripts,
    targets: &BTreeMap<NodeId, Target>,
    inline_covered: &std::collections::BTreeSet<NodeId>,
    diags: &mut Diagnostics,
) {
    let mut missing: Vec<NodeId> = scripts
        .wanted
        .iter()
        .copied()
        .filter(|n| !targets.contains_key(n) && !inline_covered.contains(n))
        .collect();
    missing.sort_by_key(|n| n.index());
    for node in missing {
        diags.warning(
            "js",
            node_line(doc, node),
            format!(
                "{} is used by a script but has no QML object of its own (inline, hidden or not converted); script access to it does nothing",
                describe(doc, node)
            ),
        );
    }
}

/// Declares `cls_<s>` on each static element a script writes classes on,
/// so the runtime's class changes reach QML, and reports classes that share
/// one property.
pub(crate) fn declare_classes(
    root: &mut Object,
    doc: &Document,
    scripts: &Scripts,
    targets: &BTreeMap<NodeId, Target>,
    diags: &mut Diagnostics,
) {
    let writes = &scripts.analysis.class_writes;
    let mut by_node: BTreeMap<NodeId, BTreeSet<String>> = BTreeMap::new();
    for write in writes {
        let ElementRef::Query(query) = &write.target else {
            // Created elements get theirs in their templates; elements a
            // script reaches without a literal query are found from the
            // style sheet once classes are styled (dynamic-styles §5.1).
            continue;
        };
        for node in scripts.matches.get(query).into_iter().flatten() {
            by_node
                .entry(*node)
                .or_default()
                .extend(write.names.iter().cloned());
        }
    }
    for (node, classes) in &by_node {
        let Some(target) = targets.get(node) else {
            continue;
        };
        if let Some(obj) = find_mut(root, &target.qml_id) {
            crate::metadata::declare_classes(obj, doc, *node, classes);
        }
    }
    let names = writes
        .iter()
        .flat_map(|w| w.names.iter().map(String::as_str));
    for (prop, classes) in crate::metadata::collisions(names) {
        let list: Vec<String> = classes.iter().map(|c| format!("`{c}`")).collect();
        let line = writes
            .iter()
            .find(|w| w.names.iter().any(|n| classes.contains(n.as_str())))
            .and_then(|w| w.line);
        diags.info(
            "js",
            line,
            format!(
                "classes {} all map to `{prop}`, so QML cannot tell them apart",
                list.join(" and ")
            ),
        );
    }
}

/// Adds the signal handlers of `js.bindings` to the objects they target.
pub(crate) fn wire(
    root: &mut Object,
    js: &JsOutput,
    forms: &BTreeMap<NodeId, Form>,
    scripts: &Scripts,
    (doc, styles): (&Document, &StyleMap),
    diags: &mut Diagnostics,
) -> Vec<String> {
    if scripts.analysis.dispatch_by_path {
        return wire_by_path(root, js, forms, scripts);
    }
    for binding in &js.bindings {
        let id = &binding.target.qml_id;
        let call = |event: &str, arg: &str| {
            let fire = format!(
                "Page.{}(Eldur.event({event:?}, {id}, {arg}));",
                binding.function
            );
            if js.redispatching_slots.contains(&binding.function) {
                format!("if (!Eldur.connected({id}, {event:?})) {{ {fire} }}")
            } else {
                fire
            }
        };
        let event = binding.event.as_str();
        if event == "submit" {
            let form = scripts
                .keys_to_node(binding.target.key)
                .and_then(|n| forms.get(&n));
            let submitters = form.map_or(0, |f| f.accepting.len() + f.submitters.len());
            if submitters == 0 {
                diags.warning(
                    "js",
                    None,
                    format!("`submit` listeners on `{id}` have no field or button to fire them"),
                );
            }
            if let Some(form) = form {
                for (ids, signal) in [
                    (&form.accepting, "onAccepted"),
                    (&form.submitters, "onClicked"),
                ] {
                    for submitter in ids {
                        if let Some(obj) = find_mut(root, submitter) {
                            add_handler(obj, signal, &[], vec![call("submit", "null")]);
                        }
                    }
                }
            }
            continue;
        }
        let Some(obj) = find_mut(root, id) else {
            diags.error(
                "qml",
                None,
                format!("event binding targets `{id}`, which is not in Main.qml"),
            );
            continue;
        };
        let handler = signal_for(&obj.type_name, event);
        match (event, handler) {
            ("click", None) => {
                let mut tap = Object::new("TapHandler");
                tap.members.push(Member::Handler {
                    name: "onTapped".to_owned(),
                    params: vec!["eventPoint".to_owned(), "button".to_owned()],
                    body: vec![call("click", "eventPoint")],
                });
                obj.push_child(tap);
                if let Some(node) = scripts.keys_to_node(binding.target.key) {
                    crate::emit::describe_interactive(obj, doc, styles, node, diags);
                }
            }
            ("keydown" | "keyup", _) => {
                let name = if event == "keydown" {
                    "Keys.onPressed"
                } else {
                    "Keys.onReleased"
                };
                // Qt accepts a key event with a handler unless told not to,
                // and an accepted key never reaches the field's own editing.
                add_handler(
                    obj,
                    name,
                    &["event"],
                    vec![
                        format!("const dom = Eldur.event({event:?}, {id}, event);"),
                        format!("Page.{}(dom);", binding.function),
                        "event.accepted = dom.defaultPrevented;".to_owned(),
                    ],
                );
            }
            ("focus" | "focusin" | "blur" | "focusout", _) => {
                let body = if matches!(event, "focus" | "focusin") {
                    format!("if (activeFocus) {{ {} }}", call(event, "null"))
                } else {
                    format!(
                        "if (!activeFocus) {{ Eldur.whenBlurred({id}, {event:?}, function() {{ {} }}); }}",
                        call(event, "null")
                    )
                };
                add_handler(obj, "onActiveFocusChanged", &[], vec![body]);
            }
            // A file input's come from the runtime: its `input` and
            // `change` once it has read the files, its `click` before it
            // opens the dialog, which a listener may cancel. A slot that
            // hands the event on is no listener: the script added the
            // listeners with `Eldur.listen` itself, and the slot would hand
            // the event to itself again.
            ("input" | "change" | "click", _)
                if binding.target.kind == TargetKind::File
                    && js.redispatching_slots.contains(&binding.function) => {}
            ("input" | "change" | "click", _) if binding.target.kind == TargetKind::File => {
                add_handler(
                    obj,
                    "Component.onCompleted",
                    &[],
                    vec![format!(
                        "Eldur.listen({id}, {event:?}, Page.{});",
                        binding.function
                    )],
                )
            }
            // These wait for the next frame, which only the runtime keeps.
            (
                "scroll" | "transitionrun" | "transitionstart" | "transitionend"
                | "transitioncancel" | "animationstart" | "animationiteration" | "animationend"
                | "animationcancel",
                _,
            ) => add_handler(
                obj,
                "Component.onCompleted",
                &[],
                vec![format!(
                    "Eldur.listen({id}, {event:?}, Page.{});",
                    binding.function
                )],
            ),
            (_, Some(signal)) => {
                let mut body = call(event, "null");
                // TextArea has no "edited by the user" signal.
                if signal == "onTextChanged" {
                    body = format!("if (activeFocus) {{ {body} }}");
                }
                if signal == "onPressedChanged" {
                    body = format!("if (!pressed) {{ {body} }}");
                }
                add_handler(obj, signal, &[], vec![body]);
            }
            (other, None) => diags.warning(
                "js",
                None,
                format!("`{other}` listeners on `{id}` are not wired to QML yet"),
            ),
        }
    }
    Vec::new()
}

/// `wire` for a page whose listeners all go through the runtime's dispatch:
/// `Eldur.listen` connects what it can, so only keys and a form's submit, which
/// it cannot, get a QML handler. Attribute handlers join as `onX` before any
/// script runs; returns those lines, for the root's `Component.onCompleted`.
fn wire_by_path(
    root: &mut Object,
    js: &JsOutput,
    forms: &BTreeMap<NodeId, Form>,
    scripts: &Scripts,
) -> Vec<String> {
    let mut start = Vec::new();
    let mut attributes = Vec::new();
    let mut keys: BTreeSet<(String, &str)> = BTreeSet::new();
    let mut inline_nodes = BTreeSet::new();
    for binding in &js.bindings {
        let id = &binding.target.qml_id;
        let event = binding.event.as_str();
        if let Some(key) = id.strip_prefix(INLINE_NODE_PREFIX)
            && inline_nodes.insert(id.clone())
        {
            root.members.push(Member::PropertyDecl {
                ty: "var".to_owned(),
                name: id.clone(),
                value: None,
                readonly: false,
                required: false,
            });
            start.push(format!("{id} = Eldur.inlineNode({key});"));
        }
        let bound = matches!(event, "keydown" | "keyup" | "submit");
        if !js.redispatching_slots.contains(&binding.function) {
            attributes.push(format!(
                "{{ item: {id}, type: {event:?}, name: {:?}, bound: {bound} }}",
                binding.function
            ));
        }
        if event == "submit" {
            let form = scripts
                .keys_to_node(binding.target.key)
                .and_then(|n| forms.get(&n));
            if let Some(form) = form {
                for (ids, signal) in [
                    (&form.accepting, "onAccepted"),
                    (&form.submitters, "onClicked"),
                ] {
                    for submitter in ids {
                        if let Some(obj) = find_mut(root, submitter) {
                            let fire = format!("Eldur.fire({id}, \"submit\", null);");
                            add_handler(obj, signal, &[], vec![fire]);
                        }
                    }
                }
            }
        } else if bound {
            keys.insert((id.clone(), event));
        }
    }
    // By name, from the table page.js handed the realm as it loaded
    // (`__eldur_handlers`): no function crosses from Main.qml
    // (docs/spec/script-worker.md, The membrane). `bound`: an event QML
    // delivers itself, a key or a form's submit.
    if !attributes.is_empty() {
        start.push(format!(
            "Eldur.handlerAttributes(Page.__eldur_handlers, [{}]);",
            attributes.join(", ")
        ));
    }
    // A form with no listener of its own starts the path of its submit too.
    if scripts.analysis.may_hear("submit") {
        let heard: BTreeSet<NodeId> = js
            .bindings
            .iter()
            .filter(|b| b.event == "submit")
            .filter_map(|b| scripts.keys_to_node(b.target.key))
            .collect();
        for (_, form) in forms.iter().filter(|(n, _)| !heard.contains(n)) {
            for (ids, signal) in [
                (&form.accepting, "onAccepted"),
                (&form.submitters, "onClicked"),
            ] {
                for submitter in ids {
                    if let Some(obj) = find_mut(root, submitter) {
                        let fire = format!("Eldur.fireSubmit({submitter});");
                        add_handler(obj, signal, &[], vec![fire]);
                    }
                }
            }
        }
    }
    // A control with no listener of its own starts the key's path too.
    for event in ["keydown", "keyup"] {
        if scripts.analysis.may_hear(event) {
            let mut ids = Vec::new();
            control_ids(root, &mut ids);
            keys.extend(ids.into_iter().map(|id| (id, event)));
        }
    }
    for (id, event) in keys {
        let Some(obj) = find_mut(root, &id) else {
            continue;
        };
        let name = if event == "keydown" {
            "Keys.onPressed"
        } else {
            "Keys.onReleased"
        };
        add_handler(
            obj,
            name,
            &["event"],
            vec![format!(
                "event.accepted = !Eldur.fire({id}, {event:?}, event);"
            )],
        );
    }
    if !start.is_empty() {
        start.insert(0, format!("Eldur.init({});", crate::emit::units::ROOT_ID));
    }
    start
}

/// A template's control has the key path a written one gets from `wire`.
pub(crate) fn hook_template_keys(obj: &mut Object, scripts: &Scripts) {
    for (event, name) in [("keydown", "Keys.onPressed"), ("keyup", "Keys.onReleased")] {
        if !scripts.analysis.may_hear(event) {
            continue;
        }
        let mut ids = Vec::new();
        control_ids(obj, &mut ids);
        for id in ids {
            if let Some(control) = find_mut(obj, &id) {
                add_handler(
                    control,
                    name,
                    &["event"],
                    vec![format!(
                        "event.accepted = !Eldur.fire({id}, {event:?}, event);"
                    )],
                );
            }
        }
    }
}

pub(crate) fn text_areas(doc: &Document) -> impl Iterator<Item = NodeId> + '_ {
    doc.descendants(doc.root())
        .filter(|&n| doc.element(n).is_some_and(|e| e.local_name() == "textarea"))
}

fn control_ids(obj: &Object, out: &mut Vec<String>) {
    let control = matches!(
        obj.type_name.as_str(),
        "Button"
            | "CheckBox"
            | "RadioButton"
            | "TextField"
            | "TextArea"
            | "ComboBox"
            | "Slider"
            | "SpinBox"
    );
    if control && let Some(id) = &obj.id {
        out.push(id.clone());
    }
    for member in &obj.members {
        if let Member::Child(child) = member {
            control_ids(child, out);
        }
    }
}

/// The signal of a Qt Quick Control that is the DOM's `event` (dom-api.md §4).
pub(crate) fn signal_for(type_name: &str, event: &str) -> Option<&'static str> {
    Some(match (type_name, event) {
        ("Button" | "CheckBox" | "RadioButton", "click") => "onClicked",
        ("TextField", "input") => "onTextEdited",
        ("TextArea", "input") => "onTextChanged",
        ("TextField" | "TextArea", "change") => "onEditingFinished",
        ("CheckBox" | "RadioButton", "input" | "change") => "onToggled",
        ("ComboBox", "input" | "change") => "onActivated",
        ("Slider", "input") => "onMoved",
        ("Slider", "change") => "onPressedChanged",
        ("SpinBox", "input" | "change") => "onValueModified",
        _ => return None,
    })
}

/// Appends to `name`'s handler: QML allows one per signal.
pub(crate) fn add_handler(obj: &mut Object, name: &str, params: &[&str], body: Vec<String>) {
    for member in &mut obj.members {
        if let Member::Handler {
            name: existing,
            body: lines,
            ..
        } = member
            && existing == name
        {
            lines.extend(body);
            return;
        }
    }
    obj.members.push(Member::Handler {
        name: name.to_owned(),
        params: params.iter().map(|p| (*p).to_owned()).collect(),
        body,
    });
}

pub(crate) fn find_mut<'o>(obj: &'o mut Object, id: &str) -> Option<&'o mut Object> {
    if obj.id.as_deref() == Some(id) {
        return Some(obj);
    }
    for member in &mut obj.members {
        let found = match member {
            Member::Child(child) => find_mut(child, id),
            _ => None,
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_document_writes_are_parsed_after_their_script() {
        let html = "<body><script type=\"text/javascript\">document.write('<p id=\"w\">a<\\/p>');</script><i></i>";
        assert_eq!(
            expand_document_writes(html).as_deref(),
            Some(
                "<body><script type=\"text/javascript\">document.write('<p id=\"w\">a<\\/p>');</script><p id=\"w\">a</p><i></i>"
            )
        );
    }

    #[test]
    fn other_scripts_and_raw_text_are_left_alone() {
        assert_eq!(
            expand_document_writes("<script>document.write(x)</script>"),
            None
        );
        assert_eq!(
            expand_document_writes("<script src=a.js>document.write('a')</script>"),
            None
        );
        assert_eq!(
            expand_document_writes("<script type=module>document.write('a')</script>"),
            None
        );
        assert_eq!(
            expand_document_writes("<textarea><script>document.write('a')</script></textarea>"),
            None
        );
        assert_eq!(
            expand_document_writes("<!-- <script>document.write('a')</script> -->"),
            None
        );
    }

    fn select(html: &str, selector: &str) -> Vec<String> {
        let doc = Document::parse(html);
        let mut diags = Diagnostics::new("t");
        resolve(
            &doc,
            &doc.elements_by_id(),
            &DomQuery::SelectorAll(selector.to_owned()),
            &mut diags,
        )
        .into_iter()
        .map(|n| describe(&doc, n))
        .collect()
    }

    #[test]
    fn simple_selectors_resolve() {
        let html = r#"<div id="a" class="x"><p class="x y">1</p><span><p>2</p></span></div><p data-k="v">3</p>"#;
        assert_eq!(select(html, "p.x"), [r#"<p class="x y">"#]);
        assert_eq!(select(html, "#a > p"), [r#"<p class="x y">"#]);
        assert_eq!(select(html, "#a p").len(), 2);
        assert_eq!(
            select(html, ".x"),
            [r#"<div id="a" class="x">"#, r#"<p class="x y">"#]
        );
        assert_eq!(select(html, "[data-k=v]"), ["<p>"]);
        assert_eq!(select(html, "div, span").len(), 2);
    }

    #[test]
    fn sibling_combinators_and_pseudo_classes_resolve() {
        let html = "<ul><li>1</li><li>2</li><li>3</li></ul>";
        assert_eq!(select(html, "li:first-child").len(), 1);
        assert_eq!(select(html, "li + li").len(), 2);
        assert_eq!(select(html, "li ~ li:last-child").len(), 1);
        assert_eq!(select(html, "li:not(:first-child)").len(), 2);
    }

    /// Every query by id is answered from one index of the document's ids,
    /// which keeps the first element of an id given twice, as
    /// `getElementById` does.
    #[test]
    fn a_query_by_id_finds_the_first_element_of_that_id() {
        let doc =
            Document::parse(r#"<p id="x" class="one"></p><div><p id="x" class="two"></p></div>"#);
        let mut diags = Diagnostics::new("t");
        let found = resolve(
            &doc,
            &doc.elements_by_id(),
            &DomQuery::ById("x".to_owned()),
            &mut diags,
        );
        assert_eq!(
            found.iter().map(|&n| describe(&doc, n)).collect::<Vec<_>>(),
            [r#"<p id="x" class="one">"#]
        );
        let none = resolve(
            &doc,
            &doc.elements_by_id(),
            &DomQuery::ById("y".to_owned()),
            &mut diags,
        );
        assert!(none.is_empty());
    }

    #[test]
    fn first_only_query_takes_the_first_match() {
        let doc = Document::parse("<p>1</p><p>2</p>");
        let mut diags = Diagnostics::new("t");
        let found = resolve(
            &doc,
            &doc.elements_by_id(),
            &DomQuery::Selector("p".to_owned()),
            &mut diags,
        );
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn invalid_selectors_are_reported_and_match_nothing() {
        let doc = Document::parse("<p>1</p>");
        let mut diags = Diagnostics::new("t");
        let found = resolve(
            &doc,
            &doc.elements_by_id(),
            &DomQuery::SelectorAll("p[".to_owned()),
            &mut diags,
        );
        assert!(found.is_empty());
        assert_eq!(diags.into_vec().len(), 1);
    }
}
