//! The fixtures under `tests/storybook/captures/`: a capture, and for each
//! rendering it names the QML the converter made of it (see that
//! directory's README).
#![allow(dead_code)]

#[path = "../../src/qml_read.rs"]
mod qml_read;
pub mod qt;

use std::path::{Path, PathBuf};

use eldur_qml::{Member, Object};
use eldur_storybook::{Capture, ComponentSpec, Merged, Rendering};

pub fn captures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/storybook/captures")
}

pub struct Fixture {
    pub dir: PathBuf,
    pub spec: ComponentSpec,
    pub base: Rendering,
    pub samples: Vec<Rendering>,
}

impl Fixture {
    pub fn load(name: &str) -> Self {
        let dir = captures().join(name);
        let text = std::fs::read_to_string(dir.join("capture.json"))
            .unwrap_or_else(|e| panic!("{name}/capture.json: {e}"));
        let capture = Capture::from_json(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
        let [component] = capture.components.as_slice() else {
            panic!("{name}: a fixture captures one component");
        };
        let story = component
            .stories
            .iter()
            .find(|s| s.id == component.args_story)
            .unwrap_or_else(|| panic!("{name}: no story {}", component.args_story));
        let base = rendering(&dir, &story.html, story.args.clone(), None);
        let samples = component
            .samples
            .iter()
            .map(|s| rendering(&dir, &s.html, s.args.clone(), s.varied.clone()))
            .collect();
        Self {
            spec: ComponentSpec::from_capture(component),
            dir,
            base,
            samples,
        }
    }

    pub fn merge(&self) -> Merged {
        eldur_storybook::merge(&self.spec, &self.base, &self.samples)
    }
}

/// The rendering of `html`: the `.qml` file of the same stem. Provenance is
/// `// node: nX` in the header for the root and `node="nX"` in the comment
/// before a child.
fn rendering(
    dir: &Path,
    html: &str,
    args: std::collections::BTreeMap<String, serde_json::Value>,
    varied: Option<String>,
) -> Rendering {
    let stem = Path::new(html)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_else(|| panic!("{html} has no stem"));
    let path = dir.join(format!("{stem}.qml"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let document = qml_read::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut provenance = Vec::new();
    if let Some(node) = document
        .header
        .iter()
        .find_map(|h| h.strip_prefix("node: "))
    {
        provenance.push((Vec::new(), node.to_owned()));
    }
    walk(&document.root, &[], &mut provenance);
    Rendering {
        args,
        varied,
        document,
        provenance,
    }
}

fn walk(obj: &Object, path: &[usize], out: &mut Vec<(Vec<usize>, String)>) {
    let mut pending: Option<String> = None;
    let mut index = 0;
    for m in &obj.members {
        match m {
            Member::Comment(c) => {
                pending = c
                    .split_once("node=\"")
                    .and_then(|(_, rest)| rest.split('"').next())
                    .map(str::to_owned);
            }
            Member::Child(child) => {
                let mut p = path.to_vec();
                p.push(index);
                if let Some(node) = pending.take() {
                    out.push((p.clone(), node));
                }
                walk(child, &p, out);
                index += 1;
            }
            _ => {}
        }
    }
}

/// The merged QML, then its diagnostics and capture requests, for a
/// snapshot.
pub fn report(merged: &Merged) -> String {
    let mut out = merged.document.to_qml();
    out.push_str("\n---- diagnostics\n");
    for d in &merged.diagnostics {
        out.push_str(&format!("{d}\n"));
    }
    out.push_str("---- capture requests\n");
    for r in &merged.capture_requests {
        out.push_str(&format!(
            "{}: {} × {}: {}\n",
            r.component,
            r.args[0],
            r.args[1],
            r.properties.join(", ")
        ));
    }
    out
}
