//! Where a `<video>` or `<audio>` plays from: a file the resolver serves is
//! copied beside the page; a web URL is streamed by Qt's player, as a
//! browser streams it, but only where the resolver's rules let it reach
//! (`Resources::stream`).

use eldur_convert::{Input, Options, Resource, Resources, Severity};

/// A resolver that fetches the web, recording what it is asked: it reads
/// nothing, and lets Qt stream only what `allowed` says.
struct Web {
    allowed: fn(&str) -> Option<String>,
    read: Vec<String>,
    streamed: Vec<String>,
}

impl Web {
    fn new(allowed: fn(&str) -> Option<String>) -> Self {
        Self {
            allowed,
            read: Vec::new(),
            streamed: Vec::new(),
        }
    }
}

impl Resources for Web {
    fn read(&mut self, url: &str, _base: &str) -> Option<Resource> {
        self.read.push(url.to_owned());
        None
    }

    fn fetches_web(&self) -> bool {
        true
    }

    fn stream(&mut self, url: &str) -> Option<String> {
        self.streamed.push(url.to_owned());
        (self.allowed)(url)
    }
}

fn convert(html: &str, url: &str, resources: &mut dyn Resources) -> (String, Vec<String>) {
    let out = eldur_convert::convert(
        &Input {
            html: html.to_owned(),
            url: url.to_owned(),
        },
        &Options::default(),
        resources,
    );
    let warnings = out
        .diagnostics
        .iter()
        .filter(|d| d.severity >= Severity::Warning)
        .map(ToString::to_string)
        .collect();
    (out.main_qml().expect("Main.qml").to_owned(), warnings)
}

