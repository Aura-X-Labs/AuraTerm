import hashlib
import platform
import tempfile
import unittest
from pathlib import Path

from benchmark import MODES, save, summarize


class BenchmarkTest(unittest.TestCase):
    def test_summary_requires_one_build_complete_samples_and_cleanup(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            binary = directory / "probe"
            binary.write_bytes(b"release")
            digest = hashlib.sha256(binary.read_bytes()).hexdigest()
            for mode in MODES:
                sample = dict(mode=mode)
                report = dict(platform=platform.system(), binary_sha256=digest,
                              diagnostic_only=True, closed=1, close_us=[1], result=sample,
                              resources=[], switch_us={})
                if mode == "prompt":
                    sample["launch_to_prompt_us"] = 321
                    report = dict(runs=[report] * 10)
                elif mode.startswith("scale"):
                    visible = int(mode[-1])
                    sample["remaining"] = 1
                    report.update(closed=100, switch_us=dict.fromkeys((10, 50, 100), 1000))
                    report["resources"] = [dict(total=n, visible=visible, shells=n)
                                           for n in (1, 10, 50, 100) if n >= visible]
                    report["resources"].append(dict(total=1, visible=1, shells=1))
                elif mode == "stream":
                    sample.update(load=[dict(lines=600000, bytes=38400000)], producer_us=600000000)
                else:
                    report["closed"] = 4 if mode == "quad" else 1
                    sample.update(load=[dict(lines=1, bytes=64)] * (report["closed"] - 1),
                                  key_to_next_frame_us=list(range(1, 501)))
                if mode != "prompt":
                    report["close_us"] = [1] * report["closed"]
                save(directory / (mode + ".json"), report)
            result = summarize(directory, binary)
            self.assertTrue(result["diagnostic_only"])
            self.assertEqual(result["warm_median_us"], 321)
            self.assertEqual(result["quad"]["p95_us"], 475)
            with self.assertRaises(FileExistsError):
                save(directory / "quad.json", {})
            binary.write_bytes(b"another build")
            with self.assertRaisesRegex(ValueError, "inconsistent build"):
                summarize(directory, binary)
            binary.write_bytes(b"release")
            (directory / "scale1.json").unlink()
            report["close_us"].pop()
            save(directory / "scale1.json", report)
            with self.assertRaisesRegex(ValueError, "cleanup"):
                summarize(directory, binary)
            (directory / "scale1.json").unlink()
            report["close_us"].append(1)
            report["resources"][-1]["shells"] = 2
            save(directory / "scale1.json", report)
            with self.assertRaisesRegex(ValueError, "shell count"):
                summarize(directory, binary)
