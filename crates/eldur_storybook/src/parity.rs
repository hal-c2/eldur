//! Whether the merged component reproduces its renderings: the merged
//! component given a rendering's args, and the rendering's own converted
//! file, laid out side by side in `qml6`, must paint the same things in the
//! same places.
//!
//! Each side is an instance in a `Column` as wide as the gallery's, as the
//! gallery shows it. What is compared is what paints, by its layout
//! geometry relative to the instance (transforms aside, so a spinner's
//! rotation at the moment of the dump does not count): visible text with
//! its text and colour, rectangles that fill or stroke with their colours
//! and radius, images by file name, and shader effects, shapes and canvases
//! by their type; plus the instance's implicit size. An item is visible
//! when it and every item up to the instance are, at an opacity above 0.
//! Positions and sizes may differ by [`TOLERANCE`]. The merged side's extra
//! structure (a `Loader`, a hidden shape, a `Binding`) paints nothing, so it
//! does not count.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use eldur_qml::{Document, Import, Object, Value};
use serde_json::Value as Json;

use crate::ArgProperty;

/// How far, in pixels, a position or size may be off.
pub const TOLERANCE: f64 = 1.0;

/// How long `qml6` may take over all the cases of one run.
const RUN_LIMIT: Duration = Duration::from_secs(300);

/// One comparison: `merged` (`Button { label: "Save" }`) against
/// `reference` (`ButtonPlayground {}`), both resolved from the directory the
/// harness is run in, with `imports`.
#[derive(Debug, Clone, PartialEq)]
pub struct Case {
    /// What the case is, for the report: a story's id, or an arg set.
    pub label: String,
    pub merged: Object,
    pub reference: Object,
}

/// Something one side painted.
#[derive(Debug, Clone, PartialEq)]
pub struct Painted {
    /// `Text`, `Rectangle`, `Image`, or the class of what else paints.
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// What must be equal besides the geometry: the text and colour, the
    /// fill, border and radius, the image's file name.
    pub detail: String,
}

impl Painted {
    fn describe(&self) -> String {
        format!(
            "{} {} at {},{} {}×{}",
            self.kind,
            self.detail,
            num(self.x),
            num(self.y),
            num(self.width),
            num(self.height)
        )
    }
}

/// One side of a case as laid out.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Measure {
    pub implicit_width: f64,
    pub implicit_height: f64,
    pub painted: Vec<Painted>,
}

/// A case's result.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub label: String,
    /// What made either side fail to load, or `qml6` give no result for it.
    pub error: Option<String>,
    /// How the merged side differs from the reference; empty when it
    /// matches.
    pub mismatches: Vec<String>,
}

impl Outcome {
    #[must_use]
    pub fn matches(&self) -> bool {
        self.error.is_none() && self.mismatches.is_empty()
    }

    /// The error or the mismatches, in one line.
    #[must_use]
    pub fn summary(&self) -> String {
        match &self.error {
            Some(e) => e.clone(),
            None => self.mismatches.join("; "),
        }
    }
}

/// A run of `qml6` over some cases.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    /// In the cases' order.
    pub outcomes: Vec<Outcome>,
    /// What else `qml6` printed (warnings of either side).
    pub log: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ParityError {
    #[error("could not write {path}: {source}")]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("could not run {program}: {source}")]
    Run {
        program: PathBuf,
        source: std::io::Error,
    },
    #[error("{program} did not finish within {seconds} s")]
    Timeout { program: PathBuf, seconds: u64 },
}

