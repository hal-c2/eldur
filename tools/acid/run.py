#!/usr/bin/env python3
"""Run the Acid tests through Eldur and ljos, and say which pass.

For each case of cases.json: convert its URL with eldur, draw the QML with
`ljos render`, take Chromium's picture of the same URL, and compare the two
(tools/visual/compare.py's metrics). A case with `score` is also run in ljos
headless with its inspector on, and passes on the text the item that shows
the score shows once it has stopped changing.

Writes <out>/report.md and <out>/report.json, and per case <out>/<name>/:
qml/ (the conversion), convert.log, ljos.png, ljos.log, chromium.png,
diff.png (Chromium | ljos | heat map), and score.txt (the score's text as it
changed, in seconds after start) for a scored case.
A case with `exempt` (["text"], ["widgets"] or both) is also compared with
those parts of Chromium's picture left out (exempt.json, diff-exempt.png),
and passes on that comparison; the plain one is still reported.
Exits 1 when a case fails, 2 when the harness itself cannot run.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
sys.path.insert(0, str(ROOT / "tools" / "visual"))

from compare import compare_arrays, load_rgb, write_diff_image  # noqa: E402

WIDTH, HEIGHT = 1280, 800
# Antialiasing reaches a pixel past a line box's edge.
EXEMPT_MARGIN = 1


class HarnessError(Exception):
    pass


def run(cmd: list[str], log: Path, *, cwd: Path | None = None, timeout: float) -> int:
    with log.open("w") as f:
        f.write("$ " + " ".join(cmd) + "\n")
        f.flush()
        try:
            return subprocess.run(
                cmd, cwd=cwd, stdout=f, stderr=subprocess.STDOUT, timeout=timeout
            ).returncode
        except subprocess.TimeoutExpired:
            f.write(f"\n(timed out after {timeout:.0f} s)\n")
            return 124


def find_ljos(given: str | None) -> str:
    for candidate in (given, os.environ.get("LJOS"), shutil.which("ljos")):
        if candidate and Path(candidate).is_file() and os.access(candidate, os.X_OK):
            return candidate
    raise HarnessError(
        "ljos not found: install it (mise run install in a ljos-ui checkout), "
        "or name the binary with --ljos or LJOS"
    )


# The text an item shows: its own `text` and its shown descendants', in
# order. A converted paragraph holds its runs in child items.
SHOWN_TEXT = (
    "(function t(i) { if (!i.visible) return ''; var s = typeof i.text === 'string' ? i.text : '';"
    " for (var k = 0; k < i.children.length; k++) s += t(i.children[k]); return s; })(this)"
)


def _attach(ljos: str, token: Path, calls: list[dict]) -> list[dict]:
    """Answers to MCP tool calls made through `ljos attach`, in order."""
    msgs = [
        {"jsonrpc": "2.0", "id": 0, "method": "initialize",
         "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                    "clientInfo": {"name": "eldur-acid", "version": "0"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
    ] + [{"jsonrpc": "2.0", "id": n + 1, "method": "tools/call", "params": c}
         for n, c in enumerate(calls)]
    res = subprocess.run([ljos, "attach", str(token)],
                         input="".join(json.dumps(m) + "\n" for m in msgs),
                         capture_output=True, text=True, timeout=60)
    answers: dict[int, dict] = {}
    for line in res.stdout.splitlines():
        try:
            msg = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(msg.get("id"), int) and msg["id"] > 0:
            if "error" in msg:
                raise HarnessError(f"{calls[msg['id'] - 1]['name']} failed: {msg['error']}")
            answers[msg["id"]] = msg["result"]
    if len(answers) != len(calls):
        raise HarnessError(f"ljos attach answered {len(answers)} of {len(calls)} calls: {res.stderr.strip()}")
    return [answers[n + 1] for n in range(len(calls))]


def item_text(ljos: str, qml: Path, locator: str, settle_ms: int, stable_ms: int,
              timeout_s: float, log: Path) -> tuple[str | None, float, list[str]]:
    """The text the item `locator` names shows in the running application once
    it has stopped changing for `stable_ms` (looked at from `settle_ms` after
    start, until `timeout_s`), when it last changed (seconds after start), and
    the texts seen on the way."""
    tokens = qml / "target" / "ljos"
    if tokens.is_dir():
        shutil.rmtree(tokens)
    with log.open("w") as f:
        app = subprocess.Popen(
            [ljos, "run", "--headless", "--size", f"{WIDTH}x{HEIGHT}",
             "--mcp=inspect,eval", "--quit-with-stdin", "Main.qml"],
            cwd=qml, stdin=subprocess.PIPE, stdout=f, stderr=subprocess.STDOUT,
        )
    try:
        start = time.monotonic()
        while not (tokens.is_dir() and any(tokens.glob("mcp-*.json"))):
            if app.poll() is not None:
                raise HarnessError(f"ljos run ended ({app.returncode}) before serving; see {log}")
            if time.monotonic() - start > 120:
                raise HarnessError(f"ljos run served no inspector in 120 s; see {log}")
            time.sleep(0.2)
        token = next(tokens.glob("mcp-*.json"))
        time.sleep(settle_ms / 1000)
        seen: list[str] = []
        text, changed = None, time.monotonic()
        while True:
            if app.poll() is not None:
                raise HarnessError(f"ljos run ended ({app.returncode}) while running; see {log}")
            [answer] = _attach(ljos, token, [{"name": "app_eval", "arguments": {
                "source": SHOWN_TEXT, "target": locator, "timeout_ms": 10000}}])
            now = time.monotonic()
            value = answer.get("structuredContent", {}).get("value") if not answer.get("isError") else None
            if value != text or not seen:
                text, changed = value, now
                seen.append(f"{now - start:6.1f} s  {value!r}")
            elif now - changed >= stable_ms / 1000:
                return text, round(changed - start, 1), seen
            if now - start > timeout_s:
                seen.append(f"{now - start:6.1f} s  still changing; gave up")
                return text, round(changed - start, 1), seen
            time.sleep(1)
    finally:
        try:
            app.stdin.close()
            app.wait(timeout=10)
        except subprocess.TimeoutExpired:
            app.kill()


def run_case(case: dict, out: Path, eldur: str, ljos: str, skip_chromium: bool) -> dict:
    name = case["name"]
    d = out / name
    if d.exists():
        shutil.rmtree(d)
    d.mkdir(parents=True)
    qml = d / "qml"
    result: dict = {"name": name, "url": case["url"], "problems": []}

    t = time.monotonic()
    code = run([eldur, "convert", case["url"], "-o", str(qml)], d / "convert.log", timeout=900)
    result["convert_s"] = round(time.monotonic() - t, 1)
    if code != 0:
        result["problems"].append(f"eldur convert exited {code}; see convert.log")
        result["passed"] = False
        return result
    warnings = [l for l in (d / "convert.log").read_text().splitlines() if l.startswith("warning[")]
    result["convert_warnings"] = len(warnings)

    settle = int(case.get("settle_ms", 2000))
    code = run([ljos, "render", str(qml), "--size", f"{WIDTH}x{HEIGHT}", "--system-fonts",
                "--settle", str(settle), "--out", str(d / "ljos.png")], d / "ljos.log", timeout=600)
    if code != 0 or not (d / "ljos.png").is_file():
        result["problems"].append(f"ljos render exited {code}; see ljos.log")
    else:
        said = _ljos_said(d / "ljos.log")
        result["ljos_said"] = said
        if said:
            result["problems"].append(f"ljos reported {len(said)} script or load error(s); see ljos.log")

    exempt = case.get("exempt", [])
    if not skip_chromium:
        shot = ["node", str(HERE / "shot.mjs"), case["url"], str(d / "chromium.png"),
                "--width", str(WIDTH), "--height", str(HEIGHT),
                "--wait", str(case.get("chromium_wait_ms", 1000))]
        if exempt:
            shot += ["--exempt", str(d / "exempt.json")]
        if "score" in case:
            shot += ["--text", case["score"]["item"]]
        code = run(shot, d / "chromium.log", timeout=300)
        if code != 0:
            raise HarnessError(f"Chromium could not take {case['url']}; see {d / 'chromium.log'}")
        if "score" in case:
            result["chromium_score"] = _last_json(d / "chromium.log").get("text")
    if (d / "ljos.png").is_file() and (d / "chromium.png").is_file():
        a, b = load_rgb(d / "chromium.png"), load_rgb(d / "ljos.png")
        if a.shape == b.shape:
            metrics, max_diff, gray = compare_arrays(a, b)
            write_diff_image(a, b, max_diff, gray, metrics, d / "diff.png")
            result["metrics"] = metrics
            if exempt:
                rects = [r for r in json.loads((d / "exempt.json").read_text())
                         if {"text": "text", "widget": "widgets"}[r["kind"]] in exempt]
                b = exempted(a, b, rects)
                metrics, max_diff, gray = compare_arrays(a, b)
                write_diff_image(a, b, max_diff, gray, metrics, d / "diff-exempt.png")
                result["metrics_exempt"] = metrics
        else:
            result["problems"].append(f"pictures differ in size: Chromium {a.shape}, ljos {b.shape}")

    if "score" in case:
        try:
            score = case["score"]
            text, at, seen = item_text(ljos, qml, score["item"], settle,
                                       int(score.get("stable_ms", 5000)),
                                       float(score.get("timeout_s", 180)), d / "ljos-run.log")
            (d / "score.txt").write_text("\n".join(seen) + "\n")
            result["score"] = text
            result["score_at_s"] = at
        except HarnessError as e:
            result["problems"].append(str(e))
            result["score"] = None
        expect = case["score"]["expect"]
        if expect == "chromium":
            expect = result.get("chromium_score")
            if expect is None:
                result["problems"].append(
                    "no score to match: Chromium's was not taken" if skip_chromium
                    else "Chromium showed no score")
        if expect is not None and result["score"] != expect:
            result["problems"].append(f"score {result['score'] or 'not found'}, not {expect}")
    elif "max_mismatch" in case:
        mm = result.get("metrics_exempt" if exempt else "metrics", {}).get("pixel_mismatch")
        if mm is None:
            result["problems"].append("no picture comparison")
        elif mm > case["max_mismatch"]:
            result["problems"].append(
                f"{mm * 100:.2f}% of pixels differ from Chromium"
                + (f" ({' and '.join(exempt)} exempt)" if exempt else "")
                + f", more than {case['max_mismatch'] * 100:.2f}%")
    result["passed"] = not result["problems"]
    return result


def exempted(chromium, ljos, rects: list[dict]):
    """ljos's picture with Chromium's pixels inside `rects`, so that they
    compare equal there."""
    out = ljos.copy()
    h, w = out.shape[:2]
    for r in rects:
        x0 = max(0, int(r["x"]) - EXEMPT_MARGIN)
        y0 = max(0, int(r["y"]) - EXEMPT_MARGIN)
        x1 = min(w, int(-(-(r["x"] + r["w"]) // 1)) + EXEMPT_MARGIN)
        y1 = min(h, int(-(-(r["y"] + r["h"]) // 1)) + EXEMPT_MARGIN)
        if x0 < x1 and y0 < y1:
            out[y0:y1, x0:x1] = chromium[y0:y1, x0:x1]
    return out


def _last_json(log: Path) -> dict:
    for line in reversed(log.read_text(errors="replace").splitlines()):
        line = line.strip()
        if line.startswith("{"):
            try:
                return json.loads(line)
            except json.JSONDecodeError:
                return {}
    return {}


def _ljos_said(log: Path) -> list[str]:
    """What `ljos render` says the application reported (its last line is JSON)."""
    for line in reversed(log.read_text(errors="replace").splitlines()):
        line = line.strip()
        if line.startswith("{") and '"said"' in line:
            try:
                return [s.get("text", "") for s in json.loads(line).get("said", [])]
            except json.JSONDecodeError:
                return []
    return []


def report(results: list[dict], out: Path) -> None:
    (out / "report.json").write_text(json.dumps(results, indent=2) + "\n")
    lines = ["# Acid tests in ljos", "",
             "| Test | Result | Differs from Chromium | Exempt parts left out | Score (Chromium's) | Convert warnings | Problems |",
             "|---|---|---|---|---|---|---|"]
    for r in results:
        mm = r.get("metrics", {}).get("pixel_mismatch")
        mx = r.get("metrics_exempt", {}).get("pixel_mismatch")
        lines.append("| {} | {} | {} | {} | {} | {} | {} |".format(
            r["name"], "pass" if r.get("passed") else "FAIL",
            f"{mm * 100:.2f}%" if mm is not None else "–",
            f"{mx * 100:.2f}%" if mx is not None else "–",
            (r.get("score") or "–") + (f" at {r['score_at_s']} s" if r.get("score") else "")
            + (f" ({r['chromium_score']})" if r.get("chromium_score") else ""),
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
    p.add_argument("--no-chromium", action="store_true",
                   help="Skip Chromium's pictures (no comparison; scores still checked)")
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
            results.append(run_case(case, a.out, a.eldur, ljos, a.no_chromium))
    except HarnessError as e:
        print(f"acid: {e}", file=sys.stderr)
        return 2
    report(results, a.out)
    print(f"\nacid: results in {a.out}", file=sys.stderr)
    return 0 if all(r["passed"] for r in results) else 1


if __name__ == "__main__":
    sys.exit(main())
