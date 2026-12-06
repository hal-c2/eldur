# Storybook merge fixtures

Each directory is one component's capture, as `eldur_storybook`'s merge
tests read it:

- `capture.json` is a capture in the format of `docs/design/storybook.md`
  §2 (version 1), with one component.
- For each story or sample, the `.qml` file with the stem of its `html`
  is what the converter made of that snapshot: the component's subtree of
  the converted page, standing alone (its imports, and nothing that refers
  to the page around it).
- Provenance (`data-eldur-node`) is written into the QML by hand: the root's
  as a `// node: n<k>` header line, a child's as `node="n<k>"` in the
  converter's `// <tag …>` comment before it.

The merged component and the diagnostics are snapshots in
`crates/eldur_storybook/tests/snapshots/`; `merge_e2e` checks the merged
QML with `qmllint` and loads it in `qml6`.

| Fixture | Modelled on | What it exercises |
|---|---|---|
| `button` | Storybook's template `Button` (storybookjs/storybook, MIT), converted by Eldur | an enum lookup, a boolean, a probed string, a `background` whose type changes (a `Loader`), an unsupported `color` arg, a Button root's own `clicked` |
| `alert` | Bootstrap's dismissible alert (twbs/bootstrap, MIT) | a child present in some renderings (`visible:`), an action wired to a child, a probed title, a three-option enum |
| `field` | Bootstrap's form control with validation feedback (twbs/bootstrap, MIT) | a child whose type changes (`TextField`/`TextArea`), two args on one colour (a capture request), `disabled` |
| `badge` | Hand-written for Eldur, no third-party content | two args on one colour with pair samples (`--pairs`), whose combination neither one-arg sample predicts |
| `chip` | Hand-written for Eldur, no third-party content | shapes in a `background:`, a sized `contentItem` child, a Layout child and a Flow child (the `Loader` takes their size and place); an id inside a shape read from outside it |

`fixture-preview` is different: the whole capture of the capture script's
fake preview (`tools/storybook/fixtures/preview`, our own), as
`node tools/storybook/capture.mjs tools/storybook/fixtures/preview -o
tests/storybook/captures/fixture-preview` wrote it, snapshots, screenshots
and assets included. `eldur storybook`'s tests convert it; it has three
components, one without an args story (`ButtonSet`), and a failed story.
Re-run that command when the capture format changes.

