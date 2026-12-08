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

#[test]
fn an_image_with_only_a_fragment_is_read_as_the_base_s_document() {
    // `#view` against `<base href="https://cdn.example/icons/">` is
    // `https://cdn.example/icons/#view`, as a browser resolves it: the
    // resolver is asked for that URL, not for a bare fragment it reads as
    // no request.
    struct Asked(Vec<String>);
    impl Resources for Asked {
        fn read(&mut self, url: &str, _base: &str) -> Option<Resource> {
            self.0.push(url.to_owned());
            None
        }
        fn fetches_web(&self) -> bool {
            true
        }
    }
    let mut asked = Asked(Vec::new());
    convert(
        r##"<base href="https://cdn.example/icons/"><img src="#view" width="4" height="4">"##,
        "https://example.org/films/page.html",
        &mut asked,
    );
    assert!(
        asked
            .0
            .iter()
            .any(|u| u == "https://cdn.example/icons/#view"),
        "{:?}",
        asked.0
    );
    assert!(!asked.0.iter().any(|u| u == "#view"), "{:?}", asked.0);
}

/// A resolver whose rules Qt's player could not keep at run time: it reads
/// each media file itself, serving `served`, and has it copied.
struct Copying {
    served: &'static [(&'static str, &'static [u8])],
    read: Vec<String>,
    streamed: Vec<String>,
}

impl Resources for Copying {
    fn read(&mut self, url: &str, base: &str) -> Option<Resource> {
        let at = url::Url::parse(base).ok()?.join(url).ok()?;
        self.read.push(at.to_string());
        let (_, bytes) = self.served.iter().find(|(u, _)| *u == at.as_str())?;
        Some(Resource {
            resolved: at.to_string(),
            bytes: bytes.to_vec(),
        })
    }

    fn fetches_web(&self) -> bool {
        true
    }

    fn copies_media(&self, _url: &str) -> bool {
        true
    }

    fn stream(&mut self, url: &str) -> Option<String> {
        self.streamed.push(url.to_owned());
        Some(url.to_owned())
    }
}