/// The merged component `component` given `args` (a story's or a
/// sample's), as the gallery instantiates it: each arg as its property, in
/// argTypes order. An arg without a property is fine where it has its base
/// value; otherwise, or when its property's type cannot hold the value, the
/// instance would show something else, and the reasons are given instead
/// (`sets hasIconOnly, which is not a property of Button`).
pub fn instance(
    component: &str,
    properties: &[ArgProperty],
    base_args: &BTreeMap<String, Json>,
    args: &BTreeMap<String, Json>,
) -> Result<Object, Vec<String>> {
    let mut object = Object::new(component);
    let mut why = Vec::new();
    for property in properties {
        let Some(value) = args.get(&property.arg) else {
            continue;
        };
        match property_value(&property.ty, value) {
            Some(v) => {
                object.set(&property.property, v);
            }
            None => why.push(format!(
                "sets {} to {value}, which is not a {} for {component}.{}",
                property.arg, property.ty, property.property
            )),
        }
    }
    for (arg, value) in args {
        let property = properties.iter().any(|p| p.arg == *arg);
        if !property && base_args.get(arg) != Some(value) {
            why.push(format!(
                "sets {arg}, which is not a property of {component}"
            ));
        }
    }
    if why.is_empty() { Ok(object) } else { Err(why) }
}

/// An arg's value as a property of type `ty` takes it.
fn property_value(ty: &str, value: &Json) -> Option<Value> {
    match (ty, value) {
        ("bool", Json::Bool(b)) => Some(Value::Bool(*b)),
        ("string", Json::String(s)) => Some(Value::string(s.as_str())),
        ("real", Json::Number(n)) => n.as_f64().map(Value::Number),
        // `{` would open a block, not an object.
        ("var", Json::Object(_)) => Some(Value::expr(format!("({value})"))),
        ("var", _) => Some(Value::expr(value.to_string())),
        _ => None,
    }
}

/// Qt 6's `qml` runtime, to run [`run`] with: `QML` when set, else `qml6`
/// on `PATH`, else `qml` in Qt 6's binaries (`qtpaths6`/`qmake6`, or where
/// distributions put them). A plain `qml` on `PATH` may be Qt 5's, so it
/// is not taken.
#[must_use]
pub fn qml6() -> Option<PathBuf> {
    if let Some(set) = std::env::var_os("QML").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(set));
    }
    let on_path = |name: &str| {
        std::env::split_paths(&std::env::var_os("PATH")?)
            .map(|d| d.join(name))
            .find(|p| p.is_file())
    };
    on_path("qml6").or_else(|| qt_bins().map(|b| b.join("qml")).filter(|p| p.is_file()))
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
    .find(|d| d.join("qml").is_file())
}

/// The harness: a `Window` that makes each side of each case, in a
/// `Column` `width` wide, waits for them to be laid out, prints one
/// `ELDUR-PARITY` line per side and quits. Each side is made on its own
/// (`Qt.createQmlObject`), so one that fails to load is that case's error,
/// not the run's.
#[must_use]
pub fn harness(cases: &[Case], imports: &[Import], width: f64) -> String {
    let mut sources = String::new();
    for case in cases {
        let side = |object: &Object| {
            let column = Object::new("Column")
                .prop("width", width)
                .child(object.clone());
            let mut doc = Document::new(column);
            for import in imports {
                doc.import(import.clone());
            }
            serde_json::to_string(&doc.to_qml()).unwrap_or_default()
        };
        let _ = writeln!(
            sources,
            "        [{}, {}],",
            side(&case.merged),
            side(&case.reference)
        );
    }
    HARNESS
        .replace("@WIDTH@", &num(width))
        .replace("@SOURCES@", sources.trim_end())
}

const HARNESS: &str = r#"import QtQuick

