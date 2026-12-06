//! `eldur storybook`: a Storybook's components as a directory of QML
//! components, and of `.ljos` files when `ljos` is found
//! (`docs/design/storybook.md` §6).

mod build;
mod guard;
mod names;
mod reserved;
mod support;
mod tools;
mod verify;

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, bail};
use clap::{Args, ValueEnum};
use eldur_convert::Severity;
use serde::Serialize;

use crate::message::{self, MessageFormat};
use crate::{DiagnosticRecord, convert_cmd::write_if_changed};
pub use tools::StorybookTools;
pub use verify::VerifySummary;

/// When `--ljos` runs `ljos migrate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum LjosArg {
    /// When `ljos` is found (`$LJOS`, else on `PATH`).
    #[default]
    Auto,
    /// Always; fail when `ljos` is not found.
    Always,
    /// Never: the output stays QML.
    Never,
}

/// When `--verify` checks the merged components in `qml6`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum VerifyArg {
    /// When `qml6` is found (`$QML`, `qml6` on `PATH`, or Qt 6's binaries).
    #[default]
    Auto,
    /// Always; fail when `qml6` is not found or cannot run the check.
    Always,
    /// Never.
    Never,
}

/// Arguments for `eldur storybook`.
#[derive(Debug, Clone, Args)]
pub struct StorybookArgs {
    /// A capture directory (with `capture.json`), a Storybook's URL, or a
    /// Storybook's static build (a directory with `index.json` or
    /// `iframe.html`). A URL or a static build is captured first with
    /// Node and Playwright's Chromium.
    #[arg(value_name = "INPUT")]
    pub input: String,

    /// Output directory.
    #[arg(short = 'o', long = "output", value_name = "DIR")]
    pub output: PathBuf,

    /// Lower the output to Ljós's API with `ljos migrate --write`.
    #[arg(long = "ljos", value_enum, default_value_t = LjosArg::Auto)]
    pub ljos: LjosArg,

    /// Lay out, in `qml6`, each instance of a merged component the gallery
    /// shows beside its story's own file, and the merged component given
    /// each rendering's args beside that rendering; report every mismatch,
    /// and show a story whose instance does not match as its own file.
    #[arg(long = "verify", value_enum, default_value_t = VerifyArg::Auto)]
    pub verify: VerifyArg,

    /// Only these components: a component's name, a title
    /// (`Components/Button`), or a title's last segment.
    #[arg(long = "components", value_name = "NAME,...", value_delimiter = ',')]
    pub components: Vec<String>,

    /// Overwrite files changed since eldur storybook wrote them, and files
    /// it did not write.
    #[arg(long = "force")]
    pub force: bool,

    /// Where a URL or a static build is captured to (defaults to
    /// `<out>/.capture`). It can be given back as INPUT later.
    #[arg(long = "capture-dir", value_name = "DIR")]
    pub capture_dir: Option<PathBuf>,

    /// Suppress the per-component and summary lines, and the capture's
    /// progress.
    #[arg(short = 'q', long = "quiet")]
    pub quiet: bool,

    /// How diagnostics and the outcome are reported: `human` lines, or
    /// `json`, one JSON object per line on stdout.
    #[arg(
        long = "message-format",
        value_enum,
        value_name = "FORMAT",
        default_value_t = MessageFormat::Human
    )]
    pub message_format: MessageFormat,
}

impl StorybookArgs {
    /// Default arguments for `input` and `output`.
    #[must_use]
    pub fn new(input: impl Into<String>, output: impl Into<PathBuf>) -> Self {
        Self {
            input: input.into(),
            output: output.into(),
            ljos: LjosArg::Auto,
            verify: VerifyArg::Auto,
            components: Vec::new(),
            force: false,
            capture_dir: None,
            quiet: false,
            message_format: MessageFormat::Human,
        }
    }
}

/// What became of one output file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "fate", rename_all = "lowercase")]
pub enum FileFate {
    /// Written.
    Written,
    /// Already had these contents.
    Unchanged,
    /// Changed since it was written (or not written by eldur storybook):
    /// left alone, with the new version at `beside`.
    Kept { beside: String },
}

