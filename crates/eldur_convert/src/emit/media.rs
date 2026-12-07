//! `<video>` → a `VideoOutput` fed by a `MediaPlayer`, `<audio>` → a
//! `MediaPlayer` alone (QtMultimedia), each with its `AudioOutput`. The box
//! is sized as CSS sizes a replaced element with no natural size until its
//! metadata comes (CSS 2.2 §10.3.2, §10.6.2): 300×150, or the poster's size.
//!
//! The box says where its parts are, so the runtime's media element plays,
//! pauses and shows a camera through them: `eldurPlayer`, and for a video
//! `eldurVideoOutput` and `eldurPoster`.

use eldur_css::{BoxSizing, ComputedStyle, HtmlDimension, ObjectFit, Size, html_dimension};
use eldur_dom::NodeId;
use eldur_js::TargetKind;
use eldur_qml::{Member, Object, Value};

use super::flow::{Emitted, MarginSet};
use super::image::one_side_box;
use super::units::{fmt_number, number, round};
use super::{Emitter, Target, describe, hint};
use crate::boxes::LayoutBox;

/// The size Chromium gives an `<audio controls>`: its control bar.
const AUDIO_CONTROLS: (f32, f32) = (300.0, 54.0);

impl Emitter<'_, '_> {
    pub(super) fn media_element(
        &mut self,
        b: &LayoutBox<'_>,
        node: NodeId,
        line: Option<u32>,
    ) -> Emitted {
        let style = &*b.style;
        let element = self.doc.element(node).expect("media is an element");
        let video = element.local_name() == "video";
        self.imports.insert("QtMultimedia");
        let what = describe(self.doc, node);
        if element.has_attr("controls") {
            self.diags.warning(
                "html",
                line,
                format!(
                    "{what}: `controls` are not drawn; it plays from its scripts and `autoplay`"
                ),
            );
        }
        let sources = self
            .doc
            .element_children(node)
            .filter_map(|c| self.doc.element(c))
            .filter(|e| e.is_html() && e.local_name() == "source" && e.has_attr("src"))
            .count();
        if !element.has_attr("src") && sources > 1 {
            self.diags.info(
                "html",
                line,
                format!(
                    "{what}: only its first `<source>` is played; the others are not tried when it fails"
                ),
            );
        }
        if self
            .doc
            .element_children(node)
            .filter_map(|c| self.doc.element(c))
            .any(|e| e.is_html() && e.local_name() == "track")
        {
            self.diags.info(
                "html",
                line,
                format!("{what}: `<track>` text (captions, subtitles) is not shown"),
            );
        }

        let insets = self.insets(style, line);
        let (extra_w, extra_h) = match style.box_sizing {
            BoxSizing::ContentBox => (0.0, 0.0),
            BoxSizing::BorderBox => (insets.horizontal(), insets.vertical()),
        };
        let css_px = |s: &Size, extra: f32| match s {
            Size::Length(l) => l.as_px().map(|px| (px - extra).max(0.0)),
            _ => None,
        };
        let width = css_px(&style.width, extra_w);
        let height = css_px(&style.height, extra_h);
        // A video has no natural size until its metadata comes, but its
        // poster's while it shows; an audio's box is its control bar.
        let poster = video.then(|| self.images.get(&node).cloned()).flatten();
        let natural = poster.as_ref().and_then(|p| p.natural);
        let (default_w, default_h) = if video {
            (
                natural.and_then(|n| n.width).unwrap_or(300.0),
                natural.and_then(|n| n.height).unwrap_or(150.0),
            )
        } else {
            AUDIO_CONTROLS
        };
        // `aspect-ratio: auto w / h` from the attributes (HTML §15.4.3): the
        // poster's own ratio first, theirs while there is none.
        let attr_px = |name: &str| match html_dimension(element.attr(name)?)? {
            HtmlDimension::Length(px) if px > 0.0 => Some(px),
            _ => None,
        };
        let attr_ratio = video
            .then(|| Some(attr_px("height")? / attr_px("width")?))
            .flatten();
        let ratio = natural
            .and_then(|n| n.ratio)
            .or(attr_ratio)
            .filter(|r| r.is_finite() && *r > 0.0);
        let (cw, ch) = match (width, height) {
            (Some(w), Some(h)) => (w, h),
            (None, None) => (default_w, default_h),
            _ => one_side_box(width, height, ratio, default_w, default_h)
                .unwrap_or((default_w, default_h)),
        };

        let base = element
            .id()
            .map_or_else(|| hint(self.doc, b), |id| id.to_owned());
        let player_id = self.ids.claim(&format!("{base} player"));
        let mut parts = Vec::new();
        let mut player = Object::new("MediaPlayer").with_id(player_id.clone());
        if let Some(source) = self.media.get(&node) {
            player.set("source", Value::string(source.clone()));
        }
        if element.has_attr("loop") {
            player.set("loops", Value::expr("MediaPlayer.Infinite"));
        }
        let mut audio = Object::new("AudioOutput");
        if element.has_attr("muted") {
            audio.set("muted", true);
        }
        player.set("audioOutput", Value::Object(Box::new(audio)));
        let mut output_id = None;
        if video {
            let id = self.ids.claim(&format!("{base} output"));
            let mut output = Object::new("VideoOutput").with_id(id.clone());
            output.set("anchors.fill", Value::expr("parent"));
            for (name, v) in [
                ("anchors.leftMargin", insets.left),
                ("anchors.rightMargin", insets.right),
                ("anchors.topMargin", insets.top),
                ("anchors.bottomMargin", insets.bottom),
            ] {
                if v != 0.0 {
                    output.set(name, number(v));
                }
            }
            if let Some(mode) = self.video_fill_mode(style, &what, line) {
                output.set("fillMode", Value::expr(mode));
            }
            player.set("videoOutput", Value::expr(id.clone()));
            parts.push(output);
            output_id = Some(id);
        }
        // Played as the page loads when it has a file; a stream a script
        // gives it plays from the runtime, which reads `eldurAutoplay`.
        if element.has_attr("autoplay") && self.media.contains_key(&node) {
            player.set("Component.onCompleted", Value::expr("play()"));
        }
        let mut poster_id = None;
        if let (Some(asset), Some(output)) = (&poster, &output_id) {
            let id = self.ids.claim(&format!("{base} poster"));
            let mut image = Object::new("Image").with_id(id.clone());
            image.set("source", Value::string(asset.source.clone()));
            if style.object_fit == ObjectFit::ScaleDown {
                // Fitted into a box no larger than its own size: contained
                // when it is larger than the output, at its size when not
                // (CSS Images 3 §5.5), which `fillMode` alone would enlarge.
                image.set("anchors.centerIn", Value::expr(output.clone()));
                image.set(
                    "width",
                    Value::expr(format!("Math.min({output}.width, implicitWidth)")),
                );
                image.set(
                    "height",
                    Value::expr(format!("Math.min({output}.height, implicitHeight)")),
                );
            } else {
                image.set("anchors.fill", Value::expr(output.clone()));
            }
            if let Some(mode) = poster_fill_mode(style) {
                image.set("fillMode", Value::expr(mode));
            }
            // Until the first frame: a stopped player that never moved.
            image.set(
                "visible",
                Value::expr(format!(
                    "{player_id}.playbackState === MediaPlayer.StoppedState && {player_id}.position === 0"
                )),
            );
            parts.push(image);
            poster_id = Some(id);
        }
        parts.push(player);

        let mut deco = self.decoration(style, true, line);
        deco.hint = hint(self.doc, b);
        let mut obj = self.wrap_with(style, &deco, true, None, parts, false, line);
        obj.set("implicitWidth", number(cw + insets.horizontal()));
        obj.set("implicitHeight", number(ch + insets.vertical()));
        // Without a poster, the size its metadata gives once it has come:
        // the sides CSS leaves, or the one its ratio derives. The clip's
        // ratio then wins over the attributes' (`aspect-ratio: auto w / h`).
        let percent_width = matches!(&style.width, Size::Length(l) if l.as_px().is_none());
        // A percentage, `max-width` or `min-width` makes the width the
        // layout's: the height follows it through the ratio, as an image's
        // does (a 32×24 clip widened to `min-width: 100px` is 100×75 in
        // Chromium, not 100×24). A zero minimum widens nothing.
        let widens = matches!(&style.min_width, Size::Length(l) if l.as_px() != Some(0.0));
        let follows =
            height.is_none() && (percent_width || widens || !matches!(style.max_width, Size::None));
        let (iw, ih) = (insets.horizontal(), insets.vertical());
        let inner_width = if iw == 0.0 {
            "width".to_owned()
        } else {
            format!("(width - {})", fmt_number(round(iw)))
        };
        let plus = |v: f32| {
            if v == 0.0 {
                String::new()
            } else {
                format!(" + {}", fmt_number(round(v)))
            }
        };
        let mut follows_ratio = ratio
            .filter(|_| follows)
            .map(|r| format!("{inner_width} * {}{}", fmt_number(f64::from(r)), plus(ih)));
        let from_metadata = video && natural.is_none() && self.media.contains_key(&node);
        if from_metadata {
            let natural = "eldurNaturalSize";
            let loaded_or = |then: String, otherwise: String| {
                Value::expr(format!(
                    "{natural}.width > 0 && {natural}.height > 0 ? {then} : {otherwise}"
                ))
            };
            let loaded =
                |then: String, otherwise: f32| loaded_or(then, fmt_number(round(otherwise)));
            let mut set = match (width, height) {
                (None, None) if !percent_width => vec![
                    (
                        "implicitWidth",
                        loaded(format!("{natural}.width{}", plus(iw)), cw + iw),
                    ),
                    (
                        "implicitHeight",
                        loaded(format!("{natural}.height{}", plus(ih)), ch + ih),
                    ),
                ],
                (Some(w), None) => vec![(
                    "implicitHeight",
                    loaded(
                        format!(
                            "{} * {natural}.height / {natural}.width{}",
                            fmt_number(round(w)),
                            plus(ih)
                        ),
                        ch + ih,
                    ),
                )],
                (None, Some(h)) if !percent_width => vec![(
                    "implicitWidth",
                    loaded(
                        format!(
                            "{} * {natural}.width / {natural}.height{}",
                            fmt_number(round(h)),
                            plus(iw)
                        ),
                        cw + iw,
                    ),
                )],
                _ => Vec::new(),
            };
            if follows {
                set.push((
                    "Layout.preferredHeight",
                    loaded_or(
                        format!(
                            "{inner_width} * {natural}.height / {natural}.width{}",
                            plus(ih)
                        ),
                        follows_ratio
                            .take()
                            .unwrap_or_else(|| fmt_number(round(ch + ih))),
                    ),
                ));
            }
            if !set.is_empty() {
                obj.members.insert(
                    0,
                    Member::PropertyDecl {
                        ty: "size".to_owned(),
                        name: natural.to_owned(),
                        value: Some(Value::expr(format!(
                            "{player_id}.metaData.value(MediaMetaData.Resolution) ?? Qt.size(0, 0)"
                        ))),
                        readonly: true,
                        required: false,
                    },
                );
                for (name, value) in set {
                    obj.set(name, value);
                }
            }
        }
        if let Some(expr) = follows_ratio {
            obj.set("Layout.preferredHeight", Value::expr(expr));
        }
        let mut decls = vec![readonly_var("eldurPlayer", &player_id)];
        if let Some(id) = &output_id {
            decls.push(readonly_var("eldurVideoOutput", id));
        }
        if let Some(id) = &poster_id {
            decls.push(readonly_var("eldurPoster", id));
        }
        if element.has_attr("autoplay") {
            decls.push(Member::PropertyDecl {
                ty: "bool".to_owned(),
                name: "eldurAutoplay".to_owned(),
                value: Some(Value::Bool(true)),
                readonly: true,
                required: false,
            });
        }
        obj.members.splice(0..0, decls);
        let qml_id = match element.id() {
            Some(id) => self.claim_html_id(id),
            None => self.ids.claim(&format!("{base} media")),
        };
        obj.id = Some(qml_id.clone());
        if self.wanted.contains(&node) {
            if let Some(id) = element.id() {
                obj.set("objectName", Value::String(id.to_owned()));
            }
            self.targets.insert(
                node,
                Target {
                    qml_id,
                    kind: TargetKind::Media,
                },
            );
        }
        self.visibility(&mut obj, style);
        let mt = self.vertical_margin(&style.margin.top, line);
        let mb = self.vertical_margin(&style.margin.bottom, line);
        Emitted {
            obj,
            top: MarginSet::of(mt),
            bottom: MarginSet::of(mb),
            collapse_through: false,
            top_cases: None,
            bottom_cases: None,
        }
    }

