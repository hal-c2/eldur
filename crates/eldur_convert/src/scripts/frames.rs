//! The documents a page's frames and objects load, read by the converter.
//!
//! Nothing at run time reads a file or compiles source, so each document a
//! frame can load is read here and handed to the runtime by a script of its
//! own that runs before the page's (`Eldur.frameDocument`): HTML as its
//! markup, which the runtime parses as `document.write` does; XML as its
//! tree, up to its first well-formedness error as a browser's parser builds
//! it, with the XHTML scripts in it compiled as functions of the frame's
//! window and document. So are the handlers a script sets as `on…`
//! attributes' text (`Eldur.handlerSource`).
//!
//! What a frame loads is named by its `src` (an object's `data`) as the
//! markup has it, which is shown as a browser shows it (text and images as
//! HTML's text and image documents), or as a script sets it by a literal
//! ([`eldur_js::frame_requests`]). A literal is not known to be a frame's,
//! so only what reads as markup is kept.

use eldur_dom::Document;
use eldur_js::{ScriptInput, ScriptKind};
use quick_xml::NsReader;
use quick_xml::events::Event;
use quick_xml::name::ResolveResult;
use serde_json::{Value, json};

use crate::Resources;

const XHTML_NS: &str = "http://www.w3.org/1999/xhtml";
const SVG_NS: &str = "http://www.w3.org/2000/svg";
const XMLNS_NS: &str = "http://www.w3.org/2000/xmlns/";
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// The scripts that hand the runtime the page's frame documents and handler
/// sources, to run before the page's own; none when the page has no script
/// to see them.
pub(super) fn inputs(
    doc: &Document,
    url: &str,
    base_href: Option<&str>,
    resources: &mut dyn Resources,
    scripts: &[ScriptInput],
) -> Vec<ScriptInput> {
    if scripts.is_empty() {
        return Vec::new();
    }
    // Each request, and whether the markup names it as a frame's.
    let mut requests: Vec<(String, bool)> = Vec::new();
    let mut static_frames = false;
    for node in doc.descendants(doc.root()) {
        let Some(element) = doc.element(node) else {
            continue;
        };
        if !element.is_html() {
            continue;
        }
        let named = match element.local_name() {
            "iframe" | "frame" => element.attr("src"),
            "object" => element.attr("data"),
            _ => None,
        };
        if let Some(named) = named {
            static_frames = true;
            requests.push((named.to_owned(), true));
        }
    }
    for script in scripts {
        requests.extend(
            eldur_js::frame_requests(script)
                .into_iter()
                .map(|r| (r, false)),
        );
    }
    let mut seen = std::collections::HashSet::new();
    requests.retain(|(r, _)| !r.trim().is_empty() && seen.insert(r.clone()));

    let mut out = Vec::new();
    for (request, framed) in &requests {
        let loaded = if *framed && let Some(shown) = image_document(request) {
            shown
        } else {
            let Some(resource) = resources.read(&eldur_css::resolve_url(base_href, request), url)
            else {
                continue;
            };
            let shown = framed
                .then(|| text_document(request, &resource.bytes))
                .flatten();
            let Some(loaded) = shown.or_else(|| load(request, &resource.bytes)) else {
                continue;
            };
            loaded
        };
        out.push(ScriptInput {
            source: format!(
                "Eldur.frameDocument({}, {});\n",
                Value::String(request.clone()),
                loaded
            ),
            name: format!("frame document {}", eldur_css::quoted_reference(request)),
            kind: ScriptKind::Classic,
            line_offset: 1,
            imports: Vec::new(),
        });
    }
    let mut handlers = Vec::new();
    for script in scripts {
        for source in eldur_js::handler_sources(script) {
            if !handlers.contains(&source) {
                handlers.push(source);
            }
        }
    }
    for source in handlers {
        out.push(ScriptInput {
            source: format!(
                "Eldur.handlerSource({}, function (event) {{\n{source}\n}});\n",
                Value::String(source.clone())
            ),
            name: "an on… attribute a script sets".to_owned(),
            kind: ScriptKind::Classic,
            line_offset: 1,
            imports: Vec::new(),
        });
    }
    // The page's own frames load as it does; the query keeps them.
    if static_frames && !out.is_empty() {
        out.push(ScriptInput {
            source: "Eldur.navigateFrames(document.querySelectorAll(\"iframe[src], frame[src], object[data]\"));\n".to_owned(),
            name: "the page's frames".to_owned(),
            kind: ScriptKind::Classic,
            line_offset: 1,
            imports: Vec::new(),
        });
    }
    out
}

