//! `@font-face` (CSS Fonts 4 §4): the files of the faces the page uses are
//! read through the page's [`Resources`], written beside the QML, and loaded
//! by a `FontLoader` each, which registers itself with `eldur_fonts.js` under
//! the CSS family. A family stack that names the face then resolves to the
//! loaded font's own family name, or, while no source of it has loaded, to the
//! next name of the stack, as CSS falls back from a face it could not load.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use eldur_css::{ComputedStyle, FontFace, StyleMap};
use eldur_dom::Document;
use eldur_qml::{Member, Object, Value};

use crate::diag::Diagnostics;
use crate::images::{asset_path, copy_name, unique_path};
use crate::{OutputFile, Resources};

/// What a source's first bytes say it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    /// TrueType or OpenType (`sfnt`), or a collection of them: every Qt and
    /// Ljós loads it, so the sources after it are not needed.
    Sfnt,
    /// WOFF or WOFF2, which a Qt built without their decompressors does not
    /// load: the sources after it are kept to fall back on.
    Woff,
}

fn format(bytes: &[u8]) -> Option<(Format, &'static str)> {
    match bytes.get(..4)? {
        [0, 1, 0, 0] | b"true" if whole_sfnt(bytes) => Some((Format::Sfnt, "ttf")),
        b"OTTO" if whole_sfnt(bytes) => Some((Format::Sfnt, "otf")),
        b"ttcf" => Some((Format::Sfnt, "ttc")),
        b"wOFF" => Some((Format::Woff, "woff")),
        b"wOF2" => Some((Format::Woff, "woff2")),
        _ => None,
    }
}

