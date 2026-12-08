"""The Acid harness's own tests, offline: `run_case` drives stand-ins for
`eldur` and `ljos` that answer as the real ones do.

    python3 -m unittest discover -s tools/acid -p "test_*.py"
"""

from __future__ import annotations

import contextlib
import http.client
import io
import json
import os
import stat
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import run  # noqa: E402

# `eldur convert <url> -o <dir>`: an empty conversion. ACID_STUB_CONVERT_SLOW
# makes converting a URL that holds ACID_STUB_CONVERT_SLOW_URL (any, unset)
# take that many seconds.
ELDUR = """
import os, sys, time
from pathlib import Path
if os.environ.get("ACID_STUB_CONVERT_SLOW_URL", "") in sys.argv[2]:
    time.sleep(float(os.environ.get("ACID_STUB_CONVERT_SLOW", "0")))
Path(sys.argv[sys.argv.index("-o") + 1]).mkdir(parents=True, exist_ok=True)
"""

# `ljos run ...` serves an inspector (its token file) until its stdin closes;
# `ljos attach <token>` answers one tool call. What the application logs once
# its report is clicked is ACID_STUB_REPORTED's lines, and what the reference
# application logs is ACID_STUB_REFERENCE_SAID's; ACID_STUB_SLOW makes every
# call take that many seconds.
LJOS = """
import base64, io, json, os, sys, time
from pathlib import Path
from PIL import Image

if sys.argv[1] == "run":
    tokens = Path("target/ljos")
    tokens.mkdir(parents=True, exist_ok=True)
    (tokens / "mcp-1.json").write_text("{}")
    sys.stdin.read()
    sys.exit(0)

state = Path(sys.argv[2]).parent
time.sleep(float(os.environ.get("ACID_STUB_SLOW", "0")))
call = [m for m in map(json.loads, sys.stdin.read().splitlines()) if m.get("id") == 1][0]
name = call["params"]["name"]
if name == "app_screenshot":
    png = io.BytesIO()
    Image.new("RGB", (8, 8), "white").save(png, "PNG")
    result = {"content": [{"type": "image", "data": base64.b64encode(png.getvalue()).decode()}]}
elif name == "app_logs":
    if "reference-qml" in str(state):
        lines = [l for l in os.environ.get("ACID_STUB_REFERENCE_SAID", "").split("|") if l]
    else:
        lines = os.environ["ACID_STUB_REPORTED"].split("|") if (state / "clicked").exists() else []
    result = {"content": [{"type": "text", "text": "\\n".join(lines)}]}
elif name == "app_click":
    (state / "clicked").write_text("")
    result = {"content": []}
elif name == "app_eval":
    result = {"structuredContent": {"value": "96/100"}}
print(json.dumps({"jsonrpc": "2.0", "id": 1, "result": result}))
"""

ALERT = ("1 warning file:///qml/eldur_runtime.js:2464 [alert] Failed 4 tests.\\n"
         "Test 22 failed: a\\nTest 23 failed: b\\nTest 25 failed: c\\nTest 35 failed: d")

CASE = {
    "name": "acid3",
    "url": "http://acid3.example/",
    "settle_ms": 0,
    "score": {"item": "#result", "expect": "96/100", "report": "#h1", "stable_ms": 0,
              "timeout_s": 5, "superseded": [22, 23, 25, 35]},
    "reference": {"page": "http://acid3.example/reference.html", "settle_ms": 0},
}