Window {
    id: win
    width: @WIDTH@
    height: 600
    visible: true

    readonly property var sources: [
@SOURCES@
    ]
    property var made: []

    // Below the window: the offscreen cursor stays at the window's (0, 0),
    // and whatever is made there last would be hovered.
    Item {
        id: stage
        y: win.height
        width: win.width
    }

    function make(text, k, side) {
        try {
            return { item: Qt.createQmlObject(text, stage, Qt.resolvedUrl("EldurParityCase" + k + side + ".qml")) }
        } catch (e) {
            const errors = (e.qmlErrors || []).map(q => q.lineNumber + ":" + q.columnNumber + ": " + q.message)
            return { error: errors.length ? errors.join("; ") : String(e) }
        }
    }

    function kind(item) {
        const cls = String(item).replace(/\(.*$/, "").replace(/_QML(TYPE)?_\d+/g, "")
        if (typeof item.text === "string" && item.contentWidth !== undefined
                && item.font !== undefined && item.contentItem === undefined)
            return "Text"
        if (item.border !== undefined && item.radius !== undefined && item.color !== undefined)
            return "Rectangle"
        if (item.sourceSize !== undefined && item.source !== undefined
                && item.fillMode !== undefined && item.status !== undefined)
            return "Image"
        if (/ShaderEffect|Shape|Canvas|BorderImage/.test(cls))
            return cls
        return ""
    }

    function round(v) { return Math.round(v * 10) / 10 }

    function painted(item, x, y, out) {
        const k = kind(item)
        let detail = null
        if (k === "Text" && item.text !== "")
            detail = JSON.stringify(item.text) + " " + item.color
        else if (k === "Rectangle") {
            const stroke = item.border.width > 0 && item.border.color.a > 0
            if (item.color.a > 0 || stroke || item.gradient)
                detail = item.color + (stroke ? " border " + round(item.border.width) + " " + item.border.color : "")
                    + (item.radius > 0 ? " radius " + round(item.radius) : "")
                    + (item.gradient ? " gradient" : "")
        } else if (k === "Image" && String(item.source) !== "")
            detail = String(item.source).replace(/^.*\//, "")
        else if (/Shape$/.test(k)) {
            // What a Shape paints is its paths' fill and stroke.
            const paths = []
            for (let i = 0; i < item.data.length; ++i) {
                const p = item.data[i]
                if (p.fillColor !== undefined && p.strokeColor !== undefined)
                    paths.push(p.fillColor + " " + p.strokeColor + " " + round(p.strokeWidth))
            }
            detail = paths.join(", ")
        } else if (k !== "" && k !== "Text" && k !== "Image")
            detail = ""
        if (detail !== null && item.width > 0 && item.height > 0)
            out.push([k, round(x), round(y), round(item.width), round(item.height), detail])
    }

    function walk(item, x, y, out) {
        for (let i = 0; i < item.children.length; ++i) {
            const c = item.children[i]
            if (!c.visible || c.opacity <= 0)
                continue
            painted(c, x + c.x, y + c.y, out)
            walk(c, x + c.x, y + c.y, out)
        }
    }

    function measure(made) {
        if (made.error !== undefined)
            return { error: made.error }
        const item = made.item.children[0]
        if (!item)
            return { error: "the instance was not made" }
        const out = []
        if (item.visible && item.opacity > 0) {
            painted(item, 0, 0, out)
            walk(item, 0, 0, out)
        }
        return { iw: round(item.implicitWidth), ih: round(item.implicitHeight), painted: out }
    }

    function report() {
        for (let k = 0; k < made.length; ++k) {
            console.log("ELDUR-PARITY " + JSON.stringify({ case: k, merged: measure(made[k][0]), reference: measure(made[k][1]) }))
        }
        console.log("ELDUR-PARITY-DONE")
        Qt.exit(0)
    }

    Component.onCompleted: {
        const all = []
        for (let k = 0; k < sources.length; ++k)
            all.push([make(sources[k][0], k, "Merged"), make(sources[k][1], k, "Reference")])
        made = all
        settle.start()
    }

    // Layouts and text are laid out by the frame after the items are made.
    Timer {
        id: settle
        interval: 300
        onTriggered: win.report()
    }
}
"#;

/// Runs the harness of `cases` with `qml` (Qt 6's `qml6`) in `dir`, where
/// the merged component and the references are, off-screen.
pub fn run(
    qml: &Path,
    dir: &Path,
    cases: &[Case],
    imports: &[Import],
    width: f64,
) -> Result<Report, ParityError> {
    let file = dir.join("EldurParity.qml");
    std::fs::write(&file, harness(cases, imports, width)).map_err(|source| ParityError::Write {
        path: file.clone(),
        source,
    })?;
    let run_error = |source| ParityError::Run {
        program: qml.to_owned(),
        source,
    };
    // As `mise run qml:check`: no desktop theme, no at-spi bridge, and the
    // log on stderr where it is read.
    let mut child = Command::new(qml)
        .arg("EldurParity.qml")
        .current_dir(dir)
        .env_remove("QT_QPA_PLATFORMTHEME")
        .env("QT_QPA_PLATFORM", "offscreen")
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .env("NO_AT_BRIDGE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(run_error)?;
    let drain = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_string(&mut text);
            }
            text
        })
    };
    let out = drain(child.stdout.take().map(|p| Box::new(p) as _));
    let err = drain(child.stderr.take().map(|p| Box::new(p) as _));
    let start = Instant::now();
    loop {
        if child.try_wait().map_err(run_error)?.is_some() {
            break;
        }
        if start.elapsed() > RUN_LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ParityError::Timeout {
                program: qml.to_owned(),
                seconds: RUN_LIMIT.as_secs(),
            });
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let text = format!(
        "{}{}",
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default()
    );
    Ok(read(&text, cases))
}

