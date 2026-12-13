#!/usr/bin/env python3
"""BQ-definitions-planet: the glossary is generated from DEF- term nodes, and every change shows, dated."""
import os
import sys

sys.path.insert(0, os.path.dirname(__file__))
import glossary  # noqa: E402


def doc(kind, item, body, ts, branch="main"):
    return {"doc_id": ts, "event": {"kind": kind, "item": item, "body": body, "ts": ts, "branch": branch}}


def create(i, title, body, sec, order, refs=(), status="agreed", code=""):
    meta = {"term": title, "section": sec, "order": order, "source": "test"}
    if code:
        meta["code"] = code
    return {"id": i, "type": "term", "title": title, "body": body, "status": status, "refs": list(refs), "meta": meta}


DOCS = [
    doc("item.create", None, create("DEF-node", "Node", "Anything on the map.", "Where", 2, ["DEF-peer", "D-glossary-v2"]), "2026-11-29T10:00:00Z"),
    doc("item.create", None, create("DEF-fact", "Fact", "Something | that happened.", "Layers", 1, code="Layer::Fact"), "2026-11-29T10:00:01Z"),
    doc("item.create", None, create("DEF-peer", "Peer", "A running copy.", "Where", 3, status="proposed"), "2026-11-29T10:00:02Z"),
    doc("item.create", None, {"id": "BQ-x", "type": "build", "title": "not a term"}, "2026-11-29T10:00:03Z"),
    doc("item.create", None, create("DEF-node", "Node", "a second create is ignored", "Where", 9), "2026-11-29T10:00:04Z"),
    doc("item.edit", "DEF-peer", {"body": "Any running copy of the core.", "why": "319 fix 2"}, "2026-12-02T09:00:00Z"),
    doc("status", "DEF-peer", {"status": "agreed"}, "2026-12-02T09:01:00Z"),
    doc("item.edit", "DEF-fact", {"body": "on a what-if"}, "2026-12-03T09:00:00Z", branch="b-try"),
    doc("link", "DEF-fact", {"refs": ["D-001"]}, "2026-12-03T09:02:00Z"),
]


def test_fold_keeps_terms_in_order_and_skips_branches():
    items = glossary.fold(DOCS)
    assert [i["id"] for i in items] == ["DEF-fact", "DEF-node", "DEF-peer"]
    assert items[0]["body"] == "Something | that happened."   # the record-branch edit doesn't count
    assert items[0]["refs"] == ["D-001"]
    assert items[1]["body"] == "Anything on the map."           # the second create didn't replace it
    assert items[2]["status"] == "agreed" and items[2]["body"] == "Any running copy of the core."


def test_every_change_is_dated_with_what_it_said():
    md = glossary.render(glossary.fold(DOCS))
    assert "- 2026-12-02 **Peer**: meaning was “A running copy.” (319 fix 2)" in md
    assert "- 2026-12-02 **Peer**: status proposed → agreed" in md


def test_render_sections_links_and_escaping():
    md = glossary.render(glossary.fold(DOCS))
    assert md.index("## Layers") < md.index("## Where")
    assert "| **Fact** | Something \\| that happened. | `Layer::Fact` | D-001 | agreed |" in md
    assert "| **Node** | Anything on the map. |  | peer, D-glossary-v2 | agreed |" in md
    assert "3 terms." in md


def test_withdrawn_terms_move_out_of_the_tables():
    md = glossary.render(glossary.fold(DOCS + [doc("status", "DEF-node", {"status": "withdrawn"}, "2026-12-04T00:00:00Z")]))
    assert "## No longer used" in md and "- **Node** (withdrawn)" in md and "| **Node** |" not in md


def test_check_fails_on_a_difference_and_write_fixes_it(tmp=None):
    import json
    import tempfile
    d = tempfile.mkdtemp()
    src, out = os.path.join(d, "ev.json"), os.path.join(d, "G.md")
    json.dump({"events": DOCS}, open(src, "w"))
    old, glossary.PATH = glossary.PATH, out
    try:
        open(out, "w").write("# hand-edited\n")
        assert glossary.main(["--from", src]) == 1
        assert glossary.main(["--from", src, "--write"]) == 0
        assert glossary.main(["--from", src]) == 0
    finally:
        glossary.PATH = old


def test_no_token_skips():
    env = {k: os.environ.pop(k) for k in ("HUB_URL", "HUB_TOKEN") if k in os.environ}
    try:
        assert glossary.main([]) == 0
    finally:
        os.environ.update(env)


if __name__ == "__main__":
    for n, f in list(globals().items()):
        if n.startswith("test_"):
            f()
            print("ok", n)
