"""BQ-session-sync B (371a a): keep open PR branches up to date with main, so none drifts 61 commits behind (#84).

Runs whenever main moves (.github/workflows/keep-fresh.yml). For every open PR into main from this repository:
- skipped if labelled "freeze" (Nowed's word: leave this branch alone), or if it comes from a fork;
- nothing to do if main is already in the branch;
- if main merges in cleanly, a merge commit "Merge main into <branch>" is pushed, as a fast-forward of the branch
  (never a force-push: if the branch moved meanwhile, the push is refused and the next run tries again), then CI is
  started on the branch, because a push made with the built-in token starts no workflows by itself (when the job
  pushes as the keeper App, --pushes-start-ci, the push starts them and the job doesn't);
- if it doesn't merge cleanly (conflicts, or the push is refused for another reason such as main changing workflow
  files, which the job's token may not push), the PR gets one comment saying so, once per branch head: a new
  comment comes only after the branch itself changes.

Merges use `git merge-tree --write-tree` and `git commit-tree`, so no working tree is touched.

    python3 scripts/keep_fresh.py --repo OWNER/NAME [--dry-run]

Needs GH_TOKEN for `gh api` and a clone whose `origin` can be pushed to.
"""
from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys

FREEZE_LABEL = "freeze"
MARK = "<!-- keep-fresh head={sha} -->"
IDENTITY = {"GIT_AUTHOR_NAME": "keep-fresh", "GIT_AUTHOR_EMAIL": "keep-fresh@users.noreply.github.com",
            "GIT_COMMITTER_NAME": "keep-fresh", "GIT_COMMITTER_EMAIL": "keep-fresh@users.noreply.github.com"}


def git(cwd: str, *args: str, check: bool = True) -> subprocess.CompletedProcess:
    return subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True, check=check, env={**os.environ, **IDENTITY})


def plan(prs: list[dict], repo: str, base: str = "main") -> tuple[list[dict], list[dict]]:
    """The PRs to try (oldest first) and the ones skipped, each with why."""
    todo, skipped = [], []
    for p in sorted(prs, key=lambda p: p.get("number") or 0):
        head = p.get("head") or {}
        entry = {"pr": p.get("number"), "branch": head.get("ref", ""), "sha": head.get("sha", "")}
        if p.get("state", "open") != "open" or (p.get("base") or {}).get("ref") != base:
            continue
        if (head.get("repo") or {}).get("full_name") != repo:
            skipped.append({**entry, "why": "from a fork"})
        elif any((lb.get("name") or "").lower() == FREEZE_LABEL for lb in p.get("labels") or []):
            skipped.append({**entry, "why": "labelled freeze"})
        else:
            todo.append(entry)
    return todo, skipped


def try_merge(cwd: str, branch_ref: str, base_ref: str, branch: str) -> dict:
    """Merge base into branch without a working tree. {"state": "up_to_date" | "merged" | "conflict", ...}."""
    if git(cwd, "merge-base", "--is-ancestor", base_ref, branch_ref, check=False).returncode == 0:
        return {"state": "up_to_date"}
    r = git(cwd, "merge-tree", "--write-tree", "--name-only", "--no-messages", branch_ref, base_ref, check=False)
    lines = r.stdout.split("\n")
    if r.returncode == 1:
        return {"state": "conflict", "files": sorted({x for x in lines[1:] if x.strip()})}
    if r.returncode != 0:
        return {"state": "conflict", "files": [], "reason": (r.stderr or "merge-tree failed").strip()[:300]}
    tree = lines[0].strip()
    head, main = git(cwd, "rev-parse", branch_ref).stdout.strip(), git(cwd, "rev-parse", base_ref).stdout.strip()
    commit = git(cwd, "commit-tree", tree, "-p", head, "-p", main,
                 "-m", f"Merge main into {branch} (keep-fresh)\n\nmain is at {main[:12]}; merged cleanly, no hand edits.").stdout.strip()
    return {"state": "merged", "commit": commit, "head": head, "main": main}


def needs_comment(comment_bodies: list[str], head_sha: str) -> bool:
    """One comment per branch head: none yet for this head means comment."""
    return MARK.format(sha=head_sha) not in "\n".join(comment_bodies)


def conflict_comment(head_sha: str, main_sha: str, files: list[str], reason: str = "") -> str:
    why = (f"these files conflict: {', '.join(f'`{f}`' for f in files[:20])}" + (" …" if len(files) > 20 else "")) if files \
        else (reason or "the merge could not be pushed")
    return (f"{MARK.format(sha=head_sha)}\nkeep-fresh couldn't bring this branch up to date with main "
            f"(`{main_sha[:12]}`): {why}.\n\nMerge main into the branch by hand and push; this job keeps it fresh again "
            f"after that. Label the PR `{FREEZE_LABEL}` if it should be left alone. I comment once per branch head, so "
            f"later moves of main won't repeat this.\n\n---\n_keep-fresh (BQ-session-sync B)_")