/// What the runtime loads for `request`, as a JavaScript expression: HTML
/// `{type, html}`, XML `{type, tree, scripts}`. None for what is not markup
/// (an image, a script, a style sheet).
fn load(request: &str, bytes: &[u8]) -> Option<String> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let extension = extension(request);
    let lead = bytes.iter().position(|b| !b.is_ascii_whitespace())?;
    if bytes[lead] != b'<' {
        return None;
    }
    let xml = match extension.as_str() {
        "html" | "htm" => false,
        "xhtml" | "xht" | "svg" | "xml" => true,
        // A server says what the rest are; what reads as XML is taken as it.
        _ => {
            let head = String::from_utf8_lossy(&bytes[lead..bytes.len().min(lead + 1024)]);
            head.starts_with("<?xml") || root_declares_namespace(&head)
        }
    };
    if !xml {
        return Some(format!(
            "{{type: \"text/html\", html: {}}}",
            Value::String(String::from_utf8_lossy(bytes).into_owned())
        ));
    }
    let parsed = parse_xml(bytes);
    let content_type = match extension.as_str() {
        "xhtml" | "xht" => "application/xhtml+xml",
        "svg" => "image/svg+xml",
        _ if parsed.root_ns.as_deref() == Some(SVG_NS) => "image/svg+xml",
        _ => "text/xml",
    };
    let scripts: Vec<String> = parsed
        .scripts
        .iter()
        .map(|source| format!("function (window, document, self) {{\n{source}\n}}"))
        .collect();
    Some(format!(
        "{{type: {}, tree: {}, scripts: [{}]}}",
        Value::String(content_type.to_owned()),
        Value::Array(parsed.tree),
        scripts.join(", ")
    ))
}

/// Whether the first element of `head` (past a doctype, comments and
/// processing instructions) has an `xmlns` attribute.
fn root_declares_namespace(head: &str) -> bool {
    let mut rest = head;
    loop {
        let Some(at) = rest.find('<') else {
            return false;
        };
        rest = &rest[at..];
        if rest.starts_with("<!") || rest.starts_with("<?") {
            let Some(end) = rest.find('>') else {
                return false;
            };
            rest = &rest[end + 1..];
            continue;
        }
        let tag = rest.split('>').next().unwrap_or(rest);
        return tag
            .split_ascii_whitespace()
            .any(|part| part.starts_with("xmlns=") || part.starts_with("xmlns:"));
    }
}

struct ParsedXml {
    tree: Vec<Value>,
    /// The XHTML scripts the parser closed, in document order.
    scripts: Vec<String>,
    root_ns: Option<String>,
}

struct OpenElement {
    local: String,
    ns: Option<String>,
    prefix: Option<String>,
    attrs: Vec<Value>,
    kids: Vec<Value>,
}

impl OpenElement {
    fn into_value(self) -> Value {
        json!({"e": self.local, "ns": self.ns, "p": self.prefix, "a": self.attrs, "k": self.kids})
    }

    fn text(&self) -> String {
        self.kids
            .iter()
            .filter_map(|kid| kid.get("t").or_else(|| kid.get("d")))
            .filter_map(Value::as_str)
            .collect()
    }
}

