//! The page's `<img>` files: copied under `assets/` so that the QML refers
//! to them relatively, with their intrinsic sizes read from the file
//! headers (the converter lays out before Qt loads anything).

use std::collections::BTreeMap;
use std::path::PathBuf;

use eldur_dom::{Document, NodeId};

use crate::diag::Diagnostics;
use crate::{OutputFile, Resources};

/// What an `<img>` shows.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ImageAsset {
    /// The `Image.source`: a copied file under `assets/`, or the URL when
    /// it is a `data:` URL or a remote one the resolver does not serve and
    /// does not fetch ([`Resources::fetches_web`]).
    pub source: String,
    /// What the file says of its size; `None` when it was not read (a
    /// remote or `data:` URL, which Qt loads itself).
    pub natural: Option<Natural>,
}

/// A file's natural dimensions (CSS Images 3 §4.1), each of which it may
/// lack: an SVG with only a `width` has no natural height, one with only a
/// `viewBox` has just a ratio (Chromium then fills the container's width).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Natural {
    pub width: Option<f32>,
    pub height: Option<f32>,
    /// Height over width.
    pub ratio: Option<f32>,
}

impl Natural {
    pub fn size(&self) -> Option<(f32, f32)> {
        self.width.zip(self.height)
    }
}

#[derive(Debug, Default)]
pub(crate) struct Images {
    pub by_node: BTreeMap<NodeId, ImageAsset>,
    /// A background's `url()` as written → its `Image.source`.
    pub backgrounds: BTreeMap<String, String>,
    /// The background images no file was found for, each reported once
    /// (here or by the resolver): the elements that use one add nothing.
    pub unserved: std::collections::BTreeSet<String>,
    /// The `MediaPlayer.source` of each `<video>` and `<audio>` with one.
    pub media: BTreeMap<NodeId, String>,
    pub files: Vec<OutputFile>,
}

pub(crate) fn collect(
    doc: &Document,
    base: &str,
    resources: &mut dyn Resources,
    diags: &mut Diagnostics,
) -> Images {
    let mut images = Images::default();
    // Resolved file → asset path, so a file used twice is copied once.
    let mut copied: BTreeMap<String, ImageAsset> = BTreeMap::new();
    // A `src` resolves against `<base href>` as a style sheet's does.
    let base_href = eldur_css::document_base_href(doc);
    for node in doc.descendants(doc.root()) {
        let Some(element) = doc.element(node) else {
            continue;
        };
        // A video's poster is its picture, and its size, until a frame
        // comes (HTML §4.8.9, measured in Chromium). An object is an image
        // only when its data is one.
        let src = match (element.is_html(), element.local_name()) {
            (true, "img") => element.attr("src"),
            (true, "video") => element.attr("poster"),
            _ => object_image(element),
        };
        let Some(src) = src.map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        if let Some(asset) = copy(
            CopyCx {
                doc,
                node,
                base,
                base_href: base_href.as_deref(),
                resources: &mut *resources,
                diags: &mut *diags,
            },
            src,
            File::Image,
            &mut images,
            &mut copied,
        ) {
            images.by_node.insert(node, asset);
        }
    }
    for node in doc.descendants(doc.root()) {
        let Some(src) = media_source(doc, node) else {
            continue;
        };
        if let Some(asset) = copy(
            CopyCx {
                doc,
                node,
                base,
                base_href: base_href.as_deref(),
                resources: &mut *resources,
                diags: &mut *diags,
            },
            src,
            File::Media,
            &mut images,
            &mut copied,
        ) {
            images.media.insert(node, asset.source);
        }
    }
    images
}

/// What a copied file is shown as.
#[derive(Clone, Copy, PartialEq, Eq)]
enum File {
    /// A picture whose size the layout reads.
    Image,
    /// A `<video>` or `<audio>` resource, which Qt's player reads.
    Media,
}

struct CopyCx<'a, 'r> {
    doc: &'a Document,
    node: NodeId,
    base: &'a str,
    base_href: Option<&'a str>,
    resources: &'r mut dyn Resources,
    diags: &'r mut Diagnostics,
}

/// The file `src` names, copied under `assets/` when the resolver serves it.
fn copy(
    mut cx: CopyCx<'_, '_>,
    src: &str,
    kind: File,
    images: &mut Images,
    copied: &mut BTreeMap<String, ImageAsset>,
) -> Option<ImageAsset> {
    let resolved = eldur_css::resolve_url(cx.base_href, src);
    // On the web, a reference resolves against `<base href>` (else the
    // page) by the URL standard: `https:pic.png` on an `https` document is
    // relative to it, which a reference read on its own would take for a
    // host. `src` as written is joined to that base, once: `resolved`
    // already has a relative `<base href>` in it, which a join to the base
    // would add a second time. A page on disk keeps its base and
    // `resolved`: its resolver reads paths.
    let web_base = web_base(cx.base, cx.base_href).map(String::from);
    let (reference, base) = match web_base.as_deref() {
        Some(web) => (src, web),
        None => (resolved.as_str(), cx.base),
    };
    // Qt loads these itself; the layout uses the element's width and
    // height attributes. A remote one is copied when the resolver serves it
    // (a fetched page's does); one a resolver that fetches refused is not
    // handed to Qt, which would load it under none of the resolver's rules.
    // A `data:` image's size is read from the URL: Qt loads it itself, but
    // the layout wants the size first.
    let pass_through = || ImageAsset {
        source: resolved.clone(),
        natural: match kind {
            File::Image => data_natural(&resolved),
            File::Media => None,
        },
    };
    let remote = resolved.contains("://");
    if resolved.starts_with("data:") {
        return Some(pass_through());
    }
    // A remote media file is streamed as a browser streams it (it may be
    // long, or live), where the resolver lets Qt reach it, or copied where
    // the resolver's rules must hold for every byte the player reads. A
    // relative one is remote when the document is: what it is resolved
    // against decides.
    let copied_url = if kind == File::Media
        && let Some(absolute) = absolute_url(reference, base)
    {
        if !cx.resources.copies_media(&absolute) {
            if let Some(source) = cx.resources.stream(&absolute) {
                return Some(ImageAsset {
                    source,
                    natural: None,
                });
            }
            if !cx.resources.reported(&absolute, base) {
                not_found(&mut cx, src, kind);
            }
            return None;
        }
        // A fragment is no part of a request; Qt reads none from a file.
        let request = absolute.split_once('#').map_or(&*absolute, |(at, _)| at);
        Some(request.to_owned())
    } else {
        None
    };
    // On the web, a reference with only a fragment (`#view`) names the
    // base's document, which a resolver given `#view` alone reads as no
    // request at all, so it is handed the URL. Any other is handed as
    // written: the copy is named after the path it gives.
    let web_url = (web_base.is_some() && reference.starts_with('#'))
        .then(|| absolute_url(reference, base))
        .flatten();
    let at = copied_url
        .as_deref()
        .or(web_url.as_deref())
        .unwrap_or(reference);
    let Some(resource) = cx.resources.read(at, base) else {
        // A copy that was not served is not handed to Qt in its place: the
        // resolver copies a file the player must not reach itself.
        if remote && copied_url.is_none() && !cx.resources.fetches_web() {
            return Some(pass_through());
        }
        if !cx.resources.reported(at, base) {
            not_found(&mut cx, src, kind);
        }
        return None;
    };
    // A playlist names the files the player is to fetch: copied, it would
    // have the player reach them (a key, a segment, at any address) under
    // none of the resolver's rules, which the copy is for.
    if copied_url.is_some() && is_playlist(&resource.bytes) {
        cx.diags.warning(
            "html",
            crate::boxes::node_line(cx.doc, cx.node),
            format!(
                "media file `{}` is a playlist, whose parts the player would fetch \
                 outside the resolver's rules; the element is left without a source",
                eldur_css::quoted_reference(src)
            ),
        );
        return None;
    }
    if let Some(asset) = copied.get(&resource.resolved) {
        return Some(asset.clone());
    }
    let path = unique_path(
        asset_path(&copy_name(src, at, &resource.resolved, cx.base)),
        &images.files,
    );
    // The size is read from the file as written, before the copy drops
    // what Chromium ignores: how Chromium sizes it depends on those.
    let (natural, contents) = match kind {
        File::Image => (
            Some(intrinsic_size(&resource.bytes)),
            drawable(resource.bytes),
        ),
        File::Media => (None, resource.bytes),
    };
    let asset = ImageAsset {
        source: path.to_string_lossy().replace('\\', "/"),
        natural,
    };
    images.files.push(OutputFile { path, contents });
    copied.insert(resource.resolved, asset.clone());
    Some(asset)
}

