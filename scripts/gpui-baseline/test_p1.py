import unittest
from unittest.mock import Mock, patch

from compare import SAMPLES, template as pairs
from p1 import check, verify_cleanup
from p1_gate import CHECKS, evaluate, template


class P1Test(unittest.TestCase):
    def test_cleanup_checks_original_process_identity_and_fails_on_survivors(self):
        gone, live = Mock(), Mock()
        gone.is_running.return_value = False
        live.is_running.return_value = True
        verify_cleanup({gone})
        with patch("p1.time.monotonic", side_effect=[1, 5]):
            with self.assertRaisesRegex(RuntimeError, "1 sampled"):
                verify_cleanup({gone, live})
        gone.wait.assert_not_called()

    def test_incomplete_or_proxy_cannot_pass(self):
        blank = template()
        self.assertEqual(evaluate(blank)["p2"], "hold")
        blank["windows-x64"]["paired"] = {"diagnostic_only": True}
        with self.assertRaises(ValueError):
            evaluate(blank)

    def test_windows_speed_does_not_override_correctness(self):
        data = template()
        for entry in data.values():
            entry.update(checks=dict.fromkeys(CHECKS, True), evidence="test")
        self.assertEqual(evaluate(data)["p2"], "hold")
        measures = pairs()
        measures["setup"] = dict.fromkeys(measures["setup"], "test")
        measures["setup"]["platform"] = "windows-x64"
        for r in measures["rounds"]:
            r["webgl"] = True
            for key, n in SAMPLES.items():
                r["baseline"][key] = [100] * n
                r["gpui"][key] = [75 if key == "quad_ms" else 100] * n
        data["windows-x64"]["paired"] = measures
        self.assertEqual(evaluate(data)["p2"], "eligible_for_review")
        data["linux-x64"]["checks"]["ime_preedit"] = False
        self.assertEqual(evaluate(data)["p2"], "hold")
        data["linux-x64"]["checks"]["ime_preedit"] = True
        measures["rounds"][1]["gpui"]["warm_ms"] = [120] * 10
        self.assertEqual(evaluate(data)["p2"], "hold")

    def test_paced_output_needs_time_count_and_exact_bytes(self):
        result = dict(mode="stream", load=[dict(bytes=38400000, lines=600000)],
                      producer_us=600000000)
        check("stream", result, [], {})
        for value in (599000000, 20):
            with self.assertRaises(ValueError):
                check("stream", dict(result, producer_us=value), [], {})
        result["load"][0]["bytes"] -= 1
        with self.assertRaises(ValueError):
            check("stream", result, [], {})

    def test_echo_count_and_nearest_rank(self):
        data = dict(mode="quad", load=[dict(bytes=64, lines=1)] * 3,
                    key_to_next_frame_us=list(range(1, 501)))
        check("quad", data, [], {})
        self.assertEqual((data["p50_us"], data["p95_us"]), (250.5, 475))
        data["key_to_next_frame_us"].pop()
        with self.assertRaises(ValueError):
            check("quad", data, [], {})

    def test_scale_requires_return_to_one(self):
        rows = [dict(total=n, visible=4) for n in (10, 50, 100)]
        result = dict(mode="scale4", remaining=1)
        with self.assertRaises(ValueError):
            check("scale4", result, rows, {10: 1, 50: 1, 100: 1})
        check("scale4", result, rows + [dict(total=1, visible=1)], {10: 1, 50: 1, 100: 1})
