//! `<video>`, `<audio>`, `navigator.mediaDevices` and `MediaStream`: what a
//! script reads and hears from them, measured against Chromium.
//!
//! Each page in `tests/media/` is converted and run through qmltestrunner;
//! what its script logged (lines starting `MD `) is compared with what
//! Chromium logged, recorded in `tests/media/chromium.json` by
//! `node crates/eldur_convert/tests/media/gen.mjs`. Every page says it has
//! finished by making `#mddone`. A QML warning or an uncaught script error
//! fails the page, but for one `SAYS` lists, which it must give. The device
//! lists are the machine's own: the pages log their shape, and what a
//! missing camera gives only where there is none.

mod support;

use std::path::{Path, PathBuf};

use eldur_convert::{Input, Options, Resource, Resources, RootKind};

const TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "Media"
    when: windowShown

    function named(item, name) {
        if (item.objectName === name)
            return true
        for (const kid of item.children) {
            if (named(kid, name))
                return true
        }
        return false
    }

    function test_page() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        tryVerify(() => named(page, "mddone"), 30000, "the page's steps ran")
    }
}
}
"##;

fn here() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/media")
}

/// The files next to the pages.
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

/// What Eldur must say on a page, where it does not do what Chromium does:
/// each is a warning the page has to give, and only these are allowed.
const SAYS: &[(&str, &str)] = &[("scripts", "eldur: a <script> a script makes is not run")];

/// Runs one page; `Err` says how its log differs from Chromium's.
fn run(name: &str, html: &str, want: &[&str]) -> Result<(), String> {
    let says: Vec<&str> = SAYS
        .iter()
        .filter(|(n, _)| *n == name)
        .map(|(_, w)| *w)
        .collect();
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let out = eldur_convert::convert(
        &Input {
            html: html.to_owned(),
            url: here()
                .join(format!("{name}.html"))
                .to_string_lossy()
                .into_owned(),
        },
        &options,
        &mut Files,
    );
    let dir = std::env::temp_dir().join(format!("eldur-media-{name}-{}", std::process::id()));
    for file in &out.files {
        let path = dir.join(&file.path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("temp dir");
        std::fs::write(path, &file.contents).expect("write output");
    }
    std::fs::write(dir.join("tst_media.qml"), TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_media.qml"))
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .expect("run qmltestrunner");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
    let mut problems: Vec<String> = support::problem_lines(&text, |l| {
        !l.contains("MD ")
            && !says.iter().any(|w| l.contains(w))
            && (l.contains("FAIL!")
                || l.contains("Warning:")
                || l.contains("QWARN")
                || l.contains("Error:"))
    });
    if !output.status.success() {
        problems.push(format!("qmltestrunner exited with {}", output.status));
    }
    for w in &says {
        if !text.contains(w) {
            problems.push(format!("Eldur did not say: {w}"));
        }
    }
    let mut logged: Vec<String> = text
        .lines()
        .filter_map(|l| l.find("MD ").map(|at| l[at..].to_owned()))
        .collect();
    // Lines a page marks `MD ~` are what the machine's devices decide, which
    // `MD ~cameras` says: they are compared only when Chromium's machine had
    // what this one has, and left out of both logs when not.
    let cameras = |l: &&str| l.starts_with("MD ~cameras ");
    let mut want = want.to_vec();
    if logged.iter().map(String::as_str).find(cameras) != want.iter().copied().find(cameras) {
        logged.retain(|l| !l.starts_with("MD ~"));
        want.retain(|l| !l.starts_with("MD ~"));
    }
    for i in 0..logged.len().max(want.len()) {
        let (got, chromium) = (logged.get(i), want.get(i));
        if got.map(String::as_str) != chromium.copied() {
            problems.push(format!(
                "line {i}\n    got      {}\n    Chromium {}",
                got.map_or("(nothing)", String::as_str),
                chromium.unwrap_or(&"(nothing)"),
            ));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!("{name}:\n  {}", problems.join("\n  ")))
    }
}

fn page(name: &str) -> Result<(), String> {
    let chromium: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(here().join("chromium.json")).expect("chromium.json"),
    )
    .expect("chromium.json");
    let want: Vec<&str> = chromium[name]
        .as_array()
        .expect("a log for the page")
        .iter()
        .map(|l| l.as_str().expect("a line"))
        .collect();
    let html = std::fs::read_to_string(here().join(format!("{name}.html"))).expect("page");
    run(name, &html, &want)
}

#[test]
fn a_media_elements_api_reads_as_in_chromium() {
    if support::no_qt() {
        return;
    }
    page("elements").unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn media_devices_answer_as_in_chromium() {
    if support::no_qt() {
        return;
    }
    page("devices").unwrap_or_else(|e| panic!("{e}"));
}

/// The play a load's autoplay starts is no page's promise: interrupting it is
/// no unhandled rejection (a report there is an `Error:` line, which fails
/// the page).
#[test]
fn an_interrupted_autoplay_is_no_unhandled_rejection() {
    if support::no_qt() {
        return;
    }
    page("autoplay").unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn a_video_plays_to_its_end_with_chromiums_events() {
    if support::no_qt() {
        return;
    }
    page("playback").unwrap_or_else(|e| panic!("{e}"));
}

/// Chromium, `getBoundingClientRect()` at 1280×800, of `media/sizes.html`.
const SIZES_TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "MediaSizes"
    when: windowShown

    property var page
    function box(name) {
        const item = findChild(page, name)
        verify(item, name)
        const p = item.mapToItem(page, 0, 0)
        return [p.x, p.y, item.width, item.height]
    }
    function compareBox(name, expected) {
        const b = box(name)
        compare([b[0], b[2], b[3]], [expected[0], expected[2], expected[3]], name)
        fuzzyCompare(b[1], expected[1], 1.5, name + " y")
    }

    function init() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
    }

    function test_sizes() {
        compareBox("sample", [0, 0, 600, 150])
        compareBox("plain", [0, 170, 300, 150])
        compareBox("wide", [0, 320, 200, 150])
        compareBox("low", [0, 470, 300, 100])
        compareBox("ratio", [0, 570, 300, 225])
        compareBox("bar", [0, 795, 300, 54])
        const silent = findChild(page, "silent")
        verify(!silent || !silent.visible, "an audio without controls has no box")
        compareBox("framed", [0, 849, 314, 164])
        compareBox("posted", [0, 1013, 40, 20])
        compareBox("posted-wide", [0, 1033, 100, 50])
        compareBox("after", [0, 1083, 1280, 10])
        // An inline-block label of a fixed width, as the samples' selects have.
        const label = box("label")
        compare([label[0], label[2]], [0, 192], "label")
        fuzzyCompare(label[1], 1093, 1.5, "label y")
        fuzzyCompare(label[3], 18, 1, "label height")
        compare(box("pick")[0], 192, "pick x")
        // An inline video's percentage width stops at its `max-width`.
        compareBox("capped", [0, 1112, 250, 150])
    }
}
}
"##;