    /// `object-fit` as `VideoOutput.fillMode` (CSS Images 3 §5.5); the
    /// output's default is `contain`'s.
    fn video_fill_mode(
        &mut self,
        style: &ComputedStyle,
        what: &str,
        line: Option<u32>,
    ) -> Option<&'static str> {
        match style.object_fit {
            ObjectFit::Contain => None,
            ObjectFit::Fill => Some("VideoOutput.Stretch"),
            ObjectFit::Cover => Some("VideoOutput.PreserveAspectCrop"),
            ObjectFit::None | ObjectFit::ScaleDown => {
                self.diags.info(
                    "html",
                    line,
                    format!(
                        "{what}: `object-fit: none` and `scale-down` have no `VideoOutput` mode; the frame is contained"
                    ),
                );
                None
            }
        }
    }
}

/// `object-fit` as the poster `Image`'s `fillMode`, which contains it too.
fn poster_fill_mode(style: &ComputedStyle) -> Option<&'static str> {
    match style.object_fit {
        ObjectFit::Fill => None,
        ObjectFit::Cover => Some("Image.PreserveAspectCrop"),
        ObjectFit::None => Some("Image.Pad"),
        ObjectFit::Contain | ObjectFit::ScaleDown => Some("Image.PreserveAspectFit"),
    }
}

fn readonly_var(name: &str, id: &str) -> Member {
    Member::PropertyDecl {
        ty: "var".to_owned(),
        name: name.to_owned(),
        value: Some(Value::expr(id.to_owned())),
        readonly: true,
        required: false,
    }
}
