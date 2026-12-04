//! The window paints the canvas with its background item, so a picture of
//! its content has it, and a script that moves the root's scheme repaints
//! the window's canvas: its colour and its background item.

mod support;

use eldur_convert::{Input, NoResources, Options};

const PAGE: &str = r###"<!DOCTYPE html><html><head><style>
body{margin:0;background:#ff0000}
.dark body{background:#00ff00}
</style></head><body>
<p>canvas</p>
<script>
setTimeout(function () { document.documentElement.className = "dark"; }, 0);
</script>
</body></html>"###;

const TEST: &str = r###"
import QtQuick
import QtTest

Item {
    id: host

TestCase {
    name: "CanvasWindow"

    function test_a_script_repaints_the_windows_canvas() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host)
        verify(page !== null, "no window")
        verify(Qt.colorEqual(page.background.color, "#ff0000"),
               "background item starts " + page.background.color)
        tryVerify(() => Qt.colorEqual(page.eldurCanvas, "#00ff00"), 2000,
                  "canvas stays " + page.eldurCanvas)
        verify(Qt.colorEqual(page.color, "#00ff00"), "window colour " + page.color)
        verify(Qt.colorEqual(page.background.color, "#00ff00"),
               "background item " + page.background.color)
    }
}
}
"###;

#[test]
fn a_script_repaints_the_windows_canvas() {
    if support::no_qt() {
        return;
    }
    let out = eldur_convert::convert(
        &Input {
            html: PAGE.to_owned(),
            url: "/page/index.html".to_owned(),
        },
        &Options::default(),
        &mut NoResources,
    );
    let dir = std::env::temp_dir().join(format!("eldur-canvas-window-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    std::fs::write(dir.join("tst_canvas.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_canvas.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
        out.main_qml().unwrap_or_default()
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    assert!(output.status.success(), "{text}");
}