/// Whether `bytes` are a list of other files a player opens in turn: an HLS
/// or a DASH manifest, FFmpeg's concat list, an SDP description (whose
/// streams the player connects to) or an IMF composition playlist.
///
/// FFmpeg's probes read their signatures as C strings, which end at the
/// first NUL byte, and a DASH or IMF one anywhere before it: so the text is
/// what comes before the first NUL, however long a prolog or comment it
/// opens with, and a file that has a NUL before any signature is a
/// container's bytes, not a list. The player also picks a demuxer by the
/// file's extension, and the XML ones read UTF-16 as well, so a file in
/// UTF-16 is read as that text too.
fn is_playlist(bytes: &[u8]) -> bool {
    let text = &bytes[..bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len())];
    names_files(text) || utf16(bytes).is_some_and(|text| names_files(text.as_bytes()))
}

fn names_files(text: &[u8]) -> bool {
    let text = text.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(text);
    let start = text
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(text.len());
    let head = &text[start..];
    let has = |needle: &[u8]| {
        text.windows(needle.len())
            .any(|w| w.eq_ignore_ascii_case(needle))
    };
    head.starts_with(b"#EXTM3U")
        || head.starts_with(b"ffconcat version")
        || has(b"<mpd")
        || has(b"<compositionplaylist")
        || text.split(|&b| b == b'\n').any(|line| {
            let line = line.trim_ascii_start();
            line.starts_with(b"c=IN IP")
        })
}

/// `bytes` as text when they are UTF-16, as an XML parser takes them: with
/// a byte order mark, or opening with a `<` either way round.
fn utf16(bytes: &[u8]) -> Option<String> {
    let (little, body) = match bytes {
        [0xFF, 0xFE, rest @ ..] => (true, rest),
        [0xFE, 0xFF, rest @ ..] => (false, rest),
        [b'<', 0, ..] => (true, bytes),
        [0, b'<', ..] => (false, bytes),
        _ => return None,
    };
    let units = body.as_chunks::<2>().0.iter().map(|&pair| {
        if little {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        }
    });
    Some(
        char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect(),
    )
}

fn not_found(cx: &mut CopyCx<'_, '_>, src: &str, kind: File) {
    let what = match kind {
        File::Image => "image",
        File::Media => "media file",
    };
    cx.diags.warning(
        "html",
        crate::boxes::node_line(cx.doc, cx.node),
        format!(
            "{what} `{}` was not found; an empty placeholder keeps its space",
            eldur_css::quoted_reference(src)
        ),
    );
}

/// The `http(s)` URL a document's references resolve against: `<base
/// href>` resolved against the page's URL, else the page's URL, or an
/// absolute `<base href>` of a page on disk. `None` when neither is on the
/// web.
fn web_base(page: &str, base_href: Option<&str>) -> Option<url::Url> {
    let page = url::Url::parse(page.trim()).ok();
    let href = base_href.map(str::trim);
    let base = match (page, href) {
        (Some(page), Some(href)) => page.join(href).unwrap_or(page),
        (Some(page), None) => page,
        (None, Some(href)) => url::Url::parse(href).ok()?,
        (None, None) => return None,
    };
    matches!(base.scheme(), "http" | "https").then_some(base)
}

/// `reference` as an absolute URL other than `data:`, when it is one or the
/// document's base makes it one; `None` for a file path. A fragment is
/// kept: a media fragment (`#t=10`) is the player's.
fn absolute_url(reference: &str, base: &str) -> Option<String> {
    // Against a base on the web, as a browser resolves it, so that a
    // reference with the base's scheme and no `//` stays relative; an
    // absolute one comes out as it is.
    let absolute = match url::Url::parse(base.trim())
        .ok()
        .filter(|b| matches!(b.scheme(), "http" | "https"))
    {
        Some(base) => base.join(reference).ok()?,
        // A page read from disk names its files by path, which the
        // resolver reads; only an absolute URL is remote.
        None => url::Url::parse(reference).ok()?,
    };
    (absolute.scheme() != "data" && absolute.scheme() != "file" && absolute.has_host())
        .then(|| absolute.to_string())
}

/// The resource a `<video>` or `<audio>` plays: its `src`, else its first
/// `<source>` child with one (HTML §4.8.11.5, the resource selection
/// algorithm). The others are tried by a browser only when one fails.
pub(crate) fn media_source(doc: &Document, node: NodeId) -> Option<&str> {
    let element = doc.element(node)?;
    if !element.is_html() || !matches!(element.local_name(), "video" | "audio") {
        return None;
    }
    if element.has_attr("src") {
        return element.attr("src").map(str::trim).filter(|s| !s.is_empty());
    }
    doc.element_children(node)
        .filter_map(|c| doc.element(c))
        .filter(|e| e.is_html() && e.local_name() == "source")
        .find_map(|e| e.attr("src").map(str::trim).filter(|s| !s.is_empty()))
}

/// The files of every `background-image` an element has or takes in a state.
/// A computed style no longer says which sheet its `url()` came from, so each
/// sheet's base is tried after the document's.
pub(crate) fn collect_backgrounds(
    images: &mut Images,
    doc: &Document,
    styles: &eldur_css::StyleMap,
    sheets: &[eldur_css::Stylesheet],
    base: &str,
    resources: &mut dyn Resources,
    diags: &mut Diagnostics,
) {
    let mut urls: BTreeMap<String, FirstUse> = BTreeMap::new();
    let mut add = |node: NodeId, style: &eldur_css::ComputedStyle| {
        let line = crate::boxes::node_line(doc, node);
        if let Some(url) = &style.list_style_image {
            urls.entry(url.clone()).or_insert(FirstUse {
                line,
                marker_only: true,
            });
        }
        for layer in &style.background_layers {
            if let Some(eldur_css::Image::Url(url)) = &layer.image {
                urls.entry(url.clone())
                    .or_insert(FirstUse {
                        line,
                        marker_only: false,
                    })
                    .marker_only = false;
            }
        }
    };
    for node in doc.descendants(doc.root()) {
        if let Some(style) = styles.style(node) {
            add(node, style);
        }
    }
    for variant in &styles.variants {
        for (node, style) in &variant.changed {
            add(*node, style);
        }
    }
    add_background_files(images, urls, sheets, base, resources, diags);
}