/// One side's measure, or why it has none.
type Side = Result<Measure, String>;

/// The outcomes in `qml6`'s output of the harness of `cases`.
#[must_use]
pub fn read(output: &str, cases: &[Case]) -> Report {
    // Each case's merged and reference sides, by case.
    let mut results: BTreeMap<usize, (Side, Side)> = BTreeMap::new();
    let mut log = Vec::new();
    let mut done = false;
    for line in output.lines() {
        let body = line.strip_prefix("qml: ").unwrap_or(line);
        if body == "ELDUR-PARITY-DONE" {
            done = true;
        } else if let Some(json) = body.strip_prefix("ELDUR-PARITY ") {
            if let Ok(v) = serde_json::from_str::<Json>(json)
                && let Some(k) = v["case"].as_u64()
            {
                results.insert(
                    usize::try_from(k).unwrap_or(usize::MAX),
                    (side(&v["merged"]), side(&v["reference"])),
                );
            }
        } else if !line.trim().is_empty() {
            log.push(line.to_owned());
        }
    }
    let outcomes = cases
        .iter()
        .enumerate()
        .map(|(k, case)| {
            let (error, mismatches) = match results.get(&k) {
                None => (
                    Some(if done {
                        "qml6 gave no result for it".to_owned()
                    } else {
                        "qml6 stopped before it gave the results".to_owned()
                    }),
                    Vec::new(),
                ),
                Some((Err(e), _)) => (Some(format!("the merged component: {e}")), Vec::new()),
                Some((_, Err(e))) => (Some(format!("the reference: {e}")), Vec::new()),
                Some((Ok(m), Ok(r))) => (None, compare(m, r)),
            };
            Outcome {
                label: case.label.clone(),
                error,
                mismatches,
            }
        })
        .collect();
    Report { outcomes, log }
}

fn side(v: &Json) -> Result<Measure, String> {
    if let Some(e) = v["error"].as_str() {
        return Err(e.to_owned());
    }
    let painted = v["painted"]
        .as_array()
        .ok_or("no result")?
        .iter()
        .filter_map(|p| {
            let p = p.as_array()?;
            Some(Painted {
                kind: p.first()?.as_str()?.to_owned(),
                x: p.get(1)?.as_f64()?,
                y: p.get(2)?.as_f64()?,
                width: p.get(3)?.as_f64()?,
                height: p.get(4)?.as_f64()?,
                detail: p.get(5)?.as_str()?.to_owned(),
            })
        })
        .collect();
    Ok(Measure {
        implicit_width: v["iw"].as_f64().unwrap_or(0.0),
        implicit_height: v["ih"].as_f64().unwrap_or(0.0),
        painted,
    })
}