def push_refusal(stderr: str) -> str:
    """Why a push of a clean merge was refused: "moved" (the branch changed meanwhile; try again next run) or a reason
    for the PR comment."""
    if "workflow" in stderr and ("permission" in stderr or "refusing" in stderr):
        return "the merge was clean, but main changed workflow files and this job's token may not push those"
    if "fetch first" in stderr or "non-fast-forward" in stderr:
        return "moved"
    return "the merge was clean, but GitHub refused the push: " + (stderr.strip().splitlines() or ["no reason given"])[-1][:200]


def gh(*args: str, input_: str | None = None) -> str:
    return subprocess.run(["gh", "api", *args], capture_output=True, text=True, check=True, input=input_).stdout


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--repo", required=True)
    ap.add_argument("--base", default="main")
    ap.add_argument("--dry-run", action="store_true")
    # 389a a: when the job pushes as the keeper App, its pushes start the PR's tests themselves; don't start CI twice
    ap.add_argument("--pushes-start-ci", action="store_true")
    a = ap.parse_args()
    cwd = os.getcwd()
    prs: list[dict] = []
    for page in range(1, 20):
        batch = json.loads(gh(f"repos/{a.repo}/pulls?state=open&base={a.base}&per_page=100&page={page}"))
        prs += batch
        if len(batch) < 100:
            break
    todo, skipped = plan(prs, a.repo, a.base)
    for s in skipped:
        print(f"#{s['pr']} {s['branch']}: skipped ({s['why']})")
    git(cwd, "fetch", "--no-tags", "origin", f"+refs/heads/{a.base}:refs/remotes/origin/{a.base}")
    report = {"updated": [], "up_to_date": [], "not_clean": [], "skipped": skipped}
    for t in todo:
        n, br = t["pr"], t["branch"]
        if git(cwd, "fetch", "--no-tags", "origin", f"+refs/heads/{br}:refs/remotes/origin/{br}", check=False).returncode:
            print(f"#{n} {br}: couldn't fetch; left for the next run")
            continue
        m = try_merge(cwd, f"refs/remotes/origin/{br}", f"refs/remotes/origin/{a.base}", br)
        if m["state"] == "up_to_date":
            report["up_to_date"].append(n)
            continue
        if m["state"] == "merged" and not a.dry_run:
            # never forced: the merge commit is a child of the head we fetched, so it's a fast-forward or it's refused
            p = git(cwd, "push", "origin", f"{m['commit']}:refs/heads/{br}", check=False)
            if p.returncode == 0:
                report["updated"].append(n)
                print(f"#{n} {br}: merged main ({m['main'][:12]}) as {m['commit'][:12]}")
                if not a.pushes_start_ci:
                    try:
                        gh("-X", "POST", f"repos/{a.repo}/actions/workflows/ci.yml/dispatches", "-f", f"ref={br}")
                    except subprocess.CalledProcessError as e:
                        print(f"#{n} {br}: CI not started: {e.stderr.strip()[:200]}")
                continue
            if push_refusal(p.stderr) == "moved":
                print(f"#{n} {br}: the branch moved while merging; left for the next run")
                continue
            m = {"state": "conflict", "files": [], "reason": push_refusal(p.stderr)}
        if m["state"] == "merged":   # dry run
            print(f"#{n} {br}: would merge main cleanly")
            report["updated"].append(n)
            continue
        report["not_clean"].append(n)
        main_sha = git(cwd, "rev-parse", f"refs/remotes/origin/{a.base}").stdout.strip()
        print(f"#{n} {br}: not clean: {m.get('files') or m.get('reason')}")
        if a.dry_run:
            continue
        bodies = json.loads(gh(f"repos/{a.repo}/issues/{n}/comments?per_page=100", "--jq", "[.[].body]"))
        if needs_comment(bodies, t["sha"]):
            gh("-X", "POST", f"repos/{a.repo}/issues/{n}/comments", "-f", f"body={conflict_comment(t['sha'], main_sha, m.get('files', []), m.get('reason', ''))}")
    print(json.dumps({k: v for k, v in report.items() if k != "skipped"}))
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(summary, "a") as f:
            f.write(f"### keep-fresh\nupdated: {report['updated'] or 'none'} · already fresh: {report['up_to_date'] or 'none'} · "
                    f"not clean: {report['not_clean'] or 'none'} · skipped: {[s['pr'] for s in skipped] or 'none'}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
