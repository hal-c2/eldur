//! What `eldur storybook` writes for the fixture capture
//! (`tests/storybook/captures/fixture-preview`) must pass Qt 6's `qmllint`
//! without a word, every file of it, and its gallery `Stories.qml` must load
//! in `qml6` off-screen without a warning, as `mise run qml:check` asks of
//! the corpus. `--verify` finds each instance the gallery shows, and each
//! rendering merged, reproduced in `qml6`, and an instance that is not
//! replaced by its story's own rendering. Without Qt the tests skip, saying
//! so; with `ELDUR_REQUIRE_QT=1` they fail instead.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use eldur_cli::{
    LjosArg, StorybookArgs, StorybookOutcome, StorybookTools, VerifyArg, VerifySummary,
    run_storybook_with_io,
};
use eldur_convert::Severity;

const REQUIRE_QT: &str = "ELDUR_REQUIRE_QT";

/// Prints why the test returns early, or fails it under [`REQUIRE_QT`].
fn skip(why: &str) {
    if env::var_os(REQUIRE_QT).is_some_and(|v| !v.is_empty() && v != "0") {
        panic!("{REQUIRE_QT} is set, so this test may not skip: {why}");
    }
    eprintln!("skipped: {why}");
}

fn on_path(name: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

fn qt_bins() -> Option<PathBuf> {
    for (tool, args) in [
        ("qtpaths6", ["--query", "QT_INSTALL_BINS"]),
        ("qmake6", ["-query", "QT_INSTALL_BINS"]),
    ] {
        if let Ok(out) = Command::new(tool).args(args).output()
            && out.status.success()
        {
            let dir = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
            if dir.is_dir() {
                return Some(dir);
            }
        }
    }
    [
        "/usr/lib/qt6/bin",
        "/usr/lib64/qt6/bin",
        "/usr/libexec/qt6",
        "/opt/homebrew/opt/qt/bin",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|d| d.join("qmllint").is_file())
}

/// Qt 6's `qmllint`: `QMLLINT` when set, `qmllint6`, or the one in Qt 6's
/// binaries (Arch's plain `qmllint` is Qt 5's).
fn qmllint() -> Option<PathBuf> {
    if let Some(set) = env::var_os("QMLLINT").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(set));
    }
    on_path("qmllint6").or_else(|| qt_bins().map(|b| b.join("qmllint")))
}

/// `qml6`, as `mise run qml:check` runs, or `qml` in Qt 6's binaries.
fn qml() -> Option<PathBuf> {
    on_path("qml6").or_else(|| qt_bins().map(|b| b.join("qml")).filter(|p| p.is_file()))
}

fn qml_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("list") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            qml_files(&path, out);
        } else if path.extension() == Some(OsStr::new("qml")) {
            out.push(path);
        }
    }
}

#[test]
fn the_fixtures_components_and_gallery_lint_and_load() {
    let (Some(lint), Some(qml)) = (qmllint().filter(|p| p.is_file()), qml()) else {
        skip(
            "Qt 6's qmllint and qml6 not found (set QMLLINT, or install qt6-declarative on \
             Arch, qt6-declarative-dev-tools on Debian/Ubuntu, qt on Homebrew)",
        );
        return;
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("storybook_e2e");
    let _ = fs::remove_dir_all(&out);
    let mut args = StorybookArgs::new(
        root.join("../../tests/storybook/captures/fixture-preview")
            .to_string_lossy(),
        &out,
    );
    args.ljos = LjosArg::Never;
    args.quiet = true;
    let tools = StorybookTools {
        node: PathBuf::from("/nonexistent/node"),
        ljos: None,
    };
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let outcome = run_storybook_with_io(&args, &tools, &mut stdout, &mut stderr)
        .unwrap_or_else(|err| panic!("{err:#}\n{}", String::from_utf8_lossy(&stderr)));
    assert_eq!(outcome.main.as_deref(), Some("Stories.qml"));

    let mut files = Vec::new();
    qml_files(&out, &mut files);
    files.sort();
    assert!(files.len() > 10, "{files:?}");
    let mut problems = Vec::new();
    for file in &files {
        let lint = Command::new(&lint).arg(file).output().expect("run qmllint");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&lint.stdout),
            String::from_utf8_lossy(&lint.stderr)
        );
        if !lint.status.success() || !text.trim().is_empty() {
            problems.push(format!("qmllint {}:\n{}", file.display(), text.trim()));
        }
    }

    let quit = root.join("../../tools/qml-check/Quit.qml");
    // As `mise run qml:check`: a desktop platform theme needs a display, the
    // at-spi bridge warns without a session bus, and a page's own
    // console.log/info is not a problem.
    let load = Command::new("timeout")
        .arg("20")
        .arg(&qml)
        .arg("Stories.qml")
        .arg(&quit)
        .current_dir(&out)
        .env_remove("QT_QPA_PLATFORMTHEME")
        .env("QT_QPA_PLATFORM", "offscreen")
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .env("QT_LOGGING_RULES", "qml.debug=false;qml.info=false")
        .env("NO_AT_BRIDGE", "1")
        .output()
        .expect("run qml6");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&load.stdout),
        String::from_utf8_lossy(&load.stderr)
    );
    if !load.status.success() || !text.trim().is_empty() {
        problems.push(format!(
            "qml6 Stories.qml ({}):\n{}",
            load.status,
            text.trim()
        ));
    }
    assert!(
        problems.is_empty(),
        "problems under {}:\n\n{}",
        out.display(),
        problems.join("\n\n")
    );
}

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/storybook/captures/fixture-preview")
}

