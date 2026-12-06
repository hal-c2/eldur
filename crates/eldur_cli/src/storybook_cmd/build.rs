//! A capture's components as QML: the merged component of each, a static
//! file of each story, and the gallery that shows them all.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use eldur_convert::Severity;
use eldur_qml::{Document, Import, Member, Object, Value};
use eldur_storybook::{
    ArgProperty, Capture, CaptureComponent, CaptureRequest, ComponentSpec, Rendering, Story,
    StoryKind,
};
use serde::Serialize;
use serde_json::Value as Json;

use super::names::{Names, Renamed};
use super::support::Scope;
use crate::{DiagnosticRecord, FsResources};

/// The directory of the stories' files, beside the components.
pub(super) const STORIES_DIR: &str = "stories";
/// The gallery.
pub(super) const GALLERY: &str = "Stories.qml";

const EDIT_FREELY: &str = "Edit freely: eldur storybook will not overwrite a changed file.";

/// What [`build`] makes of a capture.
#[derive(Debug, Default)]
pub(super) struct Built {
    /// Relative to the output, in path order.
    pub(super) files: Vec<(PathBuf, Vec<u8>)>,
    pub(super) diagnostics: Vec<DiagnosticRecord>,
    pub(super) components: Vec<ComponentReport>,
    pub(super) capture_requests: Vec<CaptureRequest>,
}

/// One component's line of the report.
#[derive(Debug, Clone, Serialize)]
pub(super) struct ComponentReport {
    /// The capture's name for it.
    pub(super) name: String,
    /// `Button.qml`, or `None` when it has no args story to merge.
    pub(super) qml: Option<String>,
    /// Its stories' files, under `stories/`.
    pub(super) stories: Vec<String>,
    /// The renderings merged: the args story and its samples.
    pub(super) renderings: usize,
    pub(super) properties: usize,
    pub(super) signals: usize,
    pub(super) diagnostics: usize,
}

/// The capture being built from.
pub(super) struct Source<'a> {
    pub(super) dir: &'a Path,
    pub(super) capture: &'a Capture,
    /// `capture.json` as read, for what the typed capture leaves out
    /// (a story's title, a sample's error or pair).
    pub(super) raw: &'a Json,
    /// A short hash of `capture.json`, for the headers.
    pub(super) hash: &'a str,
}

