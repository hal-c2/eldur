//! Links: a fragment (`href="#id"`) scrolls the page's `Flickable` to its
//! target, as a browser does; any other URL opens outside.

use eldur_dom::NodeId;
use eldur_qml::{Member, Object, Value};

use super::accessible;
use super::controls::js_string;
use super::units::ROOT_ID;
use super::{Emitter, FLICKABLE_ID};

impl Emitter<'_, '_> {
    /// Claims the QML id of an element with HTML id `html_id`, and
    /// remembers it as the target of `#html_id`.
    pub(super) fn claim_html_id(&mut self, html_id: &str) -> String {
        let id = self.ids.claim(html_id);
        self.fragment_target(html_id, &id);
        id
    }

    /// `#html_id` scrolls to the item `qml_id`; the first element with an
    /// id is the target, as in HTML.
    pub(super) fn fragment_target(&mut self, html_id: &str, qml_id: &str) {
        self.fragments
            .entry(html_id.to_owned())
            .or_insert_with(|| qml_id.to_owned());
    }

    /// The statement that follows the link `href`.
    pub(super) fn follow(&mut self, href: &str) -> String {
        if href.starts_with('#') {
            self.fragment_links = true;
            format!("{ROOT_ID}.scrollToFragment({})", js_string(href))
        } else {
            format!("Qt.openUrlExternally({})", js_string(href))
        }
    }

    /// A link with a box of its own has no text run to carry it, so the box
    /// does, and it is the link assistive technology finds.
    pub(super) fn block_link(&mut self, obj: &mut Object, node: NodeId) {
        let Some(href) = self.href(node) else {
            return;
        };
        if obj.type_name == "Text" {
            return;
        }
        self.link_handlers(obj, &href, node);
        self.link_keys(obj, &href, node);
        self.link_accessible(obj, node);
    }

    /// The `<a href>` an atomic inline (an icon) is drawn inside of, through
    /// inline ancestors only: a link with a box of its own carries itself.
    /// A `display: contents` ancestor has no box (CSS Display 3 §2.5), so
    /// the walk goes through it.
    pub(super) fn inline_link(&self, node: NodeId) -> Option<NodeId> {
        self.doc
            .ancestors(node)
            .take_while(|&n| {
                self.styles.computed(n).is_some_and(|c| {
                    matches!(
                        c.style.display,
                        eldur_css::Display::Inline | eldur_css::Display::Contents
                    )
                })
            })
            .find(|&n| self.href(n).is_some())
    }

    /// An atomic inline in a link: the text run carries the link's text, but
    /// not the box, which follows the link when tapped. The first box of a
    /// link is the link assistive technology finds, named as a browser
    /// names it, as a link that is only an icon has nothing else to read.
    /// `item` is the atomic inline's own element, whose `pointer-events`
    /// (inherited from the link unless it sets its own) decides the tap.
    pub(super) fn atomic_link(
        &mut self,
        obj: &mut Object,
        item: Option<NodeId>,
        link: NodeId,
        first: bool,
    ) {
        let Some(href) = self.href(link) else {
            return;
        };
        self.link_handlers(obj, &href, item.unwrap_or(link));
        // One stop in the focus chain per link, as a browser has.
        if first {
            self.link_keys(obj, &href, link);
            self.link_accessible(obj, link);
        }
    }

    fn href(&self, node: NodeId) -> Option<String> {
        let element = self.doc.element(node)?;
        if !element.is_html() || element.local_name() != "a" {
            return None;
        }
        element.attr("href").map(str::to_owned)
    }

    /// The tap and the pointing hand. A box with `pointer-events: none`
    /// gets neither: a click there goes to what is under it, and the cursor
    /// is what that shows (CSS UI 4 §6.2). Its keyboard reach and its role
    /// stay, as they do in a browser.
    fn link_handlers(&mut self, obj: &mut Object, href: &str, node: NodeId) {
        if self
            .styles
            .computed(node)
            .is_some_and(|c| c.style.pointer_events == eldur_css::PointerEvents::None)
        {
            return;
        }
        let follow = self.follow(href);
        // This handler may hear the tap before the one a listener is on.
        let (params, body) = if self.runtime_dom {
            (
                vec!["eventPoint".to_owned()],
                vec![format!(
                    "Eldur.afterTap(eventPoint, function () {{ {follow} }});"
                )],
            )
        } else {
            (Vec::new(), vec![follow])
        };
        let mut tap = Object::new("TapHandler");
        tap.members.push(Member::Handler {
            name: "onTapped".to_owned(),
            params,
            body,
        });
        obj.push_child(tap);
        let mut hover = Object::new("HoverHandler");
        hover.set("cursorShape", Value::expr("Qt.PointingHandCursor"));
        obj.push_child(hover);
    }

