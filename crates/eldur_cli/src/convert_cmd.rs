use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};

use crate::message::{self, DiagnosticRecord, Report};
use crate::{ConvertArgs, Converter, FsResources};

/// Format constant mixed into [`eldur_cache::CacheKey::converter_version`].
/// Bump whenever output generation changes without a crate version bump.
pub const CONVERTER_FORMAT_VERSION: u32 = 2;

static OUT_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Whether a conversion run was served from [`eldur_cache::Cache`] or executed
/// through [`Converter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConvertStatus {
    /// Outputs and diagnostics were replayed from a valid cache entry.
    Cached,
    /// The converter executed and produced fresh outputs.
    Converted,
}

/// Summary of a completed `convert` invocation.
#[derive(Debug, Clone)]
pub struct ConvertOutcome {
    /// Whether the cache hit or the converter ran.
    pub status: ConvertStatus,
    /// Directory where output files live.
    pub output_dir: PathBuf,
    /// Number of output files created or updated on disk.
    pub written_files: usize,
    /// Number of output files skipped because identical bytes were already on disk.
    pub skipped_files: usize,
    /// Diagnostics formatted as the human lines (`--message-format human`
    /// prints them to stderr).
    pub diagnostics: Vec<String>,
    /// The same diagnostics, field by field.
    pub diagnostic_records: Vec<DiagnosticRecord>,
    /// Every input dependency (entry HTML plus sub-resources, including missing
    /// ones). Empty for a page given by URL, which is neither cached nor watched.
    pub dependencies: Vec<eldur_cache::Input>,
    /// Wall-clock duration of the run.
    pub elapsed: Duration,
}

/// Computes the default output directory (`<input stem>_qml/`) next to `input`.
#[must_use]
pub fn default_output_dir(input: &Path) -> PathBuf {
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("out");
    let dir_name = format!("{stem}_qml");
    match input.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(dir_name),
        _ => PathBuf::from(dir_name),
    }
}

/// The longest stem [`default_output_dir_for_url`] takes from a URL.
const MAX_URL_STEM_BYTES: usize = 200;

/// Computes the default output directory for a page given by an `http(s)`
/// URL: `<host>-<last path segment's stem>_qml/`, or `<host>_qml/` when the
/// path has no segment, in the current directory; a port the URL gives
/// follows the host (`localhost_8080-index_qml/`). The host keeps pages of
/// different sites that share a file name, and a local conversion's
/// `<stem>_qml/`, out of each other's directory. Characters a file name
/// should not carry become `_`, and a long name is cut to 200 bytes, so that
/// the directory's name fits the 255 bytes most file systems allow.
#[must_use]
pub fn default_output_dir_for_url(url: &str) -> PathBuf {
    let parsed = url::Url::parse(url.trim()).ok();
    let segment = parsed.as_ref().and_then(|u| {
        u.path_segments()?.rev().find(|s| !s.is_empty()).map(|s| {
            let s = eldur_convert::percent_decoded(s);
            Path::new(&s)
                .file_stem()
                .map_or_else(|| s.clone(), |stem| stem.to_string_lossy().into_owned())
        })
    });
    let host = parsed.as_ref().and_then(|u| {
        let host = u.host_str()?.to_ascii_lowercase();
        Some(match u.port() {
            Some(port) => format!("{host}_{port}"),
            None => host,
        })
    });
    let segment = segment.filter(|s| !s.is_empty());
    let name = match (host, segment) {
        (Some(host), Some(segment)) => format!("{host}-{segment}"),
        (host, segment) => segment
            .or(host)
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "out".to_owned()),
    };
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut end = name.len().min(MAX_URL_STEM_BYTES);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    PathBuf::from(format!("{}_qml", &name[..end]))
}

/// Stable JSON serialisation of [`eldur_convert::Options`] for [`eldur_cache::CacheKey`].
#[must_use]
pub fn serialize_options(options: &eldur_convert::Options) -> String {
    let root = match options.root {
        eldur_convert::RootKind::Window => "window",
        eldur_convert::RootKind::Item => "item",
        eldur_convert::RootKind::Component => "component",
    };
    // `serde_json::Map` without `preserve_order` is backed by `BTreeMap`, so
    // object keys are always emitted in deterministic lexicographical order.
    serde_json::json!({
        "animations": options.animations,
        "root": root,
        "source_comments": options.source_comments,
        "state_variants": options.state_variants,
        "whole_runtime": options.whole_runtime,
        "runtime_uses": options.runtime_uses,
        "viewport": {
            "height": options.viewport.height,
            "prefers_dark": options.viewport.prefers_dark,
            "prefers_reduced_motion": options.viewport.prefers_reduced_motion,
            "width": options.viewport.width,
        }
    })
    .to_string()
}