/// Builds every component of `source` that `filter` selects (all when it
/// is empty).
pub(super) fn build(source: &Source<'_>, filter: &[String]) -> anyhow::Result<Built> {
    let selected: Vec<usize> = (0..source.capture.components.len())
        .filter(|&i| filter.is_empty() || selects(&source.capture.components[i], filter))
        .collect();
    if selected.is_empty() {
        let names: Vec<&str> = source
            .capture
            .components
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        anyhow::bail!(
            "no component of the capture matches --components {}; it has {}",
            filter.join(","),
            if names.is_empty() {
                "none".to_owned()
            } else {
                names.join(", ")
            }
        );
    }

    let mut built = Built::default();
    let mut root = Scope::default();
    let mut stories_scope = Scope::default();
    let mut gallery = Gallery::new(source);

    // Components first, as Stories.qml uses their names unqualified; then
    // the stories, which `import "stories"` would let shadow a component.
    let mut component_names = Names::default();
    let mut qml_names = Vec::new();
    for &i in &selected {
        let component = &source.capture.components[i];
        let (name, why) = component_names.claim(&component.name);
        if let Some(why) = why {
            built.diagnostics.push(renamed(
                &component.name,
                &format!("{name}.qml"),
                &why,
                "component",
            ));
        }
        qml_names.push(name);
    }
    let mut story_names = Names::default();
    for name in &qml_names {
        story_names.claim(name);
    }

    for (&i, name) in selected.iter().zip(&qml_names) {
        let component = &source.capture.components[i];
        let raw = &source.raw["components"][i];
        let mut diags = Diags::new(&component.name);
        let mut report = ComponentReport {
            name: component.name.clone(),
            qml: None,
            stories: Vec::new(),
            renderings: 0,
            properties: 0,
            signals: 0,
            diagnostics: 0,
        };
        let mut section = Section::new(component, name);

        // Every story as it was, as a static component.
        let mut converted: BTreeMap<&str, eldur_convert::ComponentOutput> = BTreeMap::new();
        for (j, story) in component.stories.iter().enumerate() {
            if story.html.is_empty() {
                continue;
            }
            let title = raw["stories"][j]["title"]
                .as_str()
                .unwrap_or_else(|| component.titles.first().map_or("", String::as_str));
            let (file, why) = story_names.claim(&format!("{name}{}", story.name));
            if let Some(why) = why {
                built.diagnostics.push(renamed(
                    &format!("{} {}", title, story.name),
                    &format!("{STORIES_DIR}/{file}.qml"),
                    &why,
                    "story",
                ));
            }
            let output = convert(source, &story.html, &mut diags);
            let mut doc = output.document.clone();
            doc.header = vec![
                format!(
                    "Generated by Eldur from the Storybook story {title} {} ({}) (capture {}).",
                    story.name, story.id, source.hash
                ),
                EDIT_FREELY.to_owned(),
            ];
            let path = PathBuf::from(format!("{file}.qml"));
            stories_scope.add_main(path.clone(), doc.to_qml());
            for f in &output.files {
                stories_scope.add_support(
                    Path::new(STORIES_DIR),
                    f.path.clone(),
                    f.contents.clone(),
                    &component.name,
                    &mut built.diagnostics,
                );
            }
            report
                .stories
                .push(format!("{STORIES_DIR}/{}", path.display()));
            section.stories.push(StoryEntry {
                story,
                title: title.to_owned(),
                file,
                document: unheaded(&output.document),
            });
            converted.insert(story.id.as_str(), output);
        }

        // The args story and its samples, merged.
        let base = match component.args_story_id() {
            None => {
                diags.push(
                    Severity::Info,
                    "storybook",
                    "capture.json".to_owned(),
                    format!(
                        "has no args story; its stories are static components only, in {STORIES_DIR}/"
                    ),
                );
                None
            }
            Some(id) => match converted.get(id) {
                Some(output) => Some(output),
                None => {
                    diags.push(
                        Severity::Warning,
                        "storybook",
                        "capture.json".to_owned(),
                        format!(
                            "its args story {id} was not captured; its stories are static \
                             components only"
                        ),
                    );
                    None
                }
            },
        };
        if let Some(base) = base {
            let samples = samples(source, component, raw, &mut diags);
            for output in &samples {
                for f in &output.files {
                    root.add_support(
                        Path::new(""),
                        f.path.clone(),
                        f.contents.clone(),
                        &component.name,
                        &mut built.diagnostics,
                    );
                }
            }
            for f in &base.files {
                root.add_support(
                    Path::new(""),
                    f.path.clone(),
                    f.contents.clone(),
                    &component.name,
                    &mut built.diagnostics,
                );
            }
            let base_story = component
                .stories
                .iter()
                .find(|s| Some(s.id.as_str()) == component.args_story_id());
            let base_rendering = Rendering {
                args: base_story.map(|s| s.args.clone()).unwrap_or_default(),
                varied: None,
                document: base.document.clone(),
                provenance: base.provenance.clone(),
            };
            let sample_renderings: Vec<Rendering> = samples
                .iter()
                .zip(sample_args(component, raw))
                .map(|(output, (args, varied))| Rendering {
                    args,
                    varied,
                    document: output.document.clone(),
                    provenance: output.provenance.clone(),
                })
                .collect();
            let spec = ComponentSpec {
                name: name.clone(),
                ..ComponentSpec::from_capture(component)
            };
            let mut merged = eldur_storybook::merge(&spec, &base_rendering, &sample_renderings);
            merged.document.header = vec![
                format!(
                    "Generated by Eldur from the Storybook component {} (capture {}), \
                     merging {} renderings.",
                    component.name,
                    source.hash,
                    1 + sample_renderings.len()
                ),
                EDIT_FREELY.to_owned(),
            ];
            let file = format!("{name}.qml");
            root.add_main(PathBuf::from(&file), merged.document.to_qml());
            for d in &merged.diagnostics {
                // Its subject names the component already.
                diags.records.push(DiagnosticRecord {
                    severity: match d.severity {
                        eldur_storybook::Severity::Info => Severity::Info,
                        eldur_storybook::Severity::Warning => Severity::Warning,
                        eldur_storybook::Severity::Error => Severity::Error,
                    },
                    stage: "storybook".to_owned(),
                    source: file.clone(),
                    line: None,
                    message: format!("{} {}", d.subject, d.message),
                });
            }
            for mut request in merged.capture_requests {
                // capture.mjs names components as the capture does.
                request.component.clone_from(&component.name);
                built.capture_requests.push(request);
            }
            report.qml = Some(file);
            report.renderings = 1 + sample_renderings.len();
            report.properties = merged.properties.len();
            report.signals = merged.signals.len();
            let renderings = std::iter::once(&base_rendering)
                .chain(&sample_renderings)
                .map(|r| (r.args.clone(), unheaded(&r.document)))
                .collect();
            section.merged = Some(MergedInfo {
                base_args: base_rendering.args,
                properties: merged.properties,
                renderings,
            });
        }

        gallery.add(section, &mut diags);
        report.diagnostics = diags.records.len();
        built.diagnostics.extend(diags.records);
        built.components.push(report);
    }

    root.add_main(PathBuf::from(GALLERY), gallery.finish());
    built.files = root.finish();
    built.files.extend(
        stories_scope
            .finish()
            .into_iter()
            .map(|(p, c)| (Path::new(STORIES_DIR).join(p), c)),
    );
    built.capture_requests.sort();
    built.capture_requests.dedup();
    Ok(built)
}

