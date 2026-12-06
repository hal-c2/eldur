//! `eldur storybook` on the fixture capture
//! (`tests/storybook/captures/fixture-preview`): the components, stories and
//! gallery it writes, the guard that keeps a changed file, how it names
//! components, and what it reports.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use eldur_cli::{
    FileFate, LjosArg, MessageFormat, StorybookArgs, StorybookOutcome, StorybookTools, VerifyArg,
    run_storybook_with_io,
};
use eldur_convert::Severity;
use serde_json::Value;

static SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let pid = std::process::id();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("eldur_cli_storybook_{label}_{pid}_{seq}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/storybook/captures/fixture-preview")
}

/// No Node and no `ljos`: a capture directory needs neither.
fn no_tools() -> StorybookTools {
    StorybookTools {
        node: PathBuf::from("/nonexistent/node"),
        ljos: None,
    }
}

fn args(input: &Path, out: &Path) -> StorybookArgs {
    let mut args = StorybookArgs::new(input.to_string_lossy(), out);
    args.ljos = LjosArg::Never;
    // What these check does not hang on whether Qt is installed;
    // `storybook_e2e` checks --verify.
    args.verify = VerifyArg::Never;
    args
}

struct Run {
    outcome: StorybookOutcome,
    stdout: String,
    stderr: String,
}

fn run(args: &StorybookArgs, tools: &StorybookTools) -> Run {
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let outcome =
        run_storybook_with_io(args, tools, &mut stdout, &mut stderr).unwrap_or_else(|err| {
            panic!(
                "eldur storybook failed: {err:#}\n{}",
                String::from_utf8_lossy(&stderr)
            )
        });
    Run {
        outcome,
        stdout: String::from_utf8(stdout).expect("utf-8 stdout"),
        stderr: String::from_utf8(stderr).expect("utf-8 stderr"),
    }
}

fn fails(args: &StorybookArgs, tools: &StorybookTools) -> String {
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    match run_storybook_with_io(args, tools, &mut stdout, &mut stderr) {
        Ok(_) => panic!("eldur storybook succeeded"),
        Err(err) => format!("{err:#}"),
    }
}

fn fate<'a>(outcome: &'a StorybookOutcome, file: &str) -> &'a FileFate {
    outcome
        .files
        .iter()
        .find(|(f, _)| f == file)
        .map(|(_, fate)| fate)
        .unwrap_or_else(|| panic!("{file} is not in the outcome: {:?}", outcome.files))
}

