import unittest

from task_trial import Attempt, REASONS, summarize


class TrialTests(unittest.TestCase):
    def test_alternating_order_and_abandonment(self):
        a = Attempt("baseline", 60, 14, 0, REASONS[0])
        b = Attempt("preview", 45, 7, 0, REASONS[0])
        stop = Attempt("preview", 120, 8, 1, REASONS[3])
        stats = summarize([[a, b], [stop, a]])
        self.assertEqual(stats["both_finished"], 1)
        self.assertEqual(stats["median_steps_saved_pct"], 50)
        self.assertEqual(stats["median_seconds_saved_pct"], 25)
        self.assertEqual(stats["preview"]["misdirected"], 1)
        self.assertEqual(stats["preview"]["abandoned"], {REASONS[3]: 1})

    def test_no_successful_pair_is_not_a_speedup(self):
        stats = summarize([[Attempt("preview", 2, 1, 0, REASONS[0]),
                            Attempt("baseline", 1, 0, 1, REASONS[2])]])
        self.assertIsNone(stats["median_seconds_saved_pct"])
        self.assertIsNone(stats["median_steps_saved_pct"])
        self.assertEqual(stats["baseline"]["misdirected"], 1)