/// Where a background image is first used, for the warning when its file
/// is not found.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FirstUse {
    pub line: Option<u32>,
    /// Used only as a `list-style-image`, for which a disc is drawn.
    pub marker_only: bool,
}

/// Copies the files of `urls`, each once, under `assets/`. One not found is
/// reported once, where it is first used, unless the resolver said why.
pub(crate) fn add_background_files(
    images: &mut Images,
    urls: BTreeMap<String, FirstUse>,
    sheets: &[eldur_css::Stylesheet],
    base: &str,
    resources: &mut dyn Resources,
    diags: &mut Diagnostics,
) {
    for (url, first) in urls {
        if images.backgrounds.contains_key(&url) || images.unserved.contains(&url) {
            continue;
        }
        if url.starts_with("data:") {
            images.backgrounds.insert(url.clone(), url);
            continue;
        }
        // An absolute URL needs no base; a remote one Qt loads itself when
        // the resolver neither serves nor fetches it.
        let remote = url.contains("://");
        let bases: Vec<&str> = if remote {
            vec![base]
        } else {
            std::iter::once(base)
                .chain(sheets.iter().filter_map(|s| s.base_url.as_deref()))
                .collect()
        };
        let Some(mut resource) = resources.read_any(&url, &bases) else {
            if remote && !resources.fetches_web() {
                images.backgrounds.insert(url.clone(), url);
                continue;
            }
            if !bases.iter().any(|b| resources.reported(&url, b)) {
                let quoted = eldur_css::quoted_reference(&url);
                diags.warning(
                    "css",
                    first.line,
                    if first.marker_only {
                        format!("`list-style-image` `{quoted}` was not found; a disc is drawn")
                    } else {
                        format!("background image `{quoted}` was not found; it paints nothing")
                    },
                );
            }
            images.unserved.insert(url);
            continue;
        };
        let resolved = std::mem::take(&mut resource.resolved);
        resource.bytes = drawable(resource.bytes);
        let known = images
            .by_node
            .values()
            .map(|a| a.source.clone())
            .chain(images.backgrounds.values().cloned())
            .find(|source| {
                images.files.iter().any(|f| {
                    f.path.to_string_lossy().replace('\\', "/") == *source
                        && f.contents == resource.bytes
                })
            });
        let source = known.unwrap_or_else(|| {
            let path = unique_path(
                asset_path(&copy_name(&url, &url, &resolved, base)),
                &images.files,
            );
            let source = path.to_string_lossy().replace('\\', "/");
            images.files.push(OutputFile {
                path,
                contents: resource.bytes,
            });
            source
        });
        images.backgrounds.insert(url, source);
    }
}

/// The name of the copy of a file the resolver read at `file`, referenced
/// as `written` (`resolved` against `<base href>`) from the page at `page`.
/// A local file is named by where it is, so that every reference to it,
/// from the page or from a sheet elsewhere, gives it the same name: its
/// path below the page's directory, or its file name when it is outside
/// it, whose steps out are no folder of the output. When the resolver's
/// path and the page's cannot be compared (one absolute, the other not),
/// the reference as written names it.
pub(crate) fn copy_name(written: &str, resolved: &str, file: &str, page: &str) -> String {
    if resolved.contains("://") || file.contains("://") {
        return asset_name(written, resolved);
    }
    let absolute = |p: &str| p.starts_with('/') || p.as_bytes().get(1) == Some(&b':');
    if file.is_empty() || absolute(file) != absolute(page) {
        return asset_name(written, resolved);
    }
    let (file, page) = (file.replace('\\', "/"), page.replace('\\', "/"));
    let file = lexical_segments(&file);
    let mut dir = lexical_segments(&page);
    dir.pop();
    let name = match file.strip_prefix(dir.as_slice()) {
        Some(below) if !below.is_empty() && below[0] != ".." => below.join("/"),
        _ => file.last().map_or_else(String::new, |s| (*s).to_owned()),
    };
    sanitized(&name, false)
}

/// The segments of a path with its `.` steps dropped and each `..` taking
/// the segment before it; a `..` with nothing before it stays.
fn lexical_segments(path: &str) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if out.last().is_some_and(|l| *l != "..") => {
                out.pop();
            }
            p => out.push(p),
        }
    }
    out
}

/// What names a copied file: the path as written, or a remote URL's path
/// (its scheme and host are no file name); percent-decoded, relative or
/// not, since Qt reads a relative `source` as a URL and would look for
/// `my logo.gif` where `my%20logo.gif` was written.
/// What decoding lets through that no file name, or no `source` Qt reads
/// back, can hold is `_`: control bytes, `\` and what Windows refuses in a
/// name, and `%`, `?` and `#`, which Qt would read as URL syntax.
fn asset_name(written: &str, resolved: &str) -> String {
    let path = match resolved.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("", |slash| &rest[slash..]),
        None => written,
    };
    let path = path.split(['?', '#']).next().unwrap_or(path);
    sanitized(path, true)
}