fn tree(dir: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        for entry in fs::read_dir(dir).expect("list") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let rel = path.strip_prefix(root).expect("under root");
                out.push(
                    rel.components()
                        .map(|c| c.as_os_str().to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/"),
                );
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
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

/// A copy of the fixture whose `capture.json` `edit` has changed.
fn edited_fixture(dir: &Path, edit: impl FnOnce(&mut Value)) -> PathBuf {
    let copy = dir.join("capture");
    copy_dir(&fixture(), &copy);
    let path = copy.join("capture.json");
    let mut capture: Value =
        serde_json::from_slice(&fs::read(&path).expect("read capture.json")).expect("json");
    edit(&mut capture);
    fs::write(&path, serde_json::to_vec(&capture).expect("json")).expect("write capture.json");
    copy
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

#[test]
fn the_fixture_becomes_components_stories_and_a_gallery() {
    let tmp = TempDir::new("fixture");
    let out = tmp.path.join("out");
    let run = run(&args(&fixture(), &out), &no_tools());

    insta::assert_snapshot!("tree", tree(&out).join("\n"));
    insta::assert_snapshot!("button", read(&out.join("Button.qml")));
    insta::assert_snapshot!("stories", read(&out.join("Stories.qml")));

    assert_eq!(run.outcome.main.as_deref(), Some("Stories.qml"));
    assert_eq!(run.outcome.captures, 0);
    assert_eq!(run.outcome.ljos, None);
    assert!(
        run.outcome
            .files
            .iter()
            .all(|(_, fate)| *fate == FileFate::Written),
        "{:?}",
        run.outcome.files
    );

    // The record names every file it wrote, and itself is not one of them.
    let record: Value =
        serde_json::from_str(&read(&out.join("eldur-storybook.json"))).expect("json");
    let recorded: Vec<&str> = record["files"]
        .as_object()
        .expect("files")
        .keys()
        .map(String::as_str)
        .collect();
    let written: Vec<&str> = run.outcome.files.iter().map(|(f, _)| f.as_str()).collect();
    assert_eq!(recorded, written);
    assert_eq!(record["capture"].as_str().map(str::len), Some(12));

    assert!(
        run.stdout
            .contains("Button: Button.qml from 8 renderings, 5 properties, 1 signals; 4 stories"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("converted ")
            && run
                .stdout
                .contains(": 3 components, 17 files written, 0 unchanged, 0 kept"),
        "{}",
        run.stdout
    );
}

#[test]
fn a_component_without_an_args_story_has_only_its_stories() {
    let tmp = TempDir::new("null_args");
    let out = tmp.path.join("out");
    let run = run(&args(&fixture(), &out), &no_tools());

    assert!(!out.join("ButtonSet.qml").exists());
    assert!(out.join("stories/ButtonSetDefault.qml").is_file());
    assert!(read(&out.join("Stories.qml")).contains("ButtonSetDefault {"));
    let note = run
        .outcome
        .diagnostics
        .iter()
        .find(|d| d.message.starts_with("ButtonSet: has no args story"))
        .expect("a diagnostic about ButtonSet");
    assert_eq!(note.severity, Severity::Info);
    assert!(
        run.stdout
            .contains("ButtonSet: no args story, no merged component; 1 stories"),
        "{}",
        run.stdout
    );
}

#[test]
fn a_second_run_changes_nothing() {
    let tmp = TempDir::new("rerun");
    let out = tmp.path.join("out");
    run(&args(&fixture(), &out), &no_tools());
    let again = run(&args(&fixture(), &out), &no_tools());
    assert!(
        again
            .outcome
            .files
            .iter()
            .all(|(_, fate)| *fate == FileFate::Unchanged),
        "{:?}",
        again.outcome.files
    );
    assert!(
        again
            .stdout
            .contains("0 files written, 17 unchanged, 0 kept"),
        "{}",
        again.stdout
    );
}

#[test]
fn a_changed_file_is_kept_with_the_new_version_beside_it_until_force() {
    let tmp = TempDir::new("guard");
    let out = tmp.path.join("out");
    run(&args(&fixture(), &out), &no_tools());
    let generated = read(&out.join("Button.qml"));
    let edited = generated.replace("Generated by Eldur", "Edited by hand, generated by Eldur");
    fs::write(out.join("Button.qml"), &edited).expect("edit Button.qml");

    let again = run(&args(&fixture(), &out), &no_tools());
    assert_eq!(
        fate(&again.outcome, "Button.qml"),
        &FileFate::Kept {
            beside: "Button.eldur.qml".to_owned()
        }
    );
    assert_eq!(read(&out.join("Button.qml")), edited);
    assert_eq!(read(&out.join("Button.eldur.qml")), generated);
    assert!(
        again.stderr.contains(
            "warning[storybook]: Button.qml: changed since eldur storybook wrote it, or not \
             written by it: left as it is, with the new version in Button.eldur.qml"
        ),
        "{}",
        again.stderr
    );
    assert_eq!(fate(&again.outcome, "Card.qml"), &FileFate::Unchanged);

    // Still changed, so still kept, on every run.
    let third = run(&args(&fixture(), &out), &no_tools());
    assert!(matches!(
        fate(&third.outcome, "Button.qml"),
        FileFate::Kept { .. }
    ));
    assert_eq!(read(&out.join("Button.qml")), edited);

    let mut force = args(&fixture(), &out);
    force.force = true;
    let forced = run(&force, &no_tools());
    assert_eq!(fate(&forced.outcome, "Button.qml"), &FileFate::Written);
    assert_eq!(read(&out.join("Button.qml")), generated);

    // Its record is the generated file's again, so a plain run leaves it.
    let after = run(&args(&fixture(), &out), &no_tools());
    assert_eq!(fate(&after.outcome, "Button.qml"), &FileFate::Unchanged);
}

#[test]
fn an_edited_copy_beside_a_kept_file_is_kept_too() {
    let tmp = TempDir::new("guard-beside");
    let out = tmp.path.join("out");
    run(&args(&fixture(), &out), &no_tools());
    let generated = read(&out.join("Button.qml"));
    fs::write(out.join("Button.qml"), "// mine\n").expect("edit Button.qml");
    run(&args(&fixture(), &out), &no_tools());
    fs::write(out.join("Button.eldur.qml"), "// also mine\n").expect("edit the copy");

    let again = run(&args(&fixture(), &out), &no_tools());
    assert_eq!(
        fate(&again.outcome, "Button.qml"),
        &FileFate::Kept {
            beside: "Button.eldur-2.qml".to_owned()
        }
    );
    assert_eq!(read(&out.join("Button.qml")), "// mine\n");
    assert_eq!(read(&out.join("Button.eldur.qml")), "// also mine\n");
    assert_eq!(read(&out.join("Button.eldur-2.qml")), generated);

    // The new copy is eldur's own, so the next run writes it in place
    // rather than adding another.
    let third = run(&args(&fixture(), &out), &no_tools());
    assert_eq!(
        fate(&third.outcome, "Button.qml"),
        &FileFate::Kept {
            beside: "Button.eldur-2.qml".to_owned()
        }
    );
    assert!(!out.join("Button.eldur-3.qml").exists());
    assert_eq!(read(&out.join("Button.eldur.qml")), "// also mine\n");
}

#[test]
fn a_captured_page_outside_the_capture_is_not_read() {
    let tmp = TempDir::new("escape");
    let outside = tmp.path.join("secret.html");
    fs::write(&outside, "<p>not the capture's</p>").expect("write secret.html");
    let capture = edited_fixture(&tmp.path, |capture| {
        let stories = capture["components"][0]["stories"]
            .as_array_mut()
            .expect("stories");
        stories[2]["html"] = Value::from("../secret.html");
        stories[3]["html"] = Value::from(outside.to_string_lossy().into_owned());
    });
    let out = tmp.path.join("out");
    let run = run(&args(&capture, &out), &no_tools());
    // One message for both: a message is reported once per component.
    assert!(
        run.stderr.contains(
            "error[storybook]: ../secret.html: Button: the captured page is not inside the capture"
        ),
        "{}",
        run.stderr
    );
    // Neither the relative nor the absolute path was read.
    for file in tree(&out) {
        assert!(
            !read(&out.join(&file)).contains("not the capture's"),
            "{file} has the page from outside the capture"
        );
    }
}

#[test]
fn a_file_it_did_not_write_is_kept() {
    let tmp = TempDir::new("unrecorded");
    let out = tmp.path.join("out");
    fs::create_dir_all(&out).expect("create");
    fs::write(out.join("Card.qml"), "import QtQuick\nItem {}\n").expect("write Card.qml");

    let run = run(&args(&fixture(), &out), &no_tools());
    assert_eq!(
        fate(&run.outcome, "Card.qml"),
        &FileFate::Kept {
            beside: "Card.eldur.qml".to_owned()
        }
    );
    assert_eq!(read(&out.join("Card.qml")), "import QtQuick\nItem {}\n");
    assert!(read(&out.join("Card.eldur.qml")).contains("Generated by Eldur"));
    assert!(run.stdout.contains(", 1 kept"), "{}", run.stdout);
}

#[test]
fn two_components_of_one_name_and_a_qt_name_are_renamed() {
    let tmp = TempDir::new("names");
    let capture = edited_fixture(&tmp.path, |capture| {
        for component in capture["components"].as_array_mut().expect("components") {
            match component["name"].as_str() {
                Some("Card") => component["name"] = "Button".into(),
                Some("ButtonSet") => component["name"] = "Image".into(),
                _ => {}
            }
        }
    });
    let out = tmp.path.join("out");
    let run = run(&args(&capture, &out), &no_tools());

    assert!(out.join("Button.qml").is_file());
    assert!(read(&out.join("Button2.qml")).contains("merging 3 renderings"));
    assert!(out.join("stories/Image2Default.qml").is_file());
    let messages: Vec<&str> = run
        .outcome
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Warning)
        .map(|d| d.message.as_str())
        .collect();
    assert!(
        messages
            .iter()
            .any(|m| m.contains("the component Button is written as Button2.qml")),
        "{messages:#?}"
    );
    let gallery = read(&out.join("Stories.qml"));
    assert!(gallery.contains("Button2 {"), "{gallery}");
    assert!(gallery.contains("Image2Default {"), "{gallery}");
    assert!(!gallery.contains("    Image {"), "{gallery}");
}

#[test]
fn an_args_story_the_component_cannot_express_shows_its_own_rendering() {
    let tmp = TempDir::new("unexpressed");
    let capture = edited_fixture(&tmp.path, |capture| {
        for component in capture["components"].as_array_mut().expect("components") {
            for story in component["stories"].as_array_mut().expect("stories") {
                match story["id"].as_str() {
                    // Not in argTypes, so not a property of Button.
                    Some("components-button--label-only") => {
                        story["args"]["hasIconOnly"] = true.into();
                    }
                    // `raised` is a bool property of Card.
                    Some("widgets-card--default") => story["args"]["raised"] = "yes".into(),
                    _ => {}
                }
            }
        }
    });
    let out = tmp.path.join("out");
    let run = run(&args(&capture, &out), &no_tools());

    let gallery = read(&out.join("Stories.qml"));
    assert!(gallery.contains("ButtonLabelOnly {"), "{gallery}");
    assert!(gallery.contains("CardDefault {"), "{gallery}");
    assert!(!gallery.contains("label: \"Only\""), "{gallery}");
    // The stories the component can express are still instances of it.
    assert!(gallery.contains("label: \"Hello\""), "{gallery}");
    let messages: Vec<&str> = run
        .outcome
        .diagnostics
        .iter()
        .map(|d| d.message.as_str())
        .collect();
    for wanted in [
        "the story components-button--label-only sets hasIconOnly, which is not a property of \
         Button; the gallery shows the story's own rendering",
        "the story widgets-card--default sets raised to \"yes\", which is not a bool for \
         Card.raised; the gallery shows the story's own rendering",
    ] {
        assert!(
            messages.iter().any(|m| m.ends_with(wanted)),
            "{wanted}\n{messages:#?}"
        );
    }
}

/// Carbon's Skeleton story has args but a render that ignores them and
/// draws another component: with its args, the merged component would show
/// the args story's rendering, which its own is not.
#[test]
fn an_args_story_whose_render_ignores_its_args_shows_its_own_rendering() {
    let tmp = TempDir::new("ignores-args");
    let capture = edited_fixture(&tmp.path, |capture| {
        let button = &mut capture["components"][0];
        let mut skeleton = button["stories"][1].clone();
        skeleton["id"] = "components-button--skeleton".into();
        skeleton["name"] = "Skeleton".into();
        skeleton["args"] = serde_json::json!({});
        // Another component's markup: the primary button's.
        skeleton["html"] = button["stories"][3]["html"].clone();
        skeleton["root"] = button["stories"][3]["root"].clone();
        button["stories"]
            .as_array_mut()
            .expect("stories")
            .push(skeleton);
    });
    let out = tmp.path.join("out");
    let run = run(&args(&capture, &out), &no_tools());

    let gallery = read(&out.join("Stories.qml"));
    assert!(gallery.contains("ButtonSkeleton {}"), "{gallery}");
    assert!(!gallery.contains("Button {}"), "{gallery}");
    // The args story and a story the samples do not cover stay instances.
    assert!(gallery.contains("label: \"Hello\""), "{gallery}");
    assert!(gallery.contains("label: \"Only\""), "{gallery}");
    let wanted = "the story components-button--skeleton renders otherwise than Button does \
                  with its args; the gallery shows the story's own rendering";
    assert!(
        run.outcome
            .diagnostics
            .iter()
            .any(|d| d.message.ends_with(wanted)),
        "{wanted}\n{:#?}",
        run.outcome.diagnostics
    );
}

/// A pair sample, as `--pairs` captures one: primary with a large size
/// renders teal, which neither arg gives alone.
#[test]
fn a_pair_sample_binds_the_combination_it_rendered() {
    let tmp = TempDir::new("pair");
    let capture = edited_fixture(&tmp.path, |capture| {
        let button = &mut capture["components"][0];
        let samples = button["samples"].as_array_mut().expect("samples");
        let mut pair = samples[1].clone();
        pair["html"] = "samples/components-button--playground/8.html".into();
        pair["args"]["primary"] = true.into();
        pair["args"]["size"] = "large".into();
        let fields = pair.as_object_mut().expect("sample");
        fields.remove("varied");
        fields.remove("value");
        fields.insert("pair".into(), serde_json::json!(["primary", "size"]));
        fields.insert("values".into(), serde_json::json!([true, "large"]));
        samples.push(pair);
    });
    let dir = capture.join("samples/components-button--playground");
    let html = read(&dir.join("2.html")).replace(
        "class=\"btn btn-medium primary\"",
        "class=\"btn btn-large primary\" style=\"background-color: teal\"",
    );
    assert!(html.contains("teal"), "{html}");
    fs::write(dir.join("8.html"), html).expect("write the pair sample");
    let out = tmp.path.join("out");
    let run = run(&args(&capture, &out), &no_tools());

    let button = read(&out.join("Button.qml"));
    assert!(
        button.contains(
            "color: (root.primary && root.buttonSize === \"large\") ? \"#008080\" : \
             (root.primary ? \"#663399\" : \"#ffffff\")"
        ),
        "{button}"
    );
    // The one-arg bindings stand where the pair agrees with them.
    assert!(
        button
            .contains("font.pixelSize: ({ \"small\": 12, \"large\": 18 })[root.buttonSize] ?? 14"),
        "{button}"
    );
    let messages: Vec<&str> = run
        .outcome
        .diagnostics
        .iter()
        .map(|d| d.message.as_str())
        .collect();
    assert!(
        !messages
            .iter()
            .any(|m| m.contains("combination") || m.contains("combines")),
        "{messages:#?}"
    );
}

#[test]
fn components_picks_by_name_title_or_last_segment() {
    for pick in ["Card", "Widgets/Card", "card"] {
        let tmp = TempDir::new("pick");
        let out = tmp.path.join("out");
        let mut args = args(&fixture(), &out);
        args.components = vec![pick.to_owned()];
        let run = run(&args, &no_tools());
        let files = tree(&out);
        assert!(files.contains(&"Card.qml".to_owned()), "{pick}: {files:?}");
        assert!(
            !files.iter().any(|f| f.contains("Button")),
            "{pick}: {files:?}"
        );
        assert!(
            run.stdout.contains(": 1 components,"),
            "{pick}: {}",
            run.stdout
        );
    }

    let tmp = TempDir::new("pick_none");
    let mut args = args(&fixture(), &tmp.path.join("out"));
    args.components = vec!["Accordion".to_owned()];
    let err = fails(&args, &no_tools());
    assert!(err.contains("Accordion"), "{err}");
    assert!(err.contains("Button, ButtonSet, Card"), "{err}");
}

#[test]
fn json_messages_are_one_object_a_line() {
    let tmp = TempDir::new("json");
    let out = tmp.path.join("out");
    let mut args = args(&fixture(), &out);
    args.message_format = MessageFormat::Json;
    let run = run(&args, &no_tools());
    assert_eq!(run.stderr, "");

    let messages: Vec<Value> = run
        .stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}")))
        .collect();
    let of = |kind: &str| {
        messages
            .iter()
            .filter(|m| m["type"] == kind)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        of("diagnostic").len(),
        run.outcome.diagnostics.len(),
        "{}",
        run.stdout
    );
    let components = of("component");
    let names: Vec<&str> = components
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert_eq!(names, ["Button", "ButtonSet", "Card"]);
    assert_eq!(components[0]["qml"], "Button.qml");
    assert_eq!(components[0]["properties"], 5);
    assert_eq!(components[1]["qml"], Value::Null);

    let done = messages.last().expect("a message");
    assert_eq!(done["type"], "done");
    assert_eq!(done["status"], "converted");
    assert_eq!(done["main"], "Stories.qml");
    assert_eq!(done["written"], 17);
    assert_eq!(done["unchanged"], 0);
    assert_eq!(done["kept"], Value::Array(Vec::new()));
    assert!(
        done["files"]
            .as_array()
            .expect("files")
            .contains(&Value::from("stories/ButtonPlayground.qml"))
    );
}

#[test]
fn a_json_failure_is_an_error_object() {
    let tmp = TempDir::new("json_error");
    let mut args = args(&tmp.path.join("nothing-here"), &tmp.path.join("out"));
    args.message_format = MessageFormat::Json;
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    assert!(run_storybook_with_io(&args, &no_tools(), &mut stdout, &mut stderr).is_err());
    let line: Value = serde_json::from_slice(&stdout).expect("one JSON line");
    assert_eq!(line["type"], "error");
    assert!(
        line["message"]
            .as_str()
            .expect("message")
            .contains("nothing-here")
    );
}

#[test]
fn a_directory_that_is_no_storybook_is_an_error() {
    let tmp = TempDir::new("not_storybook");
    let empty = tmp.path.join("empty");
    fs::create_dir_all(&empty).expect("create");
    let err = fails(&args(&empty, &tmp.path.join("out")), &no_tools());
    assert!(err.contains("capture.json"), "{err}");
}

#[test]
fn a_url_without_node_says_what_to_install() {
    let tmp = TempDir::new("no_node");
    let args = StorybookArgs {
        ljos: LjosArg::Never,
        ..StorybookArgs::new("https://storybook.example/", tmp.path.join("out"))
    };
    let err = fails(&args, &no_tools());
    assert!(err.contains("Node.js"), "{err}");
    assert!(err.contains("npx playwright install chromium"), "{err}");
}

#[test]
fn ljos_always_without_ljos_fails() {
    let tmp = TempDir::new("no_ljos");
    let mut args = args(&fixture(), &tmp.path.join("out"));
    args.ljos = LjosArg::Always;
    let err = fails(&args, &no_tools());
    assert!(err.contains("ljos"), "{err}");
}

/// `ljos` from `LJOS` or `PATH`, else a checkout of ljos-ui beside this one
/// (`~/dev/ljos-ui`), built.
fn ljos() -> Option<PathBuf> {
    StorybookTools::from_env().ljos.or_else(|| {
        let home = std::env::var_os("HOME")?;
        let built = Path::new(&home).join("dev/ljos-ui/target/debug/ljos");
        built.is_file().then_some(built)
    })
}

#[test]
fn with_ljos_the_output_is_migrated_and_checks() {
    let Some(ljos) = ljos() else {
        eprintln!("skipped: no ljos (set LJOS to one)");
        return;
    };
    let tmp = TempDir::new("ljos");
    let out = tmp.path.join("out");
    let mut args = args(&fixture(), &out);
    args.ljos = LjosArg::Always;
    let tools = StorybookTools {
        ljos: Some(ljos.clone()),
        ..no_tools()
    };
    let run = run(&args, &tools);

    assert_eq!(run.outcome.main.as_deref(), Some("Stories.ljos"));
    assert!(
        run.outcome
            .ljos
            .as_deref()
            .is_some_and(|s| s.contains(" lowered, "))
    );
    let record = read(&out.join("eldur-storybook.json"));
    assert!(record.contains("\"Stories.ljos\""), "{record}");
    assert!(!out.join("Stories.qml").exists());

    // A rerun migrates to the same files, so it writes nothing.
    let again = self::run(&args, &tools);
    assert!(
        again
            .outcome
            .files
            .iter()
            .all(|(_, fate)| *fate == FileFate::Unchanged),
        "{:?}",
        again.outcome.files
    );

    let check = std::process::Command::new(&ljos)
        .arg("check")
        .arg(&out)
        .output()
        .expect("run ljos check");
    let said = String::from_utf8_lossy(&check.stdout).into_owned()
        + &String::from_utf8_lossy(&check.stderr);
    assert!(check.status.success(), "ljos check failed:\n{said}");
    assert!(said.contains(" 0 errors"), "{said}");
}