/// A media element's box is a replaced element's with no natural size until
/// its metadata comes: 300×150, its poster's, or its attributes' ratio; an
/// `<audio controls>` is its control bar.
#[test]
fn media_boxes_are_sized_as_in_chromium() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let html = std::fs::read_to_string(here().join("sizes.html")).expect("page");
    let out = eldur_convert::convert(
        &Input {
            html,
            url: here().join("sizes.html").to_string_lossy().into_owned(),
        },
        &options,
        &mut Files,
    );
    let dir = std::env::temp_dir().join(format!("eldur-media-sizes-{}", std::process::id()));
    for file in &out.files {
        let path = dir.join(&file.path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("temp dir");
        std::fs::write(path, &file.contents).expect("write output");
    }
    std::fs::write(dir.join("tst_media_sizes.qml"), SIZES_TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_media_sizes.qml"))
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

/// Chromium's painting of `media/poster.html` at 1280×800: the 40×20
/// poster at its own size, centred, under `object-fit: scale-down`
/// (130–169 × 65–84 of the 300×150 box), and filling the box under
/// `contain`, its ratio the box's.
const POSTER_TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "MediaPoster"
    when: windowShown

    function painted(page, name, inside, outside) {
        const video = findChild(page, name)
        verify(video, name)
        const shot = grabImage(video)
        for (const [x, y] of inside) {
            verify(Qt.colorEqual(shot.pixel(x, y), "#cc6600"), `${name}: poster at ${x},${y}: ${shot.pixel(x, y)}`)
        }
        for (const [x, y] of outside) {
            verify(Qt.colorEqual(shot.pixel(x, y), "#222222"), `${name}: background at ${x},${y}: ${shot.pixel(x, y)}`)
        }
    }

    function test_posters() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        painted(page, "down", [[131, 66], [168, 83], [150, 75]],
                [[128, 75], [171, 75], [150, 63], [150, 86], [10, 10]])
        painted(page, "contained", [[2, 2], [297, 147], [150, 75]], [])
    }
}
}
"##;

