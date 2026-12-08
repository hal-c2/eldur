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
    /// load: the sources after it are kept to fall back on. Only its header
    /// and directories are checked; what they hold is Qt's to decompress.
    Woff,
}

fn format(bytes: &[u8]) -> Option<(Format, &'static str)> {
    match bytes.get(..4)? {
        [0, 1, 0, 0] | b"true" if whole_sfnt(bytes, 0) => Some((Format::Sfnt, "ttf")),
        b"OTTO" if whole_sfnt(bytes, 0) => Some((Format::Sfnt, "otf")),
        b"ttcf" if whole_collection(bytes) => Some((Format::Sfnt, "ttc")),
        b"wOFF" if whole_woff(bytes) => Some((Format::Woff, "woff")),
        b"wOF2" if whole_woff2(bytes) => Some((Format::Woff, "woff2")),
        _ => None,
    }
}

/// Big-endian reads that are `None` past the end.
fn u16_at(bytes: &[u8], at: usize) -> Option<usize> {
    bytes
        .get(at..at.checked_add(2)?)
        .map(|b| usize::from(u16::from_be_bytes([b[0], b[1]])))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<usize> {
    bytes
        .get(at..at.checked_add(4)?)
        .and_then(|b| usize::try_from(u32::from_be_bytes([b[0], b[1], b[2], b[3]])).ok())
}

/// Whether `length` bytes from `offset` are inside the file.
fn inside(bytes: &[u8], offset: usize, length: usize) -> bool {
    offset
        .checked_add(length)
        .is_some_and(|end| end <= bytes.len())
}

/// Whether every table the `sfnt` directory at `at` lists is inside the
/// file (a collection's offsets count from its start too): a cut-off file
/// fails to load, as Chromium's sanitizer refuses it, and Qt warns about it,
/// so it is not written.
fn whole_sfnt(bytes: &[u8], at: usize) -> bool {
    let Some(tables) = at.checked_add(4).and_then(|n| u16_at(bytes, n)) else {
        return false;
    };
    tables > 0
        && (0..tables).all(|i| {
            let record = at + 12 + 16 * i;
            match (u32_at(bytes, record + 8), u32_at(bytes, record + 12)) {
                (Some(offset), Some(length)) => inside(bytes, offset, length),
                _ => false,
            }
        })
}

/// A TrueType collection (OpenType's `ttcf` header, version 1.0 or 2.0):
/// its header is whole, a signature version 2.0's names is in the file, and
/// every font it lists is a whole `sfnt` after the header.
fn whole_collection(bytes: &[u8]) -> bool {
    let (Some(major), Some(fonts)) = (u16_at(bytes, 4), u32_at(bytes, 8)) else {
        return false;
    };
    let Some(offsets) = fonts.checked_mul(4) else {
        return false;
    };
    // Version 2.0 adds the signature's tag, length and offset.
    let header = match major {
        1 => 12 + offsets,
        2 => 12 + offsets + 12,
        _ => return false,
    };
    let signed = major != 2
        || match (
            bytes.get(header - 12..header - 8),
            u32_at(bytes, header - 8),
            u32_at(bytes, header - 4),
        ) {
            (Some(b"DSIG"), Some(length), Some(offset)) => inside(bytes, offset, length),
            (Some(_), Some(_), Some(_)) => true,
            _ => false,
        };
    fonts > 0
        && inside(bytes, 0, header)
        && signed
        && (0..fonts).all(|i| {
            u32_at(bytes, 12 + 4 * i).is_some_and(|at| {
                at >= header
                    && matches!(
                        bytes.get(at..at.saturating_add(4)),
                        Some([0, 1, 0, 0] | b"true" | b"OTTO")
                    )
                    && whole_sfnt(bytes, at)
            })
        })
}

/// The metadata and private blocks a WOFF header points at, when it has
/// them, are inside the file.
fn blocks_inside(bytes: &[u8], blocks: [(usize, usize); 2]) -> bool {
    blocks.into_iter().all(|(offset, length)| {
        match (u32_at(bytes, offset), u32_at(bytes, length)) {
            (Some(0), _) => true,
            (Some(offset), Some(length)) => inside(bytes, offset, length),
            _ => false,
        }
    })
}

/// A WOFF file (WOFF 1.0 §3–5) whose header and directory say it is whole:
/// it is as long as its header says, and every table, compressed to no more
/// than it holds, is in it. The tables are not decompressed: Qt does that.
fn whole_woff(bytes: &[u8]) -> bool {
    let (Some(length), Some(tables)) = (u32_at(bytes, 8), u16_at(bytes, 12)) else {
        return false;
    };
    length == bytes.len()
        && tables > 0
        && inside(bytes, 44, 20 * tables)
        && blocks_inside(bytes, [(24, 28), (36, 40)])
        && (0..tables).all(|i| {
            let entry = 44 + 20 * i;
            match (
                u32_at(bytes, entry + 4),
                u32_at(bytes, entry + 8),
                u32_at(bytes, entry + 12),
            ) {
                (Some(offset), Some(compressed), Some(original)) => {
                    compressed <= original && inside(bytes, offset, compressed)
                }
                _ => false,
            }
        })
}

/// A WOFF2 file (WOFF 2.0 §4–5) whose header and directories say it is
/// whole: as long as its header says, with its table directory, its
/// collection directory if it has one, and its Brotli stream in it. The
/// stream is not decompressed: Qt does that.
fn whole_woff2(bytes: &[u8]) -> bool {
    let (Some(length), Some(flavor), Some(tables), Some(stream)) = (
        u32_at(bytes, 8),
        bytes.get(4..8),
        u16_at(bytes, 12),
        u32_at(bytes, 20),
    ) else {
        return false;
    };
    if length != bytes.len() || tables == 0 || !blocks_inside(bytes, [(28, 32), (40, 44)]) {
        return false;
    }
    let mut at = 48;
    for _ in 0..tables {
        let Some(&flags) = bytes.get(at) else {
            return false;
        };
        at += 1;
        if flags & 0x3f == 0x3f {
            at += 4;
        }
        if base128(bytes, &mut at).is_none() {
            return false;
        }
        // `glyf` and `loca` are transformed by version 0, the others by any
        // other version; a transformed table gives its transformed length.
        let version = flags >> 6;
        let transformed = if matches!(flags & 0x3f, 10 | 11) {
            version == 0
        } else {
            version != 0
        };
        if transformed && base128(bytes, &mut at).is_none() {
            return false;
        }
    }
    if flavor == b"ttcf" && !woff2_collection(bytes, &mut at) {
        return false;
    }
    inside(bytes, at, stream)
}

/// Steps over a WOFF2 collection directory (WOFF 2.0 §5.2).
fn woff2_collection(bytes: &[u8], at: &mut usize) -> bool {
    *at += 4; // version
    let Some(fonts) = uint255(bytes, at) else {
        return false;
    };
    (0..fonts).all(|_| {
        let Some(tables) = uint255(bytes, at) else {
            return false;
        };
        *at += 4; // flavor
        (0..tables).all(|_| uint255(bytes, at).is_some())
    })
}

/// WOFF 2.0's `UIntBase128`: at most five bytes, none of them a leading zero,
/// within 32 bits.
fn base128(bytes: &[u8], at: &mut usize) -> Option<u32> {
    let mut value: u32 = 0;
    for i in 0..5 {
        let byte = *bytes.get(*at)?;
        *at += 1;
        if i == 0 && byte == 0x80 {
            return None;
        }
        if value & 0xfe00_0000 != 0 {
            return None;
        }
        value = (value << 7) | u32::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

/// WOFF 2.0's `255UInt16`.
fn uint255(bytes: &[u8], at: &mut usize) -> Option<usize> {
    let code = *bytes.get(*at)?;
    *at += 1;
    let next = |at: &mut usize| -> Option<usize> {
        let byte = *bytes.get(*at)?;
        *at += 1;
        Some(usize::from(byte))
    };
    match code {
        253 => {
            let value = u16_at(bytes, *at)?;
            *at += 2;
            Some(value)
        }
        254 => next(at).map(|v| v + 253 * 2),
        255 => next(at).map(|v| v + 253),
        code => Some(usize::from(code)),
    }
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
                // Qt completes the loaders in no set order: the index keeps
                // the list's.
                body: vec![format!("EldurFonts.addFace({family}, {id}, {i});")],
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
    // A resolver that fetches counts the bytes of a `data:` URL against its
    // limits as it does a fetched file's; one that does not leaves it here.
    let (bytes, name) = if resolved.starts_with("data:") && !resources.fetches_web() {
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
                // A `data:` URL names no file.
                let name = (!resolved.starts_with("data:"))
                    .then(|| copy_name(src, resolved, &resource.resolved, page));
                (resource.bytes, name)
            }
            // Qt fetches what a resolver that does not fetch leaves; it
            // reads the file when it loads it.
            None if resolved.contains("://") && !resources.fetches_web() => {
                return Some((Format::Woff, resolved.to_owned()));
            }
            None => {
                let shown = if resolved.starts_with("data:") {
                    "data:"
                } else {
                    shown.as_ref()
                };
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

    /// One table, `head`, of 4 bytes right after the directory.
    fn ttf() -> Vec<u8> {
        let mut ttf = vec![0, 1, 0, 0, 0, 1, 0, 16, 0, 0, 0, 0];
        ttf.extend(b"head");
        ttf.extend([0, 0, 0, 0, 0, 0, 0, 28, 0, 0, 0, 4]);
        ttf.extend([1, 2, 3, 4]);
        ttf
    }

    /// `ttf()` as the one font of a collection: its directory after the
    /// collection's header, and its table offsets, which count from the
    /// collection's start, moved with it.
    fn ttc() -> Vec<u8> {
        let mut ttc = b"ttcf".to_vec();
        ttc.extend([0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 16]);
        let mut font = ttf();
        font[12 + 8..12 + 12].copy_from_slice(&(28u32 + 16).to_be_bytes());
        ttc.extend(font);
        ttc
    }

    /// A WOFF of `ttf()`'s one table, stored uncompressed.
    fn woff() -> Vec<u8> {
        let mut woff = b"wOFF".to_vec();
        woff.extend([0, 1, 0, 0]); // flavor
        woff.extend(68u32.to_be_bytes()); // length
        woff.extend([0, 1, 0, 0]); // numTables, reserved
        woff.extend(32u32.to_be_bytes()); // totalSfntSize
        woff.extend([0, 1, 0, 0]); // version
        woff.extend([0; 20]); // metadata and private block: none
        woff.extend(b"head");
        woff.extend(64u32.to_be_bytes()); // offset
        woff.extend(4u32.to_be_bytes()); // compLength
        woff.extend(4u32.to_be_bytes()); // origLength
        woff.extend([0; 4]); // checksum
        woff.extend([1, 2, 3, 4]);
        woff
    }

    /// A WOFF2 of one `head` table, whose Brotli stream is 4 bytes.
    fn woff2() -> Vec<u8> {
        let mut woff2 = b"wOF2".to_vec();
        woff2.extend([0, 1, 0, 0]); // flavor
        woff2.extend(54u32.to_be_bytes()); // length
        woff2.extend([0, 1, 0, 0]); // numTables, reserved
        woff2.extend(32u32.to_be_bytes()); // totalSfntSize
        woff2.extend(4u32.to_be_bytes()); // totalCompressedSize
        woff2.extend([0, 1, 0, 0]); // version
        woff2.extend([0; 20]); // metadata and private block: none
        // `head` (known tag 1, no transform), 4 bytes long.
        woff2.extend([1, 4]);
        woff2.extend([1, 2, 3, 4]);
        woff2
    }

    #[test]
    fn formats_are_read_from_the_first_bytes() {
        let ttf = ttf();
        assert_eq!(format(&ttf), Some((Format::Sfnt, "ttf")));
        let mut otf = ttf.clone();
        otf[..4].copy_from_slice(b"OTTO");
        assert_eq!(format(&otf), Some((Format::Sfnt, "otf")));
        // Cut off inside the table, or inside the directory.
        assert_eq!(format(&ttf[..30]), None);
        assert_eq!(format(&ttf[..12]), None);
        assert_eq!(format(&ttc()), Some((Format::Sfnt, "ttc")));
        assert_eq!(format(&woff()), Some((Format::Woff, "woff")));
        assert_eq!(format(&woff2()), Some((Format::Woff, "woff2")));
        assert_eq!(format(b"<!doctype html>"), None);
        assert_eq!(format(b"OT"), None);
    }

    /// A cut-off collection is no font, so the sources after it are read.
    #[test]
    fn a_collection_is_whole_only_with_every_font_in_it() {
        let ttc = ttc();
        assert_eq!(format(b"ttcf"), None);
        // Cut off in the header, in the font's directory, in its table.
        assert_eq!(format(&ttc[..14]), None);
        assert_eq!(format(&ttc[..30]), None);
        assert_eq!(format(&ttc[..ttc.len() - 1]), None);
        // No fonts, or one past the end.
        let mut empty = ttc.clone();
        empty[8..12].copy_from_slice(&0u32.to_be_bytes());
        assert_eq!(format(&empty), None);
        let mut past = ttc.clone();
        past[12..16].copy_from_slice(&1000u32.to_be_bytes());
        assert_eq!(format(&past), None);
        // A font that is not one.
        let mut other = ttc;
        other[16..20].copy_from_slice(b"wOFF");
        assert_eq!(format(&other), None);
    }

    /// A version 2.0 collection's header has its `DSIG` fields after the
    /// offsets (OpenType's TTC header): a font is past them, and a signature
    /// the header names is in the file. No other version is a collection.
    #[test]
    fn a_collection_header_is_whole_for_its_version() {
        let mut v2 = b"ttcf".to_vec();
        v2.extend([0, 2, 0, 0, 0, 0, 0, 1, 0, 0, 0, 28]);
        v2.extend([0; 12]); // no signature
        let mut font = ttf();
        font[12 + 8..12 + 12].copy_from_slice(&(28u32 + 28).to_be_bytes());
        v2.extend(font);
        assert_eq!(format(&v2), Some((Format::Sfnt, "ttc")));
        // Cut off in the signature fields.
        assert_eq!(format(&v2[..20]), None);
        // A signature past the end.
        let mut signed = v2.clone();
        signed[16..20].copy_from_slice(b"DSIG");
        signed[20..24].copy_from_slice(&8u32.to_be_bytes());
        signed[24..28].copy_from_slice(&1000u32.to_be_bytes());
        assert_eq!(format(&signed), None);
        // A version 1.0 font where version 2.0's signature fields are.
        let mut overlapping = ttc();
        overlapping[4..8].copy_from_slice(&[0, 2, 0, 0]);
        assert_eq!(format(&overlapping), None);
        // No such version.
        let mut v3 = ttc();
        v3[4..8].copy_from_slice(&[0, 3, 0, 0]);
        assert_eq!(format(&v3), None);
    }

    /// A WOFF is checked as far as its header says, without decompressing:
    /// the file is as long as it says, and its tables and blocks are in it.
    #[test]
    fn a_woff_is_whole_only_as_long_as_its_header_says() {
        let woff = woff();
        assert_eq!(format(b"wOFF"), None);
        assert_eq!(format(&woff[..44]), None);
        assert_eq!(format(&woff[..woff.len() - 1]), None);
        // Longer than it says.
        let mut longer = woff.clone();
        longer.push(0);
        assert_eq!(format(&longer), None);
        // A table past the end, or compressed to more than it holds.
        let mut past = woff.clone();
        past[48..52].copy_from_slice(&66u32.to_be_bytes());
        assert_eq!(format(&past), None);
        let mut grown = woff.clone();
        grown[52..56].copy_from_slice(&8u32.to_be_bytes());
        assert_eq!(format(&grown), None);
        // A metadata block past the end.
        let mut meta = woff.clone();
        meta[24..28].copy_from_slice(&64u32.to_be_bytes());
        meta[28..32].copy_from_slice(&8u32.to_be_bytes());
        assert_eq!(format(&meta), None);
        // No tables.
        let mut none = woff;
        none[12..14].copy_from_slice(&0u16.to_be_bytes());
        assert_eq!(format(&none), None);
    }

    #[test]
    fn a_woff2_is_whole_only_as_long_as_its_header_says() {
        let woff2 = woff2();
        assert_eq!(format(b"wOF2...."), None);
        assert_eq!(format(&woff2[..48]), None);
        assert_eq!(format(&woff2[..woff2.len() - 1]), None);
        // The Brotli stream runs past the end.
        let mut stream = woff2.clone();
        stream[20..24].copy_from_slice(&8u32.to_be_bytes());
        assert_eq!(format(&stream), None);
        // A table directory that runs into the stream: a tag the flags say
        // follows, or a length that goes on.
        let mut tag = woff2.clone();
        tag[48] = 63;
        assert_eq!(format(&tag), None);
        let mut length = woff2.clone();
        length[49] = 0x84;
        assert_eq!(format(&length), None);
        // A transformed `glyf` has its transformed length too.
        let mut glyf = woff2.clone();
        glyf[48] = 10;
        assert_eq!(format(&glyf), None);
        let mut both = woff2;
        both[48] = 10;
        both.insert(50, 4);
        both[8..12].copy_from_slice(&55u32.to_be_bytes());
        assert_eq!(format(&both), Some((Format::Woff, "woff2")));
    }
}