#[test]
fn a_media_file_the_resolver_copies_is_read_and_played_from_the_copy() {
    let mut copying = Copying {
        served: &[
            ("https://example.org/films/movie.mp4", b"movie"),
            ("https://cdn.example.net/sound.ogg", b"sound"),
        ],
        read: Vec::new(),
        streamed: Vec::new(),
    };
    let out = eldur_convert::convert(
        &Input {
            html: r#"<video src="movie.mp4#t=2" autoplay></video>
<audio autoplay><source src="https://cdn.example.net/sound.ogg"></audio>
<video src="gone.mp4"></video>"#
                .to_owned(),
            url: "https://example.org/films/page.html".to_owned(),
        },
        &Options::default(),
        &mut copying,
    );
    let qml = out.main_qml().expect("Main.qml");
    assert!(copying.streamed.is_empty(), "{:?}", copying.streamed);
    assert_eq!(
        copying.read,
        [
            "https://example.org/films/movie.mp4",
            "https://cdn.example.net/sound.ogg",
            "https://example.org/films/gone.mp4"
        ]
    );
    for (path, bytes) in [
        ("assets/films/movie.mp4", &b"movie"[..]),
        ("assets/sound.ogg", &b"sound"[..]),
    ] {
        let file = out
            .files
            .iter()
            .find(|f| f.path == std::path::Path::new(path))
            .unwrap_or_else(|| panic!("{path} is copied"));
        assert_eq!(file.contents, bytes, "{path}");
        assert!(qml.contains(&format!(r#"source: "{path}""#)), "{qml}");
    }
    // Played as a file is: on completion, from the copy; no URL reaches Qt.
    assert_eq!(qml.matches("play()").count(), 2, "{qml}");
    assert!(
        !qml.contains("example.org") && !qml.contains("cdn.example.net"),
        "{qml}"
    );
    let warnings: Vec<String> = out
        .diagnostics
        .iter()
        .filter(|d| d.severity >= Severity::Warning)
        .map(ToString::to_string)
        .collect();
    assert!(
        warnings.len() == 1 && warnings[0].contains("gone.mp4"),
        "{warnings:#?}"
    );
}

/// A playlist names files the player would fetch itself, under none of the
/// resolver's rules: it is not copied, and the element has no source.
#[test]
fn a_playlist_the_resolver_would_copy_is_left_out() {
    let mut copying = Copying {
        served: &[
            (
                "https://example.org/films/live.m3u8",
                b"#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"http://127.0.0.1:8080/private\"\nseg.ts\n",
            ),
            (
                "https://example.org/films/dash.mpd",
                b"<?xml version=\"1.0\"?>\n<MPD xmlns=\"urn:mpeg:dash:schema:mpd:2011\"></MPD>",
            ),
            ("https://example.org/films/movie.mp4", b"movie"),
        ],
        read: Vec::new(),
        streamed: Vec::new(),
    };
    let out = eldur_convert::convert(
        &Input {
            html: r#"<video src="live.m3u8"></video><video src="dash.mpd"></video>
<video src="movie.mp4"></video>"#
                .to_owned(),
            url: "https://example.org/films/page.html".to_owned(),
        },
        &Options::default(),
        &mut copying,
    );
    let qml = out.main_qml().expect("Main.qml");
    let copied: Vec<_> = out
        .files
        .iter()
        .filter(|f| f.path.starts_with("assets"))
        .map(|f| f.path.to_string_lossy().into_owned())
        .collect();
    assert_eq!(copied, ["assets/films/movie.mp4"]);
    assert!(!qml.contains("m3u8") && !qml.contains("mpd"), "{qml}");
    let warnings: Vec<String> = out
        .diagnostics
        .iter()
        .filter(|d| d.severity >= Severity::Warning)
        .map(ToString::to_string)
        .collect();
    assert!(
        warnings.len() == 2 && warnings.iter().all(|w| w.contains("is a playlist")),
        "{warnings:#?}"
    );
}

/// A list is found however it opens: a DASH manifest after a prolog longer
/// than a probe's first look, one in UTF-16, an SDP description and an IMF
/// composition playlist are left out. A container that has `<MPD` only after
/// a NUL byte is a container, as FFmpeg's probes read it, and is copied.
#[test]
fn a_playlist_is_found_past_its_prolog() {
    let long = format!(
        "<?xml version=\"1.0\"?>\n<!-- {} -->\n<MPD xmlns=\"urn:mpeg:dash:schema:mpd:2011\"></MPD>",
        "x".repeat(4096)
    );
    let utf16: Vec<u8> = "\u{feff}<?xml version=\"1.0\" encoding=\"UTF-16\"?><MPD></MPD>"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let mut container = b"\0\0\0\x18ftypisom\0\0\x02\0isomiso2".to_vec();
    container.extend_from_slice(b"<MPD xmlns=\"urn:mpeg:dash:schema:mpd:2011\">");
    // `Copying` serves what lives as long as the test binary.
    let leak = |b: Vec<u8>| -> &'static [u8] { Box::leak(b.into_boxed_slice()) };
    let served: Vec<(&str, &[u8])> = vec![
            ("https://example.org/films/long.mpd", leak(long.into_bytes())),
            ("https://example.org/films/wide.mpd", leak(utf16)),
            (
                "https://example.org/films/live.sdp",
                b"v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=live\r\nc=IN IP4 127.0.0.1\r\nm=video 5004 RTP/AVP 96\r\n",
            ),
            (
                "https://example.org/films/cpl.xml",
                b"<?xml version=\"1.0\"?>\n<CompositionPlaylist xmlns=\"http://www.smpte-ra.org/schemas/2067-3/2016\"></CompositionPlaylist>",
            ),
            ("https://example.org/films/movie.mp4", leak(container)),
    ];
    let mut copying = Copying {
        served: Box::leak(served.into_boxed_slice()),
        read: Vec::new(),
        streamed: Vec::new(),
    };
    let out = eldur_convert::convert(
        &Input {
            html: r#"<video src="long.mpd"></video><video src="wide.mpd"></video>
<video src="live.sdp"></video><video src="cpl.xml"></video><video src="movie.mp4"></video>"#
                .to_owned(),
            url: "https://example.org/films/page.html".to_owned(),
        },
        &Options::default(),
        &mut copying,
    );
    let copied: Vec<_> = out
        .files
        .iter()
        .filter(|f| f.path.starts_with("assets"))
        .map(|f| f.path.to_string_lossy().into_owned())
        .collect();
    assert_eq!(copied, ["assets/films/movie.mp4"]);
    let warnings: Vec<String> = out
        .diagnostics
        .iter()
        .filter(|d| d.severity >= Severity::Warning)
        .map(ToString::to_string)
        .collect();
    assert!(
        warnings.len() == 4 && warnings.iter().all(|w| w.contains("is a playlist")),
        "{warnings:#?}"
    );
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

#[test]
fn a_file_the_resolver_reported_is_not_reported_again() {
    // A resolver that says why it served nothing (as `eldur_fetch` does,
    // naming the URL and the limit or status): a second warning of the
    // converter's would name the same file without the reason.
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
        fn stream(&mut self, url: &str) -> Option<String> {
            self.refused.push(url.to_owned());
            None
        }
        fn copies_media(&self, url: &str) -> bool {
            url.contains("copied")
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
    let (qml, warnings) = convert(
        r#"<img src="pic.png" width="1" height="1" alt="">
<video src="copied.mp4" poster="poster.png"></video>
<audio autoplay controls><source src="https://cdn.example.net/streamed.ogg"></audio>"#,
        "https://example.org/films/page.html",
        &mut reporting,
    );
    assert_eq!(
        reporting.refused,
        [
            "https://example.org/films/pic.png",
            "https://example.org/films/poster.png",
            "https://example.org/films/copied.mp4",
            "https://cdn.example.net/streamed.ogg"
        ]
    );
    assert!(!qml.contains("example"), "{qml}");
    assert!(
        !warnings.iter().any(|w| w.contains("not found")),
        "{warnings:#?}"
    );
}

#[test]
fn a_relative_base_href_is_applied_once_on_a_fetched_page() {
    // `<base href="media/">` on `…/films/page.html` makes the base
    // `…/films/media/`, against which each reference is joined once: a
    // second join would put `media/` in twice.
    let mut web = Web::new(|url| Some(url.to_owned()));
    let (qml, _) = convert(
        r#"<base href="media/"><video src="clip.webm"></video>
<audio controls><source src="https:sound.ogg"></audio>"#,
        "https://example.org/films/page.html",
        &mut web,
    );
    assert_eq!(
        web.streamed,
        [
            "https://example.org/films/media/clip.webm",
            "https://example.org/films/media/sound.ogg"
        ]
    );
    assert!(!qml.contains("media/media"), "{qml}");

    let mut copying = Copying {
        served: &[("https://example.org/films/media/clip.webm", b"clip")],
        read: Vec::new(),
        streamed: Vec::new(),
    };
    let out = eldur_convert::convert(
        &Input {
            html: r#"<base href="media/"><video src="clip.webm"></video>"#.to_owned(),
            url: "https://example.org/films/page.html".to_owned(),
        },
        &Options::default(),
        &mut copying,
    );
    assert_eq!(copying.read, ["https://example.org/films/media/clip.webm"]);
    assert!(
        out.files.iter().any(|f| f.contents == b"clip"),
        "the clip is copied"
    );
}

#[test]
fn an_image_under_a_relative_base_href_is_read_once_joined() {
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
        r#"<base href="media/"><img src="pic.png" width="4" height="4">
<video poster="https:poster.png" width="4" height="4"></video>"#,
        "https://example.org/films/page.html",
        &mut bases,
    );
    let read: Vec<String> = bases
        .0
        .iter()
        .filter(|(url, _)| url.contains("pic") || url.contains("poster"))
        .map(|(url, base)| {
            url::Url::parse(base)
                .and_then(|b| b.join(url))
                .map_or_else(|e| format!("{url} @ {base}: {e}"), |u| u.to_string())
        })
        .collect();
    assert_eq!(
        read,
        [
            "https://example.org/films/media/pic.png",
            "https://example.org/films/media/poster.png"
        ]
    );
}

#[test]
fn a_copy_that_is_not_served_leaves_no_source_even_from_a_resolver_that_does_not_fetch() {
    // `copies_media` says the player must not reach the file itself, so a
    // copy that failed is not handed to Qt in its place, whatever
    // `fetches_web` says.
    struct CopiesOnly;
    impl Resources for CopiesOnly {
        fn read(&mut self, _url: &str, _base: &str) -> Option<Resource> {
            None
        }
        fn copies_media(&self, _url: &str) -> bool {
            true
        }
    }
    let (qml, warnings) = convert(
        r#"<video src="https://media.example.com/a.mp4"></video>
<img src="https://media.example.com/b.png" width="4" height="4">"#,
        "/home/me/page.html",
        &mut CopiesOnly,
    );
    assert!(!qml.contains("a.mp4"), "{qml}");
    // An image is not a media file the resolver copies: Qt loads it.
    assert!(
        qml.contains(r#""https://media.example.com/b.png""#),
        "{qml}"
    );
    assert_eq!(
        warnings
            .iter()
            .filter(|w| w.contains("a.mp4") && w.contains("not found"))
            .count(),
        1,
        "{warnings:#?}"
    );
}
