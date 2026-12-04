//! The user-agent rules of `<video>` and `<audio>` (HTML §15.3.1, §15.4.1),
//! as Chromium computes them: an `<audio>` without `controls` has no box,
//! even against an author rule, and a video's content is contained. A
//! video's `width` and `height` attributes are hints as an `<img>`'s are
//! (§15.4.3).

use eldur_css::{
    Display, Length, LengthPercentage, ObjectFit, Size, StylesheetLoader, Viewport,
    collect_stylesheets, compute_styles,
};
use eldur_dom::Document;

struct NoSheets;

impl StylesheetLoader for NoSheets {
    fn load(&mut self, _href: &str) -> Option<eldur_css::LoadedSheet> {
        None
    }
}

const PAGE: &str = r#"<!DOCTYPE html>
<style>
  audio { display: block; }
</style>
<audio id="silent"></audio>
<audio id="shown" controls></audio>
<video id="video"></video>
<img id="img">
<video id="hinted" width="200" height="50%"></video>
<video id="ruled" width="200" height="100" style="width:auto"></video>
"#;

fn computed(id: &str) -> eldur_css::ComputedStyle {
    let doc = Document::parse(PAGE);
    let viewport = Viewport::default();
    let (sheets, _) = collect_stylesheets(&doc, &mut NoSheets, &viewport);
    let styles = compute_styles(&doc, &sheets, &viewport);
    let node = doc.element_by_id(id).expect(id);
    styles.computed(node).expect("computed").style.clone()
}

#[test]
fn audio_without_controls_has_no_box_even_against_an_author_rule() {
    assert_eq!(computed("silent").display, Display::None);
    assert_eq!(computed("shown").display, Display::Block);
}

#[test]
fn a_video_contains_its_content_and_an_image_fills_its_box() {
    assert_eq!(computed("video").object_fit, ObjectFit::Contain);
    assert_eq!(computed("video").display, Display::Inline);
    assert_eq!(computed("img").object_fit, ObjectFit::Fill);
}

#[test]
fn a_videos_width_and_height_attributes_are_hints() {
    let hinted = computed("hinted");
    assert_eq!(hinted.width, Size::Length(Length::px(200.0)));
    assert_eq!(
        hinted.height,
        Size::Length(Length::Linear(LengthPercentage::percent(50.0)))
    );
    let ruled = computed("ruled");
    assert_eq!(ruled.width, Size::Auto);
    assert_eq!(ruled.height, Size::Length(Length::px(100.0)));
}
