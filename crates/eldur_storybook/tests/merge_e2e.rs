//! Each fixture's merged component, instantiated with a few arg
//! combinations by a `Main.qml`, must pass Qt 6's `qmllint` without a word
//! and load in `qml6` off-screen without a warning, as `mise run qml:check`
//! asks of the corpus. Without Qt the tests skip, saying so; with
//! `ELDUR_REQUIRE_QT=1` they fail instead.

mod support;

use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use support::Fixture;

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

fn out_dir(name: &str) -> PathBuf {
    let base = env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")));
    let dir = base.join("storybook_merge_e2e").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("output directory");
    dir
}

/// Writes the merged component as `<Name>.qml` beside the fixture's support
/// files (`eldur_fonts.js`, `EldurLines.qml`, …) and `Main.qml`, which holds
/// one instance per item of `instances` (each the body of an instance).
fn write(name: &str, instances: &[&str]) -> PathBuf {
    let fixture = Fixture::load(name);
    let merged = fixture.merge();
    let dir = out_dir(name);
    let component = &fixture.spec.name;
    std::fs::write(
        dir.join(format!("{component}.qml")),
        merged.document.to_qml(),
    )
    .expect("write the component");
    for entry in std::fs::read_dir(&fixture.dir).expect("fixture directory") {
        let path = entry.expect("fixture entry").path();
        let file = path.file_name().and_then(OsStr::to_str).unwrap_or("");
        if file.ends_with(".js") || (file.starts_with("Eldur") && file.ends_with(".qml")) {
            std::fs::copy(&path, dir.join(file)).expect("copy a support file");
        }
    }
    let mut main = String::from(
        "import QtQuick\nimport QtQuick.Layouts\n\nWindow {\n    width: 640\n    height: 800\n    \
         visible: true\n\n    ColumnLayout {\n        width: 600\n        spacing: 8\n",
    );
    for body in instances {
        main.push_str(&format!("\n        {component} {{\n"));
        for line in body.lines().map(str::trim).filter(|l| !l.is_empty()) {
            main.push_str(&format!("            {line}\n"));
        }
        main.push_str("        }\n");
    }
    // A Loader that loaded its item but has no size shows nothing: the
    // shapes' geometry must reach it (§4.5).
    main.push_str(
        "    }\n\n    Timer {\n        interval: 200\n        running: true\n        \
         onTriggered: {\n            const walk = item => {\n                \
         if (String(item).startsWith(\"QQuickLoader\") && item.item && item.visible\n                    \
         && (item.width <= 0 || item.height <= 0))\n                    \
         console.warn(\"a loaded Loader has no size: \" + item.item + \" \" + item.width + \"x\" + item.height)\n                \
         for (let i = 0; i < item.children.length; ++i)\n                    walk(item.children[i])\n            \
         }\n            walk(contentItem)\n        }\n    }\n}\n",
    );
    std::fs::write(dir.join("Main.qml"), main).expect("write Main.qml");
    dir
}

fn check(dir: &Path) {
    let (Some(lint), Some(qml)) = (qmllint().filter(|p| p.is_file()), qml()) else {
        skip(
            "Qt 6's qmllint and qml6 not found (set QMLLINT, or install qt6-declarative on \
             Arch, qt6-declarative-dev-tools on Debian/Ubuntu, qt on Homebrew)",
        );
        return;
    };
    let mut problems = Vec::new();
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("output directory")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension() == Some(OsStr::new("qml")))
        .collect();
    files.sort();
    for file in &files {
        let out = Command::new(&lint).arg(file).output().expect("run qmllint");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        if !out.status.success() || !text.trim().is_empty() {
            problems.push(format!("qmllint {}:\n{}", file.display(), text.trim()));
        }
    }
    let quit = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/qml-check/Quit.qml");
    // As `mise run qml:check`: a desktop platform theme needs a display, the
    // at-spi bridge warns without a session bus, and a page's own
    // console.log/info is not a problem.
    let out = Command::new("timeout")
        .arg("20")
        .arg(&qml)
        .arg("Main.qml")
        .arg(&quit)
        .current_dir(dir)
        .env_remove("QT_QPA_PLATFORMTHEME")
        .env("QT_QPA_PLATFORM", "offscreen")
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .env("QT_LOGGING_RULES", "qml.debug=false;qml.info=false")
        .env("NO_AT_BRIDGE", "1")
        .output()
        .expect("run qml6");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if !out.status.success() || !text.trim().is_empty() {
        problems.push(format!("qml6 ({}):\n{}", out.status, text.trim()));
    }
    assert!(
        problems.is_empty(),
        "{} under {}:\n\n{}",
        if problems.len() == 1 {
            "a problem"
        } else {
            "problems"
        },
        dir.display(),
        problems.join("\n\n")
    );
}

#[test]
fn button_lints_and_loads() {
    check(&write(
        "button",
        &[
            "",
            "primary: true\nlabel: \"Save\"\nonClicked: console.log(\"clicked\")",
            "buttonSize: \"small\"\nprimary: true",
            "buttonSize: \"large\"\nlabel: \"A rather longer label\"",
        ],
    ));
}

#[test]
fn alert_lints_and_loads() {
    check(&write(
        "alert",
        &[
            "Layout.fillWidth: true",
            "Layout.fillWidth: true\nvariant: \"danger\"\ndismissible: true\nonClosed: visible = false",
            "Layout.fillWidth: true\nvariant: \"success\"\ntitle: \"Saved\"",
        ],
    ));
}

#[test]
fn field_lints_and_loads() {
    check(&write(
        "field",
        &[
            "",
            "label: \"Notes\"\nmultiline: true\nonChanged: console.log(\"changed\")",
            "isInvalid: true",
            "isValid: true\ndisabled: true",
        ],
    ));
}

#[test]
fn chip_lints_and_loads() {
    check(&write("chip", &["", "outlined: true"]));
}

#[test]
fn badge_lints_and_loads() {
    check(&write(
        "badge",
        &[
            "",
            "tone: \"danger\"",
            "muted: true",
            "tone: \"danger\"\nmuted: true",
        ],
    ));
}
