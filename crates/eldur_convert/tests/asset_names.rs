//! A copied image is named by the file it is, not by how a reference spells
//! it: an `<img>` in a page and a `url()` in a sheet beside the image reach
//! the same file by different paths, and get the same `assets/` name. A file
//! outside the page's directory is named by its file name: the steps out of
//! the directory are no folder of the output.

use std::collections::BTreeMap;

use eldur_convert::{Input, Options, Resource, Resources};

const DOT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="red"/></svg>"#;
const RING: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><circle cx="4" cy="4" r="3" fill="blue"/></svg>"#;

/// Files by absolute path, resolved as a file system resolver does: against
/// the directory of the base, with `.` and `..` steps taken.
struct Files(BTreeMap<&'static str, &'static str>);

fn resolve(url: &str, base: &str) -> String {
    let mut parts: Vec<&str> = if url.starts_with('/') {
        Vec::new()
    } else {
        let mut dir: Vec<&str> = base.split('/').collect();
        dir.pop();
        dir
    };
    for part in url.split('/') {
        match part {
            "." | "" => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    let joined = parts.join("/");
    if joined.starts_with('/') {
        joined
    } else {
        format!("/{joined}")
    }
}

impl Resources for Files {
    fn read(&mut self, url: &str, base: &str) -> Option<Resource> {
        let path = resolve(url, base);
        self.0.get(path.as_str()).map(|text| Resource {
            resolved: path.clone(),
            bytes: text.as_bytes().to_vec(),
        })
    }
}

fn convert(html: &str, files: &[(&'static str, &'static str)]) -> eldur_convert::Output {
    eldur_convert::convert(
        &Input {
            html: html.to_owned(),
            url: "/cap/stories/a.html".to_owned(),
        },
        &Options::default(),
        &mut Files(files.iter().copied().collect()),
    )
}

fn assets(out: &eldur_convert::Output) -> Vec<String> {
    out.files
        .iter()
        .map(|f| f.path.to_string_lossy().replace('\\', "/"))
        .filter(|p| p.starts_with("assets/"))
        .collect()
}

#[test]
fn an_img_and_a_sheet_url_to_one_file_share_its_name() {
    let out = convert(
        "<!doctype html><html><head><link rel=stylesheet href=\"../assets/s.css\"></head>\
         <body><img src=\"../assets/x.svg\" width=8 height=8><div class=bg></div></body></html>",
        &[
            ("/cap/assets/x.svg", DOT),
            (
                "/cap/assets/s.css",
                ".bg { width: 8px; height: 8px; background: url(x.svg) }",
            ),
        ],
    );
    let qml = out.main_qml().expect("Main.qml");
    assert_eq!(assets(&out), ["assets/x.svg"], "{qml}");
    assert_eq!(qml.matches("\"assets/x.svg\"").count(), 2, "{qml}");
    assert!(!qml.contains("assets/assets"), "{qml}");
}

#[test]
fn a_sheet_url_first_still_shares_the_name() {
    // The background is in the page's own sheet, written from the page.
    let out = convert(
        "<!doctype html><html><head><style>.bg{width:8px;height:8px;\
         background:url(../assets/x.svg)}</style><link rel=stylesheet href=\"../assets/s.css\">\
         </head><body><div class=bg></div><div class=other></div>\
         <img src=\"../assets/x.svg\" width=8 height=8></body></html>",
        &[
            ("/cap/assets/x.svg", DOT),
            (
                "/cap/assets/s.css",
                ".other { width: 8px; height: 8px; background: url(x.svg) }",
            ),
        ],
    );
    let qml = out.main_qml().expect("Main.qml");
    assert_eq!(assets(&out), ["assets/x.svg"], "{qml}");
}

#[test]
fn a_file_inside_the_page_directory_keeps_its_folders() {
    let out = convert(
        "<!doctype html><html><body><img src=\"img/./x.svg\" width=8 height=8>\
         <img src=\"../other/x.svg\" width=8 height=8></body></html>",
        &[("/cap/stories/img/x.svg", DOT), ("/cap/other/x.svg", RING)],
    );
    let qml = out.main_qml().expect("Main.qml");
    assert_eq!(assets(&out), ["assets/img/x.svg", "assets/x.svg"], "{qml}");
}

#[test]
fn a_video_poster_and_media_files_are_named_by_the_file_too() {
    // A poster outside the page's directory takes its file name; a media
    // file below it keeps its folders, however the reference spells them.
    let out = convert(
        "<!doctype html><html><body>\
         <video poster=\"../assets/p.svg\" src=\"media/../media/clip.webm\" width=8 height=8></video>\
         <audio controls><source src=\"./media/tone.ogg\"></audio></body></html>",
        &[
            ("/cap/assets/p.svg", DOT),
            ("/cap/stories/media/clip.webm", "webm"),
            ("/cap/stories/media/tone.ogg", "ogg"),
        ],
    );
    let qml = out.main_qml().expect("Main.qml");
    let mut names = assets(&out);
    names.sort();
    assert_eq!(
        names,
        [
            "assets/media/clip.webm",
            "assets/media/tone.ogg",
            "assets/p.svg"
        ],
        "{qml}"
    );
    assert!(qml.contains("\"assets/p.svg\""), "{qml}");
    assert!(qml.contains("\"assets/media/clip.webm\""), "{qml}");
    assert!(qml.contains("\"assets/media/tone.ogg\""), "{qml}");
}
