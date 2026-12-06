//! `capture.json`, version 1 (`docs/design/storybook.md` §2): what
//! `tools/storybook/capture.mjs` writes and the merge reads.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value as Json;

/// The major version of `capture.json` this crate reads.
pub const CAPTURE_VERSION: u64 = 1;

/// Why a `capture.json` could not be read.
#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    /// A major version other than [`CAPTURE_VERSION`]: the format may have
    /// changed in ways this reader would misread, so it does not try.
    #[error(
        "capture.json version {found} is not one this Eldur reads (it reads version {CAPTURE_VERSION})"
    )]
    UnsupportedVersion { found: String },
    #[error("capture.json has no version")]
    MissingVersion,
    #[error("capture.json is not valid: {0}")]
    Json(#[from] serde_json::Error),
}

/// A whole capture: every component the capture visited.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Capture {
    pub version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storybook: Option<StorybookInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<Viewport>,
    pub components: Vec<CaptureComponent>,
}

impl Capture {
    /// Reads `capture.json`. The version is checked before anything else, so
    /// a capture from a newer, incompatible capture script is refused with
    /// [`CaptureError::UnsupportedVersion`] rather than a confusing field
    /// error.
    ///
    /// # Errors
    ///
    /// When the text is not JSON, has no version, a major version other than
    /// [`CAPTURE_VERSION`], or does not have the version 1 shape.
    pub fn from_json(text: &str) -> Result<Self, CaptureError> {
        let raw: Json = serde_json::from_str(text)?;
        let major = match raw.get("version") {
            None | Some(Json::Null) => return Err(CaptureError::MissingVersion),
            // "1.2" and 1.2 are a minor revision of version 1: fields added,
            // which serde ignores, nothing changed.
            Some(Json::Number(n)) => n.as_f64().map(|v| (v.trunc() as u64, n.to_string())),
            Some(Json::String(s)) => s
                .split('.')
                .next()
                .and_then(|m| m.parse::<u64>().ok())
                .map(|m| (m, s.clone())),
            Some(other) => {
                return Err(CaptureError::UnsupportedVersion {
                    found: other.to_string(),
                });
            }
        };
        match major {
            Some((CAPTURE_VERSION, _)) => {}
            Some((_, found)) => return Err(CaptureError::UnsupportedVersion { found }),
            None => {
                return Err(CaptureError::UnsupportedVersion {
                    found: raw["version"].to_string(),
                });
            }
        }
        let mut raw = raw;
        raw["version"] = Json::from(CAPTURE_VERSION);
        Ok(serde_json::from_value(raw)?)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StorybookInfo {
    pub version: String,
    pub renderer: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
}

/// One component: its args story, its argTypes, its authored stories, the
/// arg exploration samples and the probed actions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureComponent {
    pub name: String,
    #[serde(default)]
    pub titles: Vec<String>,
    /// The args story's id; empty when no story's args drive the component
    /// (`"argsStory": null`), see [`CaptureComponent::args_story_id`].
    #[serde(deserialize_with = "null_as_empty", serialize_with = "empty_as_null")]
    pub args_story: String,
    /// In the order the capture wrote them, which is the order Storybook
    /// lists them in; the merge lets a later arg decide over an earlier one
    /// (§3), so the order is kept.
    #[serde(default)]
    pub arg_types: ArgTypes,
    #[serde(default)]
    pub stories: Vec<Story>,
    #[serde(default)]
    pub samples: Vec<Sample>,
    #[serde(default)]
    pub actions: Vec<Action>,
}

impl CaptureComponent {
    /// The args story's id, or `None` when the component has none: its
    /// stories are then only rendered as they are, and nothing is merged.
    #[must_use]
    pub fn args_story_id(&self) -> Option<&str> {
        Some(self.args_story.as_str()).filter(|id| !id.is_empty())
    }
}

fn null_as_empty<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
}

#[allow(clippy::ptr_arg)] // serde's serialize_with passes the field as it is.
fn empty_as_null<S: Serializer>(id: &String, serializer: S) -> Result<S::Ok, S::Error> {
    if id.is_empty() {
        serializer.serialize_none()
    } else {
        serializer.serialize_str(id)
    }
}

