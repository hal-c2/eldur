#!/usr/bin/env python3
"""Run the Acid tests through Eldur and ljos, and compare each with its
official reference rendering.

For each case of cases.json: convert its URL with eldur, run the QML in ljos
headless with its inspector on, and once the page has settled take ljos's
picture of it (`app_screenshot`). The case's reference is fetched on every run
(the tests and their references carry no licence that lets the repository keep
copies):

- `reference.page`: the reference is itself a page (Acid2 and Acid3 publish
  `reference.html`), converted and drawn by ljos the same way, so that both
  pictures have the same fonts; the two are compared whole.
- `reference.image`: the reference is a picture of a browser window (Acid1's
  GIF); `page_at` is where the page's top left corner is in it, and `region`
  the part of the page that is compared, in the page's pixels.

A pixel differs when a channel differs by more than TOLERANCE: image decoders
round a colour by a level or two. `exempt` leaves out what the test itself
exempts (Acid1: "except font rasterization and form widgets"): the text and
widgets ljos drew, from its own items, and the reference's, the small pieces
of one colour glyphs and widgets are drawn with. `exempt_elements` leaves out the
boxes of the elements with those ids in the test's run.

A case with `score` also passes on the text the item that shows the score
shows once it has stopped changing, and, with `report`, on the subtests that
fail: the page says which when that item is clicked (Acid3's "A").

Writes <out>/report.md and <out>/report.json, and per case <out>/<name>/:
qml/ (the conversion), convert.log, ljos.png, ljos.log, reference.png (and
reference-qml/, reference-convert.log, reference-ljos.log, or the fetched
image), diff.png (reference | ljos | what differs, in red), exempt.json, and
for a scored case score.txt (the score as it changed, in seconds after start)
and subtests.txt (what the page reported).
Exits 1 when a case fails, 2 when the harness itself cannot run.
"""

from __future__ import annotations

import argparse
import base64
import http.client
import io
import json
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.request
from collections import deque
from pathlib import Path

import numpy as np
from PIL import Image

HERE = Path(__file__).resolve().parent
WIDTH, HEIGHT = 1280, 800
# Decoders of the same PNG differ by a level now and then (Acid2's eyes).
TOLERANCE = 2
# Antialiasing reaches a pixel past an item's edge.
EXEMPT_MARGIN = 1
# A glyph or a widget's part is drawn in pieces of one colour smaller than
# this; the smallest box of Acid1 is far bigger.
GLYPH_PIECE = 16
USER_AGENT = "eldur-acid/1"
# How long one inspector call (`ljos attach`) may take.
ATTACH_TIMEOUT_S = 120
# How long converting a test or its reference page may take.
CONVERT_TIMEOUT_S = 900


class HarnessError(Exception):
    pass


def convert(eldur: str, url: str, qml: Path, log: Path) -> None:
    """`eldur convert url -o qml`, its output in `log`. A conversion that fails
    or does not end in CONVERT_TIMEOUT_S is a HarnessError, which fails the
    case it is for and no other."""
    with log.open("w") as f:
        f.write(f"$ {eldur} convert {url} -o {qml}\n")
        f.flush()
        try:
            code = subprocess.run([eldur, "convert", url, "-o", str(qml)], stdout=f,
                                  stderr=subprocess.STDOUT, timeout=CONVERT_TIMEOUT_S).returncode
        except subprocess.TimeoutExpired as e:
            f.write(f"\n(no answer in {CONVERT_TIMEOUT_S} s)\n")
            raise HarnessError(f"eldur convert of {url} gave no answer in {CONVERT_TIMEOUT_S} s; "
                               f"see {log.name}") from e
    if code != 0:
        raise HarnessError(f"eldur convert of {url} exited {code}; see {log.name}")


def find_ljos(given: str | None) -> str:
    for candidate in (given, os.environ.get("LJOS"), shutil.which("ljos")):
        if candidate and Path(candidate).is_file() and os.access(candidate, os.X_OK):
            return candidate
    raise HarnessError(
        "ljos not found: install it (mise run install in a ljos-ui checkout), "
        "or name the binary with --ljos or LJOS"
    )