#[test]
fn a_relative_media_file_of_a_fetched_page_is_streamed_from_the_page_s_url() {
    // Without `<base href>`, `movie.mp4` is the page's: a web URL, streamed
    // as `https://example.org/movie.mp4` would be, not downloaded whole.
    let mut web = Web::new(|url| Some(url.to_owned()));
    let (qml, warnings) = convert(
        r#"<video src="movie.mp4" autoplay></video><audio src="/sound.ogg" controls></audio>"#,
        "https://example.org/films/page.html",
        &mut web,
    );
    assert_eq!(
        web.streamed,
        [
            "https://example.org/films/movie.mp4",
            "https://example.org/sound.ogg"
        ]
    );
    assert!(
        !web.read
            .iter()
            .any(|u| u.contains("movie") || u.contains("sound")),
        "nothing is downloaded: {:?}",
        web.read
    );
    assert!(
        qml.contains(r#"source: "https://example.org/films/movie.mp4""#),
        "{qml}"
    );
    assert!(
        qml.contains(r#"source: "https://example.org/sound.ogg""#),
        "{qml}"
    );
    assert!(
        warnings.iter().all(|w| !w.contains("media file")),
        "{warnings:#?}"
    );
}

#[test]
fn a_media_url_the_resolver_refuses_is_not_handed_to_qt() {
    let mut web = Web::new(|_| None);
    let (qml, warnings) = convert(
        r#"<video src="http://127.0.0.1:8080/private" autoplay></video>
<audio autoplay controls><source src="http://169.254.169.254/latest/meta-data/"></audio>"#,
        "https://example.org/page.html",
        &mut web,
    );
    assert_eq!(
        web.streamed,
        [
            "http://127.0.0.1:8080/private",
            "http://169.254.169.254/latest/meta-data/"
        ]
    );
    assert!(
        !qml.contains("127.0.0.1") && !qml.contains("169.254.169.254"),
        "{qml}"
    );
    // Nothing plays: no file, so no play on completion.
    assert!(!qml.contains("play()"), "{qml}");
    assert_eq!(
        warnings
            .iter()
            .filter(|w| w.contains("media file") && w.contains("not found"))
            .count(),
        2,
        "{warnings:#?}"
    );
}

#[test]
fn the_resolver_says_where_a_stream_is_played_from() {
    // A resolver that followed the URL's redirects hands Qt where they end,
    // the address it checked.
    let mut web = Web::new(|url| Some(url.replace("example.org/v", "cdn.example.net/v")));
    let (qml, _) = convert(
        r#"<base href="https://example.org/v/"><video src="clip.webm#t=2"></video>"#,
        "https://example.org/page.html",
        &mut web,
    );
    assert_eq!(web.streamed, ["https://example.org/v/clip.webm#t=2"]);
    assert!(
        qml.contains(r#"source: "https://cdn.example.net/v/clip.webm#t=2""#),
        "{qml}"
    );
}

#[test]
fn a_reference_with_the_document_s_scheme_and_no_slashes_is_relative() {
    // WHATWG URL: `https:movie.mp4` on an `https` document is relative to
    // it, not a host named `movie.mp4`; against `<base href>` when there is
    // one. A reference with `//` or another scheme stays as it is.
    let mut web = Web::new(|url| Some(url.to_owned()));
    convert(
        r#"<video src="https:movie.mp4"></video><audio src="http:sound.ogg" controls></audio>
<video src="https://media.example.com/a.mp4"></video>"#,
        "https://example.org/films/page.html",
        &mut web,
    );
    assert_eq!(
        web.streamed,
        [
            "https://example.org/films/movie.mp4",
            "http://sound.ogg/",
            "https://media.example.com/a.mp4"
        ]
    );
    let mut web = Web::new(|url| Some(url.to_owned()));
    convert(
        r#"<base href="https://cdn.example.net/v/"><video src="https:clip.webm#t=2"></video>"#,
        "https://example.org/films/page.html",
        &mut web,
    );
    assert_eq!(web.streamed, ["https://cdn.example.net/v/clip.webm#t=2"]);
}

#[test]
fn an_image_with_the_document_s_scheme_and_no_slashes_is_read_against_base_href() {
    // The resolver is given the reference and the base it resolves against:
    // `<base href>`, not the page, as a browser has it.
    struct Bases(Vec<(String, String)>);
    impl Resources for Bases {
        fn read(&mut self, url: &str, base: &str) -> Option<Resource> {
            self.0.push((url.to_owned(), base.to_owned()));
            None
        }
        fn fetches_web(&self) -> bool {
            true
        }
    }
    let mut bases = Bases(Vec::new());
    convert(
        r#"<base href="/v/"><img src="https:pic.png" width="4" height="4">"#,
        "https://example.org/films/page.html",
        &mut bases,
    );
    let read: Vec<String> = bases
        .0
        .iter()
        .filter(|(url, _)| url.contains("pic"))
        .map(|(url, base)| {
            url::Url::parse(base)
                .and_then(|b| b.join(url))
                .map_or_else(|e| format!("{url} @ {base}: {e}"), |u| u.to_string())
        })
        .collect();
    assert_eq!(read, ["https://example.org/v/pic.png"]);
}

/// A local resolver, which fetches nothing.
struct Local;

impl Resources for Local {
    fn read(&mut self, _url: &str, _base: &str) -> Option<Resource> {
        None
    }
}

#[test]
fn a_resolver_that_fetches_nothing_leaves_web_media_to_qt() {
    let (qml, warnings) = convert(
        r#"<video src="https://media.example.com/a.mp4"></video>"#,
        "/home/me/page.html",
        &mut Local,
    );
    assert!(
        qml.contains(r#"source: "https://media.example.com/a.mp4""#),
        "{qml}"
    );
    assert!(warnings.is_empty(), "{warnings:#?}");
}

#[test]
fn a_resolver_that_fetches_but_does_not_say_what_it_streams_streams_nothing() {
    // `Resources::stream`'s default for a fetching resolver: Qt would load
    // the URL under none of the resolver's rules.
    struct Fetching;
    impl Resources for Fetching {
        fn read(&mut self, _url: &str, _base: &str) -> Option<Resource> {
            None
        }
        fn fetches_web(&self) -> bool {
            true
        }
    }
    let (qml, warnings) = convert(
        r#"<video src="https://media.example.com/a.mp4"></video>"#,
        "https://example.org/page.html",
        &mut Fetching,
    );
    assert!(!qml.contains("media.example.com"), "{qml}");
    assert_eq!(warnings.len(), 1, "{warnings:#?}");
}
