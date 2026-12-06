//! The programs `eldur storybook` runs: Node for the capture, `ljos` for
//! the migration.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, bail};

use crate::convert_cmd::write_if_changed;

/// The programs `eldur storybook` runs, by path.
#[derive(Debug, Clone)]
pub struct StorybookTools {
    /// Node, for `tools/storybook/capture.mjs`.
    pub node: PathBuf,
    /// `ljos`, when there is one.
    pub ljos: Option<PathBuf>,
}

impl StorybookTools {
    /// `node` from `PATH`; `ljos` from the `LJOS` environment variable,
    /// else `PATH`, as `mise run dev` finds it.
    #[must_use]
    pub fn from_env() -> Self {
        let ljos = std::env::var_os("LJOS")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .or_else(|| on_path("ljos"));
        Self {
            node: PathBuf::from("node"),
            ljos,
        }
    }
}

fn on_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

/// The capture scripts this binary was built with, at their paths under
/// `tools/`: `capture.mjs` imports `../visual/playwright.mjs`.
const EMBEDDED: [(&str, &str); 5] = [
    (
        "storybook/capture.mjs",
        include_str!("../../../../tools/storybook/capture.mjs"),
    ),
    (
        "storybook/inpage.js",
        include_str!("../../../../tools/storybook/inpage.js"),
    ),
    (
        "storybook/assets.mjs",
        include_str!("../../../../tools/storybook/assets.mjs"),
    ),
    (
        "storybook/serve.mjs",
        include_str!("../../../../tools/storybook/serve.mjs"),
    ),
    (
        "visual/playwright.mjs",
        include_str!("../../../../tools/visual/playwright.mjs"),
    ),
];

/// `capture.mjs`: the checkout's, when this binary runs from one (so an
/// edit to it is what runs), else the embedded copy written under the
/// temporary directory, in a directory named by its hash so runs of one
/// build share it and runs of two builds do not mix.
fn capture_script() -> anyhow::Result<PathBuf> {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/storybook/capture.mjs");
    if checkout.is_file() {
        return Ok(checkout);
    }
    let mut hasher = blake3::Hasher::new();
    for (path, text) in EMBEDDED {
        hasher.update(path.as_bytes());
        hasher.update(text.as_bytes());
    }
    let hex = hasher.finalize().to_hex();
    let root = std::env::temp_dir().join(format!("eldur-storybook-tools-{}", &hex[..16]));
    for (path, text) in EMBEDDED {
        write_if_changed(&root.join(path), text.as_bytes())?;
    }
    Ok(root.join("storybook/capture.mjs"))
}

/// What to capture.
pub(super) struct CaptureRun<'a> {
    pub(super) source: &'a str,
    pub(super) out: &'a Path,
    pub(super) components: &'a [String],
    pub(super) pairs: Option<&'a Path>,
    pub(super) quiet: bool,
}

/// Runs `capture.mjs`, passing its progress lines on to `stderr`.
pub(super) fn capture(
    tools: &StorybookTools,
    run: &CaptureRun<'_>,
    stderr: &mut dyn Write,
) -> anyhow::Result<()> {
    const INSTALL: &str = "capturing a Storybook needs Node.js 18 or later, with Playwright \
         and its Chromium (`npm install -g playwright && npx playwright install chromium`); \
         or give eldur storybook a capture directory made elsewhere";
    match Command::new(&tools.node)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(status) if status.success() => {}
        Ok(status) => bail!(
            "`{} --version` failed ({status}): {INSTALL}",
            tools.node.display()
        ),
        Err(err) => bail!(
            "could not run `{}` ({err}): {INSTALL}",
            tools.node.display()
        ),
    }
    let script = capture_script()?;
    let mut cmd = Command::new(&tools.node);
    cmd.arg(&script)
        .arg(run.source)
        .arg("-o")
        .arg(run.out)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    if !run.components.is_empty() {
        cmd.arg("--components").arg(run.components.join(","));
    }
    if let Some(pairs) = run.pairs {
        cmd.arg("--pairs").arg(pairs);
    }
    if run.quiet {
        cmd.arg("--quiet");
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to start {}", script.display()))?;
    let mut tail: Vec<String> = Vec::new();
    if let Some(pipe) = child.stderr.take() {
        for line in BufReader::new(pipe).lines() {
            let line = line.context("failed to read the capture's output")?;
            writeln!(stderr, "{line}").context("failed to write to stderr")?;
            tail.push(line);
        }
    }
    let status = child.wait().context("failed to wait for the capture")?;
    if status.success() {
        return Ok(());
    }
    let said = tail.join("\n");
    if said.contains("Cannot resolve 'playwright'")
        || said.contains("Executable doesn't exist")
        || said.contains("playwright install")
    {
        bail!("the capture could not start Playwright's Chromium: {INSTALL}");
    }
    bail!(
        "capturing {} failed ({status}){}",
        run.source,
        tail.last().map(|l| format!(": {l}")).unwrap_or_default()
    )
}

/// What `ljos migrate --write` made of the output.
pub(super) struct Migrated {
    /// Every file after the migration, relative to the output.
    pub(super) files: Vec<(PathBuf, Vec<u8>)>,
    /// Its summary line (`N files, N lowered, N kept`).
    pub(super) summary: String,
    /// Its other lines, with the staging directory taken out of them.
    pub(super) notes: Vec<String>,
}

static STAGE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Lowers `files` to Ljós's API with `ljos migrate --write`, in a staging
/// directory: the guard then decides what reaches the output, `.ljos` names
/// and all.
pub(super) fn migrate(ljos: &Path, files: &[(PathBuf, Vec<u8>)]) -> anyhow::Result<Migrated> {
    let stage = std::env::temp_dir().join(format!(
        "eldur-storybook-stage-{}-{}",
        std::process::id(),
        STAGE_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _cleanup = RemoveOnDrop(stage.clone());
    for (rel, contents) in files {
        let target = stage.join(rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        fs::write(&target, contents)
            .with_context(|| format!("failed to write {}", target.display()))?;
    }
    let output = Command::new(ljos)
        .arg("migrate")
        .arg("--write")
        .arg(&stage)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("failed to run {}", ljos.display()))?;
    let mut prefix = stage.to_string_lossy().into_owned();
    prefix.push('/');
    let lines: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .chain(String::from_utf8_lossy(&output.stderr).lines())
        .map(|l| {
            l.replace(&prefix, "")
                .replace(&*stage.to_string_lossy(), ".")
        })
        .filter(|l| !l.trim().is_empty())
        .collect();
    if !output.status.success() {
        bail!(
            "`ljos migrate --write` failed ({}): {}",
            output.status,
            lines.join("\n")
        );
    }
    let (summary, notes): (Vec<String>, Vec<String>) = lines
        .into_iter()
        .partition(|l| l.ends_with(" kept") && l.contains(" lowered, "));
    let mut migrated = Vec::new();
    read_tree(&stage, Path::new(""), &mut migrated)?;
    migrated.sort();
    Ok(Migrated {
        files: migrated,
        summary: summary.last().cloned().unwrap_or_default(),
        notes,
    })
}

fn read_tree(root: &Path, rel: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) -> anyhow::Result<()> {
    let dir = root.join(rel);
    for entry in fs::read_dir(&dir).with_context(|| format!("failed to list {}", dir.display()))? {
        let entry = entry?;
        let path = rel.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            read_tree(root, &path, out)?;
        } else {
            let bytes = fs::read(root.join(&path))
                .with_context(|| format!("failed to read {}", root.join(&path).display()))?;
            out.push((path, bytes));
        }
    }
    Ok(())
}

struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
