//! Where two border sides meet on a square corner they are cut on the
//! diagonal, and each pixel the cut runs through goes wholly to one side, as
//! in Acid2's reference rendering (its nose is two such boxes: a black bottom
//! between yellow sides over a black top between yellow sides). A pixel the
//! cut halves takes the colour of its upper half: the bottom triangle's rows
//! are 0, 2, … 22 pixels wide and the top triangle's 24, 22, … 2.

mod support;

use eldur_convert::{Input, NoResources, Options, RootKind};

const PAGE: &str = r###"<!DOCTYPE html><html><head><style>
body{margin:0;background:#ff0}
div{margin-left:10px;width:0;height:0;border-width:12px}
#up{margin-top:10px;border-style:none solid solid;border-color:red #ff0 #000 #ff0}
#down{border-style:solid solid none;border-color:#000 #ff0}
</style></head><body><div id="up"></div><div id="down"></div></body></html>"###;

const TEST: &str = r###"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "BorderJoins"
    when: windowShown

    function ink(image, x, y) {
        const c = image.pixel(x, y)
        if (c.r > 0.99 && c.g > 0.99 && c.b < 0.01)
            return "."
        if (c.r < 0.01 && c.g < 0.01 && c.b < 0.01)
            return "#"
        return "?"
    }

    function test_a_cut_pixel_goes_to_one_side() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        wait(100)
        const image = grabImage(page)
        const rows = []
        for (let y = 10; y < 34; ++y) {
            let row = ""
            for (let x = 10; x < 34; ++x)
                row += ink(image, x, y)
            rows.push(row)
        }
        compare(rows.join("\n"), EXPECT.join("\n"))
    }
}
}
"###;

/// The rows of the two triangles, 24 pixels wide each.
fn expected() -> Vec<String> {
    let row = |black: usize| {
        let side = (24 - black) / 2;
        format!(
            "{}{}{}",
            ".".repeat(side),
            "#".repeat(black),
            ".".repeat(side)
        )
    };
    let up = (0..12).map(|y| row(2 * y));
    let down = (0..12).map(|y| row(24 - 2 * y));
    up.chain(down).collect()
}

#[test]
fn a_pixel_the_corner_cut_runs_through_goes_to_one_side() {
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
            url: "/page/index.html".to_owned(),
        },
        &options,
        &mut NoResources,
    );
    let dir = std::env::temp_dir().join(format!("eldur-border-joins-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    let expect = serde_json::to_string(&expected()).expect("rows as JSON");
    std::fs::write(dir.join("tst_joins.qml"), TEST.replace("EXPECT", &expect)).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_joins.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .env("QT_QUICK_BACKEND", "software")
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
