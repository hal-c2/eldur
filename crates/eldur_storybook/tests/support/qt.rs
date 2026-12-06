//! Qt 6's tools, for the tests that run them. Without Qt a test skips,
//! saying so; with `ELDUR_REQUIRE_QT=1` it fails instead.

use std::env;
use std::path::PathBuf;
use std::process::Command;

const REQUIRE_QT: &str = "ELDUR_REQUIRE_QT";

/// Prints why the test returns early, or fails it under [`REQUIRE_QT`].
pub fn skip(why: &str) {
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
pub fn qmllint() -> Option<PathBuf> {
    if let Some(set) = env::var_os("QMLLINT").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(set));
    }
    on_path("qmllint6").or_else(|| qt_bins().map(|b| b.join("qmllint")))
}

/// `qml6`, as `mise run qml:check` runs, or `qml` in Qt 6's binaries.
pub fn qml() -> Option<PathBuf> {
    on_path("qml6").or_else(|| qt_bins().map(|b| b.join("qml")).filter(|p| p.is_file()))
}
