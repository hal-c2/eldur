//! A style sheet served with a Content-Type other than `text/css` is not
//! applied, unless the document is in quirks mode and the sheet is
//! same-origin with it (HTML, "link type stylesheet": fetching and
//! processing; CSS Cascade 5 §2.1 for `@import`). Acid3 links `empty.css`,
//! served as `text/html`, whose rules would turn its heading red.

use eldur_convert::{Diagnostic, Input, Options, Output, Resource, Resources, Severity};

const PAGE: &str = "http://example.test/acid/page.html";
const RULE: &str = "h1 { color: #123456 }";

/// Sheets by href: where each was read from, and the media type it was
/// served with, when known.
struct Served(Vec<(&'static str, &'static str, Option<&'static str>)>);

impl Resources for Served {
    fn read(&mut self, url: &str, _base: &str) -> Option<Resource> {
        self.0
            .iter()
            .find(|(href, ..)| url.ends_with(href))
            .map(|(_, resolved, _)| Resource {
                resolved: (*resolved).to_owned(),
                bytes: RULE.as_bytes().to_vec(),
            })
    }

    fn media_type(&mut self, resolved: &str) -> Option<String> {
        self.0
            .iter()
            .find(|(_, r, _)| *r == resolved)
            .and_then(|(.., media_type)| media_type.map(str::to_owned))
    }
}

fn convert(doctype: &str, head: &str, served: Served) -> Output {
    let html = format!("{doctype}<html><head>{head}</head><body><h1>Acid</h1></body></html>");
    eldur_convert::convert(
        &Input {
            html,
            url: PAGE.to_owned(),
        },
        &Options::default(),
        &mut { served },
    )
}

fn link(doctype: &str, resolved: &'static str, media_type: Option<&'static str>) -> Output {
    convert(
        doctype,
        r#"<link rel="stylesheet" href="empty.css">"#,
        Served(vec![("empty.css", resolved, media_type)]),
    )
}

fn applied(out: &Output) -> bool {
    out.main_qml().expect("Main.qml").contains("#123456")
}

fn ignored_warnings(out: &Output) -> Vec<&Diagnostic> {
    out.diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Warning && d.message.contains("not text/css"))
        .collect()
}

const STANDARDS: &str = "<!doctype html>";
/// XHTML 1.0 Transitional with a system identifier: limited quirks, which
/// is not quirks mode.
const LIMITED_QUIRKS: &str = r#"<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Transitional//EN" "http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd">"#;
const QUIRKS: &str = "";

#[test]
fn a_sheet_served_as_html_is_ignored_in_a_standards_mode_document() {
    let url = "http://example.test/acid/empty.css";
    for doctype in [STANDARDS, LIMITED_QUIRKS] {
        let out = link(doctype, url, Some("text/html"));
        assert!(
            !applied(&out),
            "{doctype}: {}",
            out.main_qml().expect("Main.qml")
        );
        let warnings = ignored_warnings(&out);
        assert_eq!(warnings.len(), 1, "{doctype}: {:?}", out.diagnostics);
        assert_eq!(warnings[0].stage, "css");
        // Filed under the sheet, as the CSS stage's other sheet diagnostics are.
        assert_eq!(warnings[0].source, url);
        assert!(
            warnings[0].message.contains(url) && warnings[0].message.contains("text/html"),
            "{:?}",
            warnings[0]
        );
    }
}

#[test]
fn a_sheet_served_as_css_or_of_unknown_type_is_applied() {
    for media_type in [Some("text/css"), None] {
        for doctype in [STANDARDS, QUIRKS] {
            let out = link(doctype, "http://example.test/acid/empty.css", media_type);
            assert!(applied(&out), "{media_type:?} {doctype}");
            assert!(ignored_warnings(&out).is_empty(), "{:?}", out.diagnostics);
        }
    }
}

#[test]
fn a_quirks_mode_document_applies_a_same_origin_sheet_served_as_html() {
    let out = link(
        QUIRKS,
        "http://example.test/acid/empty.css",
        Some("text/html"),
    );
    assert!(applied(&out), "{}", out.main_qml().expect("Main.qml"));
    assert!(ignored_warnings(&out).is_empty(), "{:?}", out.diagnostics);
}

#[test]
fn a_quirks_mode_document_ignores_a_cross_origin_sheet_served_as_html() {
    for url in [
        "http://elsewhere.test/empty.css",
        "https://example.test/acid/empty.css",
        "http://example.test:8080/acid/empty.css",
    ] {
        let out = link(QUIRKS, url, Some("text/html"));
        assert!(!applied(&out), "{url}");
        let warnings = ignored_warnings(&out);
        assert_eq!(warnings.len(), 1, "{url}: {:?}", out.diagnostics);
        assert!(warnings[0].message.contains(url), "{:?}", warnings[0]);
    }
}

#[test]
fn an_import_served_as_html_is_ignored_in_a_standards_mode_document() {
    let head = r#"<style>@import "empty.css";</style>"#;
    let served = || {
        Served(vec![(
            "empty.css",
            "http://example.test/acid/empty.css",
            Some("text/html"),
        )])
    };
    let out = convert(STANDARDS, head, served());
    assert!(!applied(&out), "{}", out.main_qml().expect("Main.qml"));
    assert_eq!(ignored_warnings(&out).len(), 1, "{:?}", out.diagnostics);
    let out = convert(QUIRKS, head, served());
    assert!(applied(&out), "quirks, same origin");
}

/// A sheet that a sheet served as CSS imports is checked on its own.
#[test]
fn a_nested_import_served_as_html_is_ignored() {
    struct Nested;
    impl Resources for Nested {
        fn read(&mut self, url: &str, _base: &str) -> Option<Resource> {
            // The import is resolved against the sheet holding it.
            let (resolved, text) = if url.ends_with("site.css") {
                (
                    "http://example.test/acid/site.css",
                    r#"@import "empty.css";"#,
                )
            } else if url.ends_with("empty.css") {
                ("http://example.test/acid/empty.css", RULE)
            } else {
                return None;
            };
            Some(Resource {
                resolved: resolved.to_owned(),
                bytes: text.as_bytes().to_vec(),
            })
        }

        fn media_type(&mut self, resolved: &str) -> Option<String> {
            Some(
                if resolved.ends_with("site.css") {
                    "text/css"
                } else {
                    "text/html"
                }
                .to_owned(),
            )
        }
    }
    let out = eldur_convert::convert(
        &Input {
            html: format!(
                r#"{STANDARDS}<html><head><link rel="stylesheet" href="site.css"></head><body><h1>Acid</h1></body></html>"#
            ),
            url: PAGE.to_owned(),
        },
        &Options::default(),
        &mut Nested,
    );
    assert!(!applied(&out), "{}", out.main_qml().expect("Main.qml"));
    assert_eq!(ignored_warnings(&out).len(), 1, "{:?}", out.diagnostics);
}