def fetch(url: str, dest: Path) -> None:
    try:
        req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
        with urllib.request.urlopen(req, timeout=60) as res:
            data = res.read()
    # A response cut short is no OSError (http.client.IncompleteRead).
    except (OSError, http.client.HTTPException) as e:
        raise HarnessError(f"could not fetch {url}: {e}") from e
    dest.write_bytes(data)


def to_rgb(data: bytes) -> np.ndarray:
    """A picture as (H, W, 3) RGB, what is transparent in it over white."""
    with Image.open(io.BytesIO(data)) as im:
        if im.mode in ("RGBA", "LA") or (im.mode == "P" and "transparency" in im.info):
            rgba = im.convert("RGBA")
            rgb = Image.alpha_composite(Image.new("RGBA", rgba.size, (255, 255, 255, 255)), rgba)
            return np.asarray(rgb.convert("RGB"), dtype=np.uint8)
        return np.asarray(im.convert("RGB"), dtype=np.uint8)


# The text the item shows: its own `text` and its shown descendants', in
# order. A converted paragraph holds its runs in child items.
SHOWN_TEXT = (
    "(function t(i) { if (!i.visible) return ''; var s = typeof i.text === 'string' ? i.text : '';"
    " for (var k = 0; k < i.children.length; k++) s += t(i.children[k]); return s; })(this)"
)

# Where the window shows text and form widgets: a text item's lines (as wide
# as its text, placed by its alignment) and a widget's whole box.
SHOWN_PARTS = r"""(function () {
  var top = this; while (top.parent) top = top.parent;
  var widget = /^(QQuick)?(RadioButton|CheckBox|Button|TextField|TextArea|ComboBox|SpinBox|Slider|Switch)/;
  var out = [];
  (function walk(i) {
    if (!i.visible || i.opacity === 0) return;
    var w = i.width, h = i.height, x = 0;
    var kind = widget.test(String(i)) ? 'widget'
      : (typeof i.text === 'string' && i.text.trim() !== '' && typeof i.contentWidth === 'number' ? 'text' : null);
    if (kind === 'text') {
      var cw = Math.min(i.contentWidth, w);
      var align = i.effectiveHorizontalAlignment;
      // Qt.AlignRight and Qt.AlignHCenter: the evaluator has no QtQuick types in scope.
      x = align === 2 ? w - cw : align === 4 ? (w - cw) / 2 : 0;
      w = cw; h = Math.min(i.contentHeight, h) || h;
    }
    if (kind && w > 0 && h > 0) {
      var p = i.mapToItem(null, x, 0);
      out.push({kind: kind, x: p.x, y: p.y, w: w, h: h});
      if (kind === 'widget') return;
    }
    for (var k = 0; k < i.children.length; k++) walk(i.children[k]);
  })(top);
  return JSON.stringify(out);
}).call(this)"""

# The box of the element with HTML id NAME: the visual item that carries it as
# its objectName (the element's script object carries it too, so `#NAME` is
# ambiguous to the inspector).
ELEMENT_RECT = r"""(function (name) {
  var top = this; while (top.parent) top = top.parent;
  var found = null;
  (function walk(i) {
    if (found) return;
    if (i.objectName === name && typeof i.mapToItem === 'function') { found = i; return; }
    for (var k = 0; k < i.children.length; k++) walk(i.children[k]);
  })(top);
  if (!found) return null;
  var p = found.mapToItem(null, 0, 0);
  return JSON.stringify({x: p.x, y: p.y, w: found.width, h: found.height});
}).call(this, NAME)"""


