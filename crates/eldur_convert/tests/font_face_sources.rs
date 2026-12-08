//! Which of an `@font-face` rule's `src` files the converter writes and
//! loads: a file that is no whole font is skipped for the next, a `data:`
//! source counts against a fetching resolver's limits, and each loader says
//! where in the `src` list it stands.

#[path = "support/box_font.rs"]
mod box_font;

use std::collections::BTreeMap;
use std::path::Path;

use eldur_convert::{Input, Options, Output, Resource, Resources, Severity, convert};

/// The page's directory; with `web`, a resolver that fetches, whose answers
/// to `data:` URLs are the ones in `files` too, and which records what it was
/// asked.
struct Files {
    files: BTreeMap<String, Vec<u8>>,
    web: bool,
    asked: Vec<String>,
}

impl Resources for Files {
    fn read(&mut self, url: &str, _base: &str) -> Option<Resource> {
        self.asked.push(url.to_owned());
        self.files.get(url).map(|bytes| Resource {
            resolved: url.to_owned(),
            bytes: bytes.clone(),
        })
    }

    fn fetches_web(&self) -> bool {
        self.web
    }
}

fn convert_with(css: &str, files: &mut Files) -> Output {
    let input = Input {
        html: format!(
            "<!doctype html><style>{css} p {{ font-family: Face, monospace }}</style><p>X</p>"
        ),
        url: "page.html".to_owned(),
    };
    convert(&input, &Options::default(), files)
}

fn files(web: bool, files: &[(&str, Vec<u8>)]) -> Files {
    Files {
        files: files
            .iter()
            .map(|(name, bytes)| ((*name).to_owned(), bytes.clone()))
            .collect(),
        web,
        asked: Vec::new(),
    }
}

fn written(out: &Output, path: &str) -> Option<Vec<u8>> {
    out.files
        .iter()
        .find(|f| f.path == Path::new(path))
        .map(|f| f.contents.clone())
}

fn warnings_about(out: &Output, text: &str) -> usize {
    out.diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Warning && d.message.contains(text))
        .count()
}

/// A collection or WOFF file cut off after its signature is no font: it is
/// reported and not written, and the TrueType file after it is loaded.
#[test]
fn a_cut_off_collection_or_woff_leaves_the_next_source() {
    for cut in ["cut.ttc", "cut.woff", "cut.woff2"] {
        let signature: &[u8] = match cut {
            "cut.ttc" => b"ttcf",
            "cut.woff" => b"wOFF",
            _ => b"wOF2",
        };
        let mut files = files(
            false,
            &[(cut, signature.to_vec()), ("box.ttf", box_font::ttf())],
        );
        let out = convert_with(
            &format!("@font-face {{ font-family: Face; src: url({cut}), url(box.ttf) }}"),
            &mut files,
        );
        let qml = out.main_qml().expect("Main.qml");
        assert_eq!(written(&out, &format!("assets/{cut}")), None, "{cut}");
        assert_eq!(
            written(&out, "assets/box.ttf"),
            Some(box_font::ttf()),
            "{cut}"
        );
        assert!(qml.contains("source: \"assets/box.ttf\""), "{cut}: {qml}");
        assert!(!qml.contains(&format!("assets/{cut}")), "{cut}: {qml}");
        assert_eq!(
            warnings_about(&out, cut),
            1,
            "{cut}: {:#?}",
            out.diagnostics
        );
    }
}

/// Each loader registers with its place in the `src` list, which decides
/// between two that are both loaded, whichever completes first.
#[test]
fn each_loader_registers_with_its_place_in_the_list() {
    let woff = box_font::woff();
    let mut files = files(
        false,
        &[("box.woff", woff.clone()), ("box.ttf", box_font::ttf())],
    );
    let out = convert_with(
        "@font-face { font-family: Face; src: url(box.woff) format(woff), url(box.ttf) }",
        &mut files,
    );
    let qml = out.main_qml().expect("Main.qml");
    assert_eq!(written(&out, "assets/box.woff"), Some(woff));
    assert!(
        qml.contains("EldurFonts.addFace(\"Face\", eldurFace0, 0);"),
        "{qml}"
    );
    assert!(
        qml.contains("EldurFonts.addFace(\"Face\", eldurFace1, 1);"),
        "{qml}"
    );
}

/// A `data:` source percent-encoded.
fn data_url(bytes: &[u8]) -> String {
    let mut url = "data:font/ttf,".to_owned();
    for byte in bytes {
        url.push_str(&format!("%{byte:02X}"));
    }
    url
}

/// A resolver that fetches the web answers for `data:` URLs too, so that the
/// bytes count against its limits: what it refuses is not written.
#[test]
fn a_fetching_resolver_reads_data_sources() {
    let font = box_font::ttf();
    let url = data_url(&font);
    let css = format!("@font-face {{ font-family: Face; src: url(\"{url}\") }}");

    // It refuses it, over a limit.
    let mut refusing = files(true, &[]);
    let out = convert_with(&css, &mut refusing);
    assert!(refusing.asked.contains(&url), "{:?}", refusing.asked);
    assert!(
        !out.files
            .iter()
            .any(|f| f.path.starts_with("assets") && f.contents == font),
        "{:?}",
        out.files.iter().map(|f| &f.path).collect::<Vec<_>>()
    );
    assert!(!out.main_qml().expect("Main.qml").contains("FontLoader"));
    assert_eq!(warnings_about(&out, "data:"), 1, "{:#?}", out.diagnostics);

    // What it gives is what is written.
    let mut serving = files(true, &[(url.as_str(), font.clone())]);
    let out = convert_with(&css, &mut serving);
    assert!(
        out.files
            .iter()
            .any(|f| f.path.starts_with("assets") && f.contents == font),
        "{:#?}",
        out.diagnostics
    );

    // A resolver that does not fetch is not asked: the URL is decoded here.
    let mut local = files(false, &[]);
    let out = convert_with(&css, &mut local);
    assert!(!local.asked.contains(&url), "{:?}", local.asked);
    assert!(
        out.files
            .iter()
            .any(|f| f.path.starts_with("assets") && f.contents == font),
        "{:#?}",
        out.diagnostics
    );
}