/// What `eldur storybook` did.
#[derive(Debug, Clone)]
pub struct StorybookOutcome {
    /// Every file made, relative to the output, `/`-separated, with its fate.
    pub files: Vec<(String, FileFate)>,
    /// The gallery: `Stories.qml`, or `Stories.ljos` after the migration.
    pub main: Option<String>,
    pub diagnostics: Vec<DiagnosticRecord>,
    /// `ljos migrate`'s summary, when it ran.
    pub ljos: Option<String>,
    /// How many captures ran (0 for a capture directory).
    pub captures: usize,
    /// What `--verify` found, when it ran.
    pub verify: Option<VerifySummary>,
}

enum InputKind {
    Capture(PathBuf),
    /// A URL or a static build: captured first.
    Storybook,
}

fn classify(input: &str) -> anyhow::Result<InputKind> {
    if eldur_fetch::is_http_url(input) {
        return Ok(InputKind::Storybook);
    }
    let path = Path::new(input);
    if !path.is_dir() {
        bail!(
            "{input} is neither a URL nor a directory: give a capture directory (with \
             capture.json), a Storybook's URL, or its static build"
        );
    }
    if path.join("capture.json").is_file() {
        return Ok(InputKind::Capture(path.to_path_buf()));
    }
    if path.join("index.json").is_file() || path.join("iframe.html").is_file() {
        return Ok(InputKind::Storybook);
    }
    bail!(
        "{input} has neither capture.json (a capture) nor index.json or iframe.html \
         (a Storybook's static build)"
    )
}

/// The file the merge's capture requests are written to.
const REQUESTS: &str = "capture-requests.json";

#[derive(Serialize)]
struct Requests<'a> {
    capture: &'a str,
    requests: &'a [eldur_storybook::CaptureRequest],
}