/// How `merged` differs from `reference`: its implicit size, then what the
/// reference paints that it does not (`missing …`) and what it paints that
/// the reference does not (`extra …`), each matched as a multiset within
/// [`TOLERANCE`].
#[must_use]
pub fn compare(merged: &Measure, reference: &Measure) -> Vec<String> {
    const SHOWN: usize = 4;
    let near = |a: f64, b: f64| (a - b).abs() <= TOLERANCE;
    let mut out = Vec::new();
    if !near(merged.implicit_width, reference.implicit_width)
        || !near(merged.implicit_height, reference.implicit_height)
    {
        out.push(format!(
            "implicit size {}×{} where the rendering's is {}×{}",
            num(merged.implicit_width),
            num(merged.implicit_height),
            num(reference.implicit_width),
            num(reference.implicit_height)
        ));
    }
    let mut taken = vec![false; merged.painted.len()];
    let mut missing = Vec::new();
    for r in &reference.painted {
        let found = merged.painted.iter().enumerate().position(|(i, m)| {
            !taken[i]
                && m.kind == r.kind
                && m.detail == r.detail
                && near(m.x, r.x)
                && near(m.y, r.y)
                && near(m.width, r.width)
                && near(m.height, r.height)
        });
        match found {
            Some(i) => taken[i] = true,
            None => missing.push(r),
        }
    }
    let extra: Vec<&Painted> = merged
        .painted
        .iter()
        .zip(&taken)
        .filter(|(_, t)| !**t)
        .map(|(p, _)| p)
        .collect();
    for (word, list) in [("missing", &missing), ("extra", &extra)] {
        for p in list.iter().take(SHOWN) {
            out.push(format!("{word} {}", p.describe()));
        }
        if list.len() > SHOWN {
            out.push(format!("and {} more {word}", list.len() - SHOWN));
        }
    }
    out
}

