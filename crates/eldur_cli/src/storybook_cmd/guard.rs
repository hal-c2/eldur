//! Writing the output without losing what a person changed in it.
//!
//! `eldur-storybook.json` records the BLAKE3 hash of every file as it was
//! written. A file whose contents are no longer that hash was edited, and a
//! file the record does not know is someone else's: neither is overwritten
//! unless `--force` says so; the new version goes beside it as
//! `<stem>.eldur.<ext>`, or `<stem>.eldur-2.<ext>` and on when that copy
//! was edited too.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::convert_cmd::{validate_relative_output_path, write_if_changed};

/// The record's file name, in the output directory.
pub(super) const RECORD: &str = "eldur-storybook.json";

#[derive(Debug, Default, Serialize, Deserialize)]
struct Record {
    version: u32,
    /// The hash of the `capture.json` the files were made from.
    capture: String,
    /// Path (with `/`) → BLAKE3 hex of the contents written.
    files: BTreeMap<String, String>,
}

/// What became of one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Fate {
    /// Written: it was new, unchanged since the last run, or forced.
    Written,
    /// Already had these contents.
    Unchanged,
    /// Changed since it was written, or never written by eldur: left as it
    /// is, with the new version at `beside`.
    Kept { beside: String },
}

/// Writes `files` (relative to `out`) under the guard and saves the record.
/// Returns each file's fate, in the order given.
pub(super) fn write(
    out: &Path,
    files: &[(PathBuf, Vec<u8>)],
    capture: &str,
    force: bool,
) -> anyhow::Result<Vec<(String, Fate)>> {
    let record_path = out.join(RECORD);
    let old: Record = match fs::read(&record_path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("failed to read {}", record_path.display()))?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Record::default(),
        Err(err) => {
            return Err(err).with_context(|| format!("failed to read {}", record_path.display()));
        }
    };
    // A file not made this time stays recorded, so a later run that makes
    // it again still knows whether it was edited.
    let mut new = Record {
        version: 1,
        capture: capture.to_owned(),
        files: old.files.clone(),
    };
    let mut fates = Vec::with_capacity(files.len());
    for (rel, contents) in files {
        validate_relative_output_path(rel)?;
        let key = slash(rel);
        let target = out.join(rel);
        let hash = blake3::hash(contents).to_hex().to_string();
        let existing = match fs::read(&target) {
            Ok(bytes) => Some(bytes),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => {
                return Err(err).with_context(|| format!("failed to read {}", target.display()));
            }
        };
        let fate = match existing {
            Some(bytes) if bytes == *contents => Fate::Unchanged,
            None => Fate::Written,
            Some(_) if force => Fate::Written,
            Some(bytes) => {
                let ours = old
                    .files
                    .get(&key)
                    .is_some_and(|h| *h == blake3::hash(&bytes).to_hex().as_str());
                if ours {
                    Fate::Written
                } else {
                    let beside = free_beside(out, rel, contents, &old)?;
                    write_if_changed(&out.join(&beside), contents)?;
                    let beside = slash(&beside);
                    new.files.insert(beside.clone(), hash.clone());
                    fates.push((key, Fate::Kept { beside }));
                    continue;
                }
            }
        };
        if fate == Fate::Written {
            write_if_changed(&target, contents)?;
        }
        new.files.insert(key.clone(), hash);
        fates.push((key, fate));
    }
    let mut text = serde_json::to_string_pretty(&new).context("failed to serialise the record")?;
    text.push('\n');
    write_if_changed(&record_path, text.as_bytes())?;
    Ok(fates)
}

/// The copy beside `rel` the new version may go to: the first that is
/// absent, already has these contents, or is as eldur last wrote it. A copy
/// a person edited is theirs like any other file, so the next one is tried.
fn free_beside(out: &Path, rel: &Path, contents: &[u8], old: &Record) -> anyhow::Result<PathBuf> {
    // Past this many edited copies something other than a person is at work.
    const MAX: u32 = 100;
    for n in 1..=MAX {
        let candidate = beside(rel, n);
        let bytes = match fs::read(out.join(&candidate)) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(candidate),
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("failed to read {}", out.join(&candidate).display()));
            }
        };
        let ours = old
            .files
            .get(&slash(&candidate))
            .is_some_and(|h| *h == blake3::hash(&bytes).to_hex().as_str());
        if bytes == contents || ours {
            return Ok(candidate);
        }
    }
    anyhow::bail!(
        "{} and {MAX} copies beside it were all changed by hand; --force overwrites {}",
        rel.display(),
        rel.display()
    )
}

/// `Button.qml` → `Button.eldur.qml` (`Button.eldur-2.qml` for the second);
/// `assets/a.svg` → `assets/a.eldur.svg`.
fn beside(rel: &Path, n: u32) -> PathBuf {
    let stem = rel.file_stem().unwrap_or_default().to_string_lossy();
    let tag = if n <= 1 {
        "eldur".to_owned()
    } else {
        format!("eldur-{n}")
    };
    let name = match rel.extension() {
        Some(ext) => format!("{stem}.{tag}.{}", ext.to_string_lossy()),
        None => format!("{stem}.{tag}"),
    };
    rel.with_file_name(name)
}

pub(super) fn slash(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_new_version_goes_beside_the_old_one() {
        assert_eq!(
            beside(Path::new("Button.qml"), 1),
            PathBuf::from("Button.eldur.qml")
        );
        assert_eq!(
            beside(Path::new("stories/ButtonPrimary.ljos"), 1),
            PathBuf::from("stories/ButtonPrimary.eldur.ljos")
        );
        assert_eq!(
            beside(Path::new("LICENSE"), 1),
            PathBuf::from("LICENSE.eldur")
        );
        assert_eq!(
            beside(Path::new("Button.qml"), 2),
            PathBuf::from("Button.eldur-2.qml")
        );
    }
}
