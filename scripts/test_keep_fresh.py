"""BQ-session-sync B: keep-fresh merges main into open PR branches when clean, never force-pushes, skips 'freeze',
and comments once per branch head when it can't."""
import os
import subprocess
import tempfile

from keep_fresh import conflict_comment, needs_comment, plan, push_refusal, try_merge, git

R = "Morami49/nodach-studio"


def pr(n, branch, labels=(), repo=R, base="main", sha="s"):
    return {"number": n, "state": "open", "base": {"ref": base}, "labels": [{"name": x} for x in labels],
            "head": {"ref": branch, "sha": sha + str(n), "repo": {"full_name": repo}}}


def test_plan_skips_freeze_and_forks_and_other_bases():
    todo, skipped = plan([pr(3, "b-c"), pr(1, "b-a", labels=["Freeze"]), pr(2, "b-b", repo="x/fork"), pr(4, "b-d", base="b-c"),
                          pr(5, "b-e", labels=["hold"])], R)
    assert [t["pr"] for t in todo] == [3, 5], "held PRs are kept fresh too; only freeze stops the job"
    assert [(s["pr"], s["why"]) for s in skipped] == [(1, "labelled freeze"), (2, "from a fork")]


def _repo():
    d = tempfile.mkdtemp()
    origin = os.path.join(d, "origin.git")
    subprocess.run(["git", "init", "-q", "--bare", "-b", "main", origin], check=True)
    w = os.path.join(d, "w")
    subprocess.run(["git", "clone", "-q", origin, w], check=True, capture_output=True)
    def commit(path, text, msg):
        with open(os.path.join(w, path), "w") as f:
            f.write(text)
        git(w, "add", path)
        git(w, "commit", "-qm", msg)
    commit("a.txt", "one\n", "base")
    git(w, "push", "-q", "origin", "HEAD:main")
    git(w, "checkout", "-qb", "b-clean"); commit("b.txt", "pr\n", "pr work"); git(w, "push", "-q", "origin", "b-clean")
    git(w, "checkout", "-q", "main"); git(w, "checkout", "-qb", "b-clash"); commit("a.txt", "theirs\n", "clash"); git(w, "push", "-q", "origin", "b-clash")
    git(w, "checkout", "-q", "main"); commit("a.txt", "two\n", "main moves"); git(w, "push", "-q", "origin", "main")
    git(w, "fetch", "-q", "origin")
    return w


def test_clean_merge_is_a_fast_forward_of_the_branch_and_pushes_without_force():
    w = _repo()
    m = try_merge(w, "refs/remotes/origin/b-clean", "refs/remotes/origin/main", "b-clean")
    assert m["state"] == "merged", m
    parents = git(w, "rev-list", "--parents", "-n1", m["commit"]).stdout.split()[1:]
    assert parents == [m["head"], m["main"]], "branch head first, then main: a plain merge commit"
    assert git(w, "show", f"{m['commit']}:a.txt").stdout == "two\n" and git(w, "show", f"{m['commit']}:b.txt").stdout == "pr\n"
    assert git(w, "push", "origin", f"{m['commit']}:refs/heads/b-clean", check=False).returncode == 0
    git(w, "fetch", "-q", "origin")
    assert try_merge(w, "refs/remotes/origin/b-clean", "refs/remotes/origin/main", "b-clean") == {"state": "up_to_date"}


def test_a_branch_that_moved_meanwhile_refuses_the_push():
    w = _repo()
    m = try_merge(w, "refs/remotes/origin/b-clean", "refs/remotes/origin/main", "b-clean")
    git(w, "checkout", "-q", "-b", "other", "refs/remotes/origin/b-clean")
    with open(os.path.join(w, "c.txt"), "w") as f:
        f.write("someone pushed\n")
    git(w, "add", "c.txt"); git(w, "commit", "-qm", "moved"); git(w, "push", "-q", "origin", "other:b-clean")
    p = git(w, "push", "origin", f"{m['commit']}:refs/heads/b-clean", check=False)
    assert p.returncode != 0 and push_refusal(p.stderr) == "moved", p.stderr


def test_conflicts_name_the_files():
    w = _repo()
    m = try_merge(w, "refs/remotes/origin/b-clash", "refs/remotes/origin/main", "b-clash")
    assert m == {"state": "conflict", "files": ["a.txt"]}, m


def test_one_comment_per_branch_head():
    body = conflict_comment("abc123", "def4567890123", ["a.txt"])
    assert "`a.txt`" in body and "def456789012" in body and "freeze" in body
    assert needs_comment([], "abc123")
    assert not needs_comment(["hi", body], "abc123"), "main moving again doesn't repeat it"
    assert needs_comment([body], "newhead"), "after the branch itself changes, a new conflict is worth saying"


def test_push_refusals():
    wf = "! [remote rejected] x -> b (refusing to allow a GitHub App to create or update workflow `.github/workflows/a.yml` without `workflows` permission)"
    assert "workflow files" in push_refusal(wf)
    assert push_refusal(" ! [rejected] x -> b (fetch first)") == "moved"
    assert push_refusal("remote: protected branch").startswith("the merge was clean, but GitHub refused")


if __name__ == "__main__":
    for name, fn in list(globals().items()):
        if name.startswith("test_"):
            fn()
            print("ok", name)