/// An XML document's tree (XML 1.0, Namespaces in XML), as far as it is well
/// formed: a browser's parser stops at the first error and keeps what it
/// built, the elements still open closed there. Bytes that are not UTF-8 are
/// an error where they start.
fn parse_xml(bytes: &[u8]) -> ParsedXml {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(err) => std::str::from_utf8(&bytes[..err.valid_up_to()]).unwrap_or_default(),
    };
    let mut reader = NsReader::from_str(text);
    let mut top: Vec<Value> = Vec::new();
    let mut open: Vec<OpenElement> = Vec::new();
    let mut scripts = Vec::new();
    let mut root_ns = None;
    let mut had_root = false;
    let mut text_run = String::new();

    fn push(top: &mut Vec<Value>, open: &mut [OpenElement], node: Value) {
        match open.last_mut() {
            Some(parent) => parent.kids.push(node),
            None => top.push(node),
        }
    }
    // Text outside the root element is whitespace or an error.
    fn flush(top: &mut Vec<Value>, open: &mut [OpenElement], run: &mut String) -> bool {
        if run.is_empty() {
            return true;
        }
        let run = std::mem::take(run);
        if open.is_empty() {
            return run.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r'));
        }
        push(top, open, json!({ "t": run }));
        true
    }

    while let Ok((resolved, event)) = reader.read_resolved_event() {
        let ns = match (&event, resolved) {
            (Event::Start(_) | Event::Empty(_), ResolveResult::Bound(ns)) => {
                Some(Some(ns.0.to_owned()))
            }
            (Event::Start(_) | Event::Empty(_), ResolveResult::Unbound) => Some(None),
            (Event::Start(_) | Event::Empty(_), ResolveResult::Unknown(_)) => break,
            _ => None,
        };
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Text(t) => text_run.push_str(&t.xml10_content()),
            Event::GeneralRef(r) => {
                let resolved = match r.resolve_char_ref() {
                    Ok(Some(c)) => Some(c.to_string()),
                    Ok(None) => match &*r.xml10_content() {
                        "amp" => Some("&".to_owned()),
                        "lt" => Some("<".to_owned()),
                        "gt" => Some(">".to_owned()),
                        "apos" => Some("'".to_owned()),
                        "quot" => Some("\"".to_owned()),
                        _ => None,
                    },
                    Err(_) => None,
                };
                match resolved {
                    Some(s) if !open.is_empty() => text_run.push_str(&s),
                    _ => break,
                }
            }
            Event::CData(c) => {
                if !flush(&mut top, &mut open, &mut text_run) || open.is_empty() {
                    break;
                }
                push(&mut top, &mut open, json!({ "d": c.xml10_content() }));
            }
            Event::Comment(c) => {
                if !flush(&mut top, &mut open, &mut text_run) {
                    break;
                }
                push(&mut top, &mut open, json!({ "c": c.xml10_content() }));
            }
            Event::PI(pi) => {
                if !flush(&mut top, &mut open, &mut text_run) {
                    break;
                }
                let data = pi.content().trim_start().to_owned();
                push(&mut top, &mut open, json!({ "pi": [pi.target(), data] }));
            }
            Event::DocType(d) => {
                if !flush(&mut top, &mut open, &mut text_run) || had_root || !open.is_empty() {
                    break;
                }
                let (name, public, system) = doctype_ids(&d.xml10_content());
                top.push(json!({ "dt": [name, public, system] }));
            }
            Event::Decl(_) => {}
            Event::Start(start) | Event::Empty(start) => {
                if !flush(&mut top, &mut open, &mut text_run) {
                    break;
                }
                if open.is_empty() && had_root {
                    break;
                }
                let name = start.name();
                let local = name.local_name().into_inner().to_owned();
                let prefix = name.prefix().map(|p| p.into_inner().to_owned());
                let mut attrs = Vec::new();
                let mut ok = true;
                for attr in start.attributes() {
                    let Ok(attr) = attr else {
                        ok = false;
                        break;
                    };
                    let Ok(value) = attr.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                    else {
                        ok = false;
                        break;
                    };
                    let key = attr.key;
                    let key_prefix = key.prefix().map(|p| p.into_inner().to_owned());
                    let key_local = key.local_name().into_inner().to_owned();
                    let attr_ns = if key.0 == "xmlns" || key_prefix.as_deref() == Some("xmlns") {
                        Some(XMLNS_NS.to_owned())
                    } else if key_prefix.as_deref() == Some("xml") {
                        Some(XML_NS.to_owned())
                    } else {
                        match reader.resolver().resolve_attribute(key).0 {
                            ResolveResult::Bound(ns) => Some(ns.0.to_owned()),
                            ResolveResult::Unbound => None,
                            ResolveResult::Unknown(_) => {
                                ok = false;
                                break;
                            }
                        }
                    };
                    attrs.push(json!([key_local, attr_ns, key_prefix, value]));
                }
                if !ok {
                    break;
                }
                let element = OpenElement {
                    local,
                    ns: ns.flatten(),
                    prefix,
                    attrs,
                    kids: Vec::new(),
                };
                if open.is_empty() {
                    had_root = true;
                    root_ns.clone_from(&element.ns);
                }
                open.push(element);
                if empty {
                    close(&mut top, &mut open, &mut scripts);
                }
            }
            Event::End(_) => {
                if !flush(&mut top, &mut open, &mut text_run) {
                    break;
                }
                close(&mut top, &mut open, &mut scripts);
            }
            Event::Eof => {
                flush(&mut top, &mut open, &mut text_run);
                break;
            }
        }
    }
    // What the error left open stays in the tree, its unfinished scripts unrun.
    let _ = flush(&mut top, &mut open, &mut text_run);
    while let Some(element) = open.pop() {
        let value = element.into_value();
        push(&mut top, &mut open, value);
    }
    ParsedXml {
        tree: top,
        scripts,
        root_ns,
    }
}