/// `path` with what no file name, or no `source` Qt reads back, can hold
/// replaced by `_`, segment by segment; `decode` first decodes each
/// segment's `%XX`, as a URL's are and a file's own path's are not.
fn sanitized(path: &str, decode: bool) -> String {
    // Each segment decoded alone: an encoded `/` stays in its name, so no
    // name becomes a folder another file's name already is.
    path.split('/')
        .map(|segment| {
            let segment = if decode {
                percent_decoded(segment)
            } else {
                segment.to_owned()
            };
            segment
                .chars()
                .map(|c| {
                    let bad = c.is_control()
                        || matches!(
                            c,
                            '/' | '\\' | '%' | '?' | '#' | ':' | '*' | '<' | '>' | '|' | '"'
                        );
                    if bad { '_' } else { c }
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// `text` with each `%XX` read as the byte it stands for; what is not
/// UTF-8 afterwards is replaced, so a name always comes out.
#[must_use]
pub fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .filter(|_| bytes[i] == b'%')
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        if let Some(byte) = hex {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `assets/` plus the path as written, without its query, fragment and
/// any step outside the page's directory.
pub(crate) fn asset_path(src: &str) -> PathBuf {
    let path = src.split(['?', '#']).next().unwrap_or(src);
    let mut out = PathBuf::from("assets");
    for part in path.split('/') {
        if !matches!(part, "" | "." | "..") {
            out.push(part);
        }
    }
    // A URL with no path (`https://example.com`) still names a file.
    if out.as_os_str() == "assets" {
        out.push("image");
    }
    out
}

/// `path`, or `name-2.ext`, `name-3.ext`, … when another file has it.
pub(crate) fn unique_path(path: PathBuf, files: &[OutputFile]) -> PathBuf {
    let taken = |p: &PathBuf| files.iter().any(|f| &f.path == p);
    if !taken(&path) {
        return path;
    }
    let stem = path
        .file_stem()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (2..)
        .map(|n| path.with_file_name(format!("{stem}-{n}{ext}")))
        .find(|p| !taken(p))
        .expect("an unused name")
}

/// `bytes` as Qt and Ljós can draw them: an SVG whose root has an attribute
/// Chromium ignores as invalid, without it, and with its `var()` fallbacks
/// resolved. Qt's SVG reader refuses the whole file over a negative `width`
/// or `height` or a broken `viewBox`, where Chromium draws as if the
/// attribute were not there, and neither reader knows `var()`. Anything else
/// is unchanged.
pub(crate) fn drawable(bytes: Vec<u8>) -> Vec<u8> {
    if imagesize::blob_size(&bytes).is_ok() {
        return bytes;
    }
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return bytes;
    };
    let fixed = without_invalid_root(text);
    let fixed = without_vars(fixed.as_deref().unwrap_or(text)).or(fixed);
    fixed.map_or(bytes, String::into_bytes)
}

/// `text` with each `var(--name, fallback)` in its CSS replaced by its
/// fallback, when the file's CSS defines no custom property. An SVG drawn as an
/// image is a document of its own, so nothing outside it defines one, and an
/// undefined variable takes its fallback (CSS Variables 1 §3). Only CSS is
/// rewritten: a `style` attribute, a presentation attribute and a `<style>`
/// sheet; text, comments and other attributes keep a literal `var(` as
/// Chromium does. `None` when there is nothing to replace, or when the CSS
/// defines a custom property: its cascade is not followed here. A `var()`
/// without a fallback stays.
fn without_vars(text: &str) -> Option<String> {
    let spans = css_spans(text);
    // A `--name:` in text or a comment defines nothing; only CSS can.
    if spans
        .iter()
        .any(|span| defines_custom_property(&text[span.clone()]))
    {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    let mut changed = false;
    for span in spans {
        if let Some(resolved) = resolve_vars(&text[span.clone()]) {
            out.push_str(&text[from..span.start]);
            out.push_str(&resolved);
            from = span.end;
            changed = true;
        }
    }
    out.push_str(&text[from..]);
    changed.then_some(out)
}

/// The SVG 2 presentation attributes (§6.6): attributes whose value is a
/// CSS value, so a `var()` in one is resolved as in a `style` attribute.
const PRESENTATION_ATTRIBUTES: &[&str] = &[
    "alignment-baseline",
    "baseline-shift",
    "clip",
    "clip-path",
    "clip-rule",
    "color",
    "color-interpolation",
    "color-interpolation-filters",
    "color-rendering",
    "cursor",
    "cx",
    "cy",
    "d",
    "direction",
    "display",
    "dominant-baseline",
    "fill",
    "fill-opacity",
    "fill-rule",
    "filter",
    "flood-color",
    "flood-opacity",
    "font",
    "font-family",
    "font-size",
    "font-size-adjust",
    "font-stretch",
    "font-style",
    "font-variant",
    "font-weight",
    "glyph-orientation-horizontal",
    "glyph-orientation-vertical",
    "height",
    "image-rendering",
    "letter-spacing",
    "lighting-color",
    "marker-end",
    "marker-mid",
    "marker-start",
    "mask",
    "mask-type",
    "opacity",
    "overflow",
    "paint-order",
    "pointer-events",
    "r",
    "rx",
    "ry",
    "shape-rendering",
    "stop-color",
    "stop-opacity",
    "stroke",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-opacity",
    "stroke-width",
    "text-anchor",
    "text-decoration",
    "text-overflow",
    "text-rendering",
    "transform",
    "transform-origin",
    "unicode-bidi",
    "vector-effect",
    "visibility",
    "white-space",
    "width",
    "word-spacing",
    "writing-mode",
    "x",
    "y",
];

/// The byte ranges of `text` that are CSS, read as XML reads them: the
/// values of `style` and presentation attributes, and the content of a
/// `<style>` element (inside a CDATA section too). Comments, processing
/// instructions, declarations and other text are skipped. A construct that
/// is never closed ends the scan.
fn css_spans(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut spans = Vec::new();
    let mut at = 0;
    let mut in_style = false;
    while at < text.len() {
        let rest = &text[at..];
        let Some(lt) = rest.find('<') else {
            if in_style {
                spans.push(at..text.len());
            }
            break;
        };
        if in_style && lt > 0 {
            spans.push(at..at + lt);
        }
        at += lt;
        let rest = &text[at..];
        let skip_to =
            |close: &str, open: usize| rest[open..].find(close).map(|i| open + i + close.len());
        if rest.starts_with("<!--") {
            let Some(len) = skip_to("-->", 4) else { break };
            at += len;
        } else if rest.starts_with("<![CDATA[") {
            let Some(len) = skip_to("]]>", 9) else { break };
            if in_style {
                spans.push(at + 9..at + len - 3);
            }
            at += len;
        } else if rest.starts_with("<!") || rest.starts_with("<?") {
            let Some(len) = skip_to(">", 2) else { break };
            at += len;
        } else if rest.starts_with("</") {
            let Some(len) = skip_to(">", 2) else { break };
            if local_name(rest[2..len - 1].trim()) == "style" {
                in_style = false;
            }
            at += len;
        } else {
            let Some((name, attributes, len, empty)) = start_tag(rest) else {
                break;
            };
            for (attr, value) in attributes {
                let attr = local_name(attr);
                if attr == "style" || PRESENTATION_ATTRIBUTES.contains(&attr) {
                    spans.push(at + value.start..at + value.end);
                }
            }
            in_style = local_name(name) == "style" && !empty;
            at += len;
        }
    }
    spans
}

/// `name` without its namespace prefix.
fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// The start tag at the beginning of `tag` (which starts with `<`): its
/// name, each attribute's name and value range (relative to `tag`), its
/// length, and whether it is an empty-element tag. `None` when a quoted
/// value or the tag itself is never closed.
#[allow(clippy::type_complexity)]
fn start_tag(tag: &str) -> Option<(&str, Vec<(&str, std::ops::Range<usize>)>, usize, bool)> {
    let is_break = |c: char| c.is_whitespace() || matches!(c, '=' | '>' | '/');
    let name_len = tag[1..].find(is_break).unwrap_or(tag.len() - 1);
    let name = &tag[1..1 + name_len];
    let mut attributes = Vec::new();
    let mut at = 1 + name_len;
    loop {
        let rest = &tag[at..];
        at += rest.len() - rest.trim_start().len();
        let rest = &tag[at..];
        if rest.starts_with('>') {
            return Some((name, attributes, at + 1, false));
        }
        if rest.starts_with("/>") {
            return Some((name, attributes, at + 2, true));
        }
        if rest.is_empty() {
            return None;
        }
        let attr_len = rest.find(is_break).unwrap_or(rest.len());
        if attr_len == 0 {
            // A stray `/` or `=` inside the tag; step over it.
            at += 1;
            continue;
        }
        let attr = &rest[..attr_len];
        at += attr_len;
        let after = &tag[at..];
        if !after.trim_start().starts_with('=') {
            continue;
        }
        at += after.len() - after.trim_start().len() + 1;
        let after = &tag[at..];
        at += after.len() - after.trim_start().len();
        let after = &tag[at..];
        match after.chars().next() {
            Some(q @ ('"' | '\'')) => {
                let end = after[1..].find(q)?;
                attributes.push((attr, at + 1..at + 1 + end));
                at += end + 2;
            }
            _ => {
                let end = after
                    .find(|c: char| c.is_whitespace() || c == '>')
                    .unwrap_or(after.len());
                attributes.push((attr, at..at + end));
                at += end;
            }
        }
    }
}

/// `value` (CSS) with each `var(--name, fallback)` replaced by its trimmed
/// fallback, a fallback's own `var()`s included. Parentheses are matched in
/// one pass and nesting is followed with a heap stack, so a hostile depth
/// neither overflows the call stack nor rescans each level. `None` when
/// nothing was replaced. A `var()` without a fallback, or one never closed,
/// stays as written.
fn resolve_vars(value: &str) -> Option<String> {
    if !value.contains("var(") {
        return None;
    }
    // For each `(`: the `)` that closes it and its first top-level `,`.
    let mut close = BTreeMap::new();
    let mut comma = BTreeMap::new();
    let mut open = Vec::new();
    for (i, b) in value.bytes().enumerate() {
        match b {
            b'(' => open.push(i),
            b')' => {
                if let Some(o) = open.pop() {
                    close.insert(o, i);
                }
            }
            b',' => {
                if let Some(&o) = open.last() {
                    comma.entry(o).or_insert(i);
                }
            }
            _ => {}
        }
    }
    let mut out = String::with_capacity(value.len());
    let mut changed = false;
    // What is left to copy of the current range, then of the ranges a
    // fallback interrupted, innermost last.
    let mut range = 0..value.len();
    let mut pending = Vec::new();
    loop {
        let Some(found) = value[range.clone()].find("var(") else {
            out.push_str(&value[range]);
            match pending.pop() {
                Some(next) => {
                    range = next;
                    continue;
                }
                None => break,
            }
        };
        let at = range.start + found;
        out.push_str(&value[range.start..at]);
        let paren = at + 3;
        match (close.get(&paren), comma.get(&paren)) {
            (Some(&end), Some(&c)) if c < end => {
                pending.push(end + 1..range.end);
                let fallback = &value[c + 1..end];
                let start = c + 1 + (fallback.len() - fallback.trim_start().len());
                range = start..start.max(c + 1 + fallback.trim_end().len());
                changed = true;
            }
            (Some(&end), _) => {
                out.push_str(&value[at..=end]);
                range = end + 1..range.end;
            }
            (None, _) => {
                out.push_str(&value[at..range.end]);
                range = range.end..range.end;
            }
        }
    }
    changed.then_some(out)
}

/// Whether `text` declares a custom property: `--name` followed by `:`,
/// where a `var()`'s argument is followed by `,` or `)`.
fn defines_custom_property(text: &str) -> bool {
    text.match_indices("--").any(|(at, _)| {
        let after = text[at + 2..]
            .trim_start_matches(|c: char| c.is_alphanumeric() || c == '-' || c == '_');
        after.len() < text.len() - at - 2 && after.trim_start().starts_with(':')
    })
}

/// `text` without the root `<svg>` attributes Chromium ignores: a negative
/// `width` or `height` (SVG 2 §8.3, a negative length is an error) and a
/// `viewBox` that is not four numbers or has a negative side (§8.6). A
/// `viewBox` with a zero side stays: it disables rendering, in Chromium as
/// in Qt. `None` when there is nothing to drop.
pub(crate) fn without_invalid_root(text: &str) -> Option<String> {
    let start = root_start(text)?;
    let negative = |value: &str| {
        // The number is the longest start that reads as one: `-8em` is -8,
        // `1e-3px` is 0.001.
        let v = value.trim();
        (1..=v.len())
            .rev()
            .filter(|&end| v.is_char_boundary(end))
            .find_map(|end| v[..end].parse::<f64>().ok())
            .is_some_and(|n| n < 0.0)
    };
    let broken_view_box = |value: &str| {
        let n: Vec<Option<f64>> = value
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .map(|s| s.parse().ok().filter(|n: &f64| n.is_finite()))
            .collect();
        !matches!(n.as_slice(), [Some(_), Some(_), Some(w), Some(h)] if *w >= 0.0 && *h >= 0.0)
    };
    let drop: Vec<_> = root_attributes(text, start)?
        .into_iter()
        .filter(|a| match a.name {
            "width" | "height" => negative(&unescape(a.value)),
            "viewBox" => broken_view_box(&unescape(a.value)),
            _ => false,
        })
        .map(|a| a.span)
        .collect();
    if drop.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for range in drop {
        out.push_str(&text[from..range.start]);
        from = range.end;
    }
    out.push_str(&text[from..]);
    Some(out)
}

/// An attribute of the root start tag: its name, its value as written
/// (references not yet decoded) and its span, the space before it included.
struct RootAttribute<'a> {
    name: &'a str,
    value: &'a str,
    span: std::ops::Range<usize>,
}

/// The attributes of the `<svg` start tag at `start`, read as XML reads
/// them: a `>` inside a quoted value is the value's, not the tag's end.
/// `None` when a quoted value is never closed.
fn root_attributes(text: &str, start: usize) -> Option<Vec<RootAttribute<'_>>> {
    let mut attributes = Vec::new();
    let mut at = start + 4;
    loop {
        let rest = &text[at..];
        let ws = rest.len() - rest.trim_start().len();
        let attr_start = at;
        at += ws;
        let rest = &text[at..];
        if rest.is_empty() || rest.starts_with('>') || rest.starts_with("/>") {
            return Some(attributes);
        }
        let name_len = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '=' | '>' | '/'))
            .unwrap_or(rest.len());
        if name_len == 0 {
            // A stray `/` or `=` inside the tag; step over it.
            at += 1;
            continue;
        }
        let name = &rest[..name_len];
        at += name_len;
        let after = &text[at..];
        let eq = after.len() - after.trim_start().len();
        let mut value = "";
        if after.trim_start().starts_with('=') {
            at += eq + 1;
            let after = &text[at..];
            at += after.len() - after.trim_start().len();
            let after = &text[at..];
            match after.chars().next() {
                Some(q @ ('"' | '\'')) => {
                    let end = after[1..].find(q)?;
                    value = &after[1..=end];
                    at += end + 2;
                }
                _ => {
                    let end = after
                        .find(|c: char| c.is_whitespace() || c == '>')
                        .unwrap_or(after.len());
                    value = &after[..end];
                    at += end;
                }
            }
        }
        attributes.push(RootAttribute {
            name,
            value,
            span: attr_start..at,
        });
    }
}

/// Where the root `<svg` start tag begins: the first `<svg` element tag
/// outside a comment, a CDATA section or a `<!DOCTYPE …>` (whose internal
/// subset may name one too).
fn root_start(text: &str) -> Option<usize> {
    let mut at = 0;
    while let Some(lt) = text[at..].find('<') {
        let tag = at + lt;
        let rest = &text[tag..];
        let skip = |end: &str| rest.find(end).map(|e| e + end.len());
        at = tag
            + if rest.starts_with("<!--") {
                skip("-->")?
            } else if rest.starts_with("<![CDATA[") {
                skip("]]>")?
            } else if rest.starts_with("<!") {
                match (rest.find('['), rest.find('>')) {
                    (Some(open), Some(close)) if open < close => skip("]>")?,
                    (_, close) => close? + 1,
                }
            } else if rest.starts_with("<svg")
                && rest[4..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_whitespace() || c == '>' || c == '/')
            {
                return Some(tag);
            } else {
                1
            };
    }
    None
}

/// An attribute value with its character and predefined entity references
/// replaced, as an XML reader gives it (XML 1.0 §4.6, §4.1). An unknown or
/// malformed reference stays as written.
fn unescape(value: &str) -> std::borrow::Cow<'_, str> {
    if !value.contains('&') {
        return value.into();
    }
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let decoded = rest.find(';').and_then(|semi| {
            let name = &rest[1..semi];
            let c = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => name
                    .strip_prefix("#x")
                    .map(|h| u32::from_str_radix(h, 16))
                    .or_else(|| name.strip_prefix('#').map(str::parse))
                    .and_then(Result::ok)
                    .and_then(char::from_u32),
            }?;
            Some((c, semi + 1))
        });
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out.into()
}