fn num(v: f64) -> String {
    crate::expr::format_number((v * 10.0).round() / 10.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ArgKind;

    fn painted(kind: &str, x: f64, y: f64, w: f64, h: f64, detail: &str) -> Painted {
        Painted {
            kind: kind.to_owned(),
            x,
            y,
            width: w,
            height: h,
            detail: detail.to_owned(),
        }
    }

    fn measure(iw: f64, ih: f64, painted: Vec<Painted>) -> Measure {
        Measure {
            implicit_width: iw,
            implicit_height: ih,
            painted,
        }
    }

    #[test]
    fn what_paints_the_same_within_a_pixel_matches_in_any_order() {
        let r = measure(
            67.0,
            32.0,
            vec![
                painted("Rectangle", 0.0, 0.0, 67.0, 32.0, "#f6f8fa"),
                painted("Text", 13.0, 8.0, 41.0, 21.0, "\"Button\" #1f2328"),
            ],
        );
        let m = measure(
            67.4,
            32.0,
            vec![
                painted("Text", 13.0, 8.9, 41.0, 21.0, "\"Button\" #1f2328"),
                painted("Rectangle", 0.0, 0.0, 67.0, 32.0, "#f6f8fa"),
            ],
        );
        assert_eq!(compare(&m, &r), Vec::<String>::new());
    }

    #[test]
    fn a_shift_a_size_or_a_colour_is_a_mismatch() {
        let r = measure(
            67.0,
            32.0,
            vec![painted("Text", 13.0, 8.0, 41.0, 21.0, "\"Button\" #1f2328")],
        );
        let m = measure(
            108.0,
            32.0,
            vec![painted("Text", 58.0, 8.0, 41.0, 21.0, "\"Button\" #1f2328")],
        );
        assert_eq!(
            compare(&m, &r),
            vec![
                "implicit size 108×32 where the rendering's is 67×32",
                "missing Text \"Button\" #1f2328 at 13,8 41×21",
                "extra Text \"Button\" #1f2328 at 58,8 41×21",
            ]
        );
        let recoloured = measure(
            67.0,
            32.0,
            vec![painted("Text", 13.0, 8.0, 41.0, 21.0, "\"Button\" #ffffff")],
        );
        assert_eq!(compare(&recoloured, &r).len(), 2);
    }

    #[test]
    fn a_duplicate_is_matched_once() {
        let one = painted("Rectangle", 0.0, 0.0, 4.0, 4.0, "#000000");
        let r = measure(4.0, 4.0, vec![one.clone()]);
        let m = measure(4.0, 4.0, vec![one.clone(), one]);
        assert_eq!(compare(&m, &r), vec!["extra Rectangle #000000 at 0,0 4×4"]);
    }

    #[test]
    fn the_output_is_read_per_case_and_side() {
        let case = |label: &str| Case {
            label: label.to_owned(),
            merged: Object::new("Button"),
            reference: Object::new("ButtonPlayground"),
        };
        let cases = [case("a"), case("b"), case("c")];
        let output = "\
qml: ELDUR-PARITY {\"case\":0,\"merged\":{\"iw\":10,\"ih\":5,\"painted\":[[\"Text\",0,0,10,5,\"\\\"x\\\" #000000\"]]},\"reference\":{\"iw\":10,\"ih\":5,\"painted\":[[\"Text\",0,0,10,5,\"\\\"x\\\" #000000\"]]}}
file:///tmp/Button.qml:3:5: QML Text: a warning
qml: ELDUR-PARITY {\"case\":1,\"merged\":{\"error\":\"1:1: Type Button unavailable\"},\"reference\":{\"iw\":1,\"ih\":1,\"painted\":[]}}
qml: ELDUR-PARITY-DONE
";
        let report = read(output, &cases);
        assert!(report.outcomes[0].matches(), "{:?}", report.outcomes[0]);
        assert_eq!(
            report.outcomes[1].error.as_deref(),
            Some("the merged component: 1:1: Type Button unavailable")
        );
        assert_eq!(
            report.outcomes[2].error.as_deref(),
            Some("qml6 gave no result for it")
        );
        assert_eq!(
            report.log,
            vec!["file:///tmp/Button.qml:3:5: QML Text: a warning"]
        );
    }

    #[test]
    fn an_instance_sets_each_arg_as_its_property() {
        let properties = vec![
            ArgProperty {
                arg: "primary".to_owned(),
                property: "primary".to_owned(),
                ty: "bool".to_owned(),
                kind: ArgKind::Boolean,
            },
            ArgProperty {
                arg: "children".to_owned(),
                property: "text".to_owned(),
                ty: "string".to_owned(),
                kind: ArgKind::String,
            },
        ];
        let base: BTreeMap<String, Json> = [
            ("primary".to_owned(), Json::Bool(false)),
            ("theme".to_owned(), Json::from("light")),
        ]
        .into();
        let mut args = base.clone();
        args.insert("children".to_owned(), Json::from("Save"));
        let object = instance("Button", &properties, &base, &args).expect("expressible");
        assert_eq!(object.get("primary"), Some(&Value::Bool(false)));
        assert_eq!(object.get("text"), Some(&Value::string("Save")));

        args.insert("theme".to_owned(), Json::from("dark"));
        args.insert("primary".to_owned(), Json::from("yes"));
        assert_eq!(
            instance("Button", &properties, &base, &args).expect_err("not expressible"),
            vec![
                "sets primary to \"yes\", which is not a bool for Button.primary",
                "sets theme, which is not a property of Button",
            ]
        );
    }

    #[test]
    fn an_arg_is_given_as_its_property_type_takes_it() {
        assert_eq!(
            property_value("bool", &Json::Bool(true)),
            Some(Value::Bool(true))
        );
        assert_eq!(
            property_value("string", &Json::from("Hi")),
            Some(Value::string("Hi"))
        );
        assert_eq!(
            property_value("real", &Json::from(2.5)),
            Some(Value::Number(2.5))
        );
        assert_eq!(
            property_value("var", &serde_json::json!({"a": 1})),
            Some(Value::expr("({\"a\":1})"))
        );
        assert_eq!(
            property_value("var", &serde_json::json!([1, "x"])),
            Some(Value::expr("[1,\"x\"]"))
        );
        assert_eq!(property_value("real", &Json::from("2")), None);
        assert_eq!(property_value("bool", &Json::Null), None);
    }
}
