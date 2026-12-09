#!/usr/bin/env python3
"""engine/GLOSSARY.md, generated from the record (BQ-definitions-planet, 319c a).

Definitions live on the record: one term node (DEF-<slug>, type term) per word, on Studio's Definitions planet
(Home > Definitions). A term changes by a new dated edit on its node, never silently: every item.edit and status
change on a DEF- node is listed under Changes in the file, with what it said before.

    python3 scripts/glossary.py            # check: exit 1 when engine/GLOSSARY.md and the record differ
    python3 scripts/glossary.py --write    # rewrite engine/GLOSSARY.md from the record
    python3 scripts/glossary.py --from events.json   # use saved read_events docs instead of the hub

Needs HUB_URL and HUB_TOKEN (a read token is enough). Without them the check is skipped with a warning, and an
unreachable hub warns too: only a real difference fails.
"""
from __future__ import annotations

import argparse
import json
import os
import sys

sys.path.insert(0, os.path.dirname(__file__))
from policy import read_hub  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PATH = os.path.join(ROOT, "engine", "GLOSSARY.md")
PLANET = "https://studio.nodach.com/#/home/definitions"


def fold(docs: list[dict]) -> list[dict]:
    """DEF- term nodes as they stand, oldest event first, each with its dated changes."""
    evs = sorted((d.get("event") or {} for d in docs), key=lambda e: e.get("ts") or "")
    items: dict[str, dict] = {}
    for e in evs:
        k, b = e.get("kind"), e.get("body") or {}
        if (e.get("branch") or "main") != "main":
            continue   # what-if record branches don't change the glossary until merged
        if k == "item.create":
            i = b.get("id") or ""
            if i.startswith("DEF-") and i not in items:   # a second create never replaces a node (F-19)
                items[i] = {"id": i, "title": b.get("title") or i, "body": b.get("body") or "", "status": b.get("status") or "open",
                            "refs": list(b.get("refs") or []), "meta": dict(b.get("meta") or {}), "since": (e.get("ts") or "")[:10], "changes": []}
            continue
        it = items.get(e.get("item") or "")
        if not it:
            continue
        day = (e.get("ts") or "")[:10]
        if k == "item.edit":
            was = []
            if b.get("title") is not None and b["title"] != it["title"]:
                was.append(f"term was \u201c{it['title']}\u201d"); it["title"] = b["title"]
            if b.get("body") is not None and b["body"] != it["body"]:
                was.append(f"meaning was \u201c{it['body']}\u201d"); it["body"] = b["body"]
            if isinstance(b.get("meta"), dict):
                for f in ("section", "code"):
                    if f in b["meta"] and b["meta"][f] != it["meta"].get(f):
                        was.append(f"{'in code' if f == 'code' else f} was \u201c{it['meta'].get(f) or '-'}\u201d")
                it["meta"].update(b["meta"])
            if was:
                it["changes"].append((day, "; ".join(was) + (f" ({b['why']})" if b.get("why") else "")))
        elif k == "status" and b.get("status") and b["status"] != it["status"]:
            it["changes"].append((day, f"status {it['status']} \u2192 {b['status']}")); it["status"] = b["status"]
        elif k == "link":
            it["refs"] = list(dict.fromkeys(it["refs"] + list(b.get("refs") or [])))
    return sorted(items.values(), key=lambda i: (i["meta"].get("order", 10**6), i["id"]))


def cell(s: str) -> str:
    return str(s).replace("|", "\\|").replace("\n", " ").strip()


def render(items: list[dict]) -> str:
    L = ["# Glossary", "",
         "Generated from the record by `scripts/glossary.py`. Don't edit this file: each term is a node on Studio's",
         f"Definitions planet ({PLANET}). Change a term with a new dated edit on its node, never",
         "silently; every change is listed under Changes below. Then run `python3 scripts/glossary.py --write`.",
         "CI fails while this file and the record differ.", ""]
    sections: dict[str, list[dict]] = {}
    for i in items:
        if i["status"] in ("withdrawn", "superseded"):
            continue
        sections.setdefault(i["meta"].get("section") or "Other", []).append(i)
    for sec, xs in sections.items():
        L += [f"## {sec}", "| Term | Meaning | In code | Links | Status |", "|---|---|---|---|---|"]
        for i in xs:
            code = f"`{cell(i['meta']['code'])}`" if i["meta"].get("code") else ""
            links = ", ".join(r[4:] if r.startswith("DEF-") else r for r in i["refs"])
            L.append(f"| **{cell(i['title'])}** | {cell(i['body'])} | {code} | {cell(links)} | {i['status']} |")
        L.append("")
    gone = [i for i in items if i["status"] in ("withdrawn", "superseded")]
    if gone:
        L += ["## No longer used", ""] + [f"- **{cell(i['title'])}** ({i['status']}): {cell(i['body'])}" for i in gone] + [""]
    L += ["## Changes", ""]
    ch = sorted((d, i["title"], c) for i in items for d, c in i["changes"])
    L += [f"- {d} **{cell(t)}**: {cell(c)}" for d, t, c in ch] or ["None yet. Each term's first meaning is dated by its node."]
    L += ["", f"{len(items)} terms. Sources: {', '.join(sorted({i['meta'].get('source') for i in items if i['meta'].get('source')}))}.", ""]
    return "\n".join(L)


def main(argv=None) -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--write", action="store_true")
    ap.add_argument("--from", dest="src")
    a = ap.parse_args(argv)
    if a.src:
        docs = json.load(open(a.src))
        docs = docs.get("events", docs) if isinstance(docs, dict) else docs
    else:
        url, token = os.environ.get("HUB_URL"), os.environ.get("HUB_TOKEN")
        if not (url and token):
            print("::warning title=Glossary not checked::no HUB_URL/HUB_TOKEN here, so the record can't be read")
            return 0
        try:
            docs = read_hub(url, token)
        except Exception as e:   # an outage isn't a difference
            print(f"::warning title=Glossary not checked::hub unreadable ({type(e).__name__})")
            return 0
    items = fold(docs)
    if not items:
        print("::warning title=Glossary not checked::the record has no DEF- terms yet")
        return 0
    want = render(items)
    have = open(PATH, encoding="utf-8").read() if os.path.exists(PATH) else ""
    if a.write:
        if want != have:
            open(PATH, "w", encoding="utf-8").write(want)
        print(f"engine/GLOSSARY.md: {len(items)} terms" + (" (rewritten)" if want != have else " (unchanged)"))
        return 0
    if want != have:
        print("::error title=Glossary differs from the record::engine/GLOSSARY.md doesn't match the Definitions planet. "
              "Run: HUB_URL=... HUB_TOKEN=... python3 scripts/glossary.py --write")
        import difflib
        sys.stdout.writelines(list(difflib.unified_diff(have.splitlines(True), want.splitlines(True), "engine/GLOSSARY.md", "record"))[:60])
        return 1
    print(f"engine/GLOSSARY.md matches the record ({len(items)} terms)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