/// The `data` of an `<object>` that represents an image (HTML §4.8.7): a
/// `data:` URL by the type it gives and only when the image in it can be
/// read, another by its `type` attribute or else its file's extension.
/// Anything else is a document or plugin Eldur does not convert, so the
/// element shows its fallback content, as a browser does on failing to
/// load it.
pub(crate) fn object_image(element: &eldur_dom::Element) -> Option<&str> {
    if !element.is_html() || element.local_name() != "object" {
        return None;
    }
    let data = element
        .attr("data")
        .map(str::trim)
        .filter(|d| !d.is_empty())?;
    if data
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("data:"))
    {
        let url = data_url::DataUrl::process(data).ok()?;
        return (url.mime_type().type_ == "image" && data_natural(data).is_some()).then_some(data);
    }
    if let Some(ty) = element
        .attr("type")
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        let ty = ty.to_ascii_lowercase();
        return ty.starts_with("image/").then_some(data);
    }
    let path = data.split(['?', '#']).next().unwrap_or(data);
    let extension = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    matches!(
        extension.as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "bmp" | "ico" | "avif")
    )
    .then_some(data)
}

/// The natural size of the image a `data:` URL holds, when it can be read:
/// Qt loads the URL itself, but the layout wants the size first.
pub(crate) fn data_natural(url: &str) -> Option<Natural> {
    let (bytes, _) = data_url::DataUrl::process(url).ok()?.decode_to_vec().ok()?;
    let natural = intrinsic_size(&bytes);
    (natural != Natural::default()).then_some(natural)
}