class App:
    """A QML project running in `ljos run --headless`, driven through its
    inspector (`ljos attach`)."""

    def __init__(self, ljos: str, qml: Path, log: Path):
        self.ljos, self.qml, self.log = ljos, qml, log
        self.started = 0.0

    def __enter__(self) -> "App":
        tokens = self.qml / "target" / "ljos"
        if tokens.is_dir():
            shutil.rmtree(tokens)
        with self.log.open("w") as f:
            self.proc = subprocess.Popen(
                [self.ljos, "run", "--headless", "--size", f"{WIDTH}x{HEIGHT}",
                 "--mcp=inspect,eval,input", "--quit-with-stdin", "Main.qml"],
                cwd=self.qml, stdin=subprocess.PIPE, stdout=f, stderr=subprocess.STDOUT,
            )
        self.started = time.monotonic()
        try:
            while not (tokens.is_dir() and any(tokens.glob("mcp-*.json"))):
                self.alive()
                if time.monotonic() - self.started > 120:
                    raise HarnessError(f"ljos run served no inspector in 120 s; see {self.log}")
                time.sleep(0.2)
        except BaseException:
            self.__exit__(None, None, None)
            raise
        self.token = next(tokens.glob("mcp-*.json"))
        return self

    def __exit__(self, *_exc) -> None:
        try:
            self.proc.stdin.close()
            self.proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()

    def alive(self) -> None:
        if self.proc.poll() is not None:
            raise HarnessError(f"ljos run ended ({self.proc.returncode}); see {self.log}")

    def elapsed(self) -> float:
        return time.monotonic() - self.started

    def call(self, name: str, arguments: dict) -> dict:
        self.alive()
        msgs = [
            {"jsonrpc": "2.0", "id": 0, "method": "initialize",
             "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                        "clientInfo": {"name": "eldur-acid", "version": "0"}}},
            {"jsonrpc": "2.0", "method": "notifications/initialized"},
            {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
             "params": {"name": name, "arguments": arguments}},
        ]
        try:
            res = subprocess.run([self.ljos, "attach", str(self.token)],
                                 input="".join(json.dumps(m) + "\n" for m in msgs),
                                 capture_output=True, text=True, timeout=ATTACH_TIMEOUT_S)
        except subprocess.TimeoutExpired as e:
            # A case that hangs fails; the others still run and are reported.
            raise HarnessError(f"{self.ljos} attach gave no answer to {name} in {ATTACH_TIMEOUT_S} s; "
                               f"see {self.log}") from e
        for line in res.stdout.splitlines():
            try:
                msg = json.loads(line)
            except json.JSONDecodeError:
                continue
            if msg.get("id") == 1:
                if "error" in msg:
                    raise HarnessError(f"{name} failed: {msg['error']}")
                return msg["result"]
        raise HarnessError(f"ljos attach gave no answer to {name}: {res.stderr.strip()}")

    def eval(self, source: str, target: str | None = None):
        args: dict = {"source": source, "timeout_ms": 10000}
        if target:
            args["target"] = target
        answer = self.call("app_eval", args)
        if answer.get("isError"):
            if target and "no item" in json.dumps(answer):
                return None
            raise HarnessError(f"app_eval failed: {json.dumps(answer.get('structuredContent', answer))[:300]}")
        return answer.get("structuredContent", {}).get("value")

    def screenshot(self) -> np.ndarray:
        for c in self.call("app_screenshot", {})["content"]:
            if c.get("type") == "image":
                return to_rgb(base64.b64decode(c["data"]))
        raise HarnessError("app_screenshot gave no picture")

    def warnings(self) -> list[str]:
        """The application's log lines of warning level or worse."""
        text = "".join(c.get("text", "") for c in self.call("app_logs", {"level": "warning"})["content"])
        # The answer ends on a note in parentheses on what to ask for next.
        return [l for l in text.splitlines() if l and not l.startswith("(")]

    def element_rect(self, element_id: str) -> dict | None:
        """Where the element with HTML id `element_id` is, in the window."""
        value = self.eval(ELEMENT_RECT.replace("NAME", json.dumps(element_id)), "#flickable")
        return json.loads(value) if isinstance(value, str) else None

    def settled_text(self, locator: str, stable_ms: int, timeout_s: float) -> tuple[str | None, float, list[str]]:
        """The text the item `locator` names shows once it has stopped changing
        for `stable_ms` (until `timeout_s` after start), when it last changed
        (seconds after start), and the texts seen on the way."""
        seen: list[str] = []
        text, changed = None, time.monotonic()
        while True:
            value = self.eval(SHOWN_TEXT, locator)
            now = time.monotonic()
            if value != text or not seen:
                text, changed = value, now
                seen.append(f"{self.elapsed():6.1f} s  {value!r}")
            elif now - changed >= stable_ms / 1000:
                return text, round(changed - self.started, 1), seen
            if self.elapsed() > timeout_s:
                seen.append(f"{self.elapsed():6.1f} s  still changing; gave up")
                return text, round(changed - self.started, 1), seen
            time.sleep(1)


def glyph_pieces(rgb: np.ndarray) -> list[dict]:
    """Rectangles of the 4-connected pieces of one colour smaller than a
    GLYPH_PIECE square, a pixel larger all round: what a picture's glyphs and
    form widgets are drawn with."""
    h, w = rgb.shape[:2]
    key = (rgb[..., 0].astype(np.int32) << 16) | (rgb[..., 1].astype(np.int32) << 8) | rgb[..., 2]
    seen = np.zeros((h, w), dtype=bool)
    out = []
    for y in range(h):
        for x in range(w):
            if seen[y, x]:
                continue
            colour = key[y, x]
            seen[y, x] = True
            queue = deque([(y, x)])
            x0, y0, x1, y1 = x, y, x, y
            while queue:
                cy, cx = queue.popleft()
                x0, y0, x1, y1 = min(x0, cx), min(y0, cy), max(x1, cx), max(y1, cy)
                for ny, nx in ((cy - 1, cx), (cy + 1, cx), (cy, cx - 1), (cy, cx + 1)):
                    if 0 <= ny < h and 0 <= nx < w and not seen[ny, nx] and key[ny, nx] == colour:
                        seen[ny, nx] = True
                        queue.append((ny, nx))
            if x1 - x0 < GLYPH_PIECE and y1 - y0 < GLYPH_PIECE:
                out.append({"x": x0 - 1, "y": y0 - 1, "w": x1 - x0 + 3, "h": y1 - y0 + 3})
    return out


def mask_of(rects: list[dict], shape: tuple[int, int], margin: int = 0) -> np.ndarray:
    h, w = shape
    mask = np.zeros((h, w), dtype=bool)
    for r in rects:
        x0 = max(0, int(np.floor(r["x"])) - margin)
        y0 = max(0, int(np.floor(r["y"])) - margin)
        x1 = min(w, int(np.ceil(r["x"] + r["w"])) + margin)
        y1 = min(h, int(np.ceil(r["y"] + r["h"])) + margin)
        if x0 < x1 and y0 < y1:
            mask[y0:y1, x0:x1] = True
    return mask


def differing(reference: np.ndarray, ljos: np.ndarray, exempt: np.ndarray) -> np.ndarray:
    """Where the pictures differ by more than TOLERANCE, outside `exempt`."""
    diff = np.abs(reference.astype(np.int16) - ljos.astype(np.int16)).max(axis=2) > TOLERANCE
    return diff & ~exempt


def write_diff(reference: np.ndarray, ljos: np.ndarray, diff: np.ndarray, exempt: np.ndarray,
               path: Path) -> None:
    """reference | ljos | the reference faded, with what differs red and what
    is exempt blue."""
    marks = ((reference.astype(np.uint16) + 2 * 255) // 3).astype(np.uint8)
    marks[exempt] = (marks[exempt].astype(np.uint16) * 2 // 3 + np.array([0, 0, 85])).astype(np.uint8)
    marks[diff] = (255, 0, 0)
    gap = np.full((reference.shape[0], 4, 3), 128, dtype=np.uint8)
    Image.fromarray(np.hstack([reference, gap, ljos, gap, marks])).save(path)


def page_shot(ljos: str, qml: Path, log: Path, settle_ms: int) -> tuple[np.ndarray, list[str]]:
    """The page's picture, and the warnings and errors its application gave."""
    with App(ljos, qml, log) as app:
        time.sleep(settle_ms / 1000)
        return app.screenshot(), app.warnings()


SUBTEST = re.compile(r"Test (\d+) failed")
SLOW = re.compile(r"Test (\d+) passed, but took (\d+)ms")


def split_report(before: list[str], after: list[str]) -> tuple[list[str], list[str]]:
    """What the application said after the report was asked for (`after`, all
    its warnings then; `before`, those before): the report, which Acid3 gives
    as an alert, and anything else, which is a warning like any other."""
    new = [l for l in after if l not in before]
    return [l for l in new if "[alert]" in l], [l for l in new if "[alert]" not in l]


def subtests(report_text: str) -> tuple[list[int], dict[int, int]]:
    """The subtests a report of Acid3's says failed, and those it says passed
    too slowly with how long they took."""
    text = report_text.replace("\\n", "\n")
    return (sorted({int(n) for n in SUBTEST.findall(text)}),
            {int(n): int(ms) for n, ms in SLOW.findall(text)})


def run_case(case: dict, out: Path, eldur: str, ljos: str) -> dict:
    name = case["name"]
    d = out / name
    if d.exists():
        shutil.rmtree(d)
    d.mkdir(parents=True)
    qml = d / "qml"
    result: dict = {"name": name, "url": case["url"], "problems": []}
    problems = result["problems"]

    t = time.monotonic()
    try:
        convert(eldur, case["url"], qml, d / "convert.log")
    except HarnessError as e:
        problems.append(str(e))
        result["passed"] = False
        return result
    finally:
        result["convert_s"] = round(time.monotonic() - t, 1)
    warnings = [l for l in (d / "convert.log").read_text().splitlines() if l.startswith("warning[")]
    result["convert_warnings"] = len(warnings)

    settle = int(case.get("settle_ms", 2000))
    exempt_kinds = case.get("exempt", [])
    exempt_rects: list[dict] = []
    try:
        with App(ljos, qml, d / "ljos.log") as app:
            time.sleep(settle / 1000)
            if "score" in case:
                score = case["score"]
                text, at, seen = app.settled_text(score["item"], int(score.get("stable_ms", 5000)),
                                                  float(score.get("timeout_s", 180)))
                (d / "score.txt").write_text("\n".join(seen) + "\n")
                result["score"], result["score_at_s"] = text, at
            picture = app.screenshot()
            if exempt_kinds:
                parts = json.loads(app.eval(SHOWN_PARTS, "#flickable") or "[]")
                exempt_rects += [p for p in parts
                                 if {"text": "text", "widget": "widgets"}[p["kind"]] in exempt_kinds]
            for element_id in case.get("exempt_elements", []):
                r = app.element_rect(element_id)
                if r is None:
                    problems.append(f"no element #{element_id} to leave out")
                else:
                    exempt_rects.append({"kind": "#" + element_id, **r})
            said = app.warnings()
            if "score" in case and "report" in case["score"]:
                app.call("app_click", {"target": case["score"]["report"]})
                time.sleep(1)
                reported, other = split_report(said, app.warnings())
                said = said + other
                (d / "subtests.txt").write_text("\n".join(reported) + "\n")
                result["failed_subtests"], result["slow_subtests"] = subtests("\n".join(reported))
                if not reported:
                    result["failed_subtests"] = None
            result["ljos_said"] = said
            if said:
                problems.append(f"ljos reported {len(said)} warning(s) or error(s); see ljos.log")
    except HarnessError as e:
        problems.append(str(e))
        result["passed"] = False
        return result
    Image.fromarray(picture).save(d / "ljos.png")

    ref = case["reference"]
    try:
        if "page" in ref:
            ref_qml = d / "reference-qml"
            convert(eldur, ref["page"], ref_qml, d / "reference-convert.log")
            reference, ref_said = page_shot(ljos, ref_qml, d / "reference-ljos.log",
                                            int(ref.get("settle_ms", 2000)))
            # A reference that went wrong is no reference, however alike the pictures.
            result["reference_said"] = ref_said
            if ref_said:
                problems.append(f"the reference reported {len(ref_said)} warning(s) or error(s); "
                                "see reference-ljos.log")
            region = (0, 0, WIDTH, HEIGHT)
        else:
            source = d / ("reference-source" + Path(ref["image"]).suffix)
            fetch(ref["image"], source)
            whole = to_rgb(source.read_bytes())
            px, py = ref["page_at"]
            region = tuple(ref["region"])
            x0, y0, x1, y1 = region
            if py + y1 > whole.shape[0] or px + x1 > whole.shape[1]:
                raise HarnessError(f"the region {region} is not inside the reference picture")
            # The reference on a page-sized canvas, so that page coordinates hold for both.
            reference = picture.copy()
            reference[y0:y1, x0:x1] = whole[py + y0:py + y1, px + x0:px + x1]
            if exempt_kinds:
                exempt_rects += [{"kind": "reference", **g, "x": g["x"] + x0, "y": g["y"] + y0}
                                 for g in glyph_pieces(whole[py + y0:py + y1, px + x0:px + x1])]
    except HarnessError as e:
        problems.append(str(e))
        result["passed"] = False
        return result
    Image.fromarray(reference).save(d / "reference.png")
    (d / "exempt.json").write_text(json.dumps(exempt_rects, indent=1) + "\n")

    inside = np.zeros(picture.shape[:2], dtype=bool)
    inside[region[1]:region[3], region[0]:region[2]] = True
    exempt = mask_of(exempt_rects, picture.shape[:2], EXEMPT_MARGIN) | ~inside
    diff = differing(reference, picture, exempt)
    write_diff(reference, picture, diff, exempt & inside, d / "diff.png")
    result["differing_pixels"] = int(diff.sum())
    result["compared_pixels"] = int((~exempt).sum())
    if result["differing_pixels"] > int(case.get("max_differing_pixels", 0)):
        problems.append(f"{result['differing_pixels']} pixels differ from the reference")

    if "score" in case:
        expect = case["score"]["expect"]
        if result.get("score") != expect:
            problems.append(f"score {result.get('score') or 'not found'}, not {expect}")
        if "report" in case["score"]:
            superseded = sorted(case["score"].get("superseded", []))
            failed = result.get("failed_subtests")
            if failed is None:
                problems.append("the page reported no subtests")
            elif failed != superseded:
                problems.append("subtests failed: " + (", ".join(map(str, failed)) or "none")
                                + f" (exactly {', '.join(map(str, superseded))} should)")
    result["passed"] = not problems
    return result


def report(results: list[dict], out: Path) -> None:
    (out / "report.json").write_text(json.dumps(results, indent=2) + "\n")
    lines = ["# Acid tests in ljos", "",
             "| Test | Result | Pixels differing from the reference | Score | Failed subtests"
             " | Slower than 30 fps | Convert warnings | Problems |",
             "|---|---|---|---|---|---|---|---|"]
    for r in results:
        n = r.get("differing_pixels")
        lines.append("| {} | {} | {} | {} | {} | {} | {} | {} |".format(
            r["name"], "pass" if r.get("passed") else "FAIL",
            f"{n} of {r['compared_pixels']}" if n is not None else "–",
            (r.get("score") or "–") + (f" at {r['score_at_s']} s" if r.get("score") else ""),
            ", ".join(map(str, r["failed_subtests"])) if r.get("failed_subtests") else "–",
            ", ".join(f"{k} ({v} ms)" for k, v in r["slow_subtests"].items()) if r.get("slow_subtests") else "–",
            r.get("convert_warnings", "–"),
            "; ".join(r["problems"]).replace("|", "\\|") or "–"))
    (out / "report.md").write_text("\n".join(lines) + "\n")
    print("\n".join(lines))


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--eldur", required=True, help="The eldur binary")
    p.add_argument("--ljos", help="The ljos binary (default: LJOS, then ljos on PATH)")
    p.add_argument("--out", type=Path, required=True, help="Directory for the results")
    p.add_argument("--cases", help="Comma-separated case names (default: all)")
    a = p.parse_args(argv)
    cases = json.loads((HERE / "cases.json").read_text())["cases"]
    if a.cases:
        wanted = a.cases.split(",")
        unknown = set(wanted) - {c["name"] for c in cases}
        if unknown:
            p.error(f"no such case: {', '.join(sorted(unknown))}")
        cases = [c for c in cases if c["name"] in wanted]
    try:
        ljos = find_ljos(a.ljos)
        a.out.mkdir(parents=True, exist_ok=True)
        results = []
        for case in cases:
            print(f"acid: {case['name']} …", file=sys.stderr, flush=True)
            results.append(run_case(case, a.out, a.eldur, ljos))
    except HarnessError as e:
        print(f"acid: {e}", file=sys.stderr)
        return 2
    report(results, a.out)
    print(f"\nacid: results in {a.out}", file=sys.stderr)
    return 0 if all(r["passed"] for r in results) else 1


if __name__ == "__main__":
    sys.exit(main())