/// Closes the innermost open element, noting it when it is a script to run.
fn close(top: &mut Vec<Value>, open: &mut Vec<OpenElement>, scripts: &mut Vec<String>) {
    let Some(element) = open.pop() else {
        return;
    };
    if element.local == "script"
        && element.ns.as_deref() == Some(XHTML_NS)
        && runs_as_classic(&element)
    {
        scripts.push(element.text());
    }
    let value = element.into_value();
    match open.last_mut() {
        Some(parent) => parent.kids.push(value),
        None => top.push(value),
    }
}

/// An XHTML script with no `src` whose type is JavaScript's or none.
fn runs_as_classic(element: &OpenElement) -> bool {
    let attr = |name: &str| {
        element.attrs.iter().find_map(|a| {
            (a[0].as_str() == Some(name) && a[1].is_null()).then(|| a[3].as_str().unwrap_or(""))
        })
    };
    if attr("src").is_some() {
        return false;
    }
    match attr("type").map(|t| t.trim().to_ascii_lowercase()) {
        None => true,
        Some(t) => t.is_empty() || super::is_javascript_mime(&t),
    }
}

/// A doctype's name, public and system identifiers: `name PUBLIC "p" "s"` or
/// `name SYSTEM "s"`, an internal subset after them ignored.
fn doctype_ids(content: &str) -> (String, String, String) {
    let content = content.trim();
    let (name, rest) = content
        .split_once(|c: char| c.is_ascii_whitespace())
        .unwrap_or((content, ""));
    let rest = rest.trim_start();
    let mut quoted = Vec::new();
    // `get`, not an index: the sixth byte of a server's text may fall inside
    // a character.
    let keyword = |word: &str| rest.get(..6).is_some_and(|k| k.eq_ignore_ascii_case(word));
    let mut tail = if keyword("public") {
        &rest[6..]
    } else if keyword("system") {
        quoted.push(String::new());
        &rest[6..]
    } else {
        ""
    };
    while quoted.len() < 2 {
        tail = tail.trim_start();
        let Some(q) = tail.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            break;
        };
        let Some(end) = tail[1..].find(q) else {
            break;
        };
        quoted.push(tail[1..=end].to_owned());
        tail = &tail[end + 2..];
    }
    quoted.resize(2, String::new());
    let system = quoted.pop().unwrap_or_default();
    let public = quoted.pop().unwrap_or_default();
    (name.to_owned(), public, system)
}

fn extension(request: &str) -> String {
    let path = request.split(['?', '#']).next().unwrap_or(request);
    path.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .filter(|ext| !ext.contains('/'))
        .unwrap_or_default()
}

/// A document of HTML's that shows a resource as it is, whatever it holds:
/// nothing in it runs.
fn shown(content_type: &str, body: &str) -> String {
    format!(
        "{{type: {}, html: {}}}",
        Value::String(content_type.to_owned()),
        Value::String(format!("<html><head></head><body>{body}</body></html>"))
    )
}

/// HTML's text document for a file a server gives a text type: its text in a
/// `pre`.
fn text_document(request: &str, bytes: &[u8]) -> Option<String> {
    let content_type = text_type(&extension(request))?;
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    Some(shown(
        content_type,
        &format!(
            "<pre>{}</pre>",
            escape_html(&String::from_utf8_lossy(bytes))
        ),
    ))
}

/// HTML's image document for a file a server gives an image type: an `img`
/// of it, which needs nothing read here.
fn image_document(request: &str) -> Option<String> {
    let content_type = image_type(&extension(request))?;
    Some(shown(
        content_type,
        &format!("<img src=\"{}\">", escape_html(request)),
    ))
}

/// The type a server gives a file of this extension that a browser shows as
/// text.
fn text_type(extension: &str) -> Option<&'static str> {
    Some(match extension {
        "txt" | "text" => "text/plain",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "json" => "application/json",
        "csv" => "text/csv",
        _ => return None,
    })
}

