"""BQ-hosting-port slice 1 (585a a): ops/node/record_copy.py keeps a full, current copy of the hub's record off
Cloudflare. A fake hub stands in for /status and /pull; no network."""
import datetime
import gzip
import importlib.util
import json
import sqlite3
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("record_copy", ROOT / "ops" / "node" / "record_copy.py")
rc = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rc)


class FakeHub:
    def __init__(self, n):
        self.events = [{"id": f"e{i:05d}", "u": {"kind": "comment", "body": {"text": f"t{i}"}}} for i in range(n)]
        self.down = False
        self.verified = True
        self.calls = []

    def get(self, url):
        self.calls.append(url)
        if self.down:
            raise OSError("HTTP Error 500: Internal Server Error")
        if url.endswith("/status"):
            return {"events": len(self.events), "verified": self.verified}
        q = dict(p.split("=") for p in url.split("?", 1)[1].split("&"))
        a, lim = int(q["after"]), int(q["limit"])
        evs = self.events[a:a + lim]
        return {"events": evs, "next": min(a + lim, len(self.events)) if evs else a, "total": len(self.events)}


T0 = datetime.datetime(2026, 12, 26, 0, 10, tzinfo=datetime.timezone.utc)


def count(d):
    db = sqlite3.connect(d / "record.db")
    n = db.execute("SELECT COUNT(*) FROM events").fetchone()[0]
    db.close()
    return n


def test_hosting_port_record_copy_full_then_incremental():
    hub = FakeHub(4500)  # three /pull pages
    with tempfile.TemporaryDirectory() as t:
        d = Path(t)
        s = rc.run("https://hub", hub.get, d, T0)
        assert s["ok"] and s["events_here"] == 4500 and s["added"] == 4500, s
        assert json.loads((d / "status.json").read_text())["ok"] is True
        snap = d / "snapshots" / "2026-12-26.jsonl.gz"
        lines = gzip.open(snap, "rt").read().splitlines()
        assert len(lines) == 4500 and json.loads(lines[0])["id"] == "e00000"
        hub.events += [{"id": "new1", "u": {}}, {"id": "new2", "u": {}}]
        hub.calls.clear()
        s = rc.run("https://hub", hub.get, d, T0 + datetime.timedelta(minutes=5))
        assert s["added"] == 2 and s["events_here"] == 4502 and "snapshot" not in s, s
        assert any("after=4500" in c for c in hub.calls), "only new events are asked for"


def test_hosting_port_record_copy_keeps_the_copy_when_the_hub_refuses():
    hub = FakeHub(10)
    with tempfile.TemporaryDirectory() as t:
        d = Path(t)
        rc.run("https://hub", hub.get, d, T0)
        hub.down = True
        s = rc.run("https://hub", hub.get, d, T0 + datetime.timedelta(minutes=5))
        assert not s["ok"] and "500" in s["error"] and s["events_here"] == 10, s
        assert count(d) == 10


def test_hosting_port_record_copy_rebuilt_hub_is_read_again_without_doubles():
    hub = FakeHub(30)
    with tempfile.TemporaryDirectory() as t:
        d = Path(t)
        rc.run("https://hub", hub.get, d, T0)
        hub.events = hub.events[:20] + [{"id": "after-rebuild", "u": {}}]  # shorter record: cursor 30 > total 21
        s = rc.run("https://hub", hub.get, d, T0 + datetime.timedelta(minutes=5))
        assert s["added"] == 1 and count(d) == 31, s  # nothing here is ever deleted
        hub.verified = False
        assert rc.run("https://hub", hub.get, d, T0 + datetime.timedelta(minutes=10))["ok"] is False


def test_hosting_port_record_copy_snapshots_rotate():
    hub = FakeHub(3)
    with tempfile.TemporaryDirectory() as t:
        d = Path(t)
        for day in range(rc.KEEP_DAYS + 3):
            rc.run("https://hub", hub.get, d, T0 + datetime.timedelta(days=day))
        snaps = sorted((d / "snapshots").glob("*.jsonl.gz"))
        assert len(snaps) == rc.KEEP_DAYS and snaps[-1].name == "2027-01-11.jsonl.gz", [p.name for p in snaps]


if __name__ == "__main__":
    fails = 0
    for name, fn in list(globals().items()):
        if name.startswith("test_") and callable(fn):
            try:
                fn(); print("ok  ", name)
            except Exception as e:
                fails += 1; print("FAIL", name, repr(e))
    sys.exit(1 if fails else 0)
