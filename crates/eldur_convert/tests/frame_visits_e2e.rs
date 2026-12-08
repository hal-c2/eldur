//! A URL a frame navigates to is visited, as the runtime draws links to it
//! (its `_visitedUrls`: the page's own URL and each a frame or an object of
//! it has loaded), each when the frame loads it: the URL of the document a
//! frame loaded, not the one a script of that document sends the frame on to
//! as it loads, which is visited when that load comes. What is drawn is the
//! runtime's, so the test reads it from the page's root, where the page's
//! scripts cannot: their `getComputedStyle` is of the world where no link is
//! visited (Selectors 4 §8.2).
//!
//! The lines are the ones given. Chromium 158.0.8127.18 (Playwright's full
//! Chromium, a persistent profile, `--disable-gpu`, pages served over http,
//! loaded, a link to the page clicked and the page loaded again) draws a link
//! to its own page visited and none of the links to what its frames loaded,
//! found or not, nor to where a frame's script sent it: it keeps no frame's
//! load as a visit. The runtime does, as Acid3's #linktest needs
//! (`visited_links_e2e`).

mod support;

use std::collections::HashMap;

use eldur_convert::{Input, Options, Resource, Resources, RootKind, convert};

/// The frames' documents, by name; nothing else is found.
struct Pages(HashMap<&'static str, &'static str>);

impl Resources for Pages {
    fn read(&mut self, url: &str, _base: &str) -> Option<Resource> {
        let name = url.split(['?', '#']).next().unwrap_or(url);
        self.0.get(name).map(|html| Resource {
            resolved: name.to_owned(),
            bytes: html.as_bytes().to_vec(),
        })
    }
}

/// A page of inline links, one to each of `hrefs`, and a frame for each of
/// `frames`; it counts its frames' loads.
fn page(hrefs: &[&str], frames: &[&str]) -> String {
    let quoted = |list: &[&str]| {
        list.iter()
            .map(|s| format!("\"{s}\""))
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        r##"<!doctype html><html><head><meta charset="utf-8"><style>
body{{margin:0;font:16px/20px sans-serif}}
a{{color:rgb(0,0,255)}}
a:visited{{color:rgb(255,0,0);background-color:rgb(0,128,0)}}
iframe{{width:10px;height:10px;border:0}}
</style></head><body><p id="p"></p>
<script>
// Inline links, which the runtime draws from the style it gives them.
var links = [{hrefs}].map(function (href) {{
  var a = document.createElement("a");
  a.href = href;
  a.textContent = href;
  document.getElementById("p").appendChild(a);
  return a;
}});
var loads = 0;
function frame() {{
  var f = document.createElement("iframe");
  f.onload = function () {{ loads++; }};
  document.body.appendChild(f);
  return f;
}}
{frames}
function framesLoaded() {{ return loads; }}
function read() {{
  return links.map(function (a) {{ return getComputedStyle(a).color; }}).join(" ");
}}
</script></body></html>"##,
        hrefs = quoted(hrefs),
        frames = frames
            .iter()
            .map(|src| format!("frame().src = \"{src}\";"))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// Runs the page in qmltestrunner once its frames have loaded `loads`
/// times, and checks that each link, by its index, is drawn visited or not
/// as `visited` says, and that the page's script reads none as visited.
fn check(hrefs: &[&str], frames: &[&str], loads: u32, visited: &[bool]) {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let mut pages = Pages(HashMap::from([
        (
            "_loaded.html",
            "<!doctype html><title>Loaded</title><p>loaded</p>",
        ),
        // An HTML frame's scripts do not run; an XHTML one's do
        // (scripts/frames.rs), as they load.
        (
            "_sender.xhtml",
            "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>Sender</title></head>\
             <body><p>sender</p><script type=\"text/javascript\">\
             window.frameElement.src = \"_nowhere.html\";</script></body></html>",
        ),
    ]));
    let out = convert(
        &Input {
            html: page(hrefs, frames),
            url: "page.html".to_owned(),
        },
        &options,
        &mut pages,
    );
    let dir = std::env::temp_dir().join(format!(
        "eldur-frame-visits-{}-{}",
        std::process::id(),
        hrefs.join("-").replace('.', "_")
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    for file in &out.files {
        std::fs::write(dir.join(&file.path), &file.contents).expect("write output");
    }
    // A test can only reach the page's functions, and the style the runtime
    // draws a link with, through the page's root.
    let main = dir.join("Main.qml");
    let main_text = std::fs::read_to_string(&main).expect("Main.qml");
    // The runtime is a library, so the root's import of it is the page's.
    let import = "import \"eldur_runtime.js\" as Eldur";
    let main_text = if main_text.contains(import) {
        main_text
    } else {
        main_text.replacen(
            "import \"page.js\" as Page",
            &format!("import \"page.js\" as Page\n{import}"),
            1,
        )
    };
    let at = main_text.rfind('}').expect("root object");
    let hooks = "    function callForTest(name) { return Page[name](); }\n\
                 function drawnForTest(i) { const s = Eldur._vStyle(Eldur._unwrap(Page.links[i])); return s.color + ' ' + s.bg; }\n";
    std::fs::write(
        &main,
        format!("{}{hooks}{}", &main_text[..at], &main_text[at..]),
    )
    .expect("write");
    let want = visited
        .iter()
        .map(|v| if *v { "visited" } else { "unvisited" })
        .collect::<Vec<_>>()
        .join(", ");
    let test = format!(
        r##"
import QtQuick
import QtTest

Item {{
    id: host
    width: 800
    height: 600

TestCase {{
    name: "FrameVisits"
    when: windowShown

    function test_frame_visits() {{
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, {{ width: 800, height: 600 }})
        waitForRendering(page)
        const unvisited = "rgb(0, 0, 255) rgba(0, 0, 0, 0)"
        const visited = "rgb(255, 0, 0) rgb(0, 128, 0)"
        tryVerify(() => page.callForTest("framesLoaded") === {loads}, 3000, "frames loaded")
        wait(100)
        const want = [{want}]
        for (let i = 0; i < want.length; ++i)
            compare(page.drawnForTest(i), want[i], "link " + i)
        compare(page.callForTest("read"), want.map(() => "rgb(0, 0, 255)").join(" "))
    }}
}}
}}
"##
    );
    std::fs::write(dir.join("tst_frame_visits.qml"), test).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_frame_visits.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    assert!(output.status.success(), "{text}");
    assert!(!text.contains("eldur:"), "{text}");
    assert!(!text.contains("Warning:"), "{text}");
}

#[test]
fn loaded_frame_visits_its_url() {
    // An inline link is drawn anew, in the visited colours, once a frame has
    // loaded its URL; one to a URL nothing loaded keeps its own.
    check(
        &["_loaded.html", "_elsewhere.html"],
        &["_loaded.html"],
        1,
        &[true, false],
    );
}

#[test]
fn sent_frame_visits_what_it_loaded() {
    // The sender's script sends its frame on as the sender loads, so the
    // frame fires load twice: for the sender's document, whose URL is visited
    // then, and for the URL it was sent to, which is visited once the frame
    // has navigated to it (the converter read no document there; as Acid3's
    // #linktest needs, `visited_links_e2e`, the navigation is what counts).
    check(
        &["_sender.xhtml", "_nowhere.html"],
        &["_sender.xhtml"],
        2,
        &[true, true],
    );
}
