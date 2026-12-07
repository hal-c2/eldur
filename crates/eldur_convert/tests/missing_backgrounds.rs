//! An image a stylesheet names but no resolver serves is reported once,
//! where it is first used and with what is drawn instead, however many
//! elements, states or run-time rules use it; and not at all when the
//! resolver has already said why it served nothing.

use eldur_convert::{Input, Options, Resource, Resources, Severity};

/// A local resolver with no files.
struct Empty;

impl Resources for Empty {
    fn read(&mut self, _url: &str, _base: &str) -> Option<Resource> {
        None
    }
}

fn warnings(html: &str, url: &str, resources: &mut dyn Resources) -> Vec<String> {
    eldur_convert::convert(
        &Input {
            html: html.to_owned(),
            url: url.to_owned(),
        },
        &Options::default(),
        resources,
    )
    .diagnostics
    .iter()
    .filter(|d| d.severity >= Severity::Warning)
    .map(ToString::to_string)
    .filter(|w| w.contains("not found"))
    .collect()
}

const PAGE: &str = r#"<!doctype html>
<style>
.a { width: 10px; height: 10px; background-image: url(nope.png) }
.b { width: 10px; height: 10px }
.b:hover { background-image: url(hover.png) }
ul { list-style-image: url(gone.png) }
</style>
<div class="a"></div>
<div class="a"></div>
<div class="b"></div>
<ul><li>x</li></ul>
<ul><li>y</li></ul>
"#;

#[test]
fn a_missing_image_is_reported_once_where_it_is_first_used() {
    let warnings = warnings(PAGE, "page.html", &mut Empty);
    assert_eq!(
        warnings,
        [
            "warning[css]: page.html:11: `list-style-image` `gone.png` was not found; a disc is drawn",
            "warning[css]: page.html:10: background image `hover.png` was not found; it paints nothing",
            "warning[css]: page.html:8: background image `nope.png` was not found; it paints nothing",
        ]
    );
}

#[test]
fn a_missing_image_a_run_time_rule_also_uses_is_reported_once() {
    // A script that creates elements carries the stylesheet's rules to run
    // time, and their images are looked up a second time.
    let page = format!(
        "{PAGE}<script>document.body.appendChild(document.createElement('div')).className = 'a';</script>"
    );
    let warnings = warnings(&page, "page.html", &mut Empty);
    assert_eq!(
        warnings.iter().filter(|w| w.contains("`nope.png`")).count(),
        1,
        "{warnings:#?}"
    );
}

#[test]
fn an_image_the_resolver_reported_is_not_reported_again() {
    // A resolver that says why it served nothing (as `eldur_fetch` does,
    // naming the URL and the limit or status).
    struct Reporting {
        refused: Vec<String>,
    }
    impl Resources for Reporting {
        fn read(&mut self, url: &str, base: &str) -> Option<Resource> {
            let at = url::Url::parse(base).and_then(|b| b.join(url)).ok()?;
            self.refused.push(at.to_string());
            None
        }
        fn fetches_web(&self) -> bool {
            true
        }
        fn reported(&self, url: &str, base: &str) -> bool {
            url::Url::parse(base)
                .and_then(|b| b.join(url))
                .is_ok_and(|at| self.refused.contains(&at.to_string()))
        }
    }
    let mut reporting = Reporting {
        refused: Vec::new(),
    };
    let warnings = warnings(PAGE, "https://example.org/page.html", &mut reporting);
    assert!(warnings.is_empty(), "{warnings:#?}");
    assert!(
        reporting
            .refused
            .contains(&"https://example.org/nope.png".to_owned()),
        "{:#?}",
        reporting.refused
    );
}
