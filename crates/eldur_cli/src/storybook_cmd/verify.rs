//! `--verify`: whether the merged components stand for what they merged.
//! Each instance the gallery shows is laid out in `qml6` beside its story's
//! own file, and the merged component given each rendering's args beside
//! that rendering (`eldur_storybook::parity`). An instance that does not
//! match is replaced in the gallery by the story's own file: a wrong
//! instance is worse than a static one.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::Context;
use eldur_convert::Severity;
use eldur_qml::{Document, Import, Object};
use eldur_storybook::parity::{self, Case, Outcome};
use serde::Serialize;

use super::build::{GALLERY, STORIES_DIR};
use crate::DiagnosticRecord;

/// An instance of a merged component the gallery shows for an args story.
#[derive(Debug, Clone)]
pub(crate) struct GalleryCheck {
    /// Its index among the gallery column's members.
    pub(crate) member: usize,
    /// The story's id.
    pub(crate) story: String,
    /// The merged component's type name.
    pub(crate) component: String,
    pub(crate) instance: Object,
    /// The story's own file, placed as the instance is.
    pub(crate) reference: Object,
}

/// The merged component given one rendering's args, and that rendering.
#[derive(Debug, Clone)]
pub(crate) struct SampleCheck {
    /// The merged component's type name.
    pub(crate) component: String,
    /// The args, as they differ from the args story's.
    pub(crate) args: String,
    /// Why it cannot be given them, when it cannot.
    pub(crate) instance: Result<Object, Vec<String>>,
    /// The rendering's converted QML.
    pub(crate) document: Document,
}

/// What `--verify` found, as the outcome reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerifySummary {
    /// The gallery's instances of merged components that were checked.
    pub instances: usize,
    /// Those that lay out as their stories' own files.
    pub instances_matched: usize,
    /// The renderings merged, each checked against the merged component
    /// given its args.
    pub renderings: usize,
    /// Those the merged component reproduces.
    pub renderings_matched: usize,
    /// Where the checked files were left when something did not match.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept: Option<String>,
}

/// What one run of the check found.
pub(super) struct Verified {
    /// The indices, in the gallery's instances, of those to show as their
    /// stories' own files.
    pub(super) fall_back: Vec<usize>,
    pub(super) diagnostics: Vec<DiagnosticRecord>,
    pub(super) summary: VerifySummary,
}

/// Checks `gallery`'s instances and `samples` with `qml`, in a fresh
/// directory under the temporary directory holding `files` (the output as
/// built, before `ljos migrate`), laid out `width` wide.
pub(super) fn verify(
    qml: &Path,
    files: &[(PathBuf, Vec<u8>)],
    gallery: &[GalleryCheck],
    samples: &[SampleCheck],
    width: f64,
) -> anyhow::Result<Verified> {
    let dir = scratch_dir()?;
    for (path, contents) in files {
        let path = dir.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        fs::write(&path, contents).with_context(|| format!("failed to write {}", path.display()))?;
    }

    let mut cases: Vec<Case> = gallery
        .iter()
        .map(|check| Case {
            label: check.story.clone(),
            merged: check.instance.clone(),
            reference: check.reference.clone(),
        })
        .collect();
    // The index in `cases` of each sample that has one.
    let mut sample_cases = Vec::new();
    for (k, sample) in samples.iter().enumerate() {
        let Ok(instance) = &sample.instance else {
            sample_cases.push(None);
            continue;
        };
        let reference = format!("EldurParitySample{k}");
        let path = dir.join(format!("{reference}.qml"));
        fs::write(&path, sample.document.to_qml())
            .with_context(|| format!("failed to write {}", path.display()))?;
        sample_cases.push(Some(cases.len()));
        cases.push(Case {
            label: format!("{} {}", sample.component, sample.args),
            merged: instance.clone(),
            reference: Object::new(reference),
        });
    }

    let imports = [
        Import::module("QtQuick"),
        Import::path(STORIES_DIR, None),
    ];
    let report = parity::run(qml, &dir, &cases, &imports, width)?;
    // `read` gives one outcome per case, in order.
    let outcome = |i: usize| &report.outcomes[i];

    let mut diagnostics = Vec::new();
    let mut fall_back = Vec::new();
    for (i, check) in gallery.iter().enumerate() {
        if let Some(why) = failure(outcome(i)) {
            fall_back.push(i);
            diagnostics.push(DiagnosticRecord {
                severity: Severity::Warning,
                stage: "storybook".to_owned(),
                source: GALLERY.to_owned(),
                line: None,
                message: format!(
                    "the story {} as {} given its args does not lay out as its own \
                     rendering ({why}); the gallery shows the story's own rendering",
                    check.story, check.component
                ),
            });
        }
    }
    let mut renderings_matched = 0;
    for (sample, case) in samples.iter().zip(&sample_cases) {
        let why = match (case, &sample.instance) {
            (_, Err(why)) => Some(format!("cannot be given them: it {}", why.join("; it "))),
            (Some(i), Ok(_)) => failure(outcome(*i)),
            (None, Ok(_)) => None,
        };
        match why {
            None => renderings_matched += 1,
            Some(why) => diagnostics.push(DiagnosticRecord {
                severity: Severity::Warning,
                stage: "storybook".to_owned(),
                source: format!("{}.qml", sample.component),
                line: None,
                message: format!(
                    "given {} does not reproduce that rendering: {why}",
                    sample.args
                ),
            }),
        }
    }

    let summary = VerifySummary {
        instances: gallery.len(),
        instances_matched: gallery.len() - fall_back.len(),
        renderings: samples.len(),
        renderings_matched,
        kept: None,
    };
    let summary = if diagnostics.is_empty() {
        // Ours, made fresh above: nothing else is in it.
        let _ = fs::remove_dir_all(&dir);
        summary
    } else {
        VerifySummary {
            kept: Some(dir.to_string_lossy().into_owned()),
            ..summary
        }
    };
    Ok(Verified {
        fall_back,
        diagnostics,
        summary,
    })
}

/// Why `outcome` is no match; `None` when it matches.
fn failure(outcome: &Outcome) -> Option<String> {
    (!outcome.matches()).then(|| outcome.summary())
}

/// A new, empty directory of this run's own.
fn scratch_dir() -> anyhow::Result<PathBuf> {
    static RUN: AtomicU64 = AtomicU64::new(0);
    let base = std::env::temp_dir();
    loop {
        let dir = base.join(format!(
            "eldur-verify-{}-{}",
            std::process::id(),
            RUN.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => {
                return Err(e).with_context(|| format!("failed to create {}", dir.display()));
            }
        }
    }
}