class RunCase(unittest.TestCase):
    def setUp(self) -> None:
        self.dir = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.eldur = self.stand_in("eldur", ELDUR)
        self.ljos = self.stand_in("ljos", LJOS)
        self.out = self.dir / "out"

    def stand_in(self, name: str, source: str) -> str:
        path = self.dir / name
        path.write_text(f"#!{sys.executable}\n" + textwrap.dedent(source))
        path.chmod(path.stat().st_mode | stat.S_IXUSR)
        return str(path)

    def run_case(self, **env: str) -> dict:
        with mock.patch.dict(os.environ, env):
            return run.run_case(CASE, self.out, self.eldur, self.ljos)

    def test_the_expected_report_passes(self) -> None:
        result = self.run_case(ACID_STUB_REPORTED=ALERT)
        self.assertEqual(result["problems"], [])
        self.assertEqual(result["failed_subtests"], [22, 23, 25, 35])
        self.assertTrue(result["passed"])

    def test_an_error_after_the_report_fails_the_case(self) -> None:
        error = "2 warning file:///qml/Main.qml:9 TypeError: boom"
        result = self.run_case(ACID_STUB_REPORTED=ALERT + "|" + error)
        # The report is still read whole; the error is said, and fails the case.
        self.assertEqual(result["failed_subtests"], [22, 23, 25, 35])
        self.assertEqual(result["ljos_said"], [error])
        self.assertIn("ljos reported 1 warning(s) or error(s); see ljos.log", result["problems"])
        self.assertFalse(result["passed"])
        self.assertEqual((self.out / "acid3" / "subtests.txt").read_text(), ALERT + "\n")

    def test_an_inspector_that_hangs_fails_the_case(self) -> None:
        with mock.patch.object(run, "ATTACH_TIMEOUT_S", 0.5, create=True):
            result = self.run_case(ACID_STUB_REPORTED=ALERT, ACID_STUB_SLOW="3")
        self.assertFalse(result["passed"])
        self.assertEqual(len(result["problems"]), 1)
        self.assertIn("attach gave no answer to app_eval in 0.5 s", result["problems"][0])

    def test_a_reference_that_warns_fails_the_case(self) -> None:
        error = "1 warning file:///qml/Main.qml:4 ReferenceError: x is not defined"
        result = self.run_case(ACID_STUB_REPORTED=ALERT, ACID_STUB_REFERENCE_SAID=error)
        # The pictures match; what the reference said is still a problem.
        self.assertEqual(result["differing_pixels"], 0)
        self.assertEqual(result["reference_said"], [error])
        self.assertEqual(result["problems"],
                         ["the reference reported 1 warning(s) or error(s); see reference-ljos.log"])
        self.assertFalse(result["passed"])

    def main(self, **env: str) -> int:
        cases = self.dir / "cases"
        cases.mkdir()
        (cases / "cases.json").write_text(json.dumps({"cases": [CASE]}))
        with (mock.patch.dict(os.environ, env), mock.patch.object(run, "HERE", cases),
              contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO())):
            return run.main(["--eldur", self.eldur, "--ljos", self.ljos, "--out", str(self.out)])

    def test_a_conversion_that_hangs_fails_its_case_and_is_reported(self) -> None:
        with mock.patch.object(run, "CONVERT_TIMEOUT_S", 0.5, create=True):
            code = self.main(ACID_STUB_REPORTED=ALERT, ACID_STUB_CONVERT_SLOW="3")
        self.assertEqual(code, 1)
        [result] = json.loads((self.out / "report.json").read_text())
        self.assertFalse(result["passed"])
        self.assertEqual(result["problems"], ["eldur convert of http://acid3.example/ gave no answer "
                                              "in 0.5 s; see convert.log"])
        self.assertIn("gave no answer", (self.out / "report.md").read_text())

    def test_a_reference_conversion_that_hangs_fails_its_case_and_is_reported(self) -> None:
        with mock.patch.object(run, "CONVERT_TIMEOUT_S", 0.5, create=True):
            code = self.main(ACID_STUB_REPORTED=ALERT, ACID_STUB_CONVERT_SLOW="3",
                             ACID_STUB_CONVERT_SLOW_URL="reference")
        self.assertEqual(code, 1)
        [result] = json.loads((self.out / "report.json").read_text())
        self.assertFalse(result["passed"])
        self.assertEqual(result["problems"], ["eldur convert of http://acid3.example/reference.html "
                                              "gave no answer in 0.5 s; see reference-convert.log"])
        self.assertTrue((self.out / "report.md").exists())


class Fetch(unittest.TestCase):
    def test_a_download_cut_short_is_a_harness_error(self) -> None:
        class Cut(io.BytesIO):
            def read(self, *_args):
                raise http.client.IncompleteRead(b"GIF8", 1000)

        dest = Path(self.enterContext(tempfile.TemporaryDirectory())) / "ref.gif"
        with mock.patch.object(run.urllib.request, "urlopen", return_value=Cut()):
            with self.assertRaisesRegex(run.HarnessError, "could not fetch http://x.example/r.gif"):
                run.fetch("http://x.example/r.gif", dest)
        self.assertFalse(dest.exists())


if __name__ == "__main__":
    unittest.main()
