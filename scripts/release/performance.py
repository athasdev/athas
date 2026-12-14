"""Compare platform builds using job timestamps and selected log markers."""
import json
import os
import re
import subprocess
from datetime import datetime
from functools import cache


@cache
def log_options():
    help_text = subprocess.check_output(["gh", "api", "--help"], text=True)
    return ["--allow-escape-sequences"] if "--allow-escape-sequences" in help_text else []


def api(path):
    endpoint = f"repos/{os.environ['GITHUB_REPOSITORY']}/actions/{path}"
    command = ["gh", "api", endpoint]
    if path.endswith("/logs"):
        command.extend(log_options())
    return subprocess.check_output(command).decode(errors="replace")


def seconds(start, end):
    start_time = datetime.fromisoformat(start.replace("Z", "+00:00"))
    end_time = datetime.fromisoformat(end.replace("Z", "+00:00"))
    return int((end_time - start_time).total_seconds())


def duration(item):
    return seconds(item["started_at"], item["completed_at"])


def clock(seconds):
    return f"{seconds // 60}:{seconds % 60:02}" if seconds is not None else "—"


def platforms(jobs):
    result = {}
    for job in jobs:
        match = re.search(r"\b((?:windows|macos|linux)-(?:aarch64|x86_64))\b", job["name"])
        if match and job.get("started_at") and job.get("completed_at"):
            result[match[1]] = job
    return result


def cache_status(log):
    log = log.split("##[group]Run oven-sh/setup-bun", 1)[0]
    if "No cache found." in log:
        return "miss"
    if "Cache restored successfully" in log:
        return "restored"
    return "unknown"


def report(current, previous, logs, ready=None):
    print("### Release builds (min:sec)")
    print("Start delay runs from metadata completion to runner start or cancellation before assignment.")
    print("| Platform | Result | Start delay | Job | Previous job | Compile | Bundle | Cache | Sign app | Notarize app | Notarize DMG |")
    print("|---|---|---:|---:|---:|---:|---:|---|---:|---:|---:|")
    for platform, job in sorted(current.items()):
        assigned = bool(job.get("runner_name") or job.get("steps"))
        steps = {
            step["name"]: duration(step) for step in job.get("steps", [])
            if step.get("completed_at") and step["conclusion"] == "success"
        }
        log = logs(job["id"]) if assigned else ""
        phases = dict(re.findall(r"Athas timing: ([A-Za-z ]+) (\d+s)", log))
        prior = previous.get(platform)
        compile_time = steps.get("Compile Athas and CLI", steps.get("Build (Windows, Linux)"))
        bundle = steps.get("Bundle (macOS)", steps.get("Bundle (Windows, Linux)"))
        start = job["started_at"] if assigned else job["completed_at"]
        delay = seconds(ready, start) if ready and job.get("run_attempt", 1) == 1 else None
        row = [
            platform, job["conclusion"], clock(delay), clock(duration(job) if assigned else None),
            clock(duration(prior) if prior else None), clock(compile_time), clock(bundle), cache_status(log),
        ]
        row.extend(phases.get(key, "—") for key in ("App signing", "App notarization", "DMG notarization"))
        print("| " + " | ".join(row) + " |")


def job_log(job_id):
    try:
        return api(f"jobs/{job_id}/logs")
    except subprocess.CalledProcessError:
        return ""


def jobs(run_id):
    return json.loads(api(f"runs/{run_id}/jobs?per_page=100"))["jobs"]


def main():
    run_id = int(os.environ["GITHUB_RUN_ID"])
    current = jobs(run_id)
    ready = next((job["completed_at"] for job in current if job["name"] == "metadata"), None)
    previous = {}
    try:
        runs = json.loads(api("workflows/release.draft.yml/runs?status=success&branch=main&per_page=10"))
        prior = next((run for run in runs["workflow_runs"] if run["id"] < run_id), None)
        if prior:
            previous = platforms(jobs(prior["id"]))
            print(f"Compared with [run {prior['run_number']}]({prior['html_url']})")
    except subprocess.CalledProcessError:
        print("Previous run unavailable.")
    report(platforms(current), previous, job_log, ready)


if __name__ == "__main__":
    main()
