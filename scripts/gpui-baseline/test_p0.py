import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import p0


WINDOW = dict(panes=4, width=1100, height=720, scale_factor=1.5, gpu=None)
RESULT = p0.MARKER + json.dumps(WINDOW)
SESSIONS = [
    f"pane-{i} bytes=276 queue_peak=1 max_lag_us=66 close_us=1285"
    for i in (4, 3, 2, 1)
]


class WindowTest(unittest.TestCase):
    def test_requires_a_complete_frame_and_four_closed_sessions(self):
        parsed = p0.parse_smoke(RESULT, "\r\n".join(SESSIONS + ["unrelated message"]))
        self.assertEqual(parsed["window"], WINDOW)
        self.assertEqual([s["id"] for s in parsed["sessions"]], [1, 2, 3, 4])
        self.assertNotIn("unrelated message", json.dumps(parsed))
        for rows in [SESSIONS[:3], SESSIONS + SESSIONS[:1],
                     SESSIONS[:3] + [SESSIONS[3].replace("276", "0")]]:
            with self.assertRaises(ValueError):
                p0.parse_smoke(RESULT, "\n".join(rows))

    def test_rejects_missing_duplicate_or_invalid_window_evidence(self):
        for stdout in ["", RESULT + "\n" + RESULT, p0.MARKER + "null"] + [
            p0.MARKER + json.dumps({**WINDOW, **update})
            for update in ({"panes": 3}, {"width": False}, {"height": 0},
                           {"scale_factor": float("nan")})
        ]:
            with self.assertRaises(ValueError):
                p0.parse_smoke(stdout, "\n".join(SESSIONS))

    @patch.dict(os.environ, {"ZED_HEADLESS": ""}, clear=True)
    @patch("p0.build", return_value=Path(__file__))
    def test_disallows_headless_even_when_the_flag_is_empty(self, _build):
        report = {"environment": {"host": p0.TARGETS[p0.sys.platform], "display": "X11"}}
        with self.assertRaisesRegex(ValueError, "ZED_HEADLESS"):
            p0.check(report)

    @patch("p0.environment", return_value={})
    @patch("p0.probe", return_value=None)
    @patch("p0.check", side_effect=subprocess.TimeoutExpired("window", 60))
    def test_timeout_saves_failure_and_does_not_claim_a_clean_checkout(self, *_):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "window.json"
            with patch("sys.argv", ["p0.py", "--output", str(path)]), patch("builtins.print"):
                self.assertEqual(p0.main(), 1)
            report = json.loads(path.read_text(encoding="utf-8"))
            self.assertFalse(report["passed"])
            self.assertIn("timed out", report["error"])
            self.assertIsNone(report["native_dirty"])
