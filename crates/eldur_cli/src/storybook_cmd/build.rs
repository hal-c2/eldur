//! A capture's components as QML: the merged component of each, a static
//! file of each story, and the gallery that shows them all.

use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};

use eldur_convert::Severity;
use eldur_qml::{Document, Import, Member, Object, Value};
use eldur_storybook::{
    ArgProperty, Capture, CaptureComponent, CaptureRequest, ComponentSpec, Rendering, Story,
    StoryKind, parity,
};
use serde::Serialize;
use serde_json::Value as Json;

use super::names::{Names, Renamed};
use super::support::Scope;
use super::verify::{GalleryCheck, SampleCheck};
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
    /// The gallery as written in `files`, to write again when `--verify`
    /// finds an instance that does not stand for its story.
    pub(super) gallery: Option<Gallery>,
    /// The merged component given each rendering's args, beside the
    /// rendering, for `--verify`.
    pub(super) samples: Vec<SampleCheck>,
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
            let renderings: Vec<(BTreeMap<String, Json>, Document)> =
                std::iter::once(&base_rendering)
                    .chain(&sample_renderings)
                    .map(|r| (r.args.clone(), unheaded(&r.document)))
                    .collect();
            let defaults: BTreeMap<String, Json> = spec
                .arg_types
                .iter()
                .filter_map(|(arg, ty)| Some((arg.clone(), ty.default.clone()?)))
                .collect();
            for (args, document) in &renderings {
                built.samples.push(SampleCheck {
                    component: name.clone(),
                    args: args_label(&base_rendering.args, &defaults, args),
                    instance: parity::instance(
                        name,
                        &merged.properties,
                        &base_rendering.args,
                        args,
                    ),
                    document: document.clone(),
                });
            }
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
    built.gallery = Some(gallery);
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
    // capture.json may come from anywhere; its pages are read only from
    // inside the capture, as the conversion reads everything else.
    let inside = !html.is_empty()
        && Path::new(html)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    let path = source.dir.join(html);
    let read = if inside {
        std::fs::read_to_string(&path)
            .map_err(|err| format!("could not read the captured page: {err}"))
    } else {
        Err("the captured page is not inside the capture".to_owned())
    };
    let text = match read {
        Ok(text) => text,
        Err(message) => {
            diags.push(Severity::Error, "storybook", html.to_owned(), message);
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

/// The args of a rendering where they differ from the args story's, as
/// `name=value`, for a report. An arg it leaves out is the args story's,
/// as the merged component's default is; one the story leaves out is its
/// arg type's default in `defaults`, which Storybook gives it and the
/// samples write out.
fn args_label(
    base: &BTreeMap<String, Json>,
    defaults: &BTreeMap<String, Json>,
    args: &BTreeMap<String, Json>,
) -> String {
    let changed: Vec<String> = args
        .iter()
        .filter(|(k, v)| base.get(*k).or_else(|| defaults.get(*k)) != Some(*v))
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    if changed.is_empty() {
        "the args story's args".to_owned()
    } else {
        changed.join(" ")
    }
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
#[derive(Debug)]
pub(super) struct Gallery {
    hash: String,
    width: u32,
    height: u32,
    column: Object,
    uses_stories: bool,
    /// Each instance of a merged component it shows.
    pub(super) instances: Vec<GalleryCheck>,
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
            instances: Vec::new(),
        }
    }

    /// How wide the column the stories are shown in is.
    pub(super) fn column_width(&self) -> f64 {
        f64::from(self.width) - 48.0
    }

    /// Shows `check`'s story as its own rendering instead of the instance.
    pub(super) fn fall_back(&mut self, check: &GalleryCheck) {
        self.uses_stories = true;
        self.column.members[check.member] = Member::Child(check.reference.clone());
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
            let fullscreen = entry.story.layout.as_deref() == Some("fullscreen");
            let placed = |mut object: Object| {
                if fullscreen {
                    object.set("width", Value::expr("parent.width"));
                }
                object
            };
            let reference = placed(Object::new(entry.file.clone()));
            let object = match instance {
                Some(instance) => {
                    let instance = placed(instance);
                    self.instances.push(GalleryCheck {
                        member: self.column.members.len(),
                        story: entry.story.id.clone(),
                        component: section.name.clone(),
                        instance: instance.clone(),
                        reference: reference.clone(),
                    });
                    instance
                }
                None => {
                    self.uses_stories = true;
                    reference
                }
            };
            self.column.push_child(object);
        }
    }

    pub(super) fn finish(&self) -> String {
        let flick = Object::new("Flickable")
            .with_id("flick")
            .prop("anchors.fill", Value::expr("parent"))
            .prop("contentWidth", Value::expr("width"))
            .prop("contentHeight", Value::expr("column.height + 48"))
            .prop("clip", true)
            .child(self.column.clone());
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
    match parity::instance(name, &merged.properties, &merged.base_args, &story.args) {
        Ok(object) => Some(object),
        Err(why) => {
            for reason in why {
                diags.push(
                    Severity::Info,
                    "storybook",
                    GALLERY.to_owned(),
                    format!(
                        "the story {} {reason}; the gallery shows the story's own rendering",
                        story.id
                    ),
                );
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rendering_is_named_by_the_args_it_changes() {
        let base: BTreeMap<String, Json> = [
            ("size".to_owned(), Json::from("medium")),
            ("block".to_owned(), Json::Bool(false)),
        ]
        .into();
        let none = BTreeMap::new();
        assert_eq!(args_label(&base, &none, &base), "the args story's args");
        let mut args = base.clone();
        args.insert("size".to_owned(), Json::from("small"));
        args.remove("block");
        args.insert("count".to_owned(), Json::from(2));
        assert_eq!(args_label(&base, &none, &args), "count=2 size=\"small\"");

        // Carbon's Default sets no args; its samples write out the arg
        // types' defaults beside the one they vary.
        let defaults: BTreeMap<String, Json> = [
            ("kind".to_owned(), Json::from("primary")),
            ("size".to_owned(), Json::from("medium")),
        ]
        .into();
        let args: BTreeMap<String, Json> = [
            ("kind".to_owned(), Json::from("primary")),
            ("size".to_owned(), Json::from("small")),
            ("renderIcon".to_owned(), Json::from("Add")),
        ]
        .into();
        assert_eq!(
            args_label(&none, &defaults, &args),
            "renderIcon=\"Add\" size=\"small\""
        );
        // The story's own value wins over the default.
        let small: BTreeMap<String, Json> = [("size".to_owned(), Json::from("small"))].into();
        assert_eq!(
            args_label(&base, &small, &args),
            "kind=\"primary\" renderIcon=\"Add\" size=\"small\""
        );
    }
}
