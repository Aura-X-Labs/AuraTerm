import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import workload
from fixture import verify_fixture


class FixtureTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "logs.bin"

    def generate(self, count):
        with self.path.open("wb") as stream:
            workload.generate(stream, count, 0)

    def test_ci_and_full_fixtures_match_the_reference(self):
        for count in (12_000, 600_000):
            with self.subTest(count=count):
                self.generate(count)
                report = verify_fixture(self.path)
                self.assertEqual(report["lines"], count)
                self.assertEqual(report["bytes"], count * 64)

    def test_rejects_truncation_and_diagnoses_changed_reference_record(self):
        self.generate(11_999)
        with self.assertRaisesRegex(ValueError, "complete P0 fixture"):
            verify_fixture(self.path)
        self.generate(12_000)
        with self.path.open("r+b") as stream:
            stream.seek(255 * 64)
            stream.write(b"?")
        with self.assertRaisesRegex(ValueError, "reference mismatch at line 256"):
            verify_fixture(self.path)

    def test_sha_detects_formatter_drift_outside_sampled_records(self):
        original = workload.log_line

        def changed(n):
            data = original(n)
            return data.replace(b"ok", b"OK") if n == 100 else data

        with patch.object(workload, "log_line", changed):
            self.generate(12_000)
            with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
                verify_fixture(self.path)