/// `argTypes`, a JSON object read in document order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ArgTypes(pub Vec<(String, ArgType)>);

impl ArgTypes {
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&ArgType> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, t)| t)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &ArgType)> {
        self.0.iter().map(|(n, t)| (n.as_str(), t))
    }
}

impl Serialize for ArgTypes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (name, ty) in &self.0 {
            map.serialize_entry(name, ty)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for ArgTypes {
    // serde_json's own map type sorts keys unless its `preserve_order`
    // feature is on, and turning that on would change every crate's JSON;
    // reading the map entry by entry keeps the order here alone.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Ordered;
        impl<'de> Visitor<'de> for Ordered {
            type Value = ArgTypes;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object of argTypes")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<ArgTypes, A::Error> {
                let mut out = Vec::new();
                while let Some((name, ty)) = map.next_entry::<String, ArgType>()? {
                    out.push((name, ty));
                }
                Ok(ArgTypes(out))
            }
        }
        deserializer.deserialize_map(Ordered)
    }
}

/// What the capture made of one arg's Storybook argType (§1, §2.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArgType {
    pub kind: ArgKind,
    /// An enum's options, in order. Any argType with options is an enum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<Json>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Json>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

impl ArgType {
    #[must_use]
    pub fn new(kind: ArgKind) -> Self {
        Self {
            kind,
            options: None,
            default: None,
            min: None,
            max: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArgKind {
    Boolean,
    Enum,
    String,
    Number,
    Action,
    /// Objects, arrays, colours, dates, nodes: not explored (§2.2). A kind a
    /// later capture script adds is read as this too, so a minor version
    /// that adds one still loads, with that arg not exposed.
    #[serde(other)]
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StoryKind {
    /// One instance driven by args.
    Args,
    /// A composition, converted as it is.
    Render,
}

/// An authored story.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Story {
    pub id: String,
    pub name: String,
    pub kind: StoryKind,
    #[serde(default)]
    pub args: BTreeMap<String, Json>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    /// Relative to the capture directory.
    pub html: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub png: Option<String>,
}

/// An arg exploration rendering of the args story.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    pub html: String,
    pub args: BTreeMap<String, Json>,
    /// The arg this sample changed from the base. `None` for a combination
    /// the merge asked for (§3, `capture-requests.json`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub varied: Option<String>,
}

/// A probed callback: dispatching `event` on the element `node` called the
/// function arg `arg`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    pub arg: String,
    pub event: String,
    pub node: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn component(args_story: &str) -> String {
        format!(
            r#"{{"version": 1, "components": [{{"name": "Set", "argsStory": {args_story},
               "stories": [{{"id": "set--default", "name": "Default", "kind": "render", "html": "a.html"}}]}}]}}"#
        )
    }

    #[test]
    fn a_component_without_an_args_story_reads_and_writes_back_as_null() {
        let capture = Capture::from_json(&component("null")).expect("a null argsStory reads");
        let set = &capture.components[0];
        assert_eq!(set.args_story_id(), None);
        assert_eq!(
            serde_json::to_value(set).expect("serialises")["argsStory"],
            Json::Null,
            "written back as the capture wrote it"
        );
        let with = Capture::from_json(&component(r#""set--default""#)).expect("reads");
        assert_eq!(with.components[0].args_story_id(), Some("set--default"));
        assert_eq!(
            serde_json::to_value(&with.components[0]).expect("serialises")["argsStory"],
            "set--default"
        );
    }

    #[test]
    fn the_capture_of_the_fixture_preview_reads() {
        let text = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/storybook/captures/fixture-preview/capture.json"),
        )
        .expect("the checked-in capture");
        let capture = Capture::from_json(&text).expect("reads");
        let names: Vec<_> = capture
            .components
            .iter()
            .map(|c| (c.name.as_str(), c.args_story_id()))
            .collect();
        assert_eq!(
            names,
            [
                ("Button", Some("components-button--playground")),
                ("ButtonSet", None),
                ("Card", Some("widgets-card--default")),
            ]
        );
    }
}
