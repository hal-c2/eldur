//! `tests/corpus/84-font-face/box.ttf`, which the corpus case and the Chromium
//! recording of `font_face_e2e.rs` load, is the font `support/box_font.rs`
//! writes. `ELDUR_WRITE_BOX_FONT=1` writes it again after a change there.

#[path = "support/box_font.rs"]
mod box_font;

use std::path::Path;

#[test]
fn the_corpus_box_font_is_the_one_the_tests_write() {
    let file =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/84-font-face/box.ttf");
    let font = box_font::ttf();
    if std::env::var_os("ELDUR_WRITE_BOX_FONT").is_some() {
        std::fs::write(&file, &font).expect("write box.ttf");
    }
    let committed = std::fs::read(&file).expect("tests/corpus/84-font-face/box.ttf");
    assert!(
        committed == font,
        "box.ttf differs from support/box_font.rs; run with ELDUR_WRITE_BOX_FONT=1"
    );
}