/// Whether `filter` names `component`: by its name, a title, a title's
/// last segment, or that segment as a type name, as capture.mjs's
/// `--components` matches.
/// Case aside, as a person types `--components button` for `Button`.
fn selects(component: &CaptureComponent, filter: &[String]) -> bool {
    filter.iter().any(|f| {
        f.eq_ignore_ascii_case(&component.name)
            || component.titles.iter().any(|t| {
                let last = t.rsplit('/').next().unwrap_or(t);
                t.eq_ignore_ascii_case(f)
                    || last.eq_ignore_ascii_case(f)
                    || super::names::pascal(last).eq_ignore_ascii_case(f)
            })
    })
}

fn renamed(what: &str, file: &str, why: &Renamed, kind: &str) -> DiagnosticRecord {
    let reason = match why {
        Renamed::Taken => "another one has its name",
        Renamed::Reserved => "its name is a type of QtQuick or a JavaScript global",
        Renamed::Eldur => "its name is one eldur storybook writes itself",
    };
    DiagnosticRecord {
        severity: Severity::Warning,
        stage: "storybook".to_owned(),
        source: file.to_owned(),
        line: None,
        message: format!("the {kind} {what} is written as {file}: {reason}"),
    }
}

/// One component's diagnostics: prefixed with its name, each once.
struct Diags {
    component: String,
    seen: HashSet<(Severity, String, String)>,
    records: Vec<DiagnosticRecord>,
}

impl Diags {
    fn new(component: &str) -> Self {
        Self {
            component: component.to_owned(),
            seen: HashSet::new(),
            records: Vec::new(),
        }
    }

    fn push(&mut self, severity: Severity, stage: &str, source: String, message: String) {
        // A sample's conversion says what the story's said.
        if self
            .seen
            .insert((severity, stage.to_owned(), message.clone()))
        {
            self.records.push(DiagnosticRecord {
                severity,
                stage: stage.to_owned(),
                source,
                line: None,
                message: format!("{}: {message}", self.component),
            });
        }
    }

    fn push_converted(&mut self, dir: &Path, diag: &eldur_convert::Diagnostic) {
        let source = Path::new(&diag.source).strip_prefix(dir).map_or_else(
            |_| diag.source.clone(),
            |p| p.to_string_lossy().into_owned(),
        );
        let key = (diag.severity, diag.stage.to_owned(), diag.message.clone());
        if self.seen.insert(key) {
            self.records.push(DiagnosticRecord {
                severity: diag.severity,
                stage: diag.stage.to_owned(),
                source,
                line: diag.line,
                message: format!("{}: {}", self.component, diag.message),
            });
        }
    }
}

/// Converts the capture's file `html` (relative to the capture) as a
/// component; a file that cannot be read is an empty component and an
/// error.
fn convert(source: &Source<'_>, html: &str, diags: &mut Diags) -> eldur_convert::ComponentOutput {
    let path = source.dir.join(html);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) => {
            diags.push(
                Severity::Error,
                "storybook",
                html.to_owned(),
                format!("could not read the captured page: {err}"),
            );
            String::new()
        }
    };
    let mut options = eldur_convert::Options {
        root: eldur_convert::RootKind::Component,
        ..eldur_convert::Options::default()
    };
    if let Some(viewport) = &source.capture.viewport {
        #[allow(clippy::cast_precision_loss)]
        {
            options.viewport.width = viewport.width as f32;
            options.viewport.height = viewport.height as f32;
        }
    }
    let mut resources = FsResources::with_cwd(source.dir).with_site_root(source.dir);
    let output = eldur_convert::convert_component(
        &eldur_convert::Input {
            html: text,
            url: path.to_string_lossy().into_owned(),
        },
        &options,
        &mut resources,
    );
    for d in &output.diagnostics {
        diags.push_converted(source.dir, d);
    }
    output
}