    /// A link is a stop in the tab chain, and Return or Enter there follows
    /// it (HTML §6.6.3, "activation behavior"). A negative `tabindex` takes
    /// the link out of the tab chain but not its keys, as a script or a tap
    /// can still focus it (HTML §6.6.3). A page with a runtime has both
    /// already: its tab chain holds the link, and its keys dispatch the
    /// click a listener can prevent, so the box adds nothing there.
    fn link_keys(&mut self, obj: &mut Object, href: &str, link: NodeId) {
        if self.runtime_dom {
            return;
        }
        let follow = self.follow(href);
        let skipped = self
            .doc
            .element(link)
            .and_then(|e| e.attr("tabindex"))
            .and_then(|t| t.trim().parse::<i32>().ok())
            .is_some_and(|i| i < 0);
        if !skipped && obj.get("activeFocusOnTab").is_none() {
            obj.set("activeFocusOnTab", true);
        }
        for name in ["Keys.onReturnPressed", "Keys.onEnterPressed"] {
            obj.members.push(Member::Handler {
                name: name.to_owned(),
                params: Vec::new(),
                body: vec![follow.clone()],
            });
        }
    }

    /// A link's role and name: its ARIA name, else what it reads (AccName
    /// step 2F), visually hidden text included, `aria-hidden` icons not.
    /// The box may be an `aria-hidden` icon that carries the link; the link
    /// is not hidden, so the box is no longer ignored.
    fn link_accessible(&self, obj: &mut Object, link: NodeId) {
        if accessible::hidden(self.doc, self.styles, link) {
            return;
        }
        obj.members.retain(
            |m| !matches!(m, Member::Property { name, .. } if name == "Accessible.ignored"),
        );
        // Else its `title` (step 2I), as Chromium names an icon link.
        let name = accessible::aria_name(self.doc, self.styles, link).unwrap_or_else(|| {
            accessible::content_text(self.doc, self.styles, link, None, accessible::Reading::Read)
        });
        let name = if name.is_empty() {
            self.doc
                .element(link)
                .and_then(|e| e.attr("title"))
                .map(eldur_dom::collapse_whitespace)
                .unwrap_or_default()
        } else {
            name
        };
        obj.set("Accessible.role", Value::expr("Accessible.Link"));
        if !name.is_empty() {
            obj.set("Accessible.name", Value::string(name));
        }
    }

    /// `onLinkActivated` for a `Text` with links, some to `fragments`.
    pub(super) fn link_handler(&mut self, text: &mut Object, fragments: bool) {
        let body = if fragments {
            self.fragment_links = true;
            vec![
                "if (link.startsWith(\"#\"))".to_owned(),
                format!("    {ROOT_ID}.scrollToFragment(link);"),
                "else".to_owned(),
                "    Qt.openUrlExternally(link);".to_owned(),
            ]
        } else {
            vec!["Qt.openUrlExternally(link)".to_owned()]
        };
        // `preventDefault` in a listener on the link, whose tap comes first.
        let body = if self.runtime_dom {
            let mut guarded = vec!["Eldur.afterClick(function () {".to_owned()];
            guarded.extend(body);
            guarded.push("});".to_owned());
            guarded
        } else {
            body
        };
        text.members.push(Member::Handler {
            name: "onLinkActivated".to_owned(),
            params: vec!["link".to_owned()],
            body,
        });
        // Browsers show a pointing hand over a link, and only there.
        let mut hover = Object::new("HoverHandler");
        hover.set(
            "cursorShape",
            Value::expr(
                "parent.linkAt(point.position.x, point.position.y) !== \"\" \
                 ? Qt.PointingHandCursor : Qt.ArrowCursor",
            ),
        );
        text.push_child(hover);
    }

    /// `root.scrollToFragment(link)`: the target's border-box top goes to
    /// the top of the view, clamped to the end of the page; `#` and `#top`
    /// go to the top, and an unknown fragment does nothing (HTML, "scroll
    /// to the fragment"; measured in Chromium). The fragment is looked up
    /// as written, then percent-decoded; a bad escape just fails to match.
    /// `targets` has no prototype, so `#constructor` is not a target.
    pub(super) fn scroll_to_fragment(&self, root: &mut Object) {
        let mut body = vec!["let eldurName = eldurLink.slice(1);".to_owned()];
        if self.fragments.is_empty() {
            body.push("const eldurTargets = Object.create(null);".to_owned());
        } else {
            body.push("const eldurTargets = Object.assign(Object.create(null), {".to_owned());
            let last = self.fragments.len() - 1;
            for (i, (html, qml)) in self.fragments.iter().enumerate() {
                let comma = if i == last { "" } else { "," };
                body.push(format!("    {}: {qml}{comma}", js_string(html)));
            }
            body.push("});".to_owned());
        }
        // Following a fragment moves the focus off what held it.
        body.push(format!("{FLICKABLE_ID}Input.forceActiveFocus();"));
        if self.runtime_dom {
            body.push("Eldur.fragmentFollowed(eldurLink);".to_owned());
        }
        body.push("if (!(eldurName in eldurTargets)) {".to_owned());
        body.push("    try {".to_owned());
        body.push("        eldurName = decodeURIComponent(eldurName);".to_owned());
        body.push("    } catch (e) {".to_owned());
        body.push("        eldurName = null;".to_owned());
        body.push("    }".to_owned());
        body.push("}".to_owned());
        body.push(
            "const eldurTarget = eldurName === null ? undefined : eldurTargets[eldurName];"
                .to_owned(),
        );
        body.push("if (eldurTarget) {".to_owned());
        body.extend(into_view().into_iter().map(|line| format!("    {line}")));
        body.push(
            "} else if (eldurName !== null && (eldurName === \"\" || eldurName.toLowerCase() === \"top\")) {"
                .to_owned(),
        );
        body.push(format!("    {FLICKABLE_ID}.contentY = 0;"));
        body.push("}".to_owned());
        root.members.push(Member::Function {
            name: "scrollToFragment".to_owned(),
            params: vec!["eldurLink".to_owned()],
            body,
        });
    }
}