/// A raster image's width and height, or what an SVG's root `width`,
/// `height` and `viewBox` give (SVG 2 §8.2), as Chromium reads them.
pub(crate) fn intrinsic_size(bytes: &[u8]) -> Natural {
    if let Ok(size) = imagesize::blob_size(bytes) {
        #[allow(clippy::cast_precision_loss)]
        let (w, h) = (size.width as f32, size.height as f32);
        return Natural {
            width: Some(w),
            height: Some(h),
            ratio: (w > 0.0 && h > 0.0).then(|| h / w),
        };
    }
    std::str::from_utf8(bytes).map_or_else(|_| Natural::default(), svg_natural)
}

/// An SVG's natural dimensions, as Chromium gives them, for a file and an
/// inline `<svg>` alike (inline, its lengths are also its CSS `width` and
/// `height`, as presentation attributes). A negative length is a zero one.
/// With no `viewBox` the lengths are the dimensions, a zero included, and
/// both positive give the ratio. With one, the `viewBox` gives the ratio and a
/// `width` decides the size: the `height` stands only beside a positive
/// width, else it is the width through the ratio (`width="80" height="0"`
/// is 80×40, `width="0" height="40"` is 0×0); a `height` alone gives the
/// width through the ratio.
pub(crate) fn svg_natural(text: &str) -> Natural {
    let Some((width, height, view_box)) = svg_root(text) else {
        return Natural::default();
    };
    // A negative length is a zero one (`-80×-40` is 0×0).
    let (width, height) = (width.map(|w| w.max(0.0)), height.map(|h| h.max(0.0)));
    let positive = |w: f32, h: f32| w > 0.0 && h > 0.0;
    let Some((vw, vh)) = view_box else {
        return Natural {
            width,
            height,
            ratio: width
                .zip(height)
                .filter(|(w, h)| positive(*w, *h))
                .map(|(w, h)| h / w),
        };
    };
    let r = vh / vw;
    let size = match (width, height) {
        (Some(w), Some(h)) if positive(w, h) => Some((w, h)),
        (Some(w), _) => Some((w, w * r)),
        (None, Some(h)) => Some((h / r, h)),
        (None, None) => None,
    };
    Natural {
        width: size.map(|s| s.0),
        height: size.map(|s| s.1),
        ratio: Some(
            size.filter(|(w, h)| positive(*w, *h))
                .map_or(r, |(w, h)| h / w),
        ),
    }
}

