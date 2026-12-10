#!/usr/bin/env python3
"""Re-queue a CI job that GitHub cancelled because no hosted runner took it (#985).

When no hosted runner takes a job, GitHub cancels it with the annotation "The job was not acquired by
Runner of type hosted even after multiple attempts". This happens mostly to macOS arm64 jobs when
runner capacity is short. The job never ran, so its result says nothing about the change. Before this
script, someone re-ran it by hand. requeue.yml runs this script when a CI run completes. The script
re-runs each job like that, and GitHub re-runs the jobs that depend on it too (`gate` included). It
does so only when:

* the run is still the newest of its concurrency group (ci.yml: event and branch). A re-run joins that
  group, so re-running an older run would cancel the newer one, or push it out of the queue on main;
* the job has no runner and carries that annotation. A job that failed or was cancelled after it ran,
  or was replaced by a newer push, stays as it is: a real failure is never re-run;
* the run has had fewer than MAX_ATTEMPT attempts. Each re-run fires requeue.yml again when it ends.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
from urllib.parse import quote

NOT_ACQUIRED = "was not acquired by Runner"
MAX_ATTEMPT = 3  # the first attempt and two automatic re-runs; after that, a person decides


def to_requeue(run: dict, jobs: list[dict], annotations: dict[int, list[str]], newest_id: int | None) -> list[int]:
    """Ids of the jobs of `run` to run again. `jobs` is the run's latest attempt of each job,
    `annotations` maps a job id to its annotation messages, and `newest_id` is the newest run of
    the same workflow, event and branch."""
    if run.get("status") != "completed" or run.get("run_attempt", 1) >= MAX_ATTEMPT or newest_id != run["id"]:
        return []
    return [j["id"] for j in jobs
            if j.get("conclusion") in ("cancelled", "failure") and not j.get("runner_name")
            and any(NOT_ACQUIRED in m for m in annotations.get(j["id"], []))]


def _gh(*args: str) -> str:
    return subprocess.run(["gh", *args], check=True, capture_output=True, text=True).stdout


def _api(gh, path: str) -> dict | list:
    return json.loads(gh("api", path))


def requeue(repo: str, run_id: int, gh=_gh, dry_run: bool = False) -> list[int]:
    run = _api(gh, f"repos/{repo}/actions/runs/{run_id}")
    newest = _api(gh, f"repos/{repo}/actions/workflows/{run['workflow_id']}/runs?event={run['event']}"
                      f"&branch={quote(run['head_branch'], safe='')}&per_page=1")["workflow_runs"]
    jobs = _api(gh, f"repos/{repo}/actions/runs/{run_id}/jobs?filter=latest&per_page=100")["jobs"]
    # Only a job that never got a runner can carry the annotation: read no other job's.
    annotations = {j["id"]: [a.get("message", "") for a in _api(gh, f"repos/{repo}/check-runs/{j['id']}/annotations")]
                   for j in jobs if j.get("conclusion") in ("cancelled", "failure") and not j.get("runner_name")}
    ids = to_requeue(run, jobs, annotations, newest[0]["id"] if newest else None)
    names = {j["id"]: j["name"] for j in jobs}
    # One job per call: re-running a job starts a new attempt, and GitHub refuses a second one until
    # it ends. Any job left waits for the next completion (the attempt cap still applies).
    for job in ids[:1]:
        print(f"{'would re-run' if dry_run else 're-running'}: {names[job]} (job {job}) of run {run_id}, "
              f"attempt {run.get('run_attempt', 1)}: no hosted runner took it")
        if not dry_run:
            gh("api", "-X", "POST", f"repos/{repo}/actions/jobs/{job}/rerun")
    if not ids:
        print(f"run {run_id}: nothing to re-queue")
    return ids[:1]


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("run_id", type=int, nargs="?", default=None, help="default: $RUN_ID")
    ap.add_argument("--dry-run", action="store_true", help="print the decision, re-run nothing")
    args = ap.parse_args()
    requeue(os.environ["GH_REPO"], args.run_id or int(os.environ["RUN_ID"]), dry_run=args.dry_run)


if __name__ == "__main__":
    main()
