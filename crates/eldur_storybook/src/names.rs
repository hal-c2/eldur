//! Names on the merged root: properties for args, signals for actions, and
//! what the root's Qt type already has (§4.3, §4.4).

use crate::qt_types::{CLASSES, EXPORTS};

/// Names never declared as they are, whatever the root's type: the design
/// (§4.3) lists `size` with Qt's own, as Ljós's controls take it.
const ALWAYS_TAKEN: &[&str] = &["size", "color", "visible", "enabled", "font"];

fn class(type_name: &str) -> Option<&'static str> {
    EXPORTS
        .iter()
        .find(|(t, _)| *t == type_name)
        .map(|(_, c)| *c)
}

fn lineage(
    type_name: &str,
) -> Vec<&'static (
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
)> {
    let mut out = Vec::new();
    let mut next = class(type_name);
    while let Some(name) = next {
        let Some(entry) = CLASSES.iter().find(|(n, ..)| *n == name) else {
            break;
        };
        out.push(entry);
        next = (!entry.1.is_empty()).then_some(entry.1);
    }
    out
}

/// Whether the Qt type has a property of this name, inherited ones
/// included. A type the table does not know is taken to be an `Item`.
pub(crate) fn has_property(type_name: &str, name: &str) -> bool {
    let known = if class(type_name).is_some() {
        type_name
    } else {
        "Item"
    };
    lineage(known)
        .iter()
        .any(|(_, _, props, _)| props.contains(&name))
}

/// Whether the table knows the Qt type, so a property can be declared with
/// it and its members checked.
pub(crate) fn is_known(type_name: &str) -> bool {
    class(type_name).is_some()
}

pub(crate) fn has_signal(type_name: &str, name: &str) -> bool {
    lineage(type_name)
        .iter()
        .any(|(_, _, _, signals)| signals.contains(&name))
}

/// Whether objects of the type are Qt Quick items, which take a `Binding`
/// as a child. A type the table does not know is taken to be an `Item`.
pub(crate) fn is_item(type_name: &str) -> bool {
    class(type_name).is_none() || lineage(type_name).iter().any(|(n, ..)| *n == "QQuickItem")
}

/// A Qt Quick Controls control: `enabled` drives its disabled look.
pub(crate) fn is_control(type_name: &str) -> bool {
    lineage(type_name)
        .iter()
        .any(|(n, ..)| *n == "QQuickControl")
}

/// Whether a name on the root would collide with what its type has.
pub(crate) fn taken_on(type_name: &str, name: &str) -> bool {
    ALWAYS_TAKEN.contains(&name)
        || has_property(type_name, name)
        || has_signal(type_name, name)
        || eldur_qml::is_reserved(name)
}

/// The QML name an arg would have before clashes are looked at:
/// `children` is the content (`text` when it is a string), others are made
/// valid lower camel case identifiers.
pub(crate) fn natural_property(arg: &str, is_string: bool) -> String {
    if arg == "children" {
        return if is_string { "text" } else { "content" }.to_owned();
    }
    let id = eldur_qml::sanitize_id(arg);
    id.trim_end_matches('_').to_owned()
}

/// `Button` → `button`, `TextField` → `textField`, `my-thing` → `myThing`.
pub(crate) fn lower_camel(component: &str) -> String {
    let id = eldur_qml::sanitize_id(component);
    let id = id.trim_end_matches('_');
    if id.is_empty() {
        "component".to_owned()
    } else {
        id.to_owned()
    }
}

/// `button` + `size` → `buttonSize`.
pub(crate) fn prefixed(component: &str, name: &str) -> String {
    let mut out = lower_camel(component);
    let mut chars = name.chars();
    if let Some(first) = chars.next() {
        out.extend(first.to_uppercase());
        out.push_str(chars.as_str());
    }
    out
}

/// Verbs a callback is named after (`onClick`) and the past tense a Qt
/// signal is named with (`clicked`).
const PAST: &[(&str, &str)] = &[
    ("Blur", "Blurred"),
    ("Cancel", "Canceled"),
    ("Change", "Changed"),
    ("Check", "Checked"),
    ("Click", "Clicked"),
    ("Close", "Closed"),
    ("Collapse", "Collapsed"),
    ("Dismiss", "Dismissed"),
    ("DoubleClick", "DoubleClicked"),
    ("Expand", "Expanded"),
    ("Focus", "Focused"),
    ("Input", "Input"),
    ("Open", "Opened"),
    ("Press", "Pressed"),
    ("Release", "Released"),
    ("Remove", "Removed"),
    ("Select", "Selected"),
    ("Submit", "Submitted"),
    ("Toggle", "Toggled"),
];

/// `onClick` → `clicked`, `onValueChange` → `valueChanged`, `onFooBar` →
/// `fooBar`, `handler` → `handler`.
pub(crate) fn signal_name(arg: &str) -> String {
    let rest = arg
        .strip_prefix("on")
        .filter(|r| r.starts_with(|c: char| c.is_ascii_uppercase()))
        .unwrap_or(arg);
    let mut rest = rest.to_owned();
    // The longest verb that ends the name, so `DoubleClick` wins over `Click`.
    let mut best: Option<&(&str, &str)> = None;
    for entry in PAST {
        if rest.ends_with(entry.0) && best.is_none_or(|b| entry.0.len() > b.0.len()) {
            best = Some(entry);
        }
    }
    if let Some((verb, past)) = best {
        rest.truncate(rest.len() - verb.len());
        rest.push_str(past);
    }
    let id = eldur_qml::sanitize_id(&rest);
    id.trim_end_matches('_').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_names_follow_qt() {
        assert_eq!(signal_name("onClick"), "clicked");
        assert_eq!(signal_name("onChange"), "changed");
        assert_eq!(signal_name("onValueChange"), "valueChanged");
        assert_eq!(signal_name("onDoubleClick"), "doubleClicked");
        assert_eq!(signal_name("onFooBar"), "fooBar");
        assert_eq!(signal_name("handler"), "handler");
    }

    #[test]
    fn root_types_know_their_members() {
        assert!(has_property("Button", "text"));
        assert!(has_property("Button", "width"));
        assert!(has_signal("Button", "clicked"));
        assert!(!has_signal("Rectangle", "clicked"));
        assert!(has_property("Rectangle", "color"));
        assert!(!has_property("Rectangle", "label"));
        assert!(is_control("Button"));
        assert!(!is_control("Rectangle"));
        assert!(taken_on("Item", "size"));
    }

    #[test]
    fn arg_names() {
        assert_eq!(natural_property("children", true), "text");
        assert_eq!(natural_property("children", false), "content");
        assert_eq!(
            natural_property("backgroundColor", false),
            "backgroundColor"
        );
        assert_eq!(natural_property("aria-label", true), "ariaLabel");
        assert_eq!(prefixed("Button", "size"), "buttonSize");
        assert_eq!(prefixed("TextField", "size"), "textFieldSize");
    }
}