/// A poster is drawn as `object-fit` says: `scale-down` does not enlarge
/// one that fits.
#[test]
fn a_poster_is_fitted_as_in_chromium() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let html = std::fs::read_to_string(here().join("poster.html")).expect("page");
    let out = eldur_convert::convert(
        &Input {
            html,
            url: here().join("poster.html").to_string_lossy().into_owned(),
        },
        &options,
        &mut Files,
    );
    let dir = std::env::temp_dir().join(format!("eldur-media-poster-{}", std::process::id()));
    for file in &out.files {
        let path = dir.join(&file.path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("temp dir");
        std::fs::write(path, &file.contents).expect("write output");
    }
    std::fs::write(dir.join("tst_media_poster.qml"), POSTER_TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_media_poster.qml"))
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

/// Chromium, `getBoundingClientRect()` of `media/natural.html` at 1280×800:
/// 300×150 (or 100×150) until the 32×24 clip's metadata comes, then its
/// size, the insets around it, or the side its ratio gives the other: a
/// percentage or `max-width` width's height too, and the clip's ratio over
/// the `width`/`height` attributes' (`aspect-ratio: auto w / h`).
const NATURAL_TEST: &str = r##"
import QtQuick
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "MediaNatural"
    when: windowShown

    function test_natural() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        for (const [name, w, h] of [["bare", 32, 24], ["framed", 46, 38], ["wide", 100, 75],
                                    ["half", 640, 480], ["framed-half", 334, 254], ["capped", 16, 12],
                                    ["square-wide", 100, 75], ["square-tall", 64, 48]]) {
            const video = findChild(page, name)
            verify(video, name)
            tryCompare(video, "width", w, 10000, name + " width")
            tryCompare(video, "height", h, 10000, name + " height")
        }
    }
}
}
"##;

/// A video with no poster and no size of its own takes its clip's once its
/// metadata comes.
#[test]
fn a_video_takes_its_clip_s_size_as_in_chromium() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let html = std::fs::read_to_string(here().join("natural.html")).expect("page");
    let out = eldur_convert::convert(
        &Input {
            html,
            url: here().join("natural.html").to_string_lossy().into_owned(),
        },
        &options,
        &mut Files,
    );
    let dir = std::env::temp_dir().join(format!("eldur-media-natural-{}", std::process::id()));
    for file in &out.files {
        let path = dir.join(&file.path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("temp dir");
        std::fs::write(path, &file.contents).expect("write output");
    }
    std::fs::write(dir.join("tst_media_natural.qml"), NATURAL_TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_media_natural.qml"))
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

/// The page's own `<script>` elements are elements a script finds, as the
/// samples' analytics snippet does to put its own before the first; one a
/// script makes is not run, and says so as a file that failed to load.
#[test]
fn a_pages_scripts_are_elements_as_in_chromium() {
    if support::no_qt() {
        return;
    }
    page("scripts").unwrap_or_else(|e| panic!("{e}"));
}

/// What `media/hidden.html` does in Chromium: the `<audio>` without
/// `controls` (`display: none` by the UA sheet) and the `display: none`
/// video play as the page loads, as `display` does not stop media.
const HIDDEN_TEST: &str = r##"
import QtQuick
import QtMultimedia
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "MediaHidden"
    when: windowShown

    // EndOfMedia (6), or the position at a known duration: Qt's player
    // without a video output (an `<audio>`) plays the video-only clip to
    // its end but stays BufferingMedia there. InvalidMedia (7) has neither.
    function playedToItsEnd(player) {
        return player.mediaStatus === MediaPlayer.EndOfMedia
            || (player.duration > 0 && player.position >= player.duration)
    }

    function test_hidden_media_plays() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        for (const name of ["bg", "off"]) {
            const media = findChild(page, name)
            verify(media, name + " is kept")
            verify(!media.visible, name + " is not shown")
            const player = media.eldurPlayer
            verify(player, name + " has its player")
            // The clip is half a second: it plays to its end, which a file
            // Qt cannot play (InvalidMedia) never reaches; the error is read
            // once playback has settled.
            tryVerify(() => playedToItsEnd(player), 10000, name + " plays to its end")
            compare(player.error, MediaPlayer.NoError, name + ": " + player.errorString)
        }
    }
}
}
"##;