/// The cache key's options: the conversion's, plus the site root, which
/// changes which files a root-relative URL reads (a missing file under one
/// root is recorded as missing, so the other root's run would hit it).
fn cache_options(options: &eldur_convert::Options, site_root: Option<&Path>) -> String {
    let options = serialize_options(options);
    match site_root {
        None => options,
        Some(root) => serde_json::json!({
            "options": options,
            "site_root": root.to_string_lossy(),
        })
        .to_string(),
    }
}

pub(crate) fn execute_convert(
    args: &ConvertArgs,
    converter: &dyn Converter,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> anyhow::Result<ConvertOutcome> {
    let started = Instant::now();

    if let Some(url) = args.input_url() {
        return execute_convert_url(args, url, converter, stdout, stderr, started);
    }

    let canonical_input = fs::canonicalize(&args.input)
        .with_context(|| format!("failed to resolve input file {}", args.input.display()))?;
    let input_meta = fs::metadata(&canonical_input)
        .with_context(|| format!("failed to stat input file {}", canonical_input.display()))?;
    if input_meta.is_dir() {
        bail!(
            "input path {} is a directory, expected an HTML file",
            canonical_input.display()
        );
    }
    // Verify read permission up front so an unreadable file always fails with
    // an I/O error even if a prior cache entry has matching size + mtime.
    fs::File::open(&canonical_input)
        .with_context(|| format!("failed to open input file {}", canonical_input.display()))?;

    let out_dir = args.resolved_output_dir();
    let options = args.to_convert_options();
    let site_root = args
        .site_root
        .as_ref()
        .map(|root| {
            let canonical = fs::canonicalize(root)
                .with_context(|| format!("failed to resolve site root {}", root.display()))?;
            if !canonical.is_dir() {
                bail!("site root {} is not a directory", canonical.display());
            }
            Ok(canonical)
        })
        .transpose()?;

    let key = eldur_cache::CacheKey {
        entry: canonical_input.clone(),
        converter_version: converter_version().to_owned(),
        options: cache_options(&options, site_root.as_deref()),
    };

    let cache =
        if args.no_cache {
            None
        } else {
            let cache_dir = args.resolved_cache_dir(&out_dir);
            Some(eldur_cache::Cache::open(&cache_dir).with_context(|| {
                format!("failed to open build cache at {}", cache_dir.display())
            })?)
        };

    if let Some(cache) = &cache
        && let Some((cached, dependencies)) = cache.lookup_with_inputs(&key)
        && let Some(records) = message::decode_cached(&cached.diagnostics)
    {
        let (written_files, skipped_files) = write_cached_outputs(&out_dir, &cached.outputs)?;
        let elapsed = started.elapsed();
        Report {
            status: ConvertStatus::Cached,
            input: args.input.display(),
            output_dir: &out_dir,
            files: cached.outputs.iter().map(|f| f.path.as_path()).collect(),
            diagnostics: &records,
            elapsed,
        }
        .write(args.message_format, args.quiet, stdout, stderr)?;
        return Ok(ConvertOutcome {
            status: ConvertStatus::Cached,
            output_dir: out_dir,
            written_files,
            skipped_files,
            diagnostics: records.iter().map(ToString::to_string).collect(),
            diagnostic_records: records,
            dependencies,
            elapsed,
        });
    }

    let raw_html = fs::read(&canonical_input)
        .with_context(|| format!("failed to read input file {}", canonical_input.display()))?;
    // Non-UTF-8 bytes are decoded with U+FFFD replacement per WHATWG stream
    // decoding fallback while the cache hashes the exact raw bytes on disk.
    let conv_input = eldur_convert::Input {
        html: String::from_utf8_lossy(&raw_html).into_owned(),
        url: canonical_input.to_string_lossy().into_owned(),
    };

    let mut resources = FsResources::new()?;
    if let Some(root) = site_root {
        resources = resources.with_site_root(root);
    }
    let output = converter.convert(&conv_input, &options, &mut resources);

    let records: Vec<DiagnosticRecord> = output.diagnostics.iter().map(Into::into).collect();
    let (written_files, skipped_files) = write_convert_outputs(&out_dir, &output.files)?;
    let files: Vec<PathBuf> = output.files.iter().map(|f| f.path.clone()).collect();

    let mut dep_map = BTreeMap::new();
    for dep in resources.into_inputs() {
        dep_map.insert(dep.path.clone(), dep);
    }
    dep_map.insert(
        canonical_input.clone(),
        eldur_cache::Input::new(canonical_input, &raw_html),
    );
    let dependencies: Vec<eldur_cache::Input> = dep_map.into_values().collect();

    if let Some(cache) = &cache {
        let cached = eldur_cache::Cached {
            outputs: output
                .files
                .into_iter()
                .map(|f| eldur_cache::OutputFile {
                    path: f.path,
                    contents: f.contents,
                })
                .collect(),
            diagnostics: message::encode_cached(&records),
        };
        cache
            .store(&key, &dependencies, &cached)
            .with_context(|| format!("failed to write build cache at {}", cache.dir().display()))?;
    }

    let elapsed = started.elapsed();
    Report {
        status: ConvertStatus::Converted,
        input: args.input.display(),
        output_dir: &out_dir,
        files: files.iter().map(PathBuf::as_path).collect(),
        diagnostics: &records,
        elapsed,
    }
    .write(args.message_format, args.quiet, stdout, stderr)?;

    Ok(ConvertOutcome {
        status: ConvertStatus::Converted,
        output_dir: out_dir,
        written_files,
        skipped_files,
        diagnostics: records.iter().map(ToString::to_string).collect(),
        diagnostic_records: records,
        dependencies,
        elapsed,
    })
}

/// `eldur convert <http(s) URL>`: the page and what it references are
/// fetched through [`eldur_fetch::HttpResources`]. Nothing is cached: what a
/// server answers cannot be checked for change without fetching it again.
fn execute_convert_url(
    args: &ConvertArgs,
    url: &str,
    converter: &dyn Converter,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
    started: Instant,
) -> anyhow::Result<ConvertOutcome> {
    // What is printed of the URL: credentials and a query can be secrets
    // (a token in a URL handed over by a script).
    let shown = eldur_fetch::redacted(url);
    if args.site_root.is_some() {
        bail!("--site-root is for a local page; {shown} is fetched, its server is its root");
    }
    let out_dir = args.resolved_output_dir();
    let options = args.to_convert_options();

    let reach = if args.allow_private_hosts {
        eldur_fetch::Reach::Any
    } else {
        eldur_fetch::Reach::Public
    };
    let mut resources = eldur_fetch::HttpResources::with_reach(args.fetch_limits(), reach);
    let conv_input = resources.fetch_page(url).map_err(|err| match err {
        eldur_fetch::FetchError::NotHttp { .. } => anyhow!("{shown} is not an http(s) URL"),
        eldur_fetch::FetchError::Failed { reason, .. } => {
            anyhow!("failed to fetch {shown}: {reason}")
        }
    })?;
    let output = converter.convert(&conv_input, &options, &mut resources);

    let fetched = resources.diagnostics_with(raised_by);
    let records: Vec<DiagnosticRecord> = output
        .diagnostics
        .iter()
        .chain(&fetched)
        .map(|diagnostic| {
            // A diagnostic's source is the page's URL or a reference's, and
            // its message can name the page's URL in passing: both are shown
            // as the status line shows the page. A reference a message
            // quotes is quoted without its secrets where it is made
            // (`eldur_convert::quoted_reference`).
            let mut record = DiagnosticRecord::from(diagnostic);
            record.source = eldur_fetch::redacted(&eldur_convert::quoted_reference(&record.source));
            record.message = eldur_fetch::redacted_in(&record.message);
            record
        })
        .collect();
    let (written_files, skipped_files) = write_convert_outputs(&out_dir, &output.files)?;
    let files: Vec<PathBuf> = output.files.iter().map(|f| f.path.clone()).collect();

    let elapsed = started.elapsed();
    Report {
        status: ConvertStatus::Converted,
        input: &shown,
        output_dir: &out_dir,
        files: files.iter().map(PathBuf::as_path).collect(),
        diagnostics: &records,
        elapsed,
    }
    .write(args.message_format, args.quiet, stdout, stderr)?;

    Ok(ConvertOutcome {
        status: ConvertStatus::Converted,
        output_dir: out_dir,
        written_files,
        skipped_files,
        diagnostics: records.iter().map(ToString::to_string).collect(),
        diagnostic_records: records,
        dependencies: Vec::new(),
        elapsed,
    })
}

/// The option that raises a bound of [`eldur_fetch::Limits`], named in the
/// warning for what it refused. The request count has none: a page's
/// files are what it counts, and a large one is still one request.
fn raised_by(limit: eldur_fetch::Limit) -> Option<String> {
    let option = match limit {
        eldur_fetch::Limit::Timeout => "--fetch-timeout",
        eldur_fetch::Limit::ResourceBytes => "--max-resource-size",
        eldur_fetch::Limit::TotalBytes => "--max-total-size",
        eldur_fetch::Limit::Fetches => return None,
    };
    Some(format!("{option} raises it"))
}

pub(crate) fn validate_relative_output_path(rel: &Path) -> anyhow::Result<()> {
    if rel.as_os_str().is_empty() {
        bail!("refusing to write empty output file path");
    }
    let mut has_normal = false;
    for comp in rel.components() {
        match comp {
            Component::Normal(_) => has_normal = true,
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir | Component::ParentDir => {
                bail!(
                    "refusing output path '{}' that escapes output directory",
                    rel.display()
                );
            }
        }
    }
    if !has_normal {
        bail!(
            "refusing output path '{}' without a file name",
            rel.display()
        );
    }
    Ok(())
}

fn write_cached_outputs(
    out_dir: &Path,
    files: &[eldur_cache::OutputFile],
) -> anyhow::Result<(usize, usize)> {
    for file in files {
        validate_relative_output_path(&file.path)?;
    }
    fs::create_dir_all(out_dir)
        .with_context(|| format!("failed to create output directory {}", out_dir.display()))?;
    let mut written = 0_usize;
    let mut skipped = 0_usize;
    for file in files {
        if write_if_changed(&out_dir.join(&file.path), &file.contents)? {
            written += 1;
        } else {
            skipped += 1;
        }
    }
    Ok((written, skipped))
}

fn write_convert_outputs(
    out_dir: &Path,
    files: &[eldur_convert::OutputFile],
) -> anyhow::Result<(usize, usize)> {
    for file in files {
        validate_relative_output_path(&file.path)?;
    }
    fs::create_dir_all(out_dir)
        .with_context(|| format!("failed to create output directory {}", out_dir.display()))?;
    let mut written = 0_usize;
    let mut skipped = 0_usize;
    for file in files {
        if write_if_changed(&out_dir.join(&file.path), &file.contents)? {
            written += 1;
        } else {
            skipped += 1;
        }
    }
    Ok((written, skipped))
}

/// Atomically writes `contents` to `target` (temp file + `fsync` + `rename`)
/// unless `target` already exists with identical bytes.
///
/// Skipping identical files avoids unnecessary reloads in `qml6` / `qmlscene`,
/// and atomic rename ensures live-reloaders never observe a half-written file.
pub(crate) fn write_if_changed(target: &Path, contents: &[u8]) -> anyhow::Result<bool> {
    if let Ok(existing) = fs::read(target)
        && existing == contents
    {
        return Ok(false);
    }

    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .with_context(|| format!("failed to create directory {}", parent.display()))?;

    let pid = std::process::id();
    let base_name = target
        .file_name()
        .map_or_else(|| OsString::from("out"), OsStr::to_os_string);

    let (mut file, tmp_path) = loop {
        let seq = OUT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut tmp_name = OsString::from(".");
        tmp_name.push(&base_name);
        tmp_name.push(format!(".eldur-tmp.{pid}.{seq}"));
        let candidate = parent.join(tmp_name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(f) => break (f, candidate),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(err).with_context(|| {
                    format!(
                        "failed to create temporary output file {}",
                        candidate.display()
                    )
                });
            }
        }
    };

    if let Err(err) = file.write_all(contents).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(err).with_context(|| {
            format!(
                "failed to write temporary output file {}",
                tmp_path.display()
            )
        });
    }
    drop(file);

    if let Err(err) = fs::rename(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err)
            .with_context(|| format!("failed to publish output file {}", target.display()));
    }

    Ok(true)
}

// Mix the running binary's digest into the cache key so rebuilds during
// development invalidate cached outputs without requiring a version bump.
fn converter_version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        let base = format!(
            "{}+fmt{CONVERTER_FORMAT_VERSION}",
            env!("CARGO_PKG_VERSION")
        );
        match std::env::current_exe().and_then(fs::read) {
            Ok(bytes) => {
                let hex = blake3::hash(&bytes).to_hex();
                format!("{base}+{}", &hex[..16])
            }
            Err(_) => base,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converter_version_includes_stable_non_empty_build_id() {
        let first = converter_version();
        let second = converter_version();
        assert_eq!(first, second);
        let prefix = format!(
            "{}+fmt{CONVERTER_FORMAT_VERSION}+",
            env!("CARGO_PKG_VERSION")
        );
        let build_id = first
            .strip_prefix(&prefix)
            .expect("converter_version should include build id suffix");
        assert!(!build_id.is_empty());
        assert_eq!(build_id.len(), 16);
        assert!(build_id.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}