/// Runs `eldur storybook`.
pub(crate) fn execute(
    args: &StorybookArgs,
    tools: &StorybookTools,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> anyhow::Result<StorybookOutcome> {
    let start = Instant::now();
    let kind = classify(&args.input)?;
    let out = &args.output;
    fs::create_dir_all(out).with_context(|| format!("failed to create {}", out.display()))?;
    let capture_dir = match &kind {
        InputKind::Capture(dir) => dir.clone(),
        InputKind::Storybook => args
            .capture_dir
            .clone()
            .unwrap_or_else(|| out.join(".capture")),
    };

    // A merge that could not tell two args apart asks for their
    // combinations; a Storybook it can reach is captured once more with
    // them. A capture directory is what it is.
    let mut captures = 0;
    let mut pairs: Option<PathBuf> = None;
    let mut asked: Option<Vec<eldur_storybook::CaptureRequest>> = None;
    let (mut built, hash) = loop {
        if matches!(kind, InputKind::Storybook) {
            tools::capture(
                tools,
                &tools::CaptureRun {
                    source: &args.input,
                    out: &capture_dir,
                    components: &args.components,
                    pairs: pairs.as_deref(),
                    quiet: args.quiet,
                },
                stderr,
            )?;
            captures += 1;
        }
        let path = capture_dir.join("capture.json");
        let text = fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        let capture = eldur_storybook::Capture::from_json(&text)
            .with_context(|| format!("failed to read {}", path.display()))?;
        let raw: serde_json::Value = serde_json::from_str(&text)
            .with_context(|| format!("failed to read {}", path.display()))?;
        let hash = blake3::hash(text.as_bytes()).to_hex()[..12].to_owned();
        // A capture made here already holds only what --components asked
        // for, matched as capture.mjs matches it.
        let filter: &[String] = match kind {
            InputKind::Capture(_) => &args.components,
            InputKind::Storybook => &[],
        };
        // Resources resolve against the page's own path; a relative one
        // would be taken twice.
        let dir = capture_dir
            .canonicalize()
            .with_context(|| format!("failed to find {}", capture_dir.display()))?;
        let built = build::build(
            &build::Source {
                dir: &dir,
                capture: &capture,
                raw: &raw,
                hash: &hash,
            },
            filter,
        )?;
        let again = matches!(kind, InputKind::Storybook)
            && recapture(captures, asked.as_deref(), &built.capture_requests);
        write_requests(out, &hash, &built.capture_requests)?;
        if again {
            pairs = Some(out.join(REQUESTS));
            asked = Some(built.capture_requests);
            continue;
        }
        break (built, hash);
    };

    let mut diagnostics = built.diagnostics;
    let mut files = built.files;
    let verified = match (args.verify, eldur_storybook::parity::qml6()) {
        (VerifyArg::Never, _) | (VerifyArg::Auto, None) => None,
        (VerifyArg::Always, None) => bail!(
            "--verify always: no qml6 found ($QML, `qml6` on PATH, or Qt 6's binaries); \
             --verify never skips the check"
        ),
        (mode, Some(qml)) => match built.gallery.as_mut() {
            None => None,
            Some(gallery) => {
                match verify::verify(
                    &qml,
                    &files,
                    &gallery.instances,
                    &built.samples,
                    gallery.column_width(),
                ) {
                    Ok(found) => {
                        if !found.fall_back.is_empty() {
                            for &i in &found.fall_back {
                                let check = gallery.instances[i].clone();
                                gallery.fall_back(&check);
                            }
                            let text = gallery.finish().into_bytes();
                            if let Some((_, contents)) = files
                                .iter_mut()
                                .find(|(p, _)| p == Path::new(build::GALLERY))
                            {
                                *contents = text;
                            }
                        }
                        diagnostics.extend(found.diagnostics);
                        Some(found.summary)
                    }
                    Err(err) if mode == VerifyArg::Auto => {
                        diagnostics.push(DiagnosticRecord {
                            severity: Severity::Warning,
                            stage: "storybook".to_owned(),
                            source: build::GALLERY.to_owned(),
                            line: None,
                            message: format!("not verified: {err:#}"),
                        });
                        None
                    }
                    Err(err) => return Err(err.context("--verify always")),
                }
            }
        },
    };
    let ljos = match (args.ljos, &tools.ljos) {
        (LjosArg::Never, _) | (LjosArg::Auto, None) => None,
        (LjosArg::Always, None) => bail!(
            "--ljos always: no ljos found ($LJOS, or `ljos` on PATH); --ljos never keeps \
             the output QML"
        ),
        (_, Some(ljos)) => {
            let migrated = tools::migrate(ljos, &files)?;
            for note in &migrated.notes {
                if let Some(diag) = ljos_note(note) {
                    diagnostics.push(diag);
                }
            }
            files = migrated.files;
            Some(migrated.summary)
        }
    };

    let fates = guard::write(out, &files, &hash, args.force)?;
    let files: Vec<(String, FileFate)> = fates
        .into_iter()
        .map(|(path, fate)| {
            let fate = match fate {
                guard::Fate::Written => FileFate::Written,
                guard::Fate::Unchanged => FileFate::Unchanged,
                guard::Fate::Kept { beside } => {
                    diagnostics.push(DiagnosticRecord {
                        severity: Severity::Warning,
                        stage: "storybook".to_owned(),
                        source: path.clone(),
                        line: None,
                        message: format!(
                            "changed since eldur storybook wrote it, or not written by it: \
                             left as it is, with the new version in {beside} (--force \
                             overwrites)"
                        ),
                    });
                    FileFate::Kept { beside }
                }
            };
            (path, fate)
        })
        .collect();
    let main = files
        .iter()
        .map(|(p, _)| p)
        .find(|p| *p == "Stories.qml" || *p == "Stories.ljos")
        .cloned();
    let outcome = StorybookOutcome {
        files,
        main,
        diagnostics,
        ljos,
        captures,
        verify: verified,
    };
    report(
        args,
        &outcome,
        &built.components,
        &built.capture_requests,
        start,
        stdout,
        stderr,
    )?;
    Ok(outcome)
}

/// `capture-requests.json`, or none when the merge asked for nothing.
/// Whether to capture again with the pairs `requests` asks for, after
/// `captures` captures: at most twice more, and not for the pairs the last
/// one was asked for already, which it would only sample again.
fn recapture(
    captures: usize,
    asked: Option<&[eldur_storybook::CaptureRequest]>,
    requests: &[eldur_storybook::CaptureRequest],
) -> bool {
    let pairs = |r: &[eldur_storybook::CaptureRequest]| -> BTreeSet<(String, [String; 2])> {
        r.iter()
            .map(|r| (r.component.clone(), r.args.clone()))
            .collect()
    };
    captures <= 2
        && !requests.is_empty()
        && asked.is_none_or(|asked| !pairs(requests).is_subset(&pairs(asked)))
}

fn write_requests(
    out: &Path,
    hash: &str,
    requests: &[eldur_storybook::CaptureRequest],
) -> anyhow::Result<()> {
    let path = out.join(REQUESTS);
    if requests.is_empty() {
        return match fs::remove_file(&path) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                Err(err).with_context(|| format!("failed to remove {}", path.display()))
            }
            _ => Ok(()),
        };
    }
    let mut text = serde_json::to_string_pretty(&Requests {
        capture: hash,
        requests,
    })
    .context("failed to serialise the capture requests")?;
    text.push('\n');
    write_if_changed(&path, text.as_bytes())?;
    Ok(())
}