/// The root `<svg>`'s absolute `width` and `height` as written (zero and
/// negative included; `svg_natural` reads a negative one as zero) and its
/// `viewBox` size when both of its sides are positive; `None` when the text
/// has no `<svg` tag.
#[allow(clippy::type_complexity)]
fn svg_root(text: &str) -> Option<(Option<f32>, Option<f32>, Option<(f32, f32)>)> {
    let attributes = root_attributes(text, root_start(text)?)?;
    let attr = |name: &str| {
        attributes
            .iter()
            .find(|a| a.name == name)
            .map(|a| unescape(a.value))
    };
    // Only absolute lengths size the image; `100%` defers to the viewBox.
    // A negative one is kept; `svg_natural` reads it as zero.
    let length = |name: &str| {
        attr(name)
            .as_deref()
            .map(|v| v.trim().trim_end_matches("px"))
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|v| v.is_finite())
    };
    let view_box = attr("viewBox").as_deref().and_then(|v| {
        let n: Vec<f32> = v
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse().ok())
            .collect();
        (n.len() == 4 && n[2] > 0.0 && n[3] > 0.0).then(|| (n[2], n[3]))
    });
    Some((length("width"), length("height"), view_box))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_natural_from_attributes_or_view_box() {
        let n = |width, height, ratio| Natural {
            width,
            height,
            ratio,
        };
        assert_eq!(
            svg_natural(r#"<svg xmlns="x" width="320" height="200">"#),
            n(Some(320.0), Some(200.0), Some(0.625))
        );
        assert_eq!(
            svg_natural(r#"<?xml version="1.0"?><svg viewBox="0 0 64 32" width='128px'>"#),
            n(Some(128.0), Some(64.0), Some(0.5))
        );
        // `stroke-width` is not `width`.
        assert_eq!(
            svg_natural(r#"<svg stroke-width="3" viewBox="0 0 10 20" height="40">"#),
            n(Some(20.0), Some(40.0), Some(2.0))
        );
        // Two positive lengths give their own ratio, a viewBox beside them
        // or not (Chromium: 80×40 at `width:200px;height:auto` is 200×100).
        assert_eq!(
            svg_natural(r#"<svg width="80" height="40" viewBox="0 0 20 20">"#),
            n(Some(80.0), Some(40.0), Some(0.5))
        );
        assert_eq!(
            svg_natural(r#"<svg viewBox="0 0 64 32">"#),
            n(None, None, Some(0.5))
        );
    }

    #[test]
    fn svg_files_keep_zero_and_single_dimensions() {
        let natural = |text: &str| intrinsic_size(text.as_bytes());
        let n = |width, height, ratio| Natural {
            width,
            height,
            ratio,
        };
        assert_eq!(
            natural(r#"<svg width="80" height="0">"#),
            n(Some(80.0), Some(0.0), None)
        );
        assert_eq!(
            natural(r#"<svg width="80" height="0" viewBox="0 0 20 10">"#),
            n(Some(80.0), Some(40.0), Some(0.5))
        );
        assert_eq!(
            natural(r#"<svg width="0" height="40" viewBox="0 0 20 10">"#),
            n(Some(0.0), Some(0.0), Some(0.5))
        );
        assert_eq!(
            natural(r#"<svg width="0" height="0" viewBox="0 0 20 10">"#),
            n(Some(0.0), Some(0.0), Some(0.5))
        );
        assert_eq!(
            natural(r#"<svg height="0" viewBox="0 0 20 10">"#),
            n(Some(0.0), Some(0.0), Some(0.5))
        );
        assert_eq!(
            natural(r#"<svg width="80" height="20" viewBox="0 0 20 10">"#),
            n(Some(80.0), Some(20.0), Some(0.25))
        );
        assert_eq!(natural(r#"<svg width="80">"#), n(Some(80.0), None, None));
        assert_eq!(
            natural(r#"<svg width="50%" height="40">"#),
            n(None, Some(40.0), None)
        );
        assert_eq!(
            natural(r#"<svg viewBox="0 0 64 32">"#),
            n(None, None, Some(0.5))
        );
        // A negative length is a zero one (Chromium).
        assert_eq!(
            natural(r#"<svg width="-80" height="40" viewBox="0 0 20 10">"#),
            n(Some(0.0), Some(0.0), Some(0.5))
        );
        assert_eq!(
            natural(r#"<svg width="80" height="-40" viewBox="0 0 20 10">"#),
            n(Some(80.0), Some(40.0), Some(0.5))
        );
        assert_eq!(
            natural(r#"<svg width="-80" height="-40">"#),
            n(Some(0.0), Some(0.0), None)
        );
        // A viewBox with a zero or negative size gives no ratio.
        for view_box in ["0 0 0 10", "0 0 20 -10", "0 0 -20 10", "0 0 20 0"] {
            assert_eq!(
                natural(&format!(r#"<svg width="80" viewBox="{view_box}">"#)),
                n(Some(80.0), None, None),
                "{view_box}"
            );
        }
        assert_eq!(natural("<svg>"), Natural::default());
    }

    /// A `data:` image is read where it is written: its size is known
    /// before Qt loads it, as Chromium knows it before layout.
    #[test]
    fn an_object_is_an_image_only_when_its_data_is_one() {
        let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAIAAAASFvFNAAAAC0lEQVR4nGNgwAQAABQAAX3+Hu4AAAAASUVORK5CYII=";
        let image = |html: &str| {
            let doc = eldur_dom::Document::parse(html);
            doc.descendants(doc.root())
                .find_map(|n| doc.element(n).filter(|e| e.local_name() == "object"))
                .and_then(object_image)
                .map(str::to_owned)
        };
        assert_eq!(
            image(&format!(r#"<object data="{png}"></object>"#)).as_deref(),
            Some(png)
        );
        // The data: URL's own type decides, over the attribute.
        assert_eq!(
            image(&format!(
                r#"<object type="text/html" data="{png}"></object>"#
            ))
            .as_deref(),
            Some(png)
        );
        assert_eq!(
            image(r#"<object data="data:application/x-unknown,ERROR"></object>"#),
            None
        );
        // An image that cannot be read falls back, as a broken one does.
        assert_eq!(
            image(r#"<object data="data:image/png;base64,iVBORw0K"></object>"#),
            None
        );
        assert_eq!(
            image(r#"<object data="a.html" type="text/html"></object>"#),
            None
        );
        assert_eq!(
            image(r#"<object data="a/404/" type="text/html"></object>"#),
            None
        );
        assert_eq!(
            image(r#"<object data="pic" type="image/png"></object>"#).as_deref(),
            Some("pic")
        );
        assert_eq!(
            image(r#"<object data="b.SVG?x=1"></object>"#).as_deref(),
            Some("b.SVG?x=1")
        );
        assert_eq!(image(r#"<object data="movie.swf"></object>"#), None);
        assert_eq!(image(r#"<object data=""></object>"#), None);
        assert_eq!(image(r#"<embed src="b.png">"#), None);
    }

    #[test]
    fn data_urls_give_their_natural_size() {
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAIAAAASFvFNAAAAC0lEQVR4nGNgwAQAABQAAX3+Hu4AAAAASUVORK5CYII=";
        let three_by_two = Natural {
            width: Some(3.0),
            height: Some(2.0),
            ratio: Some(2.0 / 3.0),
        };
        assert_eq!(
            data_natural(&format!("data:image/png;base64,{png}")),
            Some(three_by_two)
        );
        // The body is percent-decoded before the base64 (Fetch §4.6).
        let escaped = png.replace('+', "%2B").replace('=', "%3D");
        assert_eq!(
            data_natural(&format!("data:image/png;base64,{escaped}")),
            Some(three_by_two)
        );
        assert_eq!(
            data_natural("data:image/svg+xml,<svg width='80' height='40'/>"),
            Some(Natural {
                width: Some(80.0),
                height: Some(40.0),
                ratio: Some(0.5)
            })
        );
        // A file whose size can't be read gives none, not the default one.
        assert_eq!(data_natural("data:image/png;base64,iVBORw0KGgo="), None);
        assert_eq!(data_natural("data:image/png;base64,%%%"), None);
    }

    #[test]
    fn invalid_root_attributes_are_dropped() {
        let drop = |t: &str| without_invalid_root(t);
        assert_eq!(
            drop(r#"<svg xmlns="x" width="-80" height="40"><rect/></svg>"#).as_deref(),
            Some(r#"<svg xmlns="x" height="40"><rect/></svg>"#)
        );
        assert_eq!(
            drop(r#"<?xml version="1.0"?><svg width='-8em' height = "-4px" viewBox="0 0 20 10">"#)
                .as_deref(),
            Some(r#"<?xml version="1.0"?><svg viewBox="0 0 20 10">"#)
        );
        for broken in ["0 0 -20 10", "0,0,20,-10", "0 0 20", "a b c d", ""] {
            assert_eq!(
                drop(&format!(r#"<svg width="80" viewBox="{broken}">"#)).as_deref(),
                Some(r#"<svg width="80">"#),
                "{broken}"
            );
        }
        // What Chromium keeps stays as written: a zero length or viewBox
        // side, `-0`, a percentage, and `stroke-width` or a child's width.
        for kept in [
            r#"<svg width="0" height="-0" viewBox="0 0 0 10">"#,
            r#"<svg width="100%" stroke-width="-1"><rect width="-5"/></svg>"#,
            r#"<svgx width="-1"><svg/>"#,
            "no svg here",
        ] {
            assert_eq!(drop(kept), None, "{kept}");
        }
        // The root is the first `<svg` tag outside a comment, a CDATA section
        // or a doctype, and a reference in a value counts as what it reads.
        assert_eq!(
            drop(r#"<!-- an <svg> --><!DOCTYPE svg [<!ENTITY e "<svg x">]><svg width="&#45;8">"#)
                .as_deref(),
            Some(r#"<!-- an <svg> --><!DOCTYPE svg [<!ENTITY e "<svg x">]><svg>"#)
        );
        for kept in [
            r#"<svg viewBox="0 0 &#48; 10">"#,
            r#"<svg viewBox="0&#x20;0&#32;20 10" width="&amp;-1">"#,
        ] {
            assert_eq!(drop(kept), None, "{kept}");
        }
        assert_eq!(
            svg_natural(r#"<!-- <svg width="9"> --><svg width="&#56;0" height="40">"#),
            Natural {
                width: Some(80.0),
                height: Some(40.0),
                ratio: Some(0.5)
            }
        );
        // A `>` or an attribute's name inside a quoted value is the value's.
        assert_eq!(
            svg_natural(r#"<svg data-note="a > b" viewBox="0 0 20 10" height="40">"#),
            Natural {
                width: Some(80.0),
                height: Some(40.0),
                ratio: Some(0.5)
            }
        );
        assert_eq!(
            intrinsic_size(
                br#"<svg aria-label='w > 0 width="9"' height="40" viewBox="0 0 20 10">"#
            ),
            Natural {
                width: Some(80.0),
                height: Some(40.0),
                ratio: Some(0.5)
            }
        );
        assert_eq!(
            drop(r#"<svg data-note="a > b" width="-8">"#).as_deref(),
            Some(r#"<svg data-note="a > b">"#)
        );
        // A raster file is never touched.
        let png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        assert_eq!(drawable(png.clone()), png);
    }

    /// Chromium (scripts off) draws an `<img>` SVG's `var(--f, green)` green
    /// in an attribute or `style`, resolves a nested fallback, and draws a
    /// variable the file defines over its fallback.
    #[test]
    fn var_fallbacks_are_resolved_in_an_image_svg() {
        let svg = |body: &str| format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{body}</svg>"#);
        let drawn = |body: &str| {
            String::from_utf8(drawable(svg(body).into_bytes())).expect("an SVG stays UTF-8")
        };
        assert_eq!(
            drawn(r#"<path fill="var(--fill-0, white)" stroke="var( --s , rgb(0, 255, 0) )"/>"#),
            svg(r#"<path fill="white" stroke="rgb(0, 255, 0)"/>"#)
        );
        assert_eq!(
            drawn(r#"<rect style="fill: var(--f, var(--g, red)); opacity: .5"/>"#),
            svg(r#"<rect style="fill: red; opacity: .5"/>"#)
        );
        // Without a fallback, or where the file defines a variable, it stays.
        for kept in [
            r#"<rect fill="var(--f)"/>"#,
            r#"<rect style="--f: yellow; fill: var(--f, green)"/>"#,
            r#"<style>svg { --f : yellow }</style><rect fill="var(--f, green)"/>"#,
        ] {
            assert_eq!(drawn(kept), svg(kept), "{kept}");
        }
        // A comment's `--` is not a definition.
        assert_eq!(
            drawn(r#"<!-- icon --><rect fill="var(--f, green)"/>"#),
            svg(r#"<!-- icon --><rect fill="green"/>"#)
        );
    }

    /// Only CSS is rewritten: Chromium keeps a `var()` written in text, a
    /// `<title>`, a comment or an attribute that is not a presentation
    /// attribute as the characters it is, and resolves the one in a
    /// `<style>` sheet.
    #[test]
    fn var_outside_css_stays_as_written() {
        let svg = |body: &str| format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{body}</svg>"#);
        let drawn = |body: &str| {
            String::from_utf8(drawable(svg(body).into_bytes())).expect("an SVG stays UTF-8")
        };
        assert_eq!(
            drawn(concat!(
                r#"<title>var(--t, a)</title><!-- var(--c, b) -->"#,
                r#"<text data-v="var(--d, c)" fill='var(--f, green)'>var(--x, y)</text>"#,
            )),
            svg(concat!(
                r#"<title>var(--t, a)</title><!-- var(--c, b) -->"#,
                r#"<text data-v="var(--d, c)" fill='green'>var(--x, y)</text>"#,
            ))
        );
        assert_eq!(
            drawn(r#"<style>rect { fill: var(--f, green) }</style><desc>var(--d, x)</desc>"#),
            svg(r#"<style>rect { fill: green }</style><desc>var(--d, x)</desc>"#)
        );
        assert_eq!(
            drawn(r#"<style><![CDATA[rect { fill: var(--f, green) }]]></style>"#),
            svg(r#"<style><![CDATA[rect { fill: green }]]></style>"#)
        );
        // A `--name:` outside CSS defines nothing, so the fallback is drawn.
        assert_eq!(
            drawn(
                r#"<desc>--x: 1</desc><!-- --y: 2 --><rect data-z="--z: 3" fill="var(--f, green)"/>"#
            ),
            svg(r#"<desc>--x: 1</desc><!-- --y: 2 --><rect data-z="--z: 3" fill="green"/>"#)
        );
        // Nothing in CSS to resolve leaves the file as it came.
        let text_only = svg(r#"<text>var(--x, y)</text>"#);
        assert_eq!(
            drawable(text_only.clone().into_bytes()),
            text_only.into_bytes()
        );
    }

    /// A fallback nested as deep as a hostile file likes resolves without
    /// one stack frame per level, and without rescanning each level's tail.
    #[test]
    fn deeply_nested_var_fallbacks_resolve() {
        let depth = 200_000;
        let value = format!("{}red{}", "var(--v, ".repeat(depth), ")".repeat(depth));
        let svg =
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><rect fill="{value}"/></svg>"#);
        assert_eq!(
            String::from_utf8(drawable(svg.into_bytes())).expect("an SVG stays UTF-8"),
            r#"<svg xmlns="http://www.w3.org/2000/svg"><rect fill="red"/></svg>"#
        );
        // What follows a nested `var()` inside a fallback is kept.
        assert_eq!(
            resolve_vars("var(--a, var(--b, 1px) solid var(--c)) x").as_deref(),
            Some("1px solid var(--c) x")
        );
        // An unclosed `var(` stays as written.
        assert_eq!(resolve_vars("var(--a, red"), None);
        assert_eq!(
            resolve_vars("var(--a, blue) var(--b, red").as_deref(),
            Some("blue var(--b, red")
        );
    }

    #[test]
    fn asset_paths_stay_inside_assets() {
        assert_eq!(asset_path("a.png"), PathBuf::from("assets/a.png"));
        assert_eq!(
            asset_path("../img/./b.svg?v=2"),
            PathBuf::from("assets/img/b.svg")
        );
        let files = vec![OutputFile {
            path: PathBuf::from("assets/a.png"),
            contents: Vec::new(),
        }];
        assert_eq!(
            unique_path(PathBuf::from("assets/a.png"), &files),
            PathBuf::from("assets/a-2.png")
        );
    }

    #[test]
    fn png_size_from_header() {
        // A 3×2 PNG's signature and IHDR chunk.
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        png.extend([0, 0, 0, 13]);
        png.extend(b"IHDR");
        png.extend([0, 0, 0, 3, 0, 0, 0, 2, 8, 6, 0, 0, 0]);
        png.extend([0, 0, 0, 0]);
        assert_eq!(
            intrinsic_size(&png),
            Natural {
                width: Some(3.0),
                height: Some(2.0),
                ratio: Some(2.0 / 3.0)
            }
        );
    }
}
