//! The selectors the runtime is given are the selectors as written, one per
//! top-level part of a list. An escape is part of a name: `#\ ` is the id " "
//! (Acid3 hides a created `<div id=" ">` with it), so neither the space it
//! escapes nor an escaped comma is the end of a selector.

use eldur_css::{StylesheetLoader, Viewport, collect_stylesheets, runtime_rules};
use eldur_dom::Document;

struct NoSheets;

impl StylesheetLoader for NoSheets {
    fn load(&mut self, _href: &str) -> Option<eldur_css::LoadedSheet> {
        None
    }
}

fn selectors_of(css: &str) -> Vec<String> {
    let doc = Document::parse(&format!("<!DOCTYPE html><style>{css}</style><p>a</p>"));
    let viewport = Viewport::default();
    let (sheets, _) = collect_stylesheets(&doc, &mut NoSheets, &viewport);
    runtime_rules(&sheets, &viewport)
        .into_iter()
        .filter(|r| !r.user_agent)
        .map(|r| r.selector)
        .collect()
}

#[test]
fn an_escaped_space_ends_no_selector() {
    assert_eq!(selectors_of(r"#\  { height: 1px }"), [r"#\ "]);
    assert_eq!(selectors_of("#\\ \n{ height: 1px }"), [r"#\ "]);
    assert_eq!(
        selectors_of(r"#\31 x, p #\  { height: 1px }"),
        [r"#\31 x", r"p #\ "]
    );
}

#[test]
fn an_escaped_comma_or_one_in_a_string_splits_no_list() {
    assert_eq!(selectors_of(r"#a\,b, .c { height: 1px }"), [r"#a\,b", ".c"]);
    assert_eq!(
        selectors_of(r#"[title=","], #a\(b { height: 1px }"#),
        [r#"[title=","]"#, r"#a\(b"]
    );
    // An escaped quote does not end the string.
    assert_eq!(
        selectors_of(r#"[title="a\",b"], .c { height: 1px }"#),
        [r#"[title="a\",b"]"#, ".c"]
    );
}

#[test]
fn plain_lists_still_split() {
    assert_eq!(
        selectors_of("a ,  :is(b, c) > d,e{height:1px}"),
        ["a", ":is(b, c) > d", "e"]
    );
}

#[test]
fn a_leading_name_decodes_its_escapes() {
    use eldur_css::leading_name;
    assert_eq!(leading_name(r"a\.b c"), ("a.b".to_owned(), 4));
    assert_eq!(leading_name(r"\31 x.y"), ("1x".to_owned(), 5));
    assert_eq!(leading_name(r"\ "), (" ".to_owned(), 2));
    assert_eq!(leading_name(r"\66 o\o"), ("foo".to_owned(), 7));
    assert_eq!(leading_name("c-a:hover"), ("c-a".to_owned(), 3));
    assert_eq!(leading_name(":x"), (String::new(), 0));
}

#[test]
fn a_comment_splits_no_list() {
    // A quote or comma in a comment is no string's start and no part's end.
    assert_eq!(selectors_of(r#"#x/*"*/, p { height: 1px }"#), ["#x", "p"]);
    assert_eq!(selectors_of("#y/*,*/ , q { height: 1px }"), ["#y", "q"]);
}

/// A comment ends a hex escape as any other non-hex character does, so the
/// space after it is still a combinator. Chromium 158 reads `#\61/**/ b` as
/// `#a b` and `#\61/**/.c` as `#a.c` (`selectorText` of the parsed rule, and
/// the computed colour of `<div id=a><b>` and of `<div id=ab><b>`; measured
/// with Playwright, `--disable-gpu`).
#[test]
fn a_comment_after_a_hex_escape_keeps_the_combinator() {
    let doc = Document::parse(
        r#"<!DOCTYPE html><div id="a" class="c"><b id="in-a"></b></div><div id="ab"><b id="in-ab"></b></div>"#,
    );
    let ids = |selector: &str| -> Vec<String> {
        eldur_css::query_selector_all(&doc, selector)
            .unwrap_or_else(|| panic!("{selector:?} does not parse"))
            .into_iter()
            .filter_map(|n| doc.element(n)?.attr("id").map(str::to_owned))
            .collect()
    };
    let [descendant] = &selectors_of(r"#\61/**/ b { height: 1px }")[..] else {
        panic!("one selector")
    };
    assert_eq!(ids(descendant), ["in-a"], "{descendant:?}");
    let [compound] = &selectors_of(r"#\61/**/.c { height: 1px }")[..] else {
        panic!("one selector")
    };
    assert_eq!(ids(compound), ["a"], "{compound:?}");
    // A comment between two plain names still joins them into one compound.
    let [plain] = &selectors_of("#a/**/.c { height: 1px }")[..] else {
        panic!("one selector")
    };
    assert_eq!(ids(plain), ["a"], "{plain:?}");
}