/// A file `ljos migrate` kept in Qt's QML, and why
/// (`kept Main.qml:1:1: reason`).
fn ljos_note(note: &str) -> Option<DiagnosticRecord> {
    let rest = note.strip_prefix("kept ")?;
    let (place, reason) = rest.split_once(": ")?;
    let mut parts = place.split(':');
    let source = parts.next()?.to_owned();
    let line = parts.next().and_then(|l| l.parse().ok());
    Some(DiagnosticRecord {
        severity: Severity::Info,
        stage: "ljos".to_owned(),
        source,
        line,
        message: format!("kept in Qt's QML: {reason}"),
    })
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Message<'a> {
    Diagnostic(&'a DiagnosticRecord),
    Component {
        #[serde(flatten)]
        report: &'a build::ComponentReport,
        written: usize,
        kept: usize,
    },
    Done {
        status: &'static str,
        output: String,
        files: Vec<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        main: Option<&'a str>,
        written: usize,
        unchanged: usize,
        kept: Vec<Kept<'a>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        ljos: Option<&'a str>,
        capture_requests: &'a [eldur_storybook::CaptureRequest],
        captures: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        verify: Option<&'a VerifySummary>,
    },
}

#[derive(Serialize)]
struct Kept<'a> {
    file: &'a str,
    beside: &'a str,
}

/// A component's own files' fates: its `.qml` (or `.ljos`) and its stories'.
fn own_counts(component: &build::ComponentReport, files: &[(String, FileFate)]) -> (usize, usize) {
    let stem = |p: &str| p.rsplit_once('.').map_or(p, |(s, _)| s).to_owned();
    let own: Vec<String> = component
        .qml
        .iter()
        .chain(&component.stories)
        .map(|p| stem(p))
        .collect();
    let mut written = 0;
    let mut kept = 0;
    for (path, fate) in files {
        if own.contains(&stem(path)) {
            match fate {
                FileFate::Written => written += 1,
                FileFate::Kept { .. } => kept += 1,
                FileFate::Unchanged => {}
            }
        }
    }
    (written, kept)
}