/// Whether the merge takes the `k`th sample: one that varies one arg, or a
/// pair sample (`--pairs`, §3), and rendered. A pair sample has no
/// `varied`; the merge reads which two args it set from its args.
fn takes_sample(sample: &eldur_storybook::Sample, raw: &Json) -> bool {
    (sample.varied.is_some() || raw.get("pair").is_some_and(Json::is_array))
        && raw.get("error").is_none_or(Json::is_null)
        && !sample.html.is_empty()
}

fn samples(
    source: &Source<'_>,
    component: &CaptureComponent,
    raw: &Json,
    diags: &mut Diags,
) -> Vec<eldur_convert::ComponentOutput> {
    component
        .samples
        .iter()
        .enumerate()
        .filter(|(k, s)| takes_sample(s, &raw["samples"][*k]))
        .map(|(_, s)| convert(source, &s.html, diags))
        .collect()
}

type SampleArgs = (BTreeMap<String, Json>, Option<String>);

fn sample_args(component: &CaptureComponent, raw: &Json) -> Vec<SampleArgs> {
    component
        .samples
        .iter()
        .enumerate()
        .filter(|(k, s)| takes_sample(s, &raw["samples"][*k]))
        .map(|(_, s)| (s.args.clone(), s.varied.clone()))
        .collect()
}

struct StoryEntry<'a> {
    story: &'a Story,
    title: String,
    /// The type name of its file under `stories/`.
    file: String,
    /// Its own rendering, converted, without the header.
    document: Document,
}

struct MergedInfo {
    base_args: BTreeMap<String, Json>,
    properties: Vec<ArgProperty>,
    /// The args and converted document (without the header) of each
    /// rendering the merge took: the args story's and its samples'.
    renderings: Vec<(BTreeMap<String, Json>, Document)>,
}

/// `doc` without its header, which names the story, to compare renderings.
fn unheaded(doc: &Document) -> Document {
    Document {
        header: Vec::new(),
        ..doc.clone()
    }
}

/// Whether `entry`, an args story, renders as no rendering the merge took
/// with the same args does: its render ignores its args (Carbon's Skeleton
/// draws a skeleton whatever they are), so the merged component given its
/// args would show another story. A story whose args no rendering had
/// cannot be checked, and is not.
fn renders_otherwise(entry: &StoryEntry<'_>, merged: &MergedInfo) -> bool {
    let mut args = merged.base_args.clone();
    args.extend(entry.story.args.iter().map(|(k, v)| (k.clone(), v.clone())));
    let mut same_args = merged.renderings.iter().filter(|(taken, _)| {
        // An arg one side leaves out is its default on that side.
        args.iter()
            .all(|(k, v)| taken.get(k).is_none_or(|t| t == v))
    });
    match same_args.next() {
        None => false,
        Some(first) => std::iter::once(first)
            .chain(same_args)
            .all(|(_, document)| *document != entry.document),
    }
}

/// One component's part of the gallery.
struct Section<'a> {
    component: &'a CaptureComponent,
    name: String,
    stories: Vec<StoryEntry<'a>>,
    merged: Option<MergedInfo>,
}

impl<'a> Section<'a> {
    fn new(component: &'a CaptureComponent, name: &str) -> Self {
        Self {
            component,
            name: name.to_owned(),
            stories: Vec::new(),
            merged: None,
        }
    }
}

/// `Stories.qml`: every story of every component, an args story as an
/// instance of the merged component given the story's args, any other as
/// its static file. It imports only QtQuick, where no component's name is
/// a type, so `Button` is the `Button.qml` beside it; `ljos migrate` lowers
/// types used unqualified, not `C.Button`.
struct Gallery {
    hash: String,
    width: u32,
    height: u32,
    column: Object,
    uses_stories: bool,
}

impl Gallery {
    fn new(source: &Source<'_>) -> Self {
        let (width, height) = source
            .capture
            .viewport
            .as_ref()
            .map_or((1280, 800), |v| (v.width, v.height));
        Self {
            hash: source.hash.to_owned(),
            width,
            height,
            column: Object::new("Column")
                .with_id("column")
                .prop("x", 24.0)
                .prop("y", 24.0)
                .prop("width", Value::expr("flick.width - 48"))
                .prop("spacing", 16.0),
            uses_stories: false,
        }
    }

