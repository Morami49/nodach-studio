"""BQ-two-device-confirm: the approved-merge job's decisions (scripts/approved_merge.py). Names follow G-test-names."""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from approved_merge import checks_view, hold_check_passed, merge_decision, meta_for, refresh_writes, review_link, tests_view  # noqa: E402
from should_automerge import REQUIRED  # noqa: E402

GREEN = [{"name": n, "conclusion": "success", "started_at": "2026-12-09T15:00:00Z", "html_url": f"https://gh/runs/{n}"} for n in REQUIRED]
PR = {"number": 121, "state": "open", "merged": False, "base": {"ref": "main"}, "head": {"sha": "a" * 40},
      "title": "Two-device confirm", "html_url": "https://github.com/x/pull/121",
      "body": "**HIGH RISK**\nReview: https://claude.ai/code/artifact/abc-123 and https://staging.nodach.com/studio#approvals"}
APPROVED = {"id": "APPROVAL-pr-121", "pr": 121, "sha": "a" * 40, "repo": "Morami49/nodach-studio"}


def test_two_device_confirm_review_link_prefers_the_artifact():
    assert review_link(PR["body"]) == "https://claude.ai/code/artifact/abc-123"
    assert review_link("see https://staging.nodach.com/studio#approvals.") == "https://staging.nodach.com/studio#approvals."
    assert review_link(None) == ""


def test_two_device_confirm_approval_shows_checks_and_tests():
    runs = GREEN + [{"name": "no-hold-label", "conclusion": "failure", "started_at": "2026-12-09T15:00:00Z"},
                    {"name": "engine", "conclusion": "failure", "started_at": "2026-12-09T14:00:00Z"}]  # an older run
    checks = checks_view(runs)
    assert [c["name"] for c in checks][:2] == ["no-hold-label", "engine"]
    assert {c["name"]: c["conclusion"] for c in checks}["engine"] == "success", "the latest run counts"
    t = tests_view(checks)
    assert t["passed"] and t["summary"] == f"{len(REQUIRED)} of {len(REQUIRED)} test suites passed"
    bad = tests_view(checks_view([r for r in GREEN if r["name"] != "studio"] + [{"name": "hub", "conclusion": "failure", "started_at": "z"}]))
    assert not bad["passed"] and "hub failure" in bad["summary"] and "studio not run" in bad["summary"]
    m = meta_for("Morami49/nodach-studio", PR, GREEN)
    assert m["target"] == {"kind": "pr", "repo": "Morami49/nodach-studio", "pr": 121, "sha": "a" * 40,
                           "title": "Two-device confirm", "url": "https://github.com/x/pull/121"}
    assert m["review_url"].startswith("https://claude.ai/code/artifact/")


def test_two_device_confirm_refresh_creates_then_edits_only_on_change():
    first = refresh_writes("Morami49/nodach-studio", PR, GREEN, None)
    assert [w["kind"] for w in first] == ["item.create"] and first[0]["body"]["id"] == "APPROVAL-pr-121"
    assert first[0]["body"]["type"] == "approval"
    same = {"id": "APPROVAL-pr-121", "meta": first[0]["body"]["meta"]}
    assert refresh_writes("Morami49/nodach-studio", PR, GREEN, same) == []
    moved = dict(PR, head={"sha": "b" * 40})
    w = refresh_writes("Morami49/nodach-studio", moved, GREEN, same)
    assert w[0]["kind"] == "item.edit" and w[0]["body"]["meta"]["target"]["sha"] == "b" * 40


def test_two_device_confirm_merges_only_the_approved_head_with_tests_green():
    assert merge_decision(APPROVED, PR, GREEN)[0] == "merge"
    d, why = merge_decision(APPROVED, dict(PR, head={"sha": "b" * 40}), GREEN)
    assert d == "skip" and "moved after the approval" in why
    d, why = merge_decision(APPROVED, PR, GREEN[:-1])
    assert d == "skip" and "not run" in why
    assert merge_decision(APPROVED, dict(PR, state="closed"), GREEN)[0] == "skip"
    assert merge_decision(APPROVED, dict(PR, merged=True), GREEN)[0] == "skip"
    assert merge_decision(APPROVED, dict(PR, base={"ref": "b-other"}), GREEN)[0] == "skip"


def test_two_device_confirm_as_app_waits_for_the_hold_check():
    # as the keeper App the label removal re-runs hold.yml: merge only once its latest run on this head has passed
    assert not hold_check_passed([])
    assert not hold_check_passed([{"name": "no-hold-label", "conclusion": "failure", "started_at": "2026-12-09T15:00:00Z"}])
    assert hold_check_passed([{"name": "no-hold-label", "conclusion": "failure", "started_at": "2026-12-09T15:00:00Z"},
                              {"name": "no-hold-label", "conclusion": "success", "started_at": "2026-12-09T15:05:00Z"}])
    assert not hold_check_passed([{"name": "no-hold-label", "conclusion": None, "started_at": "2026-12-09T15:06:00Z"},
                                  {"name": "no-hold-label", "conclusion": "success", "started_at": "2026-12-09T15:05:00Z"}]), "a re-run still going"


def test_approvals_misfire_fallback_acts_on_its_own_pr_only_and_skips_conflicts():
    # the Actions fallback keeps the hub's rules: APPROVAL-pr-98 never acts on #121, and a conflicting PR keeps hold
    crossed = dict(APPROVED, id="APPROVAL-pr-98")
    d, why = merge_decision(crossed, PR, GREEN)
    assert d == "skip" and "only APPROVAL-pr-121" in why, why
    d, why = merge_decision(APPROVED, dict(PR, mergeable=False), GREEN)
    assert d == "skip" and "conflicts with main" in why, why
    assert merge_decision(APPROVED, dict(PR, mergeable=None), GREEN)[0] == "merge", "still being worked out isn't a conflict"


if __name__ == "__main__":
    for name, fn in list(globals().items()):
        if name.startswith("test_"):
            fn()
            print("ok", name)