fn report(
    args: &StorybookArgs,
    outcome: &StorybookOutcome,
    components: &[build::ComponentReport],
    requests: &[eldur_storybook::CaptureRequest],
    start: Instant,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> anyhow::Result<()> {
    let count = |want: fn(&FileFate) -> bool| outcome.files.iter().filter(|(_, f)| want(f)).count();
    let written = count(|f| *f == FileFate::Written);
    let unchanged = count(|f| *f == FileFate::Unchanged);
    let kept: Vec<Kept<'_>> = outcome
        .files
        .iter()
        .filter_map(|(file, fate)| match fate {
            FileFate::Kept { beside } => Some(Kept { file, beside }),
            _ => None,
        })
        .collect();
    match args.message_format {
        MessageFormat::Json => {
            for diag in &outcome.diagnostics {
                message::write_json_line(stdout, &Message::Diagnostic(diag))?;
            }
            for component in components {
                let (written, kept) = own_counts(component, &outcome.files);
                message::write_json_line(
                    stdout,
                    &Message::Component {
                        report: component,
                        written,
                        kept,
                    },
                )?;
            }
            message::write_json_line(
                stdout,
                &Message::Done {
                    status: "converted",
                    output: args.output.to_string_lossy().into_owned(),
                    files: outcome.files.iter().map(|(p, _)| p.as_str()).collect(),
                    main: outcome.main.as_deref(),
                    written,
                    unchanged,
                    kept,
                    ljos: outcome.ljos.as_deref(),
                    capture_requests: requests,
                    captures: outcome.captures,
                    verify: outcome.verify.as_ref(),
                },
            )?;
        }
        MessageFormat::Human => {
            for diag in &outcome.diagnostics {
                writeln!(stderr, "{diag}").context("failed to write diagnostic to stderr")?;
            }
            if args.quiet {
                return Ok(());
            }
            for component in components {
                let (written, kept) = own_counts(component, &outcome.files);
                let what = match &component.qml {
                    Some(qml) => format!(
                        "{qml} from {} renderings, {} properties, {} signals",
                        component.renderings, component.properties, component.signals
                    ),
                    None => "no args story, no merged component".to_owned(),
                };
                writeln!(
                    stdout,
                    "{}: {what}; {} stories; {} diagnostics; {written} files written, {kept} kept",
                    component.name,
                    component.stories.len(),
                    component.diagnostics
                )
                .context("failed to write to stdout")?;
            }
            if let Some(summary) = &outcome.ljos {
                writeln!(stdout, "ljos migrate: {summary}").context("failed to write to stdout")?;
            }
            if let Some(v) = &outcome.verify {
                let fell_back = v.instances - v.instances_matched;
                writeln!(
                    stdout,
                    "verify: {} of {} gallery instances and {} of {} renderings reproduced in \
                     qml6{}{}",
                    v.instances_matched,
                    v.instances,
                    v.renderings_matched,
                    v.renderings,
                    if fell_back > 0 {
                        format!("; {fell_back} shown as their stories' own renderings")
                    } else {
                        String::new()
                    },
                    v.kept
                        .as_ref()
                        .map(|k| format!("; the checked files are in {k}"))
                        .unwrap_or_default()
                )
                .context("failed to write to stdout")?;
            }
            if !requests.is_empty() {
                let pairs: Vec<String> = requests
                    .iter()
                    .map(|r| format!("{} {}+{}", r.component, r.args[0], r.args[1]))
                    .collect();
                writeln!(
                    stdout,
                    "{REQUESTS}: the merge would need these combinations sampled: {}",
                    pairs.join(", ")
                )
                .context("failed to write to stdout")?;
            }
            writeln!(
                stdout,
                "converted {} -> {}: {} components, {written} files written, {unchanged} \
                 unchanged, {} kept ({:.2?})",
                args.input,
                args.output.display(),
                components.len(),
                kept.len(),
                start.elapsed()
            )
            .context("failed to write to stdout")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use eldur_storybook::CaptureRequest;

    use super::*;

    fn request(a: &str, b: &str) -> CaptureRequest {
        CaptureRequest {
            component: "Button".to_owned(),
            args: [a.to_owned(), b.to_owned()],
            properties: vec!["Button.color".to_owned()],
        }
    }

    #[test]
    fn a_storybook_is_captured_again_for_new_pairs_only_twice_more() {
        let ab = [request("a", "b")];
        let both = [request("a", "b"), request("c", "d")];
        assert!(recapture(1, None, &ab));
        assert!(!recapture(1, None, &[]));
        // The pairs the last capture sampled already.
        assert!(!recapture(2, Some(&ab), &ab));
        assert!(!recapture(2, Some(&both), &ab));
        assert!(recapture(2, Some(&ab), &both));
        assert!(!recapture(3, Some(&ab), &both));
    }

    #[test]
    fn a_kept_file_note_of_ljos_is_a_diagnostic() {
        let diag = ljos_note(
            "kept EldurBackgroundLayer.qml:134:25: `ShaderEffectSource` is not in Ljos.Ui yet",
        )
        .expect("a kept note");
        assert_eq!(diag.source, "EldurBackgroundLayer.qml");
        assert_eq!(diag.line, Some(134));
        assert_eq!(
            diag.message,
            "kept in Qt's QML: `ShaderEffectSource` is not in Ljos.Ui yet"
        );
        assert!(ljos_note("lowered Button.qml (2 edits)").is_none());
    }
}
