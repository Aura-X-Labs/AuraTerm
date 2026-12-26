import io
import unittest
from unittest.mock import patch

from compare import SAMPLES, compare, summarize, template
from workload import echo, generate, log_line, verify


class WorkloadTest(unittest.TestCase):
    def test_record_format_and_capture(self):
        output = io.BytesIO()
        generate(output, 2, 0)
        self.assertEqual(output.getvalue().splitlines(keepends=True)[0],
                         "\x1b[38;2;001;128;200m000000001 AuraTerm 中文 e\u0301 status=ok\x1b[0m\r\n".encode())
        output.seek(0)
        self.assertEqual(verify(output, 2), {"lines": 2, "bytes": 128})
        for data in [log_line(2) + log_line(1), log_line(1) * 2,
                     output.getvalue()[:-1], output.getvalue() + b"x"]:
            with self.assertRaises(ValueError):
                verify(io.BytesIO(data), 2)

    def test_slow_writer_does_not_drop_lines(self):
        output = io.BytesIO()
        with patch("workload.time.monotonic", side_effect=[0, 0, 3, 3]), \
                patch("workload.time.sleep") as sleep:
            generate(output, 3, 1)
            sleep.assert_called_once_with(1)
        output.seek(0)
        self.assertEqual(verify(output, 3)["lines"], 3)

    def test_echo_markers_and_early_stop(self):
        output = io.BytesIO()
        echo(iter("A\rB\x1bC").__next__, output, 500)
        self.assertEqual(output.getvalue(), b"READY\r\n000001 A\r\n000002 B\r\n")


class CompareTest(unittest.TestCase):
    def setUp(self):
        self.data = template()
        self.data["setup"] = dict.fromkeys(self.data["setup"], "test")
        for pair in self.data["rounds"]:
            pair["webgl"] = True
            for key, n in SAMPLES.items():
                pair["baseline"][key] = [1.0] * n
                pair["gpui"][key] = [0.8 if key == "quad_ms" else 1.1] * n

    def test_exact_thresholds_and_nearest_rank(self):
        self.assertEqual(compare(self.data)["performance_only"], "pass")
        group = self.data["rounds"][0]["baseline"]
        group["idle_ms"] = list(range(500, 0, -1))
        self.assertEqual(summarize(group)["idle_ms"],
                         {"p50": 250.5, "p95": 475, "min": 1, "max": 500, "count": 500})

    def test_inconsistent_results_need_retest(self):
        for key, value in [("quad_ms", 0.81), ("warm_ms", 0.99), ("memory_10_mib", 1.2)]:
            first = self.data["rounds"][0]["gpui"]
            original = first[key]
            first[key] = [value] * SAMPLES[key]
            self.assertEqual(compare(self.data)["performance_only"], "retest")
            first[key] = original

    def test_memory_alternative_and_hard_regression(self):
        for pair in self.data["rounds"]:
            pair["gpui"]["quad_ms"] = [1.0] * 500
        self.assertEqual(compare(self.data)["performance_only"], "stop")
        for pair in self.data["rounds"]:
            pair["gpui"]["memory_10_mib"] = [0.7]
        self.assertEqual(compare(self.data)["performance_only"], "pass")
        for pair in self.data["rounds"]:
            pair["gpui"]["warm_ms"] = [1.11] * 10
        self.assertEqual(compare(self.data)["performance_only"], "stop")

    def test_reject_bad_samples(self):
        for values in [[1] * 499, [0] * 500, [float("nan")] * 500, [True] * 500]:
            self.data["rounds"][2]["gpui"]["quad_ms"] = values
            with self.assertRaises(ValueError):
                compare(self.data)
