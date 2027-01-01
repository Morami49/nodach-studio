#!/usr/bin/env python3
"""Merge held pull requests once Nowed has approved them on the hub from two devices (BQ-two-device-confirm, 380c a).

Two steps, both run by .github/workflows/approved-merge.yml every 10 minutes (and on Run workflow):

    python3 scripts/approved_merge.py refresh   # each open PR labelled "hold" gets an approval item on the hub,
                                                # APPROVAL-pr-<n>, showing its head, review page, checks and tests
    python3 scripts/approved_merge.py merge     # each approval the hub says is approved (two devices) and not merged:
                                                # check it still matches, remove "hold", merge, mark it merged, deploy

The approval is the hub's; GitHub merging is mechanics (D-one-approval). The job never decides anything a person
should: it merges only exactly the head Nowed approved, only when the required checks passed on that head, and says
why when it doesn't.

As the keeper App (389a a; `merge --as-app`, when the secrets KEEPER_APP_ID and KEEPER_APP_PRIVATE_KEY exist), the job
acts like a person: removing the label re-runs hold.yml, so the job waits for "no-hold-label" to pass on the approved
head before merging (or leaves it for the next run), and the merge's push starts ci on main, so the deploy follows
its normal path (ci, then hub-deploy). Nothing is reported or started on GitHub's behalf.

Fallback, built-in GITHUB_TOKEN (no App secrets), with its two limits:
  1. Removing "hold" with GITHUB_TOKEN doesn't re-run the hold check (GitHub starts no workflow for the built-in
     token's events), and "no-hold-label" is required. So, after checking the label is gone, the job reports
     "no-hold-label" as passed on that head itself.
  2. A GITHUB_TOKEN merge starts no ci on main, so the job starts hub-deploy itself, as automerge does.

Needs HUB_URL and HUB_TOKEN (the hub), GH_TOKEN and GITHUB_REPOSITORY (gh). Pure parts are tested in
test_approved_merge.py.
"""
from __future__ import annotations

import hashlib
import json
import os
import re
import subprocess
import sys
import urllib.request

sys.path.insert(0, os.path.dirname(__file__))
from policy import call_tool  # noqa: E402
from should_automerge import REQUIRED  # noqa: E402

HOLD = "hold"
HOLD_CHECK = "no-hold-label"
REVIEW_LINK = re.compile(r"https://(?:claude\.ai/(?:code/)?artifact/[\w-]+|staging\.nodach\.com/[^\s)>\]]*)")


def approval_id(pr: int) -> str:
    return f"APPROVAL-pr-{pr}"


def review_link(body: str | None) -> str:
    """The review page Nowed opens (G-review-visible): the first artifact link in the PR body, else a staging link."""
    links = REVIEW_LINK.findall(body or "")
    art = [l for l in links if "claude.ai" in l]
    return (art or links or [""])[0]


def checks_view(runs: list[dict]) -> list[dict]:
    """One row per check name (its latest run), required ones first: what the approval shows."""
    latest: dict[str, dict] = {}
    for r in sorted(runs or [], key=lambda r: r.get("started_at") or ""):
        latest[r.get("name") or "?"] = {"name": r.get("name") or "?", "conclusion": r.get("conclusion") or r.get("status") or "pending",
                                        "url": r.get("html_url") or ""}
    req = [HOLD_CHECK] + REQUIRED
    return sorted(latest.values(), key=lambda c: (c["name"] not in req, req.index(c["name"]) if c["name"] in req else 0, c["name"]))


def tests_view(checks: list[dict]) -> dict:
    """The tests in one line: how many required test checks passed, and which didn't."""
    tests = [c for c in checks if c["name"] in REQUIRED]
    bad = [f'{c["name"]} {c["conclusion"]}' for c in tests if c["conclusion"] != "success"]
    missing = [n for n in REQUIRED if n not in {c["name"] for c in tests}]
    ok = len(tests) - len(bad)
    summary = f"{ok} of {len(REQUIRED)} test suites passed" + (f"; not passed: {', '.join(bad + [m + ' not run' for m in missing])}" if bad or missing else "")
    url = next((c["url"] for c in tests if c["url"]), "")
    return {"summary": summary, "url": url, "passed": not bad and not missing}


def meta_for(repo: str, pr: dict, runs: list[dict]) -> dict:
    checks = checks_view(runs)
    return {"target": {"kind": "pr", "repo": repo, "pr": pr["number"], "sha": pr["head"]["sha"], "title": pr.get("title", ""),
                       "url": pr.get("html_url", "")},
            "review_url": review_link(pr.get("body")), "checks": checks, "tests": tests_view(checks)}


