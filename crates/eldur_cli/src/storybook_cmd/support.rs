//! The files the converter writes beside a component (`Eldur*.qml`,
//! `eldur_*.js`, assets), gathered once per directory from every
//! conversion whose QML lands there.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use eldur_convert::Severity;

use crate::DiagnosticRecord;

/// The converter's libraries, each with the name the QML imports it as. A
/// conversion keeps only what its own page reaches of them, so two
/// conversions write different ones; the directory gets one shaken to what
/// every file in it reaches.
const LIBRARIES: [(&str, &str, &str); 2] = [
    ("eldur_runtime.js", eldur_js::RUNTIME_JS, "Eldur"),
    ("eldur_fonts.js", eldur_js::FONTS_JS, "EldurFonts"),
];

/// One directory's files: the QML written there and its support files.
#[derive(Debug, Default)]
pub(super) struct Scope {
    /// Relative to the directory.
    files: BTreeMap<PathBuf, Vec<u8>>,
    /// The QML files of the components and stories, which reach into the
    /// libraries.
    main: BTreeSet<PathBuf>,
    reshake: BTreeSet<PathBuf>,
}

impl Scope {
    /// A component's or story's own QML.
    pub(super) fn add_main(&mut self, path: PathBuf, text: String) {
        self.main.insert(path.clone());
        self.files.insert(path, text.into_bytes());
    }

    /// A support file of a conversion of `from`. The first conversion to
    /// write a path decides its contents, except for the libraries, which
    /// are made again from everything that reaches them.
    pub(super) fn add_support(
        &mut self,
        dir: &Path,
        path: PathBuf,
        contents: Vec<u8>,
        from: &str,
        diagnostics: &mut Vec<DiagnosticRecord>,
    ) {
        match self.files.get(&path) {
            None => {
                self.files.insert(path, contents);
            }
            Some(existing) if *existing == contents => {}
            Some(_) if LIBRARIES.iter().any(|(name, ..)| path == Path::new(name)) => {
                self.reshake.insert(path);
            }
            Some(_) => diagnostics.push(DiagnosticRecord {
                severity: Severity::Warning,
                stage: "storybook".to_owned(),
                source: dir.join(&path).to_string_lossy().into_owned(),
                line: None,
                message: format!(
                    "{from}'s conversion wrote this file differently from an earlier one; \
                     the earlier one is kept"
                ),
            }),
        }
    }

    /// Every file, relative to the directory, in path order.
    pub(super) fn finish(mut self) -> Vec<(PathBuf, Vec<u8>)> {
        for (name, library, alias) in LIBRARIES {
            let path = PathBuf::from(name);
            if !self.reshake.contains(&path) {
                continue;
            }
            let mut used = BTreeSet::new();
            for (other, contents) in &self.files {
                let reads = self.main.contains(other)
                    || other.extension().is_some_and(|e| e == "js" || e == "qml");
                if *other != path && reads {
                    eldur_js::library_names(&String::from_utf8_lossy(contents), alias, &mut used);
                }
            }
            let shaken = eldur_js::shake_library(library, used.iter().map(String::as_str));
            self.files.insert(path, shaken.into_bytes());
        }
        self.files.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_two_conversions_wrote_differently_is_shaken_to_what_both_reach() {
        let mut scope = Scope::default();
        let mut diags = Vec::new();
        let one = eldur_js::shake_library(eldur_js::FONTS_JS, ["family"]);
        let two = eldur_js::shake_library(eldur_js::FONTS_JS, std::iter::empty());
        assert_ne!(one, two, "the test needs two different shakes");
        scope.add_main(
            PathBuf::from("A.qml"),
            "Text { font.family: EldurFonts.family(\"x\") }".to_owned(),
        );
        scope.add_main(PathBuf::from("B.qml"), "Item {}".to_owned());
        let dir = Path::new("");
        scope.add_support(dir, "eldur_fonts.js".into(), two.into(), "B", &mut diags);
        scope.add_support(
            dir,
            "eldur_fonts.js".into(),
            one.clone().into(),
            "A",
            &mut diags,
        );
        let files = scope.finish();
        let fonts = files
            .iter()
            .find(|(p, _)| p == Path::new("eldur_fonts.js"))
            .map(|(_, c)| String::from_utf8_lossy(c).into_owned());
        assert_eq!(fonts.as_deref(), Some(one.as_str()));
        assert!(diags.is_empty(), "{diags:?}");
    }

    #[test]
    fn another_file_written_differently_keeps_the_first_and_says_so() {
        let mut scope = Scope::default();
        let mut diags = Vec::new();
        let dir = Path::new("stories");
        scope.add_support(
            dir,
            "EldurX.qml".into(),
            b"Item {}".to_vec(),
            "Button",
            &mut diags,
        );
        scope.add_support(
            dir,
            "EldurX.qml".into(),
            b"Rectangle {}".to_vec(),
            "Card",
            &mut diags,
        );
        let files = scope.finish();
        assert_eq!(
            files,
            vec![(PathBuf::from("EldurX.qml"), b"Item {}".to_vec())]
        );
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].source, "stories/EldurX.qml");
        assert!(
            diags[0].message.starts_with("Card's conversion"),
            "{diags:?}"
        );
    }
}