/// The type a server gives an image file of this extension.
fn image_type(extension: &str) -> Option<&'static str> {
    Some(match extension {
        "png" => "image/png",
        "gif" => "image/gif",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        _ => return None,
    })
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_file_is_its_text_in_a_pre_and_an_image_its_img() {
        let text = text_document("empty.txt?1", b"<p>FAIL</p> & more").expect("text");
        assert_eq!(
            text,
            r#"{type: "text/plain", html: "<html><head></head><body><pre>&lt;p&gt;FAIL&lt;/p&gt; &amp; more</pre></body></html>"}"#
        );
        let image = image_document("support-b.png").expect("image");
        assert_eq!(
            image,
            r#"{type: "image/png", html: "<html><head></head><body><img src=\"support-b.png\"></body></html>"}"#
        );
        assert!(text_document("a.html", b"<p>x</p>").is_none());
        assert!(image_document("a.svg").is_none());
    }

    #[test]
    fn an_xml_tree_stops_at_its_first_error() {
        let parsed = parse_xml(b"<root>\n <fail><b></fail>\n <test/>\n</root>");
        let tree = Value::Array(parsed.tree).to_string();
        assert!(tree.contains("\"e\":\"root\""), "{tree}");
        assert!(tree.contains("\"e\":\"b\""), "{tree}");
        assert!(!tree.contains("\"e\":\"test\""), "{tree}");
    }

    #[test]
    fn bytes_that_are_not_utf8_end_the_tree() {
        let parsed = parse_xml(b"<root><a>x\xBF</a><test/></root>");
        let tree = Value::Array(parsed.tree).to_string();
        assert!(tree.contains("\"e\":\"a\""), "{tree}");
        assert!(!tree.contains("test"), "{tree}");
    }

    #[test]
    fn an_xhtml_script_in_its_namespace_runs_and_one_outside_does_not() {
        let parsed = parse_xml(
            b"<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><script>run(1)</script><script type=\"text/plain\">no()</script></body></html>",
        );
        assert_eq!(parsed.scripts, vec!["run(1)"]);
        assert_eq!(parsed.root_ns.as_deref(), Some(XHTML_NS));
        let parsed = parse_xml(
            b"<html xmlns=\"http://www.w3.org/1999/xhtml#\"><script>run(2)</script></html>",
        );
        assert!(parsed.scripts.is_empty());
    }

    #[test]
    fn names_resolve_through_their_prefixes() {
        let parsed = parse_xml(
            b"<?xml-stylesheet href=\"a\"?><svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:x=\"http://www.w3.org/1999/xlink\"><use x:href=\"#a\"/>a &amp; &#66;</svg>",
        );
        let tree = Value::Array(parsed.tree).to_string();
        assert!(
            tree.starts_with("[{\"pi\":[\"xml-stylesheet\",\"href=\\\"a\\\"\"]}"),
            "{tree}"
        );
        assert!(
            tree.contains("[\"href\",\"http://www.w3.org/1999/xlink\",\"x\",\"#a\"]"),
            "{tree}"
        );
        assert!(tree.contains("{\"t\":\"a & B\"}"), "{tree}");
        assert_eq!(parsed.root_ns.as_deref(), Some(SVG_NS));
    }

    #[test]
    fn what_a_frame_loads_is_markup() {
        assert!(load("a.png", b"\x89PNG").is_none());
        assert!(load("a.js", b"var x = 1;").is_none());
        let html = load("e.html", b"<!DOCTYPE html><p>x</p>").unwrap_or_default();
        assert!(html.starts_with("{type: \"text/html\", html: "), "{html}");
        let svg =
            load("svg.xml", b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>").unwrap_or_default();
        assert!(svg.starts_with("{type: \"image/svg+xml\", tree: "), "{svg}");
        let xml =
            load("x.1", b"<html xmlns=\"http://www.w3.org/1999/xhtml\"/>").unwrap_or_default();
        assert!(xml.starts_with("{type: \"text/xml\", tree: "), "{xml}");
    }

    #[test]
    fn a_doctype_names_its_ids() {
        assert_eq!(
            doctype_ids("html PUBLIC \"-//W3C//DTD XHTML 1.0//EN\" 'x.dtd'"),
            (
                "html".to_owned(),
                "-//W3C//DTD XHTML 1.0//EN".to_owned(),
                "x.dtd".to_owned()
            )
        );
        assert_eq!(
            doctype_ids("svg SYSTEM \"s.dtd\" [ <!ENTITY a \"b\"> ]"),
            ("svg".to_owned(), String::new(), "s.dtd".to_owned())
        );
    }

    /// A fetched document's doctype is the server's text: a keyword's six
    /// bytes may end inside a character, and the ids may hold any.
    #[test]
    fn a_doctype_is_read_whatever_characters_it_holds() {
        assert_eq!(
            doctype_ids("x aaaaa\u{e9}"),
            ("x".to_owned(), String::new(), String::new())
        );
        assert_eq!(
            doctype_ids("x PUBLIC \"\u{e9}\" '\u{fc}'"),
            ("x".to_owned(), "\u{e9}".to_owned(), "\u{fc}".to_owned())
        );
    }
}