def refresh_writes(repo: str, pr: dict, runs: list[dict], existing: dict | None) -> list[dict]:
    """write_event calls that make the hub's approval item match the PR now (none when nothing changed)."""
    meta = meta_for(repo, pr, runs)
    aid = approval_id(pr["number"])
    if not existing:
        return [{"kind": "item.create", "item": None, "idempotency_key": f"approval/{aid}/create",
                 "body": {"id": aid, "type": "approval", "title": f"Merge #{pr['number']}: {pr.get('title', '')}"[:200],
                          "status": "open", "refs": ["BQ-two-device-confirm", "D-one-approval"], "meta": meta,
                          "body": "Approve from two of your devices (Studio → Approvals). Once both confirm, the approved-merge "
                                  "job removes the hold label and merges exactly this head."}}]
    old = existing.get("meta") or {}
    if all(old.get(k) == meta[k] for k in meta):
        return []
    key = json.dumps(meta, sort_keys=True)
    return [{"kind": "item.edit", "item": aid, "idempotency_key": f"approval/{aid}/edit/{hashlib.sha256(key.encode()).hexdigest()[:16]}", "body": {"meta": meta}}]


def hold_check_passed(runs: list[dict]) -> bool:
    """Has the hold check passed on this head since the label came off? (its latest run is what counts)"""
    hold = [r for r in runs or [] if r.get("name") == HOLD_CHECK]
    if not hold:
        return False
    return max(hold, key=lambda r: r.get("started_at") or "").get("conclusion") == "success"


def merge_decision(approval: dict, pr: dict, runs: list[dict]) -> tuple[str, str]:
    """("merge", why) or ("skip", why) for one approved PR. Merges only the exact head approved, with tests green."""
    if pr.get("state") != "open" or pr.get("merged"):
        return "skip", f"#{pr.get('number')} is {'merged' if pr.get('merged') else pr.get('state')}: nothing to do"
    if (pr.get("base") or {}).get("ref") != "main":
        return "skip", f"#{pr['number']} targets {(pr.get('base') or {}).get('ref')}, not main"
    # BQ-approvals-misfire: an approval acts on its own PR only (APPROVAL-pr-98 can never take hold off #56)
    if approval.get("id") and approval.get("id") != approval_id(pr["number"]):
        return "skip", f"{approval.get('id')} names #{pr['number']}, but only {approval_id(pr['number'])} may act on it"
    if pr["head"]["sha"] != approval.get("sha"):
        return "skip", (f"#{pr['number']} moved after the approval (approved {str(approval.get('sha'))[:7]}, head now "
                        f"{pr['head']['sha'][:7]}): the approval doesn't cover it; approve the new head")
    # same as hub_core::code_host (BQ-hub-wake-rows): a conflicting PR can't merge and GitHub runs no hold check on it
    if pr.get("mergeable") is False:
        return "skip", f"#{pr['number']} conflicts with main: merge main into it first; hold stays on"
    t = tests_view(checks_view(runs))
    if not t["passed"]:
        return "skip", f"#{pr['number']}: {t['summary']}: merges once they pass"
    return "merge", f"#{pr['number']} at {pr['head']['sha'][:7]}: approved on the hub from two devices ({approval.get('id')}), tests passed"


# ---- the side effects (gh and the hub); kept thin ----

def gh(*args: str, input: str | None = None) -> str:
    return subprocess.run(["gh", "api", *args], capture_output=True, text=True, check=True, input=input).stdout


def hub_get(path: str) -> dict:
    url, token = os.environ["HUB_URL"].rstrip("/"), os.environ["HUB_TOKEN"]
    req = urllib.request.Request(url + path, headers={"authorization": f"Bearer {token}", "accept": "application/json",
                                                      "user-agent": "clanstack-approved-merge/1 (+github actions)"})
    with urllib.request.urlopen(req, timeout=20) as r:
        return json.load(r)


def hub_write(w: dict) -> dict:
    return call_tool(os.environ["HUB_URL"], os.environ["HUB_TOKEN"], "write_event", w)


def runs_for(repo: str, sha: str) -> list[dict]:
    return json.loads(gh(f"repos/{repo}/commits/{sha}/check-runs?per_page=100", "--jq", "[.check_runs[] | {name, conclusion, status, started_at, html_url}]"))


def refresh(repo: str) -> int:
    prs = json.loads(gh(f"repos/{repo}/pulls?state=open&base=main&per_page=100"))
    held = [p for p in prs if HOLD in {(l.get("name") or "").lower() for l in p.get("labels") or []}]
    for pr in held:
        try:
            existing = call_tool(os.environ["HUB_URL"], os.environ["HUB_TOKEN"], "read_item", {"id": approval_id(pr["number"])})
        except Exception:  # not on the record yet (or unreadable): create it; the idempotency key stops doubles
            existing = None
        existing = existing if isinstance(existing, dict) and existing.get("id") else None
        for w in refresh_writes(repo, pr, runs_for(repo, pr["head"]["sha"]), existing):
            r = hub_write(w)
            print(f"#{pr['number']}: {w['kind']} {approval_id(pr['number'])}: {'refused: ' + str(r.get('error')) if r.get('refused') else 'ok'}")
    print(f"{len(held)} held pull request(s) have an approval on the hub")
    return 0


