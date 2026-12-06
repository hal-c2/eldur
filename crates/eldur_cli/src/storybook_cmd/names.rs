//! QML type names for components and stories.

use std::collections::HashSet;

use super::reserved::RESERVED;

/// `raw` as a QML type name: its runs of ASCII letters and digits, each
/// with its first letter upper-cased (`label-only` → `LabelOnly`,
/// `iconButton` → `IconButton`). A type name starts with an upper-case
/// letter, so one that would start with a digit gets a `C` before it.
#[must_use]
pub(super) fn pascal(raw: &str) -> String {
    let mut out = String::new();
    for part in raw.split(|c: char| !c.is_ascii_alphanumeric()) {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.push(first.to_ascii_uppercase());
            out.extend(chars);
        }
    }
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, 'C');
    }
    out
}

/// Why a name could not be used as it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Renamed {
    /// Another component or story has it.
    Taken,
    /// `import QtQuick` (or JavaScript) has a type or global of that name.
    Reserved,
    /// The converter's own files (`Eldur*`) or the gallery use it.
    Eldur,
}

/// The names given out so far. Compared without case: on a file system
/// that ignores case `Button.qml` and `BUTTON.qml` are one file.
#[derive(Debug, Default)]
pub(super) struct Names {
    taken: HashSet<String>,
}

impl Names {
    /// `wanted` (made a type name), or with the smallest number from 2 on
    /// after it that makes it free; with why, when it is not `wanted`.
    pub(super) fn claim(&mut self, wanted: &str) -> (String, Option<Renamed>) {
        let base = match pascal(wanted) {
            s if s.is_empty() => "Unnamed".to_owned(),
            s => s,
        };
        let why = if RESERVED.binary_search(&base.as_str()).is_ok() {
            Some(Renamed::Reserved)
        } else if is_eldur(&base) {
            Some(Renamed::Eldur)
        } else if self.taken.contains(&base.to_ascii_lowercase()) {
            Some(Renamed::Taken)
        } else {
            None
        };
        let name = if why.is_none() {
            base
        } else {
            (2..)
                .map(|n| format!("{base}{n}"))
                .find(|candidate| {
                    !self.taken.contains(&candidate.to_ascii_lowercase())
                        && RESERVED.binary_search(&candidate.as_str()).is_err()
                })
                .expect("an unbounded range has a free name")
        };
        self.taken.insert(name.to_ascii_lowercase());
        (name, why)
    }
}

/// The gallery's own name and the converter's support files' prefix.
fn is_eldur(name: &str) -> bool {
    name == "Stories" || name == "Main" || name.starts_with("Eldur")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_becomes_a_type_name() {
        assert_eq!(pascal("Button"), "Button");
        assert_eq!(pascal("label-only"), "LabelOnly");
        assert_eq!(pascal("Label Only"), "LabelOnly");
        assert_eq!(pascal("iconButton"), "IconButton");
        assert_eq!(pascal("3d card"), "C3dCard");
        assert_eq!(pascal("Ünïcode"), "NCode");
    }

    #[test]
    fn reserved_names_are_in_byte_order() {
        assert!(RESERVED.windows(2).all(|w| w[0] < w[1]));
        assert!(RESERVED.binary_search(&"Text").is_ok());
        assert!(RESERVED.binary_search(&"Math").is_ok());
        assert!(RESERVED.binary_search(&"Button").is_err());
    }

    #[test]
    fn a_taken_or_reserved_name_gets_a_number() {
        let mut names = Names::default();
        assert_eq!(names.claim("Button"), ("Button".to_owned(), None));
        assert_eq!(
            names.claim("button"),
            ("Button2".to_owned(), Some(Renamed::Taken))
        );
        assert_eq!(
            names.claim("Image"),
            ("Image2".to_owned(), Some(Renamed::Reserved))
        );
        assert_eq!(
            names.claim("Stories"),
            ("Stories2".to_owned(), Some(Renamed::Eldur))
        );
        assert_eq!(
            names.claim("EldurBackgroundLayer"),
            ("EldurBackgroundLayer2".to_owned(), Some(Renamed::Eldur))
        );
        assert_eq!(names.claim(""), ("Unnamed".to_owned(), None));
        // QML's own Component is not shadowed.
        assert_eq!(
            names.claim("Component"),
            ("Component2".to_owned(), Some(Renamed::Reserved))
        );
    }
}