    fn add(&mut self, section: Section<'_>, diags: &mut Diags) {
        let title = section
            .component
            .titles
            .first()
            .cloned()
            .unwrap_or_else(|| section.component.name.clone());
        self.column.push_child(
            Object::new("Text")
                .prop("text", title.as_str())
                .prop("font.pixelSize", 22.0)
                .prop("font.bold", true)
                .prop("color", "#202020"),
        );
        let main_title = section.component.titles.first();
        for entry in &section.stories {
            let label = if Some(&entry.title) == main_title || entry.title.is_empty() {
                entry.story.name.clone()
            } else {
                let last = entry.title.rsplit('/').next().unwrap_or(&entry.title);
                format!("{last} / {}", entry.story.name)
            };
            self.column.members.push(Member::Comment(format!(
                "{} ({}, {})",
                entry.story.id,
                match entry.story.kind {
                    StoryKind::Args => "args",
                    StoryKind::Render => "render",
                },
                entry.file
            )));
            self.column.push_child(
                Object::new("Text")
                    .prop("text", label.as_str())
                    .prop("font.pixelSize", 14.0)
                    .prop("color", "#606060"),
            );
            let instance = match (&section.merged, entry.story.kind) {
                (Some(merged), StoryKind::Args) if renders_otherwise(entry, merged) => {
                    diags.push(
                        Severity::Info,
                        "storybook",
                        GALLERY.to_owned(),
                        format!(
                            "the story {} renders otherwise than {} does with its args; \
                             the gallery shows the story's own rendering",
                            entry.story.id, section.name
                        ),
                    );
                    None
                }
                (Some(merged), StoryKind::Args) => {
                    instance(&section.name, entry.story, merged, diags)
                }
                _ => None,
            };
            let mut object = instance.unwrap_or_else(|| {
                self.uses_stories = true;
                Object::new(entry.file.clone())
            });
            if entry.story.layout.as_deref() == Some("fullscreen") {
                object.set("width", Value::expr("parent.width"));
            }
            self.column.push_child(object);
        }
    }

    fn finish(self) -> String {
        let flick = Object::new("Flickable")
            .with_id("flick")
            .prop("anchors.fill", Value::expr("parent"))
            .prop("contentWidth", Value::expr("width"))
            .prop("contentHeight", Value::expr("column.height + 48"))
            .prop("clip", true)
            .child(self.column);
        let window = Object::new("Window")
            .prop("width", f64::from(self.width))
            .prop("height", f64::from(self.height))
            .prop("visible", true)
            .prop("title", "Stories")
            .prop("color", "#ffffff")
            .child(flick);
        let mut doc = Document::new(window);
        doc.header = vec![
            format!(
                "Generated by Eldur from a Storybook (capture {}): every story of its components.",
                self.hash
            ),
            EDIT_FREELY.to_owned(),
        ];
        doc.import(Import::module("QtQuick"));
        if self.uses_stories {
            doc.import(Import::path(STORIES_DIR, None));
        }
        doc.to_qml()
    }
}

/// The merged component `name`, given `story`'s args as its properties, in
/// argTypes order; `None` when an arg it sets has no property to go to, or
/// a value its property cannot hold. The story's own rendering shows it
/// then: an instance without that arg would be another story (Carbon's
/// Icon Button sets `hasIconOnly`, which is not in its argTypes).
fn instance(name: &str, story: &Story, merged: &MergedInfo, diags: &mut Diags) -> Option<Object> {
    let mut object = Object::new(name);
    let mut expressed = true;
    for property in &merged.properties {
        let Some(value) = story.args.get(&property.arg) else {
            continue;
        };
        match property_value(&property.ty, value) {
            Some(v) => {
                object.set(&property.property, v);
            }
            None => {
                expressed = false;
                diags.push(
                    Severity::Info,
                    "storybook",
                    GALLERY.to_owned(),
                    format!(
                        "the story {} sets {} to {value}, which is not a {} for {name}.{}; \
                         the gallery shows the story's own rendering",
                        story.id, property.arg, property.ty, property.property
                    ),
                );
            }
        }
    }
    for (arg, value) in &story.args {
        let property = merged.properties.iter().any(|p| p.arg == *arg);
        if !property && merged.base_args.get(arg) != Some(value) {
            expressed = false;
            diags.push(
                Severity::Info,
                "storybook",
                GALLERY.to_owned(),
                format!(
                    "the story {} sets {arg}, which is not a property of {name}; \
                     the gallery shows the story's own rendering",
                    story.id
                ),
            );
        }
    }
    expressed.then_some(object)
}

/// An arg's value as the merged property of type `ty` takes it.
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

#[cfg(test)]
mod tests {
    use super::*;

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
