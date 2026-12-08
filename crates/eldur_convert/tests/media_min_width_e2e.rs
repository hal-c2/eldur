//! A `<video>` with no height of its own whose width `min-width` (or
//! `min-height`'s height) sets: the other side follows the clip's ratio at
//! that size once its metadata comes, as an auto side of a replaced element
//! does (CSS 2.2 §10.4). The sizes are Chromium's, read with
//! `tools/visual/computed.mjs` (`getComputedStyle` after `loadedmetadata`)
//! at 1280×800 for the 32×24 `tests/media/clip.webm`: each box's
//! `width`/`height` there, with its padding and border added.

mod support;

use std::path::{Path, PathBuf};

use eldur_convert::{Input, Options, Resource, Resources, RootKind};

fn here() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/media")
}

/// The clip, next to the page.
struct Files;

impl Resources for Files {
    fn read(&mut self, url: &str, _base: &str) -> Option<Resource> {
        let path = here().join(url);
        let bytes = std::fs::read(&path).ok()?;
        Some(Resource {
            resolved: path.to_string_lossy().into_owned(),
            bytes,
        })
    }
}

const PAGE: &str = r#"<!DOCTYPE html><html><head><meta charset="utf-8"><style>
body { margin: 0 }
video { display: block }
</style></head><body>
<video id="min" src="clip.webm" style="min-width: 100px"></video>
<video id="min-small" src="clip.webm" style="min-width: 10px"></video>
<video id="min-framed" src="clip.webm" style="min-width: 100px; padding: 5px; border: 2px solid"></video>
<video id="min-border-box" src="clip.webm" style="min-width: 100px; padding: 5px; border: 2px solid; box-sizing: border-box"></video>
<video id="min-attr" src="clip.webm" width="50" style="min-width: 100px"></video>
<script>
var named = ["min", "min-small", "min-framed", "min-border-box", "min-attr"].map(function(id) { return document.getElementById(id); });
</script>
</body></html>"#;

/// Chromium: `getComputedStyle` width × height, then the border box.
/// min 100×75; min-small 32×24 (the clip is wider than its minimum);
/// min-framed 100×75 inside 7px insets; min-border-box 100×78.5 (a border
/// box: 86×64.5 inside); min-attr 100×75 (`width="50"` is less than the
/// minimum).
const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "MediaMinWidth"
    when: windowShown

    function test_min_width() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        for (const [name, w, h] of [["min", 100, 75], ["min-small", 32, 24],
                                    ["min-framed", 114, 89], ["min-border-box", 100, 78.5],
                                    ["min-attr", 100, 75]]) {
            const video = findChild(page, name)
            verify(video, name)
            tryCompare(video, "width", w, 10000, name + " width")
            tryCompare(video, "height", h, 10000, name + " height")
        }
    }
}
}
"##;

#[test]
fn a_video_widened_by_min_width_keeps_its_clip_s_ratio_as_in_chromium() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = eldur_convert::convert(
        &Input {
            html: PAGE.to_owned(),
            url: here().join("min_width.html").to_string_lossy().into_owned(),
        },
        &options,
        &mut Files,
    );
    let dir = std::env::temp_dir().join(format!("eldur-media-min-width-{}", std::process::id()));
    for file in &out.files {
        let path = dir.join(&file.path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("temp dir");
        std::fs::write(path, &file.contents).expect("write output");
    }
    std::fs::write(dir.join("tst_media_min_width.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_media_min_width.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    let problems = support::problem_lines(&text, |l| {
        l.contains("FAIL!") || l.contains("Warning:") || l.contains("QWARN") || l.contains("Error:")
    });
    assert!(
        problems.is_empty() && output.status.success(),
        "{}\n{text}",
        problems.join("\n")
    );
}
