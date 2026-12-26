#!/usr/bin/env python3
"""BQ-hosting-port slice 1, part 1 (585a a, 25 Dec): keep a copy of the hub's shared record on a node of our own.

From 22 to 25 Dec the only full copy of Nodach's record sat inside Cloudflare's Durable Object, and when Cloudflare
refused it (the free daily allowance ran out) nothing else could show it. This job runs on another node (first:
the Oracle Always Free server nodach-node), pulls every new event from the hub with a read-only token and keeps:

- record.db       SQLite: one row per event (id, the hub's order, the signed event as JSON), never edited;
- snapshots/      one gzipped JSON-lines file a day (YYYY-MM-DD.jsonl.gz), the newest KEEP_DAYS kept;
- status.json     the last run: when, how many events here and on the hub, whether the hub's chain verified, ok.

It only reads from the hub (GET /status and /pull with HUB_READ_TOKEN); it never writes to any hub. The Private
tier is not copied: it is encrypted per owner and stays on the hub. Serving Studio read-only from this copy is the
next slice.

Usage:  HUB_URL=https://studio.nodach.com HUB_READ_TOKEN=... python3 record_copy.py [data dir]
        (data dir defaults to ~/nodach/record; exit 0 ok, 1 behind or mismatch, 2 couldn't reach the hub)
"""
import datetime
import gzip
import json
import os
import sqlite3
import sys
import urllib.request
from pathlib import Path

PAGE = 2000        # the hub's /pull maximum
KEEP_DAYS = 14


def http_get(url: str, token: str) -> dict:
    req = urllib.request.Request(url, headers={"authorization": f"Bearer {token}", "user-agent": "nodach-record-copy"})
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.load(r)


def open_db(path: Path) -> sqlite3.Connection:
    db = sqlite3.connect(path)
    db.execute("CREATE TABLE IF NOT EXISTS events (id TEXT PRIMARY KEY, pos INTEGER NOT NULL, json TEXT NOT NULL)")
    db.execute("CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v TEXT NOT NULL)")
    return db


def get_meta(db, k: str, default: str = "") -> str:
    row = db.execute("SELECT v FROM meta WHERE k = ?", (k,)).fetchone()
    return row[0] if row else default


def set_meta(db, k: str, v) -> None:
    db.execute("INSERT INTO meta (k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v", (k, str(v)))


def pull_new(db, base: str, get) -> dict:
    """Pull from this copy's cursor until caught up. If the hub's record is shorter than the cursor (a rebuilt hub),
    read it again from 0: events are keyed by id, so nothing is doubled and nothing here is ever deleted."""
    after = int(get_meta(db, "cursor", "0"))
    added = 0
    first = get(f"{base}/pull?after={after}&limit={PAGE}")
    if int(first.get("total", 0)) < after:
        after = 0
        first = get(f"{base}/pull?after=0&limit={PAGE}")
    page = first
    while True:
        evs = page.get("events") or []
        for k, ev in enumerate(evs):
            eid = ev.get("id")
            if not eid:
                continue
            cur = db.execute("INSERT OR IGNORE INTO events (id, pos, json) VALUES (?, ?, ?)",
                             (eid, after + k, json.dumps(ev, separators=(",", ":"), sort_keys=True)))
            added += cur.rowcount
        nxt = int(page.get("next", after))
        if evs and nxt <= after:
            raise RuntimeError(f"/pull cursor did not move past {after}")
        after = nxt
        set_meta(db, "cursor", after)
        db.commit()
        if not evs or after >= int(page.get("total", after)):
            break
        page = get(f"{base}/pull?after={after}&limit={PAGE}")
    return {"added": added, "cursor": after, "total": int(page.get("total", after))}


def snapshot(db, snapdir: Path, today: datetime.date) -> Path:
    """One file a day, written whole to a temp name and then renamed, so a half-written file never looks done."""
    snapdir.mkdir(parents=True, exist_ok=True)
    out = snapdir / f"{today.isoformat()}.jsonl.gz"
    tmp = out.with_suffix(".tmp")
    with gzip.open(tmp, "wt", encoding="utf-8") as f:
        for (j,) in db.execute("SELECT json FROM events ORDER BY pos, id"):
            f.write(j + "\n")
    os.replace(tmp, out)
    old = sorted(p for p in snapdir.glob("*.jsonl.gz"))[:-KEEP_DAYS]
    for p in old:
        p.unlink()
    return out


def run(base: str, get, data: Path, now: datetime.datetime) -> dict:
    data.mkdir(parents=True, exist_ok=True)
    db = open_db(data / "record.db")
    status = {"at": now.isoformat(timespec="seconds"), "hub": base, "ok": False}
    try:
        st = get(f"{base}/status")
        p = pull_new(db, base, get)
        here = db.execute("SELECT COUNT(*) FROM events").fetchone()[0]
        status.update({"added": p["added"], "events_here": here, "events_on_hub": int(st.get("events", 0)),
                       "hub_chain_verified": bool(st.get("verified")), "cursor": p["cursor"]})
        status["ok"] = here >= status["events_on_hub"] and status["hub_chain_verified"]
        if get_meta(db, "snapshot_day") != now.date().isoformat():
            status["snapshot"] = snapshot(db, data / "snapshots", now.date()).name
            set_meta(db, "snapshot_day", now.date().isoformat())
            db.commit()
    except Exception as e:  # the hub refused or is unreachable: say so; the copy here stays as it was
        status["error"] = f"{type(e).__name__}: {str(e)[:200]}"
        status["events_here"] = db.execute("SELECT COUNT(*) FROM events").fetchone()[0]
    finally:
        db.close()
    tmp = data / "status.tmp"
    tmp.write_text(json.dumps(status, indent=1))
    os.replace(tmp, data / "status.json")
    return status


def main(argv: list[str]) -> int:
    base = os.environ.get("HUB_URL", "https://studio.nodach.com").rstrip("/")
    token = os.environ.get("HUB_READ_TOKEN", "")
    data = Path(argv[1]) if len(argv) > 1 else Path.home() / "nodach" / "record"
    if not token:
        print("no HUB_READ_TOKEN; nothing copied", file=sys.stderr)
        return 2
    s = run(base, lambda u: http_get(u, token), data, datetime.datetime.now(datetime.timezone.utc))
    print(json.dumps({k: v for k, v in s.items() if k != "hub"}))
    return 0 if s.get("ok") else (2 if "error" in s else 1)


if __name__ == "__main__":
    sys.exit(main(sys.argv))
