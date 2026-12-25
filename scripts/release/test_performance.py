import io
import unittest
from contextlib import redirect_stdout

from performance import cache_status, platforms, report


class PerformanceTest(unittest.TestCase):
    def test_cache_results(self):
        self.assertEqual(cache_status("Cache hit for restore-key: x\nCache restored successfully"), "restored")
        self.assertEqual(cache_status("No cache found.\nCache saved successfully"), "miss")
        self.assertEqual(cache_status(""), "unknown")
        self.assertEqual(cache_status("##[group]Run oven-sh/setup-bun@v2\nCache restored successfully"), "unknown")

    def test_platform_comparison(self):
        times = {"started_at": "2026-12-12T10:00:00Z", "completed_at": "2026-12-12T10:12:34Z"}
        job = {
            **times, "id": 4, "name": "build (macos-latest, macos, macos-x86_64, x86_64-apple-darwin)",
            "conclusion": "success", "steps": [
                {**times, "name": "Compile Athas and CLI", "conclusion": "success"},
                {**times, "name": "Bundle (Windows, Linux)", "conclusion": "skipped"},
            ],
        }
        jobs = platforms([job, {"name": "metadata"}, {"name": "assemble"}])
        log = "Cache restored successfully\nAthas timing: App signing 4s\nAthas timing: DMG notarization 51s"
        with redirect_stdout(io.StringIO()) as output:
            report(jobs, jobs, lambda _: log, "2026-12-12T09:58:30Z")
        self.assertIn("macos-x86_64 | success | 1:30 | 12:34 | 12:34 | 12:34 | — | restored | 4s | — | 51s", output.getvalue())

    def test_failed_job_without_previous_run_or_logs(self):
        job = {
            "id": 3, "name": "build (windows-latest, windows, windows-aarch64, aarch64-pc-windows-msvc)",
            "started_at": "2026-12-12T10:00:00Z", "completed_at": "2026-12-12T10:01:02Z",
            "conclusion": "failure", "runner_name": "runner", "steps": [],
        }
        with redirect_stdout(io.StringIO()) as output:
            report(platforms([job]), {}, lambda _: "")
        self.assertIn("windows-aarch64 | failure | — | 1:02 | — | — | — | unknown", output.getvalue())

    def test_cancelled_before_assignment(self):
        job = {
            "id": 1, "name": "build (macos-latest, macos, macos-x86_64, x86_64-apple-darwin)",
            "started_at": "2026-12-14T19:43:15Z", "completed_at": "2026-12-14T19:58:17Z",
            "conclusion": "cancelled", "runner_name": "", "steps": [],
        }
        with redirect_stdout(io.StringIO()) as output:
            report(platforms([job]), {}, self.fail, "2026-12-14T19:43:14Z")
        self.assertIn("macos-x86_64 | cancelled | 15:03 | — | —", output.getvalue())
