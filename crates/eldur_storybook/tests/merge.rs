//! Whole merges of the fixtures under `tests/storybook/captures/`: the
//! merged QML, its diagnostics and the capture requests.

mod support;

use support::{Fixture, report};

fn snapshot(name: &str) {
    let merged = Fixture::load(name).merge();
    insta::assert_snapshot!(name, report(&merged));
}

/// Storybook's template Button: `primary` swaps the background, `size`
/// changes padding and font, `label` is the text, `onClick` is the root's own
/// `clicked`.
#[test]
fn button() {
    snapshot("button");
}

/// Bootstrap's dismissible alert: colours per `variant`, a close button
/// present only when `dismissible`, whose click is `onClose`.
#[test]
fn alert() {
    snapshot("alert");
}

/// A Bootstrap form control: `multiline` changes the field's type, the
/// feedback text is there only when `isInvalid`.
#[test]
fn field() {
    snapshot("field");
}

/// Our own chip: `outlined` changes the type of a `contentItem` that fills
/// its parent, of a `background`, of a Layout child and of a Flow child, and
/// a text outside the content reads an id inside it.
#[test]
fn chip() {
    snapshot("chip");
}

/// Our own badge: `tone` and `muted` both set its colours, and the pair
/// samples (`--pairs`) say what the two give together, which neither
/// one-arg sample predicts.
#[test]
fn badge() {
    snapshot("badge");
}