def wait_for_hold_check(repo: str, sha: str, tries: int = 12, pause: float = 10.0) -> bool:
    """As the App: removing the label re-runs hold.yml; wait up to about two minutes for it to pass on `sha`."""
    import time
    for i in range(tries):
        if hold_check_passed(runs_for(repo, sha)):
            return True
        time.sleep(pause)
    return False


def merge(repo: str, as_app: bool = False) -> int:
    ready = hub_get("/approvals/ready").get("ready") or []
    server, run_id = os.environ.get("GITHUB_SERVER_URL", "https://github.com"), os.environ.get("GITHUB_RUN_ID", "local")
    run_url = f"{server}/{repo}/actions/runs/{run_id}"
    last = ""
    for a in ready:
        if a.get("repo") and a["repo"].lower() != repo.lower():
            continue
        n = a["pr"]
        pr = json.loads(gh(f"repos/{repo}/pulls/{n}"))
        decision, why = merge_decision(a, pr, runs_for(repo, pr["head"]["sha"]))
        print(f"{decision}: {why}")
        if decision != "merge":
            continue
        sha = pr["head"]["sha"]
        subprocess.run(["gh", "api", "-X", "DELETE", f"repos/{repo}/issues/{n}/labels/{HOLD}"], capture_output=True, text=True)
        labels = json.loads(gh(f"repos/{repo}/issues/{n}/labels", "--jq", "[.[].name]"))
        if HOLD in {l.lower() for l in labels}:
            print(f"#{n}: the hold label is still there; not merging")
            continue
        if as_app:
            # the App's label removal re-ran hold.yml like a person's would; merge once it has passed on this head
            if not wait_for_hold_check(repo, sha):
                print(f"#{n}: the hold check hasn't passed on {sha[:7]} yet; the label is off, so the next run merges it")
                continue
        else:
            # fallback (built-in token): its label removal starts no workflow, so report the label state ourselves
            gh("-X", "POST", f"repos/{repo}/check-runs", "-f", f"name={HOLD_CHECK}", "-f", f"head_sha={sha}", "-f", "status=completed",
               "-f", "conclusion=success", "-f", "output[title]=Not held: label removed after two-device approval",
               "-f", f"output[summary]=The approved-merge job removed the hold label after {a['id']} was approved on the hub from two devices ({run_url}).")
        try:
            merged = gh("-X", "PUT", f"repos/{repo}/pulls/{n}/merge", "-f", "merge_method=merge", "-f", f"sha={sha}",
                        "-f", f"commit_title=Merge pull request #{n} (approved on the hub from two devices: {a['id']})", "--jq", ".sha").strip()
        except subprocess.CalledProcessError as e:
            print(f"#{n}: GitHub refused the merge ({(e.stderr or '').strip()[:200]}): left for the next run")
            continue
        print(f"merged #{n} as {merged}")
        r = hub_write({"kind": "status", "item": a["id"], "idempotency_key": f"approval/{a['id']}/merged/{sha}",
                       "body": {"status": "merged", "merged_sha": merged, "run": run_url}})
        if r.get("refused"):
            print(f"{a['id']}: the hub refused the merged status: {r.get('error')}")
        gh(f"repos/{repo}/issues/{n}/comments", "-f", f"body=Merged after two-device approval on the hub ({a['id']}), "
           f"exactly at {sha[:7]}. Run: {run_url}\n\n---\n_Generated by the approved-merge job_")
        last = merged
    if last and as_app:
        print(f"merged up to {last}: its push starts ci on main, and the deploy follows from there")
    elif last:
        # fallback (built-in token): its merge starts no ci on main, so start the deploy here (as automerge does)
        gh("-X", "POST", f"repos/{repo}/actions/workflows/hub-deploy.yml/dispatches", "-f", "ref=main", "-f", f"inputs[sha]={last}")
        print(f"production deploy started for {last}")
    elif not ready:
        print("no approvals waiting to merge")
    return 0


def main(argv=None) -> int:
    argv = sys.argv[1:] if argv is None else argv
    repo = os.environ.get("GITHUB_REPOSITORY", "")
    if argv[:1] == ["refresh"]:
        return refresh(repo)
    if argv[:1] == ["merge"]:
        return merge(repo, as_app="--as-app" in argv[1:])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