/// A `display: none` media element with a source still plays: a page without
/// scripts keeps a player for it, which shows nothing.
#[test]
fn hidden_media_plays_as_in_chromium() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let html = std::fs::read_to_string(here().join("hidden.html")).expect("page");
    let out = eldur_convert::convert(
        &Input {
            html,
            url: here().join("hidden.html").to_string_lossy().into_owned(),
        },
        &options,
        &mut Files,
    );
    let dir = std::env::temp_dir().join(format!("eldur-media-hidden-{}", std::process::id()));
    for file in &out.files {
        let path = dir.join(&file.path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("temp dir");
        std::fs::write(path, &file.contents).expect("write output");
    }
    std::fs::write(dir.join("tst_media_hidden.qml"), HIDDEN_TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_media_hidden.qml"))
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

/// A fetched page's media, played from the copies its resolver made: a
/// player that read the web itself would apply none of the resolver's rules.
const FETCHED_TEST: &str = r##"
import QtQuick
import QtMultimedia
import QtTest

Item {
    id: host
    width: 1280
    height: 800

TestCase {
    name: "MediaFetched"
    when: windowShown

    // EndOfMedia (6), or the position at a known duration: Qt's player
    // without a video output (an `<audio>`) plays the video-only clip to
    // its end but stays BufferingMedia there. InvalidMedia (7) has neither.
    function playedToItsEnd(player) {
        return player.mediaStatus === MediaPlayer.EndOfMedia
            || (player.duration > 0 && player.position >= player.duration)
    }

    // The page has no script, so its elements are not named: each media
    // element is the item that says where its player is.
    function players(item, found) {
        if (item.eldurPlayer)
            found.push(item.eldurPlayer)
        for (const kid of item.children)
            players(kid, found)
        return found
    }

    function test_copies_play() {
        const component = Qt.createComponent("Main.qml")
        verify(component.status === Component.Ready, component.errorString())
        const page = createTemporaryObject(component, host, { width: 1280, height: 800 })
        waitForRendering(page)
        const found = players(page, [])
        compare(found.length, 2, "the video and the audio")
        for (const [i, player] of found.entries()) {
            const name = ["movie", "sound"][i]
            const source = player.source.toString()
            verify(source === "assets/media/clip.webm",
                   name + " plays the copy: " + source)
            // The clip is half a second: it plays to its end, which a file
            // Qt cannot play (InvalidMedia) never reaches; the error is read
            // once playback has settled.
            tryVerify(() => playedToItsEnd(player), 10000, name + " plays to its end")
            compare(player.error, MediaPlayer.NoError, name + ": " + player.errorString)
        }
    }
}
}
"##;

/// A resolver that fetches the web and copies media, as `eldur_fetch` does
/// for a public page: it serves `clip.webm` as the page's neighbour.
struct Fetched;

impl Resources for Fetched {
    fn read(&mut self, url: &str, base: &str) -> Option<Resource> {
        let at = url::Url::parse(base).ok()?.join(url).ok()?;
        if at.as_str() != "https://example.org/media/clip.webm" {
            return None;
        }
        Some(Resource {
            resolved: at.to_string(),
            bytes: std::fs::read(here().join("clip.webm")).ok()?,
        })
    }

    fn fetches_web(&self) -> bool {
        true
    }

    fn copies_media(&self, _url: &str) -> bool {
        true
    }

    fn stream(&mut self, url: &str) -> Option<String> {
        panic!("{url} is copied, not streamed");
    }
}

#[test]
fn a_fetched_page_s_media_plays_from_its_copy() {
    if support::no_qt() {
        return;
    }
    let options = Options {
        root: RootKind::Item,
        ..Options::default()
    };
    let html = std::fs::read_to_string(here().join("fetched.html")).expect("page");
    let out = eldur_convert::convert(
        &Input {
            html,
            url: "https://example.org/media/fetched.html".to_owned(),
        },
        &options,
        &mut Fetched,
    );
    let main = out.main_qml().expect("Main.qml");
    assert!(!main.contains("example.org"), "{main}");
    let dir = std::env::temp_dir().join(format!("eldur-media-fetched-{}", std::process::id()));
    for file in &out.files {
        let path = dir.join(&file.path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("temp dir");
        std::fs::write(path, &file.contents).expect("write output");
    }
    std::fs::write(dir.join("tst_media_fetched.qml"), FETCHED_TEST).expect("write test");
    let output = support::qmltestrunner()
        .args(["-platform", "offscreen", "-input"])
        .arg(dir.join("tst_media_fetched.qml"))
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
