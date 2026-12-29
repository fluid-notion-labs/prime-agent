#!/usr/bin/env python3
"""Tests for the stat parsing and summary in seeded-measure.py."""
import importlib.util
import pathlib
import unittest

spec = importlib.util.spec_from_file_location("seeded_measure", pathlib.Path(__file__).with_name("seeded-measure.py"))
seeded_measure = importlib.util.module_from_spec(spec)
spec.loader.exec_module(seeded_measure)

LINE = (
    "pa-merida frames root=13 transcript=13 rebuilds=13 transcript_ms=0.2 transcript_max_ms=0.1 "
    "row_updates=20 rows_copied=40 gap_max_ms=84.0 gap>16=13 gap>100=2 cpu_proc=227% cpu_main=96%"
)


class SeededMeasureTest(unittest.TestCase):
    def test_summary_of_two_seconds(self):
        row = seeded_measure.parse_stat(LINE)
        idle = seeded_measure.parse_stat(LINE.replace("root=13", "root=1").replace("gap_max_ms=84.0", "gap_max_ms=500.0"))
        self.assertEqual(
            seeded_measure.summarize([row, idle]),
            {
                "seconds": 2,
                "paints_per_s": 7.0,
                "row_updates_per_s": 20.0,
                "rows_copied_per_s": 40.0,
                "transcript_ms_per_s": 0.2,
                "transcript_max_ms": 0.1,
                "gap_max_ms": 500.0,
                "gap_over_16": 26,
                "gap_over_100": 4,
                "cpu_proc_mean": 227.0,
                "cpu_main_mean": 96.0,
                "cpu_main_max": 96.0,
            },
        )

    def test_non_stat_lines_are_ignored(self):
        self.assertIsNone(seeded_measure.parse_stat("pa-merida ready"))


if __name__ == "__main__":
    unittest.main()
