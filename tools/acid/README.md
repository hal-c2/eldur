# Acid tests (`tools/acid/`)

`mise run acid` runs [Acid1](https://www.w3.org/Style/CSS/Test/CSS1/current/test5526c.htm),
[Acid2](http://acid2.acidtests.org/#top) and [Acid3](http://acid3.acidtests.org/)
through Eldur and ljos, the runtime that matters (see `cases.json`).

The pages are fetched from where they are published on every run: they carry
no licence that lets the repository keep copies. So the task needs the
network, and is not part of CI. A fix that a test needs starts as our own
reduced test (a unit test or a `tests/corpus/` case), as every change does.

For each case the harness:

1. converts the URL with `eldur convert` (its sub-resources are fetched too);
2. draws the QML with `ljos render` at 1280×800 with the system's fonts;
3. takes Chromium's picture of the same URL (`shot.mjs`, Playwright);
4. compares them with `tools/visual/compare.py`'s metrics;
5. for a case with a `score`, runs the QML in `ljos run --headless --mcp`
   and, through `ljos attach` (`app_eval`), reads the text the score's item
   shows (its runs are child items) every second until it has not changed
   for `stable_ms` (default 5 s; at most `timeout_s`, default 180 s).

Acid1 and Acid2 pass when the pixels that differ from Chromium are at most
`max_mismatch`. Acid1 asks to be matched "except font rasterization and form
widgets", so its case lists them in `exempt`: Chromium's text lines (a text
node's client rects) and form widgets, a pixel wider for antialiasing, are
left out of the comparison it passes on (`diff-exempt.png`). The plain
comparison is still reported beside it.
Acid3 passes when it shows the score Chromium shows for the same page
(`expect: chromium`; 96/100 today): four of its subtests (22, 23, 25, 35)
expect what DOM and Selectors have since changed, and Chromium follows the
current specs. Its picture is only reported.

```bash
mise run acid                       # all three, eldur in debug
mise run acid --release --cases acid3
mise run acid --ljos ~/dev/ljos-ui/target/release/ljos   # or LJOS=...
mise run acid --no-chromium         # no pictures to compare, and no score for Acid3 to match
```

Results go to `<cargo target dir>/acid/`: `report.md`, `report.json`, and per
case `qml/` (the conversion), `convert.log`, `ljos.png`, `ljos.log`,
`chromium.png`, `diff.png` (Chromium | ljos | heat map), for Acid1
`exempt.json` and `diff-exempt.png`, and for Acid3 `score.txt` (the score as it changed, in seconds after start). A script error the application reported fails the case.