impl Emitter<'_, '_> {
    /// A page whose URL has a fragment opens scrolled to its target, as a
    /// browser opens it (HTML, "scroll to the fragment"): `#top` and a
    /// fragment that names nothing leave it at the top. The layout places
    /// the target once the page is made and may move it as it settles, so
    /// the page follows the target, and what holds it, until the reader
    /// scrolls: until the view is no longer where it was put.
    pub(super) fn open_at_fragment(&self, root: &mut Object) {
        let Some(fragment) = self.start_fragment.as_deref() else {
            return;
        };
        // Looked up as written, then percent-decoded, as `scrollToFragment`.
        let decoded = crate::images::percent_decoded(fragment);
        let Some(target) = self.fragments.get(fragment).or_else(|| {
            (!decoded.contains('\u{FFFD}'))
                .then(|| self.fragments.get(&decoded))
                .flatten()
        }) else {
            return;
        };
        let mut body = vec![
            format!("const eldurTarget = {target};"),
            "let eldurPut = null;".to_owned(),
            "const eldurFollow = function () {".to_owned(),
            // Moved by the reader: left there for good (NaN equals nothing).
            format!("    if (eldurPut !== null && {FLICKABLE_ID}.contentY !== eldurPut) {{"),
            "        eldurPut = NaN;".to_owned(),
            "        return;".to_owned(),
            "    }".to_owned(),
        ];
        body.extend(into_view().into_iter().map(|line| format!("    {line}")));
        body.extend([
            format!("    eldurPut = {FLICKABLE_ID}.contentY;"),
            "};".to_owned(),
            format!(
                "for (let eldurAt = eldurTarget; eldurAt && eldurAt !== {FLICKABLE_ID}.contentItem; eldurAt = eldurAt.parent)"
            ),
            "    eldurAt.yChanged.connect(eldurFollow);".to_owned(),
            format!("{FLICKABLE_ID}.contentHeightChanged.connect(eldurFollow);"),
            format!("{FLICKABLE_ID}.heightChanged.connect(eldurFollow);"),
            "eldurFollow();".to_owned(),
        ]);
        root.members.push(Member::Function {
            name: "openAtFragment".to_owned(),
            params: Vec::new(),
            body,
        });
        if let Some(flickable) = root.members.iter_mut().find_map(|m| match m {
            Member::Child(c) if c.id.as_deref() == Some(FLICKABLE_ID) => Some(c),
            _ => None,
        }) {
            flickable.set(
                "Component.onCompleted",
                Value::expr(format!("{ROOT_ID}.openAtFragment()")),
            );
        }
    }
}

/// The lines that scroll `eldurTarget` to the top of the view, clamped to
/// the end of the page; a target in a box that scrolls comes into that
/// box's view first.
fn into_view() -> Vec<String> {
    vec![
        format!(
            "for (let eldurAt = eldurTarget.parent; eldurAt && eldurAt !== {FLICKABLE_ID}; eldurAt = eldurAt.parent) {{"
        ),
        "    if (eldurAt instanceof Flickable)".to_owned(),
        "        eldurAt.contentY = Math.max(0, Math.min(eldurTarget.mapToItem(eldurAt.contentItem, 0, 0).y, eldurAt.contentHeight - eldurAt.height));"
            .to_owned(),
        "}".to_owned(),
        format!("const eldurY = eldurTarget.mapToItem({FLICKABLE_ID}.contentItem, 0, 0).y;"),
        format!(
            "{FLICKABLE_ID}.contentY = Math.max(0, Math.min(eldurY, {FLICKABLE_ID}.contentHeight - {FLICKABLE_ID}.height));"
        ),
    ]
}
