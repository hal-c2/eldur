//! The merged component of each fixture reproduces each of its renderings:
//! given a rendering's args, it lays out in `qml6` as the rendering's own
//! QML does (`eldur_storybook::parity`). Without Qt the tests skip, saying
//! so; with `ELDUR_REQUIRE_QT=1` they fail instead.

mod support;

use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use eldur_qml::{Import, Object};
use eldur_storybook::parity::{self, Case};
use support::Fixture;
use support::qt::{qml, skip};

fn out_dir(name: &str) -> PathBuf {
    let base = env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")));
    let dir = base.join("storybook_parity_e2e").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("output directory");
    dir
}

fn label(args: &std::collections::BTreeMap<String, serde_json::Value>) -> String {
    args.iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn qml6() -> Option<PathBuf> {
    let found = qml();
    if found.is_none() {
        skip(
            "Qt 6's qml6 not found (install qt6-declarative on Arch, \
             qt6-declarative-dev-tools on Debian/Ubuntu, qt on Homebrew)",
        );
    }
    found
}

/// Writes the fixture's merged component, support files and each
/// rendering, as `EldurParitySample<k>.qml` (the base is 0), and gives the
/// case of each rendering.
fn write(name: &str, dir: &Path) -> (Fixture, Vec<Case>) {
    let fixture = Fixture::load(name);
    let merged = fixture.merge();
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
    let mut cases = Vec::new();
    for (k, rendering) in std::iter::once(&fixture.base)
        .chain(&fixture.samples)
        .enumerate()
    {
        let reference = format!("EldurParitySample{k}");
        std::fs::write(
            dir.join(format!("{reference}.qml")),
            rendering.document.to_qml(),
        )
        .expect("write a rendering");
        let instance = parity::instance(
            component,
            &merged.properties,
            &fixture.base.args,
            &rendering.args,
        )
        .unwrap_or_else(|why| {
            panic!(
                "{name}: {} cannot be given: {why:?}",
                label(&rendering.args)
            )
        });
        cases.push(Case {
            label: label(&rendering.args),
            merged: instance,
            reference: Object::new(reference),
        });
    }
    (fixture, cases)
}

/// Every rendering the fixture has, the base first, must match.
fn reproduces(name: &str) {
    let Some(qml) = qml6() else { return };
    let dir = out_dir(name);
    let (_, cases) = write(name, &dir);
    let report = parity::run(&qml, &dir, &cases, &[Import::module("QtQuick")], 600.0)
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    let failed: Vec<String> = report
        .outcomes
        .iter()
        .filter(|o| !o.matches())
        .map(|o| format!("  {}: {}", o.label, o.summary()))
        .collect();
    assert!(
        failed.is_empty(),
        "{name}: {} of {} renderings are not reproduced (under {}):\n{}\nqml6 said:\n{}",
        failed.len(),
        cases.len(),
        dir.display(),
        failed.join("\n"),
        report.log.join("\n")
    );
}

#[test]
fn alert_reproduces_its_renderings() {
    reproduces("alert");
}

#[test]
fn badge_reproduces_its_renderings() {
    reproduces("badge");
}

#[test]
fn button_reproduces_its_renderings() {
    reproduces("button");
}

#[test]
fn chip_reproduces_its_renderings() {
    reproduces("chip");
}

#[test]
fn field_reproduces_its_renderings() {
    reproduces("field");
}

#[test]
fn a_wrong_instance_is_reported() {
    // Each rendering's instance against another rendering: the primary
    // button's fill, the small one's size, the label's text all differ from
    // the base's.
    let Some(qml) = qml6() else { return };
    let dir = out_dir("button-crossed");
    let (_, cases) = write("button", &dir);
    let crossed: Vec<Case> = cases[1..]
        .iter()
        .map(|c| Case {
            label: c.label.clone(),
            merged: c.merged.clone(),
            reference: cases[0].reference.clone(),
        })
        .collect();
    let report = parity::run(&qml, &dir, &crossed, &[Import::module("QtQuick")], 600.0)
        .unwrap_or_else(|e| panic!("{e}"));
    let matched: Vec<&str> = report
        .outcomes
        .iter()
        .filter(|o| o.matches())
        .map(|o| o.label.as_str())
        .collect();
    assert!(
        matched.is_empty(),
        "these match the base though their args differ: {matched:?}\n{:#?}",
        report.outcomes
    );
    assert!(
        report
            .outcomes
            .iter()
            .all(|o| o.error.is_none() && !o.mismatches.is_empty()),
        "{:#?}",
        report.outcomes
    );
}

#[test]
fn what_is_compared_is_not_hovered() {
    // The offscreen cursor rests at the window's (0, 0); a side made there
    // would take its hover colour and the other not.
    let Some(qml) = qml6() else { return };
    let dir = out_dir("hover");
    let hovering = || {
        Object::new("Rectangle")
            .prop("width", 40.0)
            .prop("height", 20.0)
            .prop(
                "color",
                eldur_qml::Value::expr("area.containsMouse ? \"#ff0000\" : \"#0000ff\""),
            )
            .child(
                Object::new("MouseArea")
                    .with_id("area")
                    .prop("anchors.fill", eldur_qml::Value::expr("parent"))
                    .prop("hoverEnabled", true),
            )
    };
    let cases = vec![Case {
        label: "hover".to_owned(),
        merged: hovering(),
        reference: hovering(),
    }];
    let report = parity::run(&qml, &dir, &cases, &[Import::module("QtQuick")], 600.0)
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(report.outcomes[0].matches(), "{:#?}", report.outcomes);
}