/// Whether every table an `sfnt`'s directory lists is inside the file: a
/// cut-off file fails to load, as Chromium's sanitizer refuses it, and Qt
/// warns about it, so it is not written.
fn whole_sfnt(bytes: &[u8]) -> bool {
    let u16_at = |at: usize| {
        bytes
            .get(at..at + 2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
    };
    let u32_at = |at: usize| {
        bytes
            .get(at..at + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let Some(tables) = u16_at(4) else {
        return false;
    };
    tables > 0
        && (0..usize::from(tables)).all(|i| {
            let record = 12 + 16 * i;
            match (u32_at(record + 8), u32_at(record + 12)) {
                (Some(offset), Some(length)) => offset
                    .checked_add(length)
                    .is_some_and(|end| end <= bytes.len()),
                _ => false,
            }
        })
}

/// The families, lowercased, that any style of the page names, in any state.
fn named_families(doc: &Document, styles: &StyleMap) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut add = |style: &ComputedStyle| {
        names.extend(style.font_family.iter().map(|f| f.to_lowercase()));
    };
    for node in doc.descendants(doc.root()) {
        let Some(element) = styles.computed(node) else {
            continue;
        };
        add(&element.style);
        for pseudo in [
            &element.before,
            &element.after,
            &element.placeholder,
            &element.marker,
            &element.first_letter,
        ]
        .into_iter()
        .flatten()
        {
            add(pseudo);
        }
    }
    for variant in &styles.variants {
        for (_, style) in &variant.changed {
            add(style);
        }
    }
    names
}

/// One file of a face, as the `FontLoader` gets it.
struct Source {
    family: String,
    /// The written file, or a remote URL Qt loads itself.
    path: String,
}

/// The `FontLoader`s of the faces the page uses, in the order of the rules
/// and of each rule's `src`, writing the files they load into `files`. With
/// `every_face`, a face no style names yet is kept too: a script may give an
/// element a class that names it.
pub(crate) fn loaders(
    doc: &Document,
    styles: &StyleMap,
    page: &str,
    every_face: bool,
    resources: &mut dyn Resources,
    files: &mut Vec<OutputFile>,
    diags: &mut Diagnostics,
) -> Vec<Member> {
    if styles.font_faces.is_empty() {
        return Vec::new();
    }
    let named = if every_face {
        BTreeSet::new()
    } else {
        named_families(doc, styles)
    };
    // A file two faces (or two sources) name is written once.
    let mut written: BTreeMap<String, Option<(Format, String)>> = BTreeMap::new();
    let mut sources: Vec<Source> = Vec::new();
    for face in &styles.font_faces {
        if !every_face && !named.contains(&face.family.to_lowercase()) {
            continue;
        }
        for path in face_files(face, page, resources, files, diags, &mut written) {
            if !sources
                .iter()
                .any(|s| s.path == path && s.family.eq_ignore_ascii_case(&face.family))
            {
                sources.push(Source {
                    family: face.family.clone(),
                    path,
                });
            }
        }
    }
    sources
        .into_iter()
        .enumerate()
        .map(|(i, source)| {
            let id = format!("eldurFace{i}");
            let mut loader = Object::new("FontLoader").with_id(id.clone());
            loader.set("source", Value::string(source.path));
            let family = serde_json::to_string(&source.family).expect("a string serializes");
            loader.members.push(Member::Handler {
                name: "Component.onCompleted".to_owned(),
                params: Vec::new(),
                body: vec![format!("EldurFonts.addFace({family}, {id});")],
            });
            Member::Child(loader)
        })
        .collect()
}

/// The files of `face` to load, in the order of its `src`: up to and
/// including the first TrueType or OpenType one.
fn face_files(
    face: &FontFace,
    page: &str,
    resources: &mut dyn Resources,
    files: &mut Vec<OutputFile>,
    diags: &mut Diagnostics,
    written: &mut BTreeMap<String, Option<(Format, String)>>,
) -> Vec<String> {
    let mut out = Vec::new();
    for src in &face.sources {
        // Against the sheet's URL (or the document's `<base>`); what is still
        // relative then is read against the page, as an image is.
        let resolved = eldur_css::resolve_url(face.base_url.as_deref(), src);
        let known = written.get(&resolved).cloned();
        let file = match known {
            Some(file) => file,
            None => {
                let file = read(face, src, &resolved, page, resources, files, diags);
                written.insert(resolved, file.clone());
                file
            }
        };
        if let Some((format, path)) = file {
            out.push(path);
            if format == Format::Sfnt {
                break;
            }
        }
    }
    out
}

/// Reads one source and writes it under `assets/`: its path, or the URL when
/// Qt is left to load it, and what it is.
fn read(
    face: &FontFace,
    src: &str,
    resolved: &str,
    page: &str,
    resources: &mut dyn Resources,
    files: &mut Vec<OutputFile>,
    diags: &mut Diagnostics,
) -> Option<(Format, String)> {
    let shown = eldur_css::quoted_reference(src);
    let (bytes, name) = if resolved.starts_with("data:") {
        let bytes = data_url::DataUrl::process(resolved)
            .ok()
            .and_then(|url| url.decode_to_vec().ok())
            .map(|(bytes, _)| bytes);
        let Some(bytes) = bytes else {
            diags.warning(
                "css",
                None,
                format!(
                    "`@font-face` `{}`: a `data:` source that does not decode is skipped",
                    face.family
                ),
            );
            return None;
        };
        (bytes, None)
    } else {
        match resources.read(resolved, page) {
            Some(resource) => {
                let name = copy_name(src, resolved, &resource.resolved, page);
                (resource.bytes, Some(name))
            }
            // Qt fetches what a resolver that does not fetch leaves; it
            // reads the file when it loads it.
            None if resolved.contains("://") && !resources.fetches_web() => {
                return Some((Format::Woff, resolved.to_owned()));
            }
            None => {
                diags.warning(
                    "css",
                    None,
                    format!(
                        "`@font-face` `{}`: `{shown}` was not found; the next family of a list \
                         naming it is used",
                        face.family
                    ),
                );
                return None;
            }
        }
    };
    let Some((format, extension)) = format(&bytes) else {
        diags.warning(
            "css",
            None,
            format!(
                "`@font-face` `{}`: `{}` is not a whole TrueType or OpenType font, nor a WOFF one, and is skipped",
                face.family,
                if name.is_some() { shown.as_ref() } else { "data:" }
            ),
        );
        return None;
    };
    let mut path = asset_path(name.as_deref().unwrap_or("font"));
    if path.extension().is_none() {
        path.set_extension(extension);
    }
    let path: PathBuf = unique_path(path, files);
    let source = path.to_string_lossy().replace('\\', "/");
    files.push(OutputFile {
        path,
        contents: bytes,
    });
    Some((format, source))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_are_read_from_the_first_bytes() {
        // One table, `head`, of 4 bytes right after the directory.
        let mut ttf = vec![0, 1, 0, 0, 0, 1, 0, 16, 0, 0, 0, 0];
        ttf.extend(b"head");
        ttf.extend([0, 0, 0, 0, 0, 0, 0, 28, 0, 0, 0, 4]);
        ttf.extend([1, 2, 3, 4]);
        assert_eq!(format(&ttf), Some((Format::Sfnt, "ttf")));
        let mut otf = ttf.clone();
        otf[..4].copy_from_slice(b"OTTO");
        assert_eq!(format(&otf), Some((Format::Sfnt, "otf")));
        // Cut off inside the table, or inside the directory.
        assert_eq!(format(&ttf[..30]), None);
        assert_eq!(format(&ttf[..12]), None);
        assert_eq!(format(b"ttcf"), Some((Format::Sfnt, "ttc")));
        assert_eq!(format(b"wOF2...."), Some((Format::Woff, "woff2")));
        assert_eq!(format(b"wOFF"), Some((Format::Woff, "woff")));
        assert_eq!(format(b"<!doctype html>"), None);
        assert_eq!(format(b"OT"), None);
    }
}