/// A fresh, empty directory under the test target's temporary directory.
fn out_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("storybook_e2e_verify")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("output directory");
    dir
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create");
    for entry in fs::read_dir(from).expect("list") {
        let path = entry.expect("entry").path();
        let target = to.join(path.file_name().expect("name"));
        if path.is_dir() {
            copy_dir(&path, &target);
        } else {
            fs::copy(&path, &target).expect("copy");
        }
    }
}

/// `eldur storybook --verify always` on `input`, into `out`; `None` when Qt
/// 6's `qml6` is not found.
fn verified(input: &Path, out: &Path) -> Option<StorybookOutcome> {
    if eldur_storybook::parity::qml6().is_none() {
        skip(
            "Qt 6's qml6 not found (install qt6-declarative on Arch, \
             qt6-declarative-dev-tools on Debian/Ubuntu, qt on Homebrew)",
        );
        return None;
    }
    let mut args = StorybookArgs::new(input.to_string_lossy(), out);
    args.ljos = LjosArg::Never;
    args.verify = VerifyArg::Always;
    args.quiet = true;
    let tools = StorybookTools {
        node: PathBuf::from("/nonexistent/node"),
        ljos: None,
    };
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    Some(
        run_storybook_with_io(&args, &tools, &mut stdout, &mut stderr)
            .unwrap_or_else(|err| panic!("{err:#}\n{}", String::from_utf8_lossy(&stderr))),
    )
}

/// The warnings `--verify` gave: the conversion's own are another matter.
fn warnings(outcome: &StorybookOutcome) -> Vec<String> {
    outcome
        .diagnostics
        .iter()
        .filter(|d| {
            d.severity == Severity::Warning
                && ["does not lay out", "does not reproduce", "not verified"]
                    .iter()
                    .any(|m| d.message.contains(m))
        })
        .map(|d| format!("{}: {}", d.source, d.message))
        .collect()
}

#[test]
fn verify_finds_the_fixtures_instances_and_renderings_reproduced() {
    let out = out_dir("fixture");
    let Some(outcome) = verified(&fixture(), &out) else {
        return;
    };
    let warnings = warnings(&outcome);
    assert!(warnings.is_empty(), "{warnings:#?}");
    // Two Button args stories besides the Playground's own and Card's
    // Default; Button's 7 samples and Card's 2, each with its base.
    assert_eq!(
        outcome.verify,
        Some(VerifySummary {
            instances: 3,
            instances_matched: 3,
            renderings: 11,
            renderings_matched: 11,
            kept: None,
        })
    );
}

#[test]
fn an_instance_unlike_its_story_is_shown_as_the_story_s_own_rendering() {
    let out = out_dir("crossed");
    let capture = out.join("capture");
    copy_dir(&fixture(), &capture);
    // The label-only story drawn large: Button { label: "Only" } is medium,
    // the default its args leave.
    let story = capture.join("stories/components-button--label-only.html");
    let html = fs::read_to_string(&story).expect("read the story");
    assert!(html.contains("btn btn-medium"), "{html}");
    fs::write(&story, html.replace("btn btn-medium", "btn btn-large")).expect("write the story");

    let gallery_dir = out.join("out");
    let Some(outcome) = verified(&capture, &gallery_dir) else {
        return;
    };
    let summary = outcome.verify.clone().expect("verified");
    assert_eq!(
        (summary.instances, summary.instances_matched),
        (3, 2),
        "{summary:?}"
    );
    // The merge does not see the story: its renderings still match.
    assert_eq!(
        summary.renderings, summary.renderings_matched,
        "{summary:?}"
    );
    let kept = PathBuf::from(summary.kept.expect("the checked files are kept"));
    assert!(kept.join("Stories.qml").is_file(), "{}", kept.display());

    let warnings = warnings(&outcome);
    assert!(
        warnings.len() == 1
            && warnings[0]
                .starts_with("Stories.qml: the story components-button--label-only as Button")
            && warnings[0].ends_with("the gallery shows the story's own rendering"),
        "{warnings:#?}"
    );
    let gallery = fs::read_to_string(gallery_dir.join("Stories.qml")).expect("read Stories.qml");
    assert!(!gallery.contains("label: \"Only\""), "{gallery}");
    assert!(gallery.contains("ButtonLabelOnly {}"), "{gallery}");
    let _ = fs::remove_dir_all(&kept);
}
