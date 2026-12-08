# Acid tests (`tools/acid/`)

`mise run acid` runs [Acid1](https://www.w3.org/Style/CSS/Test/CSS1/current/test5526c.htm),
[Acid2](http://acid2.acidtests.org/#top) and [Acid3](http://acid3.acidtests.org/)
through Eldur and ljos, the runtime that matters, and compares each with its
official reference rendering (see `cases.json`):

- Acid1: [`sec5526c.gif`](https://www.w3.org/Style/CSS/Test/CSS1/current/sec5526c.gif),
  a picture of a browser window;
- Acid2: [`reference.html`](http://acid2.acidtests.org/reference.html);
- Acid3: [`reference.html`](http://acid3.acidtests.org/reference.html).

The pages and their references are fetched from where they are published on
every run: they carry no licence that lets the repository keep copies. So the
task needs the network, and is not part of CI. A fix that a test needs starts
as our own reduced test (a unit test or a `tests/corpus/` case), as every
change does.

For each case the harness:

1. converts the URL with `eldur convert` (its sub-resources are fetched too);
2. runs the QML in `ljos run --headless --mcp` at 1280×800 and, once the page
   has settled (`settle_ms`), takes its picture through `ljos attach`
   (`app_screenshot`);
3. for a case with a `score`, reads the text the score's item shows every
   second until it has not changed for `stable_ms` (default 5 s; at most
   `timeout_s`, default 180 s), and with `report` clicks that item and reads
   which subtests the page says failed;
4. gets the reference: a reference page (`reference.page`) is converted and
   drawn by ljos the same way, so both pictures have the same fonts; a
   reference picture (`reference.image`) is fetched, and `page_at` says where
   the page's corner is in it and `region` which part of the page is compared;
5. counts the pixels that differ (a channel by more than 2, what decoders
   round differently), outside what the case leaves out.

A case passes when no more than `max_differing_pixels` (default 0) differ and
its score is the one expected. Acid1 asks to match "except font rasterization
and form widgets", so its case lists them in `exempt`: the text and widgets
ljos drew, from its own items, and the small pieces of one colour the
reference's glyphs and widgets are drawn with, each a pixel wider for
antialiasing. Acid3's reference shows 100/100, but four of its subtests (22,
23, 25, 35) expect what DOM and Selectors have since changed, so an engine
that follows the current specs ends on 96/100 with buckets 2 and 3 a
different colour: the case expects 96/100 and exactly those four to fail, and
leaves out the score's and the two buckets' boxes (`exempt_elements`).

```bash
mise run acid                       # all three, eldur in debug
mise run acid --release --cases acid3
mise run acid --ljos ~/dev/ljos-ui/target/release/ljos   # or LJOS=...
```

Results go to `<cargo target dir>/acid/`: `report.md`, `report.json`, and per
case `qml/` (the conversion), `convert.log`, `ljos.png`, `ljos.log`,
`reference.png` (with `reference-qml/` and its logs, or the fetched picture),
`diff.png` (reference | ljos | what differs, in red), `exempt.json`, and for
Acid3 `score.txt` (the score as it changed, in seconds after start) and
`subtests.txt`. A warning or script error ljos reported, for the test or for
its reference page, fails the case.
