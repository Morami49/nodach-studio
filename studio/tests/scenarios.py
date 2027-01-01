"""Clanstack Studio scenario tests: simulated people, states and organisations.

Each scenario is a person in a situation (tired, on a phone, view-only, a
collaborator, an outside AI relaying answers, two people at once, a store
that fails...) doing something they need to work. It passes only if the
page behaves the way that person would need it to.

    python tests/scenarios.py [path/to/index.html]

Runs the real page in Chromium against an in-memory store shared by every
open page, so multi-person scenarios are real concurrency, not mocks of it.
"""
from __future__ import annotations

import asyncio
import json
import os
import sys
import time
from pathlib import Path

from playwright.async_api import async_playwright

HERE = Path(__file__).resolve().parent
PAGE = (Path(sys.argv[1]) if len(sys.argv) > 1 else HERE.parent / "index.html").resolve()
GENESIS = json.loads((HERE / "genesis.json").read_text())
OUT = Path(os.environ.get("STUDIO_TEST_OUT", HERE / "out")).resolve()
OUT.mkdir(parents=True, exist_ok=True)
# Wrap the page in the same skeleton the Artifact host adds at publish time.
WRAPPED = OUT / "page.html"
WRAPPED.write_text('<!doctype html><html><head><meta charset=utf8><meta name=viewport content="width=device-width,initial-scale=1,viewport-fit=cover">'
                   '<style>:root{color-scheme:light}body{margin:0;font:14px system-ui}img{max-width:100%}[hidden]{display:none!important}</style></head><body>'
                   + PAGE.read_text() + '</body></html>')

MOCK = r"""
(() => {
const C = window.__cfg;
let seq = 0;
const snapOf = e => ({id:e._id, data:()=>e, metadata:{fromCache:false}});
const listeners = [];
window.__evs = C.paths || {events: C.events || []};
window.__push = (path, evs) => { window.__evs[path] = evs; listeners.forEach(f => f()); };
const mine = path => !path.startsWith("data/users/") || path.startsWith("data/users/" + C.me + "/");
function query(path, dir, lim, filt){
  const rows = () => { let a=mine(path) ? [...(window.__evs[path]||[])] : []; if (filt) a = a.filter(filt);
    a.sort((x,y)=>x.ts<y.ts?-1:x.ts>y.ts?1:0); if(dir==="desc")a.reverse(); if(lim)a=a.slice(0,lim); return a; };
  const q = {
    orderBy:(f,d)=>query(path, d||"asc", lim, filt), limit:n=>query(path, dir, n, filt),
    where:(f,op,v)=>query(path, dir, lim, e => op==="<" ? e[f] < v : op===">" ? e[f] > v : e[f] === v),
    get: async()=>{ const a = rows(); return {docs:a.map(snapOf), size:a.length, empty:!a.length}; },
    doc: id => ({ set: async d => { if (C.readOnly || !mine(path)) throw {code:"invalid_argument", message:"no"}; await window.__bridgeAdd(path, {...d, _id:id}); } }),
    onSnapshot:(next, err)=>{ const f=()=>{ const a = rows();
        next({docs:a.map(snapOf), size:a.length, empty:!a.length, metadata:{fromCache:false}, docChanges:()=>[]}); };
      listeners.push(f); setTimeout(f, 30); return ()=>{}; },
    add: async d => { if (C.failWrites) throw {code:"unavailable", message:"offline"}; if (C.readOnly || !mine(path)) throw {code:"invalid_argument", message:"no"};
      // s13 root cause (18 Nov): ids were time + a per-page counter, so two pages writing in the same millisecond made
      // the same id and each page kept only one answer. The real store's ids are unique; so are these now.
      const e = {...d, _id:"e"+Date.now().toString(36)+Math.random().toString(36).slice(2, 8)+(seq++)}; await window.__bridgeAdd(path, e); return {id:e._id}; },
  };
  return q;
}
if (C.fakeSpeech) {   // s47: a stand-in for the browser's speech recognition; records every start, speaks on demand
  window.__speech = {starts:0, last:null};
  window.SpeechRecognition = class { constructor(){ window.__speech.last = this; }
    start(){ window.__speech.starts++; } stop(){ this.onend && this.onend(); }
    say(t){ this.onresult && this.onresult({resultIndex:0, results:[Object.assign([{transcript:t}], {isFinal:true})]}); } };
}
window.__autoSyncDelay = C.autoSyncDelay ?? 60000;   // tests opt in to the on-open sync
window.claude = { use: async n => {
  if (n === "user") return { id: async()=>C.me, isOwner: async()=>C.owner, canEdit: async()=>C.canEdit,
      can: async k => k==="data.write" ? C.canWrite : null,
      profiles: async ids => Object.fromEntries(ids.map(i => [i, {id:i, name:(C.names||{})[i]||""}])), me: async()=>({id:C.me}) };
  if (n === "db") return { doc: p => ({ onSnapshot:(next)=>{ setTimeout(()=>next({exists:true, data:()=>C.genesis, metadata:{fromCache:false}}), 20); return ()=>{}; } }),
                           collection: p => query(p, "asc", null) };
  if (n === "assets" && C.assets) {
    // a stand-in for the file store: keeps text uploads in memory and serves them at /_blob/<id>
    window.__blobs = {}; let k = 0;
    const realFetch = window.fetch.bind(window);
    window.fetch = async (u, o) => { const m = String(u).match(/^\/_blob\/(\w+)$/); if (m) return new Response(window.__blobs[m[1]] ?? "", {status: window.__blobs[m[1]] ? 200 : 404}); return realFetch(u, o); };
    return { upload: async (blob, opt) => { if ((opt?.type || blob.type) !== "text/plain") throw {code:"unsupported_type"}; const id = "a" + (++k);
      window.__blobs[id] = await blob.text(); return {id, url:"/_blob/" + id, sizeBytes:blob.size, contentType:"text/plain"}; } };
  }
  if (n === "mcp" && C.hub) {
    // A stand-in for the Clanstack hub connector: read_events pages by cursor, import skips doc ids it has.
    const H = C.hub; H.calls = [];
    return { callTool: async (server, tool, input) => {
      H.calls.push(tool); window.__hubCalls = H.calls;
      if (server !== "Clanstack hub") throw {code:"server_not_connected"};
      if (H.fail) throw {code:H.fail};
      if (tool === "read_events") { const after = input.after||0, lim = input.limit||100, page = H.docs.slice(after, after+lim);
        return {payload:{events:page, next:after+page.length, total:H.docs.length}}; }
      if (tool === "import_studio_events") { let n = 0; for (const d of input.docs) if (!H.docs.some(x => x.doc_id === d.doc_id)) { H.docs.push(d); n++; }
        window.__hubDocs = H.docs.map(x => x.doc_id); return {payload:{imported:n, already_there:input.docs.length-n}}; }
      if (tool === "hub_status") return {payload:{events:H.docs.length, imported_studio_events:H.docs.length, verified:true, detail:"", build:"test"}};
      throw {code:"tool_error", message:"unknown tool"}; } };
  }
  return null; } };
})();
"""


class Store:
    """One in-memory database shared by every open page. Paths under data/users/<id>/ reach only that person's pages."""
    def __init__(self, events=None):
        self.paths = {"events": list(events or [])}
        self.pages = []

    @property
    def events(self):
        return self.paths["events"]

    def all(self):
        return [e for v in self.paths.values() for e in v]

    async def add(self, path, ev):
        # F-64: two writes at once could deliver an older snapshot after a newer one, so a page kept only its own
        # answer. Delivery is now one at a time, always the full current list (as the real store's snapshots are).
        self.paths.setdefault(path, []).append(ev)
        if not hasattr(self, "_lock"):
            self._lock = asyncio.Lock()
        async with self._lock:
            await self._deliver(path)

    async def _deliver(self, path):
        for p in self.pages:
            if path.startswith("data/users/") and not path.startswith(f"data/users/{p.me}/"):
                continue
            # F-nodach s13 (17 Nov): a delivery that failed was dropped silently, so a page could keep only its own
            # answer. The real store re-sends its latest snapshot until a listener has it, so retry a few times.
            for attempt in range(5):
                try:
                    await p.evaluate("([path, evs]) => window.__push(path, evs)", [path, list(self.paths[path])])
                    break
                except Exception:
                    await asyncio.sleep(0.1 * (attempt + 1))


def nav_init(classic=True, env=None):
    """NAV-2: the scenarios written before the new bar drive Studio through Classic tabs (Settings → Classic tabs), which
    must keep working until each move is verified; s55–s58 drive the new bar itself (cfg classic=False). env="staging"
    makes the page behave as the staging hub serves it (NVS-4: only there do Developer-mode saves apply)."""
    # only on a context's first load, so a scenario can reload and see the choice kept
    act = 'localStorage.setItem("studio.classicTabs","1")' if classic else 'localStorage.removeItem("studio.classicTabs")'
    # W0: the map is always the Galaxy (R-261125-201 took Whole graph out of the interface); scenarios written for the
    # whole graph still reach it through a test-only switch until the W steps move them (s92+ clear it)
    act += ';localStorage.setItem("studio.test.wholeGraph","1")'
    # F-s58-classic-lost: the "first load" mark used to live in sessionStorage alone, and about 1 run in 10 (after s57)
    # Chromium came back from a reload with it gone while localStorage was kept, so this ran again and removed the
    # Classic tabs choice s58 had just saved. window.name survives a reload in the same tab, so it carries the mark too.
    js = ('try{if(!/(^|;)navInit(;|$)/.test(window.name) && !sessionStorage.getItem("navInit")){'
          'window.name = (window.name ? window.name + ";" : "") + "navInit"; sessionStorage.setItem("navInit","1");' + act + '}}catch(e){}')
    return js + (f'window.__nodachEnv={json.dumps(env)};' if env else '')


async def open_page(browser, store: Store, cfg: dict, width=1440, height=900, name="p", touch=False, reduced=False):
    ctx = await browser.new_context(viewport={"width": width, "height": height}, has_touch=touch, reduced_motion="reduce" if reduced else "no-preference")
    page = await ctx.new_page()
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    full = {"genesis": GENESIS, "me": "u_nowed", "owner": True, "canEdit": True, "canWrite": True,
            "names": {"u_nowed": "Nowed", "u_rad": "Rad"}, **cfg, "paths": store.paths}
    await page.expose_function("__bridgeAdd", store.add)
    await page.add_init_script(nav_init(full.get("classic", True), full.get("env")))
    await page.add_init_script("window.__cfg = " + json.dumps(full) + ";" + MOCK)
    await page.goto(WRAPPED.as_uri())
    await page.wait_for_timeout(900)
    page.me = full["me"]
    store.pages.append(page)
    page.errors = errors
    return page


def ev(kind, item, body, who="u_nowed", ts="2026-11-01T15:00:00.000Z", branch="main", label="Nowed"):
    return {"_id": f"x{abs(hash((kind, item, ts, who))) % 10**9}", "ts": ts, "kind": kind, "item": item, "branch": branch,
            "body": body, "author": {"id": who, "label": label, "role": "owner" if who == "u_nowed" else "member"}}


async def exists(page, sel):
    return await page.locator(sel).count() > 0


async def visible_text(page):
    return await page.evaluate("document.body.innerText")


# ---------------------------------------------------------------- scenarios
async def s01_tired_misclick(b):
    """Tired, clicks Challenge with nothing typed. Nothing irreversible should happen; it asks for a reason."""
    st = Store(); p = await open_page(b, st, {})
    await p.evaluate("select('A-actionmap-v02')"); await p.wait_for_timeout(200)
    await p.click("#mkChallenge"); await p.wait_for_timeout(300)
    return len(st.events) == 0, f"{len(st.events)} events written by an empty challenge"


async def s02_undo(b):
    """Changes their mind right after answering. One tap undoes it; history keeps both (no silent overwrite)."""
    st = Store(); p = await open_page(b, st, {})
    await p.evaluate("select('Q-layers')"); await p.wait_for_timeout(200)
    await p.fill("#reply", "A"); await p.click("#sendAnswer"); await p.wait_for_timeout(300)
    if not await exists(p, "[data-undo]"):
        return False, "no undo control after answering"
    await p.click("[data-undo]"); await p.wait_for_timeout(300)
    ans = await p.evaluate("F.items.get('Q-layers').answers.length")
    return ans == 0 and len(st.events) == 2, f"answers shown after undo: {ans}; events kept: {len(st.events)}"


async def s03_stable_codes(b):
    """An outside AI answers from yesterday's pack. Codes must still point at the same items after new questions appear and others close."""
    st = Store(); p = await open_page(b, st, {})
    before = await p.evaluate("codeOf('Q-confirm-budget')")
    await st.add("events", ev("item.create", None, {"id": "Q-new1", "type": "question", "title": "New early question", "body": "", "status": "open"}, ts="2026-11-04T15:01:00.000Z"))
    await st.add("events", ev("status", "Q-layers", {"status": "closed"}, ts="2026-11-04T15:02:00.000Z"))
    await p.wait_for_timeout(300)
    after = await p.evaluate("codeOf('Q-confirm-budget')")
    return before == after and before is not None, f"code before {before}, after {after}"


async def s04_past_view_lock(b):
    """Looking at last week to remember a decision. Typing there must not silently write into today."""
    st = Store([ev("comment", "D-001", {"text": "hi"})]); p = await open_page(b, st, {})
    await p.evaluate("S.asof='0'; refresh(); select('Q-layers')"); await p.wait_for_timeout(300)
    dis = await p.evaluate("!!document.querySelector('#sendAnswer')?.disabled")
    banner = "Return to live" in await visible_text(p)
    return dis and banner, f"answer disabled={dis}, return-to-live shown={banner}"


async def s05_branch_awareness(b):
    """Exploring an idea on a branch. They must see that changes stay on the branch until merged."""
    st = Store([ev("branch.create", None, {"name": "try-quiet", "fork_ts": "2026-11-04T15:00:00.000Z", "from": "main"})])
    p = await open_page(b, st, {})
    await p.evaluate("S.branch='try-quiet'; refresh()"); await p.wait_for_timeout(200)
    t = await visible_text(p)
    ok = "try-quiet" in t and "until" in t.lower() and "merged" in t.lower()
    return ok, "branch banner explains merging" if ok else "no branch banner explaining merge"


async def s06_view_only_client(b):
    """A client opened a shared link with view-only access. They should know before typing that they can't change things."""
    st = Store(); p = await open_page(b, st, {"me": "u_client", "owner": False, "canEdit": False, "canWrite": False, "readOnly": True})
    await p.evaluate("select('Q-layers')"); await p.wait_for_timeout(200)
    dis = await p.evaluate("!!document.querySelector('#sendAnswer')?.disabled")
    banner = "view only" in (await visible_text(p)).lower()
    return dis and banner, f"answer disabled={dis}, view-only notice={banner}"


async def s07_names(b):
    """A co-founder answered. Nowed must see who it was, not 'Member'."""
    st = Store([ev("answer", "Q-layers", {"code": "Q1", "text": "B"}, who="u_rad", label="Member")])
    p = await open_page(b, st, {})
    await p.evaluate("select('Q-layers')"); await p.wait_for_timeout(400)
    t = await p.inner_text("#insp")
    return "Rad" in t, "author shown by name" if "Rad" in t else "author shown as generic label"


async def s08_long_history(b):
    """A busy community after months: 1,200 changes. The newest must still show."""
    evs = [ev("comment", "D-001", {"text": f"c{i}"}, ts=f"2026-11-{4 + i // 1000:02d}T{(i // 60) % 24:02d}:{i % 60:02d}:00.000Z") for i in range(1200)]
    evs.append(ev("answer", "Q-layers", {"code": "Q1", "text": "NEWEST"}, ts="2026-12-30T00:00:00.000Z"))
    st = Store(evs); p = await open_page(b, st, {})
    await p.wait_for_timeout(500)
    n = await p.evaluate("F.items.get('Q-layers').answers.length")
    return n == 1, f"newest answer visible: {n == 1}"


async def s09_ai_relay(b):
    """Pasting ChatGPT's reply. Multiple lines, a new idea, and the source recorded."""
    st = Store(); p = await open_page(b, st, {})
    await p.click("#tabs button[data-v=ask]")
    src = await exists(p, "#codeSource")
    if src:
        await p.select_option("#codeSource", "chatgpt")
    await p.fill("#codes", "Q1 A\nQ3 B, quieter at night\nNEW let voice notes become captures")
    await p.click("#codesGo"); await p.wait_for_timeout(500)
    kinds = sorted(e["kind"] for e in st.events)
    sourced = all((e["body"] or {}).get("source") == "chatgpt" for e in st.events) if st.events else False
    ok = kinds.count("answer") == 2 and "item.create" in kinds and sourced
    return ok, f"events {kinds}, source recorded={sourced}"


async def s10_keyboard_list(b):
    """Keyboard-only or screen-reader user. Every item must be reachable without the canvas."""
    st = Store(); p = await open_page(b, st, {})
    if not await exists(p, "#tabs button[data-v=list]"):
        return False, "no list view"
    await p.click("#tabs button[data-v=list]"); await p.wait_for_timeout(200)
    btns = await p.locator("#listView button[data-open]").count()
    await p.locator("#listView button[data-open]").first.focus(); await p.keyboard.press("Enter"); await p.wait_for_timeout(200)
    return btns >= 150 and await p.evaluate("!!S.sel"), f"{btns} items reachable by keyboard"


async def s11_offline_capture(b):
    """On a train with no signal, captures an idea. The text must not be lost."""
    st = Store(); p = await open_page(b, st, {"failWrites": True})
    await p.click("#tabs button[data-v=capture]")
    await p.fill("#capTitle", "Train idea"); await p.fill("#capBody", "Pools for community kitchens")
    await p.click("#capGo"); await p.wait_for_timeout(300)
    kept = await p.input_value("#capBody") == "Pools for community kitchens"
    await p.reload(); await p.wait_for_timeout(900)
    await p.click("#tabs button[data-v=capture]")
    survived = await p.input_value("#capBody") == "Pools for community kitchens"
    return kept and survived, f"kept after failure={kept}, survived reload={survived}"


async def s12_member_rights(b):
    """A collaborator can answer and propose, but marking things agreed is the owner's (charter)."""
    st = Store(); p = await open_page(b, st, {"me": "u_rad", "owner": False, "canEdit": False})
    await p.evaluate("select('T-scope')"); await p.wait_for_timeout(200)
    can_answer = await exists(p, "#sendAnswer") and not await p.evaluate("document.querySelector('#sendAnswer').disabled")
    no_agree = not await exists(p, "#mkAgreed")
    return can_answer and no_agree, f"can answer={can_answer}, agree hidden={no_agree}"


async def s13_two_people_at_once(b):
    """Nowed and Rad answer the same question at the same time. Both answers survive and both see them."""
    st = Store()
    a = await open_page(b, st, {}); c = await open_page(b, st, {"me": "u_rad", "owner": False, "canEdit": False})
    for pg, txt in ((a, "A from Nowed"), (c, "B from Rad")):
        await pg.evaluate("select('Q-delegation')"); await pg.fill("#reply", txt)
    await asyncio.gather(a.click("#sendAnswer"), c.click("#sendAnswer"))
    for _ in range(80):   # both writes travel to both pages; slow runners need more than 3 s (CI flakes 8 and 17 Nov)
        await a.wait_for_timeout(100)
        na = await a.evaluate("F.items.get('Q-delegation').answers.length"); nc = await c.evaluate("F.items.get('Q-delegation').answers.length")
        if na == 2 and nc == 2:
            break
    return na == 2 and nc == 2, f"answers seen: Nowed {na}, Rad {nc}"


async def s14_phone(b):
    """Mid-shift on a phone: opens on Capture, nothing scrolls sideways, and the Ask tab says how much needs him."""
    st = Store(); p = await open_page(b, st, {}, width=390, height=800)
    overflow = await p.evaluate("document.documentElement.scrollWidth > innerWidth")
    view = await p.evaluate("S.view")
    badge = await p.inner_text("#tabs button[data-v=ask]")
    has_badge = any(ch.isdigit() for ch in badge)
    await p.screenshot(path=str(OUT / "phone.png"))
    return (not overflow) and view == "capture" and has_badge, f"overflow={overflow}, view={view}, ask tab='{badge}'"


async def s15_undo_old_status(b):
    """Nowed's real case: a status set by mistake earlier must be revertible from its history line."""
    st = Store([ev("comment", "A-actionmap-v02", {"text": "⚑ Challenged"}), ev("status", "A-actionmap-v02", {"status": "challenged"}, ts="2026-11-01T15:00:01.000Z")])
    p = await open_page(b, st, {})
    await p.evaluate("select('A-actionmap-v02')"); await p.wait_for_timeout(200)
    if not await exists(p, "[data-revert]"):
        return False, "no revert on history lines"
    await p.locator("[data-revert]").last.click(); await p.wait_for_timeout(300)
    status = await p.evaluate("F.items.get('A-actionmap-v02').status")
    return status == "built", f"status after revert: {status}"


async def s16_overwhelm(b):
    """Low on energy, opens Ask. The badge counts only what truly needs him, and 28 proposed terms can be agreed in one go (and undone)."""
    st = Store(); p = await open_page(b, st, {})
    badge = await p.inner_text("#askBadge")
    await p.click("#tabs button[data-v=ask]")
    has_all = await exists(p, "[data-agreeall]")
    if has_all:
        await p.click("[data-agreeall]")
        # F-65: 28 writes now travel one at a time (F-64), so wait for the result instead of a fixed 2.5 s
        try: await p.wait_for_selector(".toast [data-undo]", timeout=20000)
        except Exception: pass
    left = await p.evaluate("askable().filter(i=>i.type==='term').length")
    undo = await exists(p, ".toast [data-undo]")
    undone = None
    if undo:
        await p.click(".toast [data-undo]")
        try: await p.wait_for_function("askable().filter(i=>i.type==='term').length === 28", timeout=20000)
        except Exception: pass
        undone = await p.evaluate("askable().filter(i=>i.type==='term').length")
    ok = badge.isdigit() and int(badge) <= 15 and has_all and left == 0 and undo and undone == 28
    return ok, f"badge={badge}, agree-all={has_all}, terms left={left}, undo offered={undo}, back after undo={undone}"


async def s17_disagreement(b):
    """Nowed and Rad gave different answers. The card must say so instead of hiding the conflict."""
    st = Store([ev("answer", "Q-layers", {"code": "Q1", "text": "A"}), ev("answer", "Q-layers", {"code": "Q1", "text": "B"}, who="u_rad", ts="2026-11-01T15:05:00.000Z")])
    p = await open_page(b, st, {})
    await p.click("#tabs button[data-v=ask]")
    t = await p.inner_text("#askList")
    ok = "answered differently" in t
    return ok, "conflict surfaced on the card" if ok else "conflict not surfaced"


async def s18_clock_skew(b):
    """A device with a fast clock wrote in the 'future'. Reverting it from a correct device must still win."""
    st = Store([ev("status", "A-actionmap-v02", {"status": "challenged"}, ts="2027-01-01T00:00:00.000Z")])
    p = await open_page(b, st, {})
    await p.evaluate("select('A-actionmap-v02')"); await p.wait_for_timeout(200)
    await p.locator("[data-revert]").last.click(); await p.wait_for_timeout(300)
    status = await p.evaluate("F.items.get('A-actionmap-v02').status")
    return status == "built", f"status after revert: {status} (device clocks disagree; needs the Core's causal clock)"


async def s19_private_area(b):
    """Nowed notes something personal. It lands in his private area: invisible to a co-founder, left out of the AI pack unless he opts in."""
    st = Store()
    a = await open_page(b, st, {}); c = await open_page(b, st, {"me": "u_rad", "owner": False, "canEdit": False})
    await a.click("#tabs button[data-v=capture]")
    await a.check("#capPrivate"); await a.fill("#capTitle", "Sleep after night shifts"); await a.fill("#capBody", "private note")
    await a.click("#capGo"); await a.wait_for_timeout(500)
    in_private = len(st.paths.get("data/users/u_nowed/vault/events", [])) == 1 and len(st.events) == 0
    a_sees = await a.evaluate("[...F.items.values()].some(i=>i.title==='Sleep after night shifts' && i.private)")
    c_sees = await c.evaluate("[...F.items.values()].some(i=>i.title==='Sleep after night shifts')")
    await a.click("#tabs button[data-v=pack]"); pack = await a.inner_text("#pack")
    in_pack = "Sleep after night shifts" in pack
    await a.check("#packPriv"); in_pack_opt = "Sleep after night shifts" in await a.inner_text("#pack")
    ok = in_private and a_sees and not c_sees and not in_pack and in_pack_opt
    return ok, f"stored privately={in_private}, owner sees={a_sees}, co-founder sees={c_sees}, in pack by default={in_pack}, with opt-in={in_pack_opt}"


SETTINGS = [("SET-cut-small", "Cut: small seller", 500), ("SET-cut-large", "Cut: after the threshold", 800),
            ("SET-cut-community", "Cut: community / non-profit", 300), ("SET-tier-threshold", "Threshold over 12 months", 5000000)]


def setting_events():
    return [ev("item.create", None, {"id": k, "type": "setting", "title": t, "body": "", "status": "agreed", "value": v},
               who="claude", label="Claude", ts=f"2026-11-01T14:0{i}:00.000Z") for i, (k, t, v) in enumerate(SETTINGS)]


async def s20_addresses(b):
    """Nowed pastes an address from a chat into Go to. It must land on the exact item, version and line, and code addresses must link to GitHub."""
    reply = ev("item.create", None, {"id": "R-261105-2", "type": "asset", "title": "Reply R-261105-2", "status": "built",
                                     "body": "1) first\n3.1) the line that matters\n4) last"}, who="claude", label="Claude", ts="2026-11-01T14:30:00.000Z")
    st = Store([reply, ev("item.edit", "D-001", {"body": "second wording"}, ts="2026-11-02T10:00:00.000Z")])
    p = await open_page(b, st, {})
    await p.fill("#goAddr", "chat/R-261105-2#3.1"); await p.press("#goAddr", "Enter"); await p.wait_for_timeout(400)
    hit = await p.evaluate("document.querySelector('#inspBody .ln.hit')?.textContent || ''")
    await p.fill("#goAddr", "studio/D-001@0"); await p.press("#goAddr", "Enter"); await p.wait_for_timeout(400)
    past = await p.evaluate("S.asof !== null && document.querySelector('#inspector h2')?.textContent || ''")
    body0 = await p.evaluate("document.querySelector('#inspBody')?.textContent || ''")
    await p.evaluate("S.asof=null; refresh()")
    await p.fill("#goAddr", "repo/b254818:engine/crates/exchange-core/src/lib.rs#L10"); await p.press("#goAddr", "Enter"); await p.wait_for_timeout(300)
    link = await p.evaluate("document.querySelector('.toast a')?.href || ''")
    ok = "3.1) the line" in hit and past and "second wording" not in body0 \
        and link == "https://github.com/Morami49/clanstack-studio/blob/b254818/engine/crates/exchange-core/src/lib.rs#L10" and not p.errors
    return ok, f"line hit={hit[:30]!r}, past view={bool(past)}, old body shown={'second wording' not in body0}, link={link[-40:]}, errors={p.errors[:1]}"


async def s21_money_settings(b):
    """A seller checks what they'd keep; the owner raises a cut, then undoes it. Maths must match the engine and every change must be a version."""
    st = Store(setting_events()); p = await open_page(b, st, {})
    await p.click("#tabs button[data-v=money]"); await p.wait_for_timeout(200)
    await p.fill("#calcAmt", "1200"); await p.fill("#calcSales", "0"); await p.wait_for_timeout(100)
    small = await p.inner_text("#calcOut")
    await p.fill("#calcSales", "50000"); await p.wait_for_timeout(100)
    large = await p.inner_text("#calcOut")
    await p.fill('[data-set="SET-cut-small"]', "600"); await p.click('[data-save="SET-cut-small"]'); await p.wait_for_timeout(300)
    after = await p.evaluate("setting('SET-cut-small')")
    await p.click("[data-undo]"); await p.wait_for_timeout(300)
    undone = await p.evaluate("setting('SET-cut-small')")
    # a co-founder without edit rights sees no edit boxes
    c = await open_page(b, st, {"me": "u_rad", "owner": False, "canEdit": False})
    await c.click("#tabs button[data-v=money]"); await c.wait_for_timeout(200)
    c_inputs = await c.locator("[data-set]").count()
    ok = "£1,140.00" in small and "£60.00" in small and "£96.00" in large and "growth £32.40" in small.replace("\n", " ") \
        and after == 600 and undone == 500 and c_inputs == 0
    return ok, f"small ok={'£1,140.00' in small}, large 8%={'£96.00' in large}, split ok={'growth £32.40' in small}, set→{after}, undo→{undone}, co-founder edit boxes={c_inputs}"


async def s22_duplicate_id(b):
    """An AI (or a stale tab) re-creates an id that exists. The original and its history must survive, and the UI must refuse a duplicate."""
    dup = ev("item.create", None, {"id": "D-001", "type": "decision", "title": "Imposter", "body": "overwritten", "status": "agreed"},
             who="claude", label="Claude", ts="2026-11-03T10:00:00.000Z")
    st = Store([dup]); p = await open_page(b, st, {})
    title = await p.evaluate("F.items.get('D-001').title")
    hist = await p.evaluate("F.items.get('D-001').history.length")
    refused = await p.evaluate("write('item.create', null, {id:'D-001', type:'decision', title:'x', body:'y'})")
    ok = title != "Imposter" and hist >= 2 and refused is None and not p.errors
    return ok, f"title kept={title!=chr(73)+'mposter'} ({title[:30]!r}), history={hist}, duplicate write refused={refused is None}"


async def s23_same_order_everywhere(b):
    """Two nodes write to the same item at the same instant (Q44 C now). Every viewer must fold them in the same order."""
    ts = "2026-11-06T10:00:00.000Z"
    a = ev("item.edit", "D-001", {"title": "From Studio Web"}, ts=ts); a["_id"] = "claude-zz"
    h = ev("item.edit", "D-001", {"title": "From the PC node"}, ts=ts); h["_id"] = "hub-aa"
    seen = []
    for order in ([a, h], [h, a]):
        p = await open_page(b, Store(order), {})
        seen.append(await p.evaluate("F.items.get('D-001').title"))
    ok = seen[0] == seen[1]
    return ok, f"titles by load order: {seen} (must match)"


async def s24_hub_sync(b):
    """Nowed syncs Studio with the hub (D-129): missing changes go up with their authors, hub writes come down, and a second sync changes nothing."""
    e1 = ev("comment", "D-001", {"text": "one"}, ts="2026-11-08T10:00:00.000Z"); e1["_id"] = "claude-a1"
    e2 = ev("comment", "D-001", {"text": "two"}, who="claude", label="Claude", ts="2026-11-08T10:01:00.000Z"); e2["_id"] = "claude-a2"
    hubw = {"ts": "2026-11-08T10:02:00.000Z", "kind": "comment", "item": "D-001", "branch": "main", "body": {"text": "from Claude via hub"},
            "author": {"id": "github:Morami49", "label": "Morami49", "role": "owner"}, "via": "claude-connector"}
    hub = {"docs": [{"doc_id": "claude-a1", "event": {k: v for k, v in e1.items() if k != "_id"}}, {"doc_id": "hub-xyz", "event": hubw}]}
    st = Store([e1, e2]); p = await open_page(b, st, {"hub": hub})
    await p.click("#tabs button[data-v=hub]"); await p.click("#hubSync"); await p.wait_for_timeout(900)
    note1 = await p.inner_text("#hubNote")
    hub_ids = await p.evaluate("window.__hubDocs || []")
    came = any(e.get("_id") == "hub-xyz" for e in st.events)
    runs = [e for e in st.events if e.get("item") == "RUNS-hub-sync" or (e.get("body") or {}).get("id") == "RUNS-hub-sync"]
    await p.click("#hubSync"); await p.wait_for_timeout(900)
    note2 = await p.inner_text("#hubNote")
    # the second sync copies only the first run's own record (P-13): the run-log item and its comment
    ok = ("1 copied" in note1 and "1 brought here" in note1 and "claude-a2" in hub_ids and came and len(runs) == 2
          and "2 copied" in note2 and "0 brought here" in note2 and not p.errors)
    return ok, f"first: {note1[:80]!r}; hub has a2={'claude-a2' in hub_ids}; hub write landed={came}; run records={len(runs)}; second: {note2[:60]!r}"


async def s25_more_than_1000(b):
    """A Studio with more than 1,000 changes (F-62). The oldest item must not drop out of the fold."""
    first = ev("item.create", None, {"id": "D-900", "type": "decision", "title": "Oldest", "body": "x", "status": "agreed"},
               ts="2026-01-01T00:00:00.000Z")
    rest = [ev("comment", "D-001", {"text": str(i)}, ts=f"2026-02-01T00:{i//60:02d}:{i%60:02d}.000Z") for i in range(1005)]
    for i, e in enumerate(rest): e["_id"] = f"c{i:05d}"
    p = await open_page(b, Store([first] + rest), {}); await p.wait_for_timeout(800)
    has = await p.evaluate("F.items.has('D-900')")
    n = await p.evaluate("S.events.length")
    ok = has and n == 1006 and not p.errors
    return ok, f"oldest item present={has}, changes folded={n}/1006"


async def s26_hub_not_connected(b):
    """Someone opens the Hub view without the connector. They must be told exactly how to fix it, and nothing breaks."""
    p = await open_page(b, Store([]), {"hub": {"docs": [], "fail": "server_not_connected"}})
    await p.click("#tabs button[data-v=hub]"); await p.click("#hubSync"); await p.wait_for_timeout(500)
    note = await p.inner_text("#hubNote")
    ok = "Settings" in note and "Connectors" in note and not p.errors
    return ok, f"message: {note[:100]!r}"


async def s27_read_on_open(b):
    """Q102 A: Nowed opens Studio; hub changes arrive by themselves, but nothing is copied up until enough clean runs."""
    hubw = {"ts": "2026-11-08T10:02:00.000Z", "kind": "comment", "item": "D-001", "branch": "main", "body": {"text": "via hub"},
            "author": {"id": "github:Morami49", "label": "Morami49", "role": "owner"}, "via": "claude-connector"}
    st = Store([]); p = await open_page(b, st, {"hub": {"docs": [{"doc_id": "hub-q1", "event": hubw}]}, "autoSyncDelay": 300})
    await p.wait_for_timeout(1500)
    came = any(e.get("_id") == "hub-q1" for e in st.events)
    calls = await p.evaluate("window.__hubCalls || []")
    ok = came and "import_studio_events" not in calls and not p.errors
    return ok, f"hub change arrived={came}; calls={calls}"


async def s28_push_after_clean_runs(b):
    """After 5 clean recorded runs (the default), copying up runs by itself on open; a viewer who isn't the owner never auto-syncs."""
    runs = [ev("item.create", None, {"id": "RUNS-hub-sync", "type": "asset", "title": "Hub sync runs", "body": "", "status": "built"},
               ts="2026-11-08T09:00:00.000Z")]
    runs += [ev("comment", "RUNS-hub-sync", {"text": "ok", "clean": True, "pushed": 0, "pulled": 0}, ts=f"2026-11-08T09:0{i+1}:00.000Z") for i in range(5)]
    local = ev("comment", "D-001", {"text": "local"}, ts="2026-11-08T11:00:00.000Z")
    hub = {"docs": []}
    st = Store(runs + [local]); p = await open_page(b, st, {"hub": hub, "autoSyncDelay": 300})
    await p.wait_for_timeout(1800)
    pushed = await p.evaluate("(window.__hubDocs || []).length")
    st2 = Store([local]); q = await open_page(b, st2, {"hub": {"docs": []}, "autoSyncDelay": 300, "owner": False, "me": "u_rad"})
    await q.wait_for_timeout(1200)
    other = await q.evaluate("window.__hubCalls || []")
    ok = pushed >= 7 and other == [] and not p.errors and not q.errors
    return ok, f"copied up on open={pushed}; non-owner calls={other}"


async def s29_runs_timeline(b):
    """Nowed checks what ran overnight: every executor's runs in one list, newest first, failures marked, filterable, each with its undo."""
    def mk(ex):
        e = ev("item.create", None, {"id": f"RUNS-{ex}", "type": "asset", "title": ex, "body": "", "status": "built"}, ts="2026-11-09T00:00:00.000Z")
        e["_id"] = "runs-" + ex
        return e
    runs = [mk("branch-cleanup"), mk("hub-deploy"), mk("hub-sync"),
            ev("comment", "RUNS-branch-cleanup", {"text": "Deleted 1 merged branch(es): b-x@abc.", "outcome": "success", "policy": "auto",
               "trigger": "push", "undo": "Restore from sha", "run_url": "https://github.com/x/y/actions/runs/1"}, who="github:service", ts="2026-11-09T01:00:00.000Z"),
            ev("comment", "RUNS-hub-deploy", {"text": "Deploy of abc1234 failure", "outcome": "failure", "policy": "auto"}, who="github:service", ts="2026-11-09T02:00:00.000Z"),
            ev("comment", "RUNS-hub-sync", {"text": "Read from the hub on open: 1 brought here.", "clean": True, "mode": "read", "auto": True}, ts="2026-11-09T03:00:00.000Z")]
    p = await open_page(b, Store(runs), {})
    await p.click("#tabs button[data-v=runs]"); await p.wait_for_timeout(200)
    items = await p.locator("#runList li").all_inner_texts()
    first_sync = "hub-sync" in items[0] if items else False
    failed = any("failed" in t and "hub-deploy" in t for t in items)
    undo = any("Undo: Restore from sha" in t for t in items)
    await p.select_option("#runOutcome", "failure"); await p.wait_for_timeout(100)
    only = await p.locator("#runList li").all_inner_texts()
    ok = len(items) == 3 and first_sync and failed and undo and len(only) == 1 and "hub-deploy" in only[0] and not p.errors
    return ok, f"runs={len(items)}, newest first={first_sync}, failure marked={failed}, undo shown={undo}, filtered={len(only)}"


async def s30_builder_pipeline(b):
    """Nowed adds a builder, moves them along, and tries to publish. They stay private, publishing waits for a release, and Next up points at the right step."""
    kit = ev("item.create", None, {"id": "KIT-builder-interview", "type": "asset", "title": "Kit", "status": "built",
             "body": "## Outreach\nHi {name}, a {kind} chat?\n## Questions\n1. What do you build, {name}?"}, ts="2026-11-09T00:00:00.000Z")
    st = Store([kit]); p = await open_page(b, st, {})
    await p.click("#tabs button[data-v=builders]")
    await p.fill("#bName", "Amina"); await p.select_option("#bKind", index=0); await p.click("#bAdd"); await p.wait_for_timeout(300)
    await p.fill("#bName", "Joe"); await p.select_option("#bKind", index=2); await p.click("#bAdd"); await p.wait_for_timeout(300)
    private_only = not any((e.get("body") or {}).get("title") in ("Amina", "Joe") for e in st.events)
    in_vault = sum(1 for k, v in st.paths.items() if k.startswith("data/users/u_nowed/") for e in v if (e.get("body") or {}).get("title") in ("Amina", "Joe"))
    bid = await p.evaluate("[...F.items.values()].find(i => i.title === 'Amina').id")
    await p.select_option(f'[data-bstage="{bid}"]', "drafted"); await p.wait_for_timeout(300)
    nxt = await p.inner_text("#bNext")
    await p.select_option(f'[data-bstage="{bid}"]', "published"); await p.wait_for_timeout(300)
    blocked = await p.evaluate(f"F.items.get('{bid}').status") == "drafted"
    await p.click(f'[data-brel="{bid}"]'); await p.fill(f'[data-relform="{bid}"] [data-relparts]', "quotes only")
    await p.check(f'[data-relform="{bid}"] [data-relfmt="quotes"]')
    await p.click(f'[data-relsave="{bid}"]'); await p.wait_for_timeout(300)
    await p.select_option(f'[data-bstage="{bid}"]', "published"); await p.wait_for_timeout(300)
    published = await p.evaluate(f"F.items.get('{bid}').status") == "published"
    await p.select_option("#bKitFor", bid); kit_txt = await p.inner_text("#bKit")
    ok = (private_only and in_vault == 2 and nxt.strip().startswith("Amina") and "Confirm their release" in nxt and blocked and published
          and "Hi Amina" in kit_txt and not p.errors)
    return ok, f"private only={private_only} ({in_vault} in vault), next up first={nxt.split(chr(10))[0][:40]!r}, publish blocked without release={blocked}, published after={published}, kit personalised={'Hi Amina' in kit_txt}"


async def s31_content_cycles(b):
    """Q109: one interview becomes pieces in several formats. Only formats the guest released can be published; results feed the content tests."""
    kit = ev("item.create", None, {"id": "KIT-builder-interview", "type": "asset", "title": "Kit", "status": "built", "body": "## Outreach\nHi {name}"}, ts="2026-11-09T00:00:00.000Z")
    st = Store([kit]); p = await open_page(b, st, {})
    await p.click("#tabs button[data-v=builders]")
    await p.fill("#bName", "Amina"); await p.click("#bAdd"); await p.wait_for_timeout(300)
    bid = await p.evaluate("[...F.items.values()].find(i => i.title === 'Amina').id")
    await p.click(f'[data-brel="{bid}"]'); f = f'[data-relform="{bid}"]'
    await p.fill(f"{f} [data-relparts]", "quotes and a clip"); await p.check(f'{f} [data-relfmt="quotes"]'); await p.check(f'{f} [data-relfmt="video"]')
    await p.click(f'[data-relsave="{bid}"]'); await p.wait_for_timeout(300)
    await p.click(f'[data-bmat="{bid}"]'); m = f'[data-matpanel="{bid}"]'
    await p.fill(f"{m} [data-rawwhere]", "drive/amina.m4a"); await p.click(f'[data-rawadd="{bid}"]'); await p.wait_for_timeout(300)
    for fmt, ch in (("quotes", "LinkedIn"), ("audio", "Spotify")):
        await p.select_option(f"{m} [data-piecefmt]", fmt); await p.fill(f"{m} [data-piecech]", ch); await p.click(f'[data-pieceadd="{bid}"]'); await p.wait_for_timeout(300)
    ps = await p.evaluate(f"pieces(F.items.get('{bid}'))")
    q = next(x for x in ps if x["format"] == "quotes"); a = next(x for x in ps if x["format"] == "audio")
    await p.select_option(f'[data-piecestat="{bid}|{a["id"]}"]', "published"); await p.wait_for_timeout(300)
    audio_blocked = (await p.evaluate(f"pieces(F.items.get('{bid}')).find(x => x.id === '{a['id']}').status")) == "planned"
    await p.select_option(f'[data-piecestat="{bid}|{q["id"]}"]', "published"); await p.wait_for_timeout(300)
    form = f'{m} [data-pieceres="{bid}|{q["id"]}"] >> xpath=..'
    await p.fill(f'{form} >> [data-metric="channel measure"]', "42"); await p.fill(f'{form} >> [data-metric="replies"]', "3")
    await p.click(f'[data-pieceres="{bid}|{q["id"]}"]'); await p.wait_for_timeout(300)
    tests = await p.inner_text("#bTests")
    raw = await p.inner_text(m)
    ok = audio_blocked and "Quote cards" in tests and "42" in tests and "drive/amina.m4a" in raw and not p.errors
    return ok, f"audio blocked by release={audio_blocked}, tests show quotes avg 42={'42' in tests}, raw listed={'drive/amina.m4a' in raw}"


async def s32_private_files_and_views(b):
    """Q111 B + Q110: a guest's recording is encrypted before it leaves the browser; the wrong passphrase can't open it; Nowed designs and saves his own view."""
    kit = ev("item.create", None, {"id": "KIT-builder-interview", "type": "asset", "title": "Kit", "status": "built", "body": "## Outreach\nHi"}, ts="2026-11-09T00:00:00.000Z")
    st = Store([kit]); p = await open_page(b, st, {"assets": True})
    await p.click("#tabs button[data-v=builders]")
    await p.fill("#bName", "Amina"); await p.click("#bAdd"); await p.wait_for_timeout(300)
    bid = await p.evaluate("[...F.items.values()].find(i => i.title === 'Amina').id")
    await p.click(f'[data-bmat="{bid}"]'); m = f'[data-matpanel="{bid}"]'
    png = bytes.fromhex("89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c6360000002000154a24f5d0000000049454e44ae426082")
    await p.set_input_files(f"{m} [data-rawfile]", files=[{"name": "photo.png", "mimeType": "image/png", "buffer": png}])
    await p.click(f'[data-rawup="{bid}"]'); await p.wait_for_timeout(300)
    no_pass = await p.evaluate("Object.keys(window.__blobs || {}).length") == 0
    await p.fill("#vPass", "correct horse battery"); await p.click(f'[data-rawup="{bid}"]'); await p.wait_for_timeout(1500)
    stored = await p.evaluate("Object.values(window.__blobs)[0] || ''")
    sealed = stored.startswith("CLANSTACK-ENC1") and "IHDR" not in stored and "photo.png" not in stored.split("\n", 2)[2]
    await p.fill("#vPass", "wrong passphrase!!"); await p.click(f"{m} [data-vopen]"); await p.wait_for_timeout(1500)
    wrong_blocked = await p.locator(f"{m} [data-vview] img").count() == 0
    await p.fill("#vPass", "correct horse battery"); await p.click(f"{m} [data-vopen]"); await p.wait_for_timeout(1500)
    shown = await p.locator(f"{m} [data-vview] img").count() == 1
    shared_leak = any("photo.png" in json.dumps(e) for e in st.events)
    await p.select_option("#dGroup", "kind"); await p.select_option("#dAgg", "sum"); await p.click("#dSave"); await p.wait_for_timeout(300)
    view = await p.evaluate("F.items.get('DASH-content')")
    ok = (no_pass and sealed and wrong_blocked and shown and not shared_leak and view and view["private"] and '"group":"kind"' in view["value"] and not p.errors)
    return ok, f"refused without passphrase={no_pass}, stored sealed={sealed}, wrong passphrase blocked={wrong_blocked}, opened with right one={shown}, name kept out of shared record={not shared_leak}, private view saved={bool(view and view['private'])}"


async def s33_studio_edits_studio(b):
    """D-152/153: on staging, Nowed adds an item type and changes the look from Developer mode; both take effect at once and are versions; a change request can be proposed and approved. (Away from staging these saves are proposals: s59.)"""
    st = Store([]); p = await open_page(b, st, {"env": "staging"})
    await p.click("#tabs button[data-v=self]")
    await p.fill("#tyKey", "venue"); await p.fill("#tyLabel", "Venue"); await p.click("#tyAdd"); await p.wait_for_timeout(400)
    in_capture = await p.evaluate("[...document.querySelectorAll('#capType option')].some(o => o.value === 'venue')")
    in_filters = await p.evaluate("TYPES.venue === 'Venue'")
    await p.evaluate("""() => { const i = document.querySelector('[data-tok="--accent"]'); i.value = '#aa0000'; i.dispatchEvent(new Event('input')); }""")
    await p.click("#lkSave"); await p.wait_for_timeout(400)
    accent = await p.evaluate("getComputedStyle(document.documentElement).getPropertyValue('--accent').trim()")
    saved = await p.evaluate("F.items.get('SET-ui-theme')?.value || ''")
    await p.fill("#crTitle", "Show a weekly digest"); await p.fill("#crTest", "Digest lists last week's decisions"); await p.click("#crAdd"); await p.wait_for_timeout(400)
    cid = await p.evaluate("[...F.items.values()].find(i => i.type === 'change')?.id")
    await p.select_option(f'[data-crstage="{cid}"]', "approved"); await p.wait_for_timeout(400)
    status = await p.evaluate(f"F.items.get('{cid}').status")
    q = await open_page(b, st, {"env": "staging"}); fresh_accent = await q.evaluate("getComputedStyle(document.documentElement).getPropertyValue('--accent').trim()")
    ok = in_capture and in_filters and accent == "#aa0000" and "#aa0000" in saved and status == "approved" and fresh_accent == "#aa0000" and not p.errors
    return ok, f"type in capture={in_capture}, in types={in_filters}, accent live={accent}, saved={'#aa0000' in saved}, change approved={status}, other page sees look={fresh_accent}"


async def s34_command_map(b):
    """Q119 C: Nowed types commands; in suggest mode they wait as nodes until confirmed; act runs reversible ones at once; irreversible ones always ask; the log stays private."""
    st = Store([]); p = await open_page(b, st, {})
    await p.click("#tabs button[data-v=command]")
    await p.fill("#cmdText", "propose change weekly digest"); await p.press("#cmdText", "Enter"); await p.wait_for_timeout(500)
    waiting = await p.evaluate("commands()[0]?.state") == "suggested" and not await p.evaluate("[...F.items.values()].some(i => i.type === 'change')")
    nodes = await p.locator("#cmdMap [data-cmd]").count()
    await p.click("#cmdPanel [data-cmdgo]"); await p.wait_for_timeout(500)
    cr = await p.evaluate("[...F.items.values()].find(i => i.type === 'change')?.id")
    await p.select_option("#cmdMode", "act")
    await p.fill("#cmdText", "capture idea venue list"); await p.press("#cmdText", "Enter"); await p.wait_for_timeout(600)
    idea = await p.evaluate("[...F.items.values()].some(i => i.type === 'idea' && i.title === 'venue list')")
    await p.fill("#cmdText", f"approve {cr}"); await p.press("#cmdText", "Enter"); await p.wait_for_timeout(500)
    still_asks = await p.evaluate(f"F.items.get('{cr}').status") == "proposed"
    log_private = not any((e.get("body") or {}).get("cmd") for e in st.events)
    ok = waiting and nodes == 1 and bool(cr) and idea and still_asks and log_private and not p.errors
    return ok, f"suggest waits={waiting}, node drawn={nodes}, confirmed → {cr}, act ran capture={idea}, approve still asks={still_asks}, log private={log_private}"


async def s35_history_words(b):
    """Opens an item's history. Every line must say what happened in words; no line may read 'undefined' (F-73)."""
    st = Store([ev("comment", "D-001", {"text": "looks right"}), ev("link", "D-001", {"refs": ["D-002"], "rel": "depends_on"}, ts="2026-11-01T15:01:00.000Z")])
    p = await open_page(b, st, {})
    await p.evaluate("select('D-001')"); await p.wait_for_timeout(300)
    txt = await p.locator("#inspector").inner_text()
    ok = "undefined" not in txt and "recorded from the chats" in txt and "(depends on)" in txt and not p.errors
    return ok, f"undefined shown={'undefined' in txt}, genesis line={'recorded from the chats' in txt}, typed link line={'(depends on)' in txt}"


async def s40_point_mode(b):
    """Points at a part of Studio and leaves a note. One idea item is written, saying where (named region, element,
    view); clicking in point mode never triggers the thing under it; Esc leaves point mode (U1, pointer.v1)."""
    st = Store(); p = await open_page(b, st, {})
    await p.click("#pointBtn"); await p.wait_for_timeout(150)
    await p.click('#tabs button[data-v="list"]'); await p.wait_for_timeout(200)
    view_after_click = await p.evaluate("S.view")
    if not await exists(p, "#pointNote textarea"):
        return False, "no note box after clicking in point mode"
    await p.fill("#pointNote textarea", "Make this tab bigger"); await p.press("#pointNote textarea", "Enter"); await p.wait_for_timeout(300)
    made = [e for e in st.events if e.get("kind") == "item.create" and (e.get("body") or {}).get("source") == "point"]
    pt = (made[0]["body"].get("point") if made else {}) or {}
    await p.wait_for_selector("#pointNote", state="detached", timeout=3000)  # the save finishes before Esc (CI run 1 was flaky)
    await p.keyboard.press("Escape"); await p.wait_for_timeout(150)
    off = await p.evaluate("document.querySelector('#pointBtn').getAttribute('aria-pressed')")
    ok = (len(made) == 1 and pt.get("part") == "studio.tabs" and pt.get("schema") == "pointer.v1" and view_after_click == "map"
          and off == "false" and not p.errors)
    return ok, f"items={len(made)}, part={pt.get('part')}, view after click={view_after_click}, pressed after Esc={off}, errors={p.errors[:1]}"


async def s41_multi_point(b):
    """Shift+clicks two parts of Studio, then Enter, and leaves one note on both. One idea item is written whose point
    has targets in click order (pointer.v1 each); numbered badges show while picking and go after saving; nothing underneath fires."""
    st = Store(); p = await open_page(b, st, {})
    await p.click("#pointBtn"); await p.wait_for_timeout(150)
    await p.click('#tabs button[data-v="list"]', modifiers=["Shift"]); await p.wait_for_timeout(100)
    await p.click('#tabs button[data-v="tree"]', modifiers=["Shift"]); await p.wait_for_timeout(100)
    badges = await p.locator(".ptBadge").all_inner_texts()
    await p.keyboard.press("Enter"); await p.wait_for_timeout(150)
    if not await exists(p, "#pointNote textarea"):
        return False, f"no note box after Enter, badges={badges}"
    await p.fill("#pointNote textarea", "Group these two"); await p.press("#pointNote textarea", "Enter"); await p.wait_for_timeout(300)
    made = [e for e in st.events if e.get("kind") == "item.create" and (e.get("body") or {}).get("source") == "point"]
    pt = (made[0]["body"].get("point") if made else {}) or {}
    tg = pt.get("targets") or []
    left = await p.locator(".ptBadge").count()
    view = await p.evaluate("S.view")
    body = made[0]["body"]["body"] if made else ""
    ok = (len(made) == 1 and badges == ["1", "2"] and len(tg) == 2 and all(t.get("schema") == "pointer.v1" and t.get("part") == "studio.tabs" for t in tg)
          and "data-v=list" in tg[0].get("element", "") and "data-v=tree" in tg[1].get("element", "") and "\n1. studio.tabs" in body and "\n2. studio.tabs" in body
          and left == 0 and view == "map" and not p.errors)
    return ok, f"items={len(made)}, badges={badges}, targets={[t.get('element') for t in tg]}, badges left={left}, view={view}, errors={p.errors[:1]}"


async def until(cond, timeout=8.0):
    """Wait for a store condition instead of a fixed sleep (CI runners are slower than a laptop)."""
    t = 0.0
    while not cond() and t < timeout:
        await asyncio.sleep(0.1); t += 0.1
    await asyncio.sleep(0.2)


def now_ts():
    from datetime import datetime, timezone
    return datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")


async def stroke(p, x, y, pts=((60, 0), (60, 50), (0, 50), (0, 0))):
    await p.mouse.move(x, y); await p.mouse.down()
    for dx, dy in pts:
        await p.mouse.move(x + dx, y + dy, steps=3); await p.wait_for_timeout(45)
    await p.mouse.up(); await p.wait_for_timeout(150)


async def s42_show_record_save(b):
    """Records a show for one watcher: two clicks, a drawn stroke and a note. The item is live from the start, the watcher
    is granted it, each step is a live comment the watcher sees with Claude's reply in between, nothing underneath fires,
    and Stop saves one item with ordered show.v1 steps, addressable lines, and status open."""
    st = Store([ev("comment", "Q-layers", {"text": "hello"}, who="github:watcher1", label="Watcher")])
    p = await open_page(b, st, {})
    await p.click("#showBtn"); await p.wait_for_timeout(200)
    has_watcher = await exists(p, '#showBar [data-login="watcher1"]')
    if has_watcher:
        await p.click("#showAud summary"); await p.check('#showBar [data-login="watcher1"]'); await p.click("#showAud summary")
    await p.click("#showGo"); await p.wait_for_timeout(400)
    created = [e for e in st.events if e["kind"] == "item.create" and e["body"].get("source") == "show"]
    if not created:
        return False, "no live item created on start"
    sid = created[0]["body"]["id"]
    await p.click('#tabs button[data-v="list"]'); await p.wait_for_timeout(120)
    await p.click('#tabs button[data-v="ask"]'); await p.wait_for_timeout(300)
    view_mid = await p.evaluate("S.view")
    # a watcher opens the live item; Claude replies through the hub
    w = await open_page(b, st, {"me": "github:watcher1", "owner": False})
    await st.add("events", ev("comment", sid, {"text": "I see the tabs"}, who="claude", label="Claude", ts=now_ts()))
    await w.evaluate(f"select('{sid}')"); await w.wait_for_timeout(300)
    w_live = await exists(w, "#showLive"); w_steps = await w.locator(".showlog li.step").count(); w_reply = await w.locator(".showlog li.reply").count()
    await stroke(p, 700, 450)
    await p.keyboard.press("n"); await p.wait_for_timeout(120)
    await p.fill("#showNoteBox textarea", "Look here"); await p.press("#showNoteBox textarea", "Enter"); await p.wait_for_timeout(300)
    await w.wait_for_timeout(200); w_steps2 = await w.locator(".showlog li.step").count()
    await p.keyboard.press("Escape"); await p.wait_for_timeout(150)
    await p.fill("#showTitle", "Tabs walkthrough"); await p.click("#showSave")
    await until(lambda: any(e["kind"] == "status" and e["item"] == sid for e in st.events))   # CI run 1: a slow runner needed >700 ms
    live = [e for e in st.events if e["kind"] == "comment" and e["item"] == sid and (e["body"] or {}).get("step")]
    grants = [e for e in st.events if e["kind"] == "access.grant"]
    edits = [e for e in st.events if e["kind"] == "item.edit" and e["item"] == sid]
    status = [e["body"]["status"] for e in st.events if e["kind"] == "status" and e["item"] == sid]
    sh = (edits[-1]["body"].get("show") if edits else {}) or {}
    steps = sh.get("steps") or []
    kinds = [s["kind"] for s in steps]; ns = [s["n"] for s in steps]
    body = edits[-1]["body"].get("body", "") if edits else ""
    await p.evaluate(f"openAddress('{sid}#3')"); await p.wait_for_timeout(200)
    line3 = await p.evaluate("document.getElementById('L-3')?.textContent || ''")
    size = len(json.dumps(sh))
    ok = (has_watcher and created[0]["body"]["status"] == "live" and len(created) == 1
          and grants and grants[0]["body"] == {"login": "watcher1", "items": [sid]}
          and view_mid == "map" and kinds == ["point", "point", "stroke", "note"] and ns == [1, 2, 3, 4]
          and sh.get("schema") == "show.v1" and len(steps[2].get("path") or []) >= 3 and steps[3].get("text") == "Look here"
          and steps[0]["target"]["part"] == "studio.tabs" and isinstance(sh.get("cursor"), list) and sh.get("audience") == ["watcher1"]
          and len(live) == 4 and status == ["open"] and "\n3. Drew around" in body and "\n4. Note: Look here" in body
          and line3.startswith("3. Drew around") and size < 200000
          and w_live and w_steps == 2 and w_reply == 1 and w_steps2 == 4 and not p.errors and not w.errors)
    return ok, (f"watcher listed={has_watcher}, grants={[g['body'] for g in grants]}, view after clicks={view_mid}, kinds={kinds}, n={ns}, live comments={len(live)}, "
                f"status={status}, line 3={line3[:40]!r}, watcher saw live={w_live} steps={w_steps}->{w_steps2} replies={w_reply}, bytes={size}, errors={(p.errors + w.errors)[:1]}")


async def s43_show_pause(b):
    """Pauses mid-show. What he does while paused is not written live and is left out of the saved show unless he ticks
    include paused steps (default off); numbering of the shared steps stays 1, 2."""
    st = Store(); p = await open_page(b, st, {})
    await p.click("#showBtn"); await p.wait_for_timeout(150)
    await p.click("#showGo"); await p.wait_for_timeout(300)
    sid = next(e["body"]["id"] for e in st.events if e["kind"] == "item.create")
    await p.click('#tabs button[data-v="list"]'); await p.wait_for_timeout(150)
    await p.click("#showPause"); await p.wait_for_timeout(100)
    await p.click('#tabs button[data-v="tree"]'); await p.wait_for_timeout(150)
    paused_live = len([e for e in st.events if e["kind"] == "comment" and e["item"] == sid])
    await p.click("#showPause"); await p.wait_for_timeout(100)
    await p.click('#tabs button[data-v="ask"]'); await p.wait_for_timeout(300)
    await p.keyboard.press("Escape"); await p.wait_for_timeout(150)
    box = await exists(p, "#showInclPaused"); ticked = await p.is_checked("#showInclPaused") if box else None
    await p.click("#showSave")
    await until(lambda: any(e["kind"] == "status" and e["item"] == sid for e in st.events))
    live = [e["body"]["step"] for e in st.events if e["kind"] == "comment" and e["item"] == sid and e["body"].get("step")]
    edits = [e for e in st.events if e["kind"] == "item.edit" and e["item"] == sid]
    steps = ((edits[-1]["body"].get("show") if edits else {}) or {}).get("steps") or []
    els = [s.get("target", {}).get("element", "") for s in steps]
    ok = (paused_live == 1 and box and ticked is False and len(live) == 2 and [s["n"] for s in live] == [1, 2]
          and [s["n"] for s in steps] == [1, 2] and not any("tree" in x for x in els) and not any(s.get("paused") for s in steps) and not p.errors)
    return ok, f"live comments after paused click={paused_live}, include box={box} ticked={ticked}, live n={[s['n'] for s in live]}, saved={els}, errors={p.errors[:1]}"


async def s44_show_replay(b):
    """Opens a saved show and presses Replay: Studio switches to the recorded view and plays the cursor, stroke and numbered
    badges over it; Esc closes the replay and returns to where he was."""
    tgt = {"schema": "pointer.v1", "kind": "pointer.studio", "part": "list.items", "element": "button", "text": "x", "view": "list",
           "rect": {"left": 200, "top": 120, "right": 300, "bottom": 150}, "viewport": {"w": 1200, "h": 800}}
    show = {"schema": "show.v1", "started": "2026-11-19T10:00:00.000Z", "duration_ms": 1200, "view": "list", "viewport": {"w": 1200, "h": 800},
            "audience": [], "steps": [{"n": 1, "t_ms": 50, "kind": "point", "target": tgt},
                                      {"n": 2, "t_ms": 200, "kind": "stroke", "target": tgt, "path": [[100, 100], [200, 160], [300, 100]], "dur_ms": 300}],
            "cursor": [[0, 10, 10], [300, 150, 120], [900, 300, 100]]}
    st = Store([ev("item.create", None, {"id": "SH-test", "type": "idea", "title": "A show", "body": "1. Pointed at x\n2. Drew around x",
                                          "status": "open", "source": "show", "show": show})])
    p = await open_page(b, st, {})
    await p.evaluate("select('SH-test')"); await p.wait_for_timeout(200)
    if not await exists(p, "#showReplayBtn"):
        return False, "no Replay button on a show item"
    await p.click("#showReplayBtn"); await p.wait_for_timeout(700)
    on = await exists(p, "#showReplay"); view = await p.evaluate("S.view")
    badges = await p.locator("#showReplay .ptBadge").count()
    pts = await p.evaluate("document.querySelector('#showReplay polyline')?.getAttribute('points') || ''")
    await p.keyboard.press("Escape"); await p.wait_for_timeout(200)
    gone = not await exists(p, "#showReplay"); back = await p.evaluate("S.view")
    ok = on and view == "list" and badges == 2 and pts.count(",") == 3 and gone and back == "map" and not p.errors
    return ok, f"overlay={on}, view={view}, badges={badges}, stroke points={pts!r}, closed by Esc={gone}, back to={back}, errors={p.errors[:1]}"


FAKE_CLOCK = "window.__fake = 0; window.__clockNow = () => window.__fake;"


async def s49_show_pause_clock(b):
    """F-show-pause-clock (20 Nov, staging): pauses a show for five seconds on a fake clock. The timer freezes while paused,
    and paused time is left out of every step's t_ms, the cursor trail and the saved duration; the save box holds it too."""
    st = Store(); p = await open_page(b, st, {})
    await p.evaluate(FAKE_CLOCK)
    await p.click("#showBtn"); await p.wait_for_timeout(150)
    await p.click("#showGo"); await p.wait_for_timeout(300)
    sid = next(e["body"]["id"] for e in st.events if e["kind"] == "item.create")
    await p.evaluate("window.__fake = 1000"); await p.mouse.move(400, 300); await p.wait_for_timeout(200)
    await p.click('#tabs button[data-v="list"]'); await p.wait_for_timeout(150)
    await p.click("#showPause"); await p.wait_for_timeout(100)
    await p.evaluate("window.__fake = 6000"); await p.mouse.move(420, 320); await p.wait_for_timeout(400)
    timer_paused = await p.inner_text("#showTime"); el_paused = (await p.evaluate("NodachShow.state()"))["elapsed_ms"]
    await p.click("#showPause"); await p.wait_for_timeout(100)
    await p.evaluate("window.__fake = 6500"); await p.mouse.move(440, 340); await p.wait_for_timeout(250)
    await p.click('#tabs button[data-v="ask"]'); await p.wait_for_timeout(200)
    await p.keyboard.press("Escape"); await p.wait_for_timeout(150)
    await p.evaluate("window.__fake = 30000"); await p.wait_for_timeout(300)
    timer_stop = await p.inner_text("#showTime")
    await p.click("#showSave")
    await until(lambda: any(e["kind"] == "status" and e["item"] == sid for e in st.events))
    edits = [e for e in st.events if e["kind"] == "item.edit" and e["item"] == sid]
    sh = (edits[-1]["body"].get("show") if edits else {}) or {}
    t_ms = [s["t_ms"] for s in sh.get("steps") or []]
    live = [e["body"]["step"]["t_ms"] for e in st.events if e["kind"] == "comment" and e["item"] == sid and e["body"].get("step")]
    curs = [c[0] for c in sh.get("cursor") or []]
    await p.evaluate("delete window.__clockNow")
    ok = (timer_paused == "0:01" and el_paused == 1000 and t_ms == [1000, 1500] and live == [1000, 1500] and sh.get("duration_ms") == 1500
          and timer_stop == "0:01" and curs and max(curs) <= 1500 and not p.errors)
    return ok, f"timer while paused={timer_paused} (elapsed {el_paused}), step t_ms={t_ms}, live t_ms={live}, duration={sh.get('duration_ms')}, timer in save box={timer_stop}, cursor times={curs}, errors={p.errors[:1]}"


async def s50_show_states(b):
    """Show is an explicit state machine: open, cancel, open, start, pause, stop, keep (back to paused), resume, stop, discard.
    NodachShow.state() reads the state and an ordered trace; an event the state doesn't take is refused and traced."""
    st = Store(); p = await open_page(b, st, {})
    seq = []
    async def s(): seq.append((await p.evaluate("NodachShow.state().state")))
    await s()
    await p.click("#showBtn"); await p.wait_for_timeout(150); await s()
    await p.click("#showCancel"); await p.wait_for_timeout(100); await s()
    await p.click("#showBtn"); await p.wait_for_timeout(150)
    await p.click("#showGo"); await p.wait_for_timeout(300); await s()
    await p.click("#showPause"); await p.wait_for_timeout(100); await s()
    await p.keyboard.press("Escape"); await p.wait_for_timeout(150); await s()
    await p.click("#showResume"); await p.wait_for_timeout(100); await s()
    rec_label = await p.inner_text("#showRec")
    await p.click("#showPause"); await p.wait_for_timeout(100); await s()
    await p.keyboard.press("Escape"); await p.wait_for_timeout(150)
    await p.click("#showDiscard"); await p.wait_for_timeout(400); await s()
    tr = await p.evaluate("NodachShow.state().trace")
    events = [(t["event"], t["to"]) for t in tr if t["ok"]]
    want = [("open", "ready"), ("cancel", "idle"), ("open", "ready"), ("start", "recording"), ("pause", "paused"), ("stop", "stopping"),
            ("keep", "paused"), ("resume", "recording"), ("stop", "stopping"), ("discard", "idle")]
    refused = await p.evaluate("(() => { const m = NodachFSM.machine('t', SHOW_TABLE, 'idle'); const a = m.send('pause'); return [a, m.state, m.trace()[0].ok]; })()")
    edges = await p.evaluate("NodachShow.state().edges.length")
    withdrawn = any(e["kind"] == "status" and e["body"].get("status") == "withdrawn" for e in st.events)
    ok = (seq == ["idle", "ready", "idle", "recording", "paused", "stopping", "paused", "recording", "idle"] and events == want
          and "paused" in rec_label and refused == [False, "idle", False] and edges >= 12 and withdrawn and not p.errors)
    return ok, f"states={seq}, trace={events}, label after keep={rec_label!r}, refused={refused}, edges={edges}, withdrawn={withdrawn}, errors={p.errors[:1]}"


VENDOR = HERE.parent / "vendor"


async def open_canvas_page(browser, store: Store, cfg: dict):
    """Like open_page, but over http so the page can load the canvas bundle the hub serves (/studio/vendor/...)."""
    ctx = await browser.new_context(viewport={"width": 1400, "height": 900})
    async def serve(route):
        path = route.request.url.split("studio.test", 1)[1].split("?")[0]
        if path == "/page.html":
            return await route.fulfill(body=WRAPPED.read_text(), content_type="text/html")
        f = VENDOR / path.rsplit("/", 1)[-1]
        if path.startswith("/studio/vendor/") and f.exists():
            return await route.fulfill(body=f.read_bytes(), content_type="text/javascript" if f.suffix == ".js" else "text/css")
        return await route.fulfill(status=404, body="")
    await ctx.route("http://studio.test/**", serve)
    page = await ctx.new_page()
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    full = {"genesis": GENESIS, "me": "u_nowed", "owner": True, "canEdit": True, "canWrite": True,
            "names": {"u_nowed": "Nowed"}, **cfg, "paths": store.paths}
    await page.expose_function("__bridgeAdd", store.add)
    await page.add_init_script(nav_init(full.get("classic", True), full.get("env")))
    await page.add_init_script("window.__cfg = " + json.dumps(full) + ";" + MOCK)
    await page.goto("http://studio.test/page.html")
    await page.wait_for_selector(".react-flow__node-item", timeout=20000)
    await page.wait_for_timeout(800)
    page.me = full["me"]; store.pages.append(page); page.errors = errors
    return page


async def s36_canvas(b):
    """D-172 C1: the map is a canvas. Dragging saves a position; dragging from one item's dot to another asks the link type and saves it; a group can be added; positions survive a reload."""
    st = Store([]); p = await open_canvas_page(b, st, {})
    nodes = await p.locator(".react-flow__node-item").count()
    n = p.locator('.react-flow__node[data-id="D-001"]')
    for _ in range(8):
        bb = await n.bounding_box(); await p.mouse.move(bb["x"] + 5, bb["y"] + 5); await p.mouse.wheel(0, -300); await p.wait_for_timeout(120)
    await p.wait_for_timeout(300)
    bb = await n.bounding_box()
    await p.mouse.move(bb["x"] + 60, bb["y"] + 15); await p.mouse.down(); await p.mouse.move(bb["x"] + 160, bb["y"] + 115, steps=10); await p.mouse.up()
    await p.wait_for_timeout(600)
    moved = [e for e in st.events if e["kind"] == "canvas.layout" and "D-001" in e["body"].get("moves", {})]
    sb = await p.locator('.react-flow__node[data-id="D-001"] .react-flow__handle.source').bounding_box()
    db = await p.locator('.react-flow__node[data-id="D-002"] .react-flow__handle.target').bounding_box()
    await p.mouse.move(sb["x"] + sb["width"] / 2, sb["y"] + sb["height"] / 2); await p.mouse.down()
    await p.mouse.move(db["x"] + db["width"] / 2, db["y"] + db["height"] / 2, steps=12); await p.mouse.up()
    await p.wait_for_selector(".nd-pick", timeout=4000)
    await p.get_by_role("button", name="depends on").click(); await p.wait_for_timeout(600)
    linked = [e for e in st.events if e["kind"] == "link" and e["item"] == "D-001" and e["body"].get("rel") == "depends_on"]
    label = await p.locator(".react-flow__edge-text").all_text_contents()
    await p.get_by_role("button", name="+ Group").click(); await p.wait_for_timeout(600)
    grouped = [e for e in st.events if e["kind"] == "canvas.frame"]
    q = await open_canvas_page(b, st, {})
    style = await q.locator('.react-flow__node[data-id="D-001"]').get_attribute("style") or ""
    x, y = moved[-1]["body"]["moves"]["D-001"] if moved else (None, None)
    kept = moved and f"translate({x}px, {y}px)" in style
    clean_items = all(e["item"] is None for e in st.events if e["kind"].startswith("canvas."))
    ok = nodes > 100 and bool(moved) and bool(linked) and "depends on" in label and len(grouped) == 1 and kept and clean_items and not p.errors and not q.errors
    return ok, f"nodes={nodes}, drag saved={bool(moved)}, typed link saved={bool(linked)}, label={label[:1]}, group={len(grouped)}, position kept after reload={bool(kept)}, canvas events keep items clean={clean_items}, errors={(p.errors + q.errors)[:1]}"


async def s37_classic_map_fallback(b):
    """Where the canvas bundle can't load (e.g. inside claude.ai), the classic map still shows everything."""
    st = Store([]); p = await open_page(b, st, {})
    await p.wait_for_timeout(600)
    canvas = await p.evaluate("!!window.NodachCanvas")
    classic = await p.evaluate("!!(window.cy || (typeof cy !== 'undefined' && cy)) && !document.getElementById('cy').hidden")
    return (not canvas) and classic and not p.errors, f"canvas loaded={canvas}, classic map shown={classic}"


async def s38_runnable_steps(b):
    """D-174 C2: adds the Shift Scout template (5 steps, 4 wires), edits a filter in plain lines (saved as data), wires a new step, and a bad line is refused, not guessed."""
    st = Store([]); p = await open_canvas_page(b, st, {})
    await p.get_by_role("button", name="+ Step").click()
    await p.get_by_role("button", name="Shift Scout (5 steps)").click()
    for _ in range(100):   # the template writes 9 events one after another; slow machines need longer
        if sum(e["kind"] == "flow.wire" for e in st.events) >= 4: break
        await p.wait_for_timeout(150)
    await p.wait_for_timeout(500)
    nodes = [e for e in st.events if e["kind"] == "flow.node"]
    wires = [e for e in st.events if e["kind"] == "flow.wire"]
    shown = await p.locator(".react-flow__node-step").count()
    filt = next(e["body"]["id"] for e in nodes if e["body"].get("step") == "filter")
    await p.evaluate(f"selectStep('{filt}')")
    await p.wait_for_selector("#stConds", timeout=10000)
    await p.fill("#stConds", "minimumSalary >= 12\nnot jobTitle contains driver"); await p.click("#stSave"); await p.wait_for_timeout(500)
    saved = [e for e in st.events if e["kind"] == "flow.node" and e["body"].get("id") == filt and "config" in e["body"]][-1]["body"]["config"]
    good = saved == {"all": [{"field": "minimumSalary", "op": ">=", "value": 12}], "none": [{"field": "jobTitle", "op": "contains", "value": "driver"}]}
    before = len(st.events)
    await p.fill("#stConds", "pay is more than twelve"); await p.click("#stSave"); await p.wait_for_timeout(400)
    refused = len(st.events) == before
    run_disabled = await p.locator("#stRun").is_disabled()   # no hub here, so Run can't be pressed
    clean = all(e["item"] is None for e in st.events if e["kind"].startswith("flow."))
    await p.click("#stClose")   # a step's panel closes like an item's does
    closed = await p.evaluate("document.querySelector('#inspector').classList.contains('closed')")
    ok = len(nodes) == 5 and len(wires) == 4 and shown == 5 and good and refused and run_disabled and clean and closed and not p.errors
    return ok, f"steps={len(nodes)}, wires={len(wires)}, drawn={shown}, filter saved as data={good}, bad line refused={refused}, run off without hub={run_disabled}, items clean={clean}, panel closes={closed}, errors={p.errors[:1]}"


async def s39_scheduled_steps(b):
    """S3: the start step of Shift Scout gets UK hours (saved as numbers, shown on the canvas), a wired-into step offers no schedule, a bad hour is refused, and the post step only posts new jobs by default."""
    st = Store([]); p = await open_canvas_page(b, st, {})
    await p.get_by_role("button", name="+ Step").click()
    await p.get_by_role("button", name="Shift Scout (5 steps)").click()
    for _ in range(100):
        if sum(e["kind"] == "flow.wire" for e in st.events) >= 4: break
        await p.wait_for_timeout(150)
    for _ in range(100):   # wait until the canvas has drawn all five steps (slow CI browsers)
        if await p.locator(".react-flow__node-step").count() >= 5: break
        await p.wait_for_timeout(150)
    await p.wait_for_timeout(500)

    async def pick(step_id, sel):   # select a step and wait for its panel; retried, as a late redraw can replace it
        for _ in range(4):
            await p.evaluate(f"selectStep('{step_id}')")
            try:
                await p.wait_for_selector(f"#inspector .step-form", timeout=5000)
                if sel is None or await p.locator(sel).count(): return True
            except Exception:
                pass
            await p.wait_for_timeout(500)
        return False
    nodes = [e for e in st.events if e["kind"] == "flow.node"]
    fetch = next(e["body"]["id"] for e in nodes if e["body"].get("step") == "fetch")
    filt = next(e["body"]["id"] for e in nodes if e["body"].get("step") == "filter")
    post = next(e["body"] for e in nodes if e["body"].get("step") == "post")
    only_new = post["config"].get("once") == "{{jobId}}"
    await pick(filt, "#stConds")
    no_sched_mid = await p.locator("#stSched").count() == 0
    if not await pick(fetch, "#stSched"):
        panel = (await p.locator('#inspector').inner_text())[:120]
        return False, f"fetch panel had no schedule field; panel={panel!r}"
    await p.fill("#stSched", "18, 7"); await p.click("#stSave"); await p.wait_for_timeout(500)
    saved = [e for e in st.events if e["kind"] == "flow.node" and e["body"].get("id") == fetch and "config" in e["body"]][-1]["body"]["config"]
    hours = saved.get("schedule") == [7, 18] and saved.get("url", "").startswith("https://www.reed.co.uk")
    await p.wait_for_timeout(400)
    badge = await p.locator(".nd-sched", has_text="7, 18").count() == 1
    before = len(st.events)
    await p.fill("#stSched", "7, 25"); await p.click("#stSave"); await p.wait_for_timeout(400)
    refused = len(st.events) == before
    ok = only_new and no_sched_mid and hours and badge and refused and not p.errors
    return ok, f"post only-new by default={only_new}, no schedule on wired-into step={no_sched_mid}, hours saved={hours}, badge shown={badge}, bad hour refused={refused}, errors={p.errors[:1]}"


async def s51_show_marks_follow_canvas(b):
    """F-show-replay-drift (20 Nov, staging): points at a node on the canvas and draws on another while showing, then drags
    the map and moves the first node. Live and in the replay, each badge stays on the node it marked (map units and
    node anchor kept), not at the old screen spot."""
    st = Store([]); p = await open_canvas_page(b, st, {})
    async def box(nid):
        return await p.locator(f'.react-flow__node[data-id="{nid}"]').bounding_box()
    def inside(pt, bb, pad=3):
        return pt and bb and bb["x"] - pad <= pt[0] <= bb["x"] + bb["width"] + pad and bb["y"] - pad <= pt[1] <= bb["y"] + bb["height"] + pad
    await p.click("#showBtn"); await p.wait_for_timeout(150)
    await p.click("#showGo"); await p.wait_for_timeout(300)
    sid = next(e["body"]["id"] for e in st.events if e["kind"] == "item.create")
    a = await box("D-001"); await p.mouse.click(a["x"] + 20, a["y"] + 10); await p.wait_for_timeout(150)
    c = await box("D-002"); await stroke(p, c["x"] + 15, c["y"] + 10, ((40, 0), (40, 25), (0, 25)))
    vp = await p.evaluate("NodachCanvas.geo.viewport()")
    await p.evaluate(f"NodachCanvas.geo.setViewport({{x:{vp['x'] + 180}, y:{vp['y'] + 110}, zoom:{vp['zoom']}}})"); await p.wait_for_timeout(250)
    live_badge = await p.evaluate("(() => { const b = document.querySelector('#showLayer .ptBadge'); return b ? [parseFloat(b.style.left) + 9, parseFloat(b.style.top) + 9] : null; })()")
    a_live = await box("D-001")
    await p.keyboard.press("Escape"); await p.wait_for_timeout(150)
    await p.fill("#showTitle", "Canvas marks"); await p.click("#showSave")
    await until(lambda: any(e["kind"] == "status" and e["item"] == sid for e in st.events))
    edits = [e for e in st.events if e["kind"] == "item.edit" and e["item"] == sid]
    steps = ((edits[-1]["body"].get("show") if edits else {}) or {}).get("steps") or []
    f1 = (steps[0].get("target") or {}).get("flow") if steps else None
    f2 = steps[1].get("fpath") if len(steps) > 1 else None
    # drag the map again and move D-001 somewhere else on the board
    vp = await p.evaluate("NodachCanvas.geo.viewport()")
    await p.evaluate(f"NodachCanvas.geo.setViewport({{x:{vp['x'] - 260}, y:{vp['y'] + 40}, zoom:{vp['zoom'] * 1.25}}})")
    n1 = await p.evaluate("NodachCanvas.geo.node('D-001')")
    await st.add("events", ev("canvas.layout", None, {"board": "main", "moves": {"D-001": [round(n1["x"]) + 300, round(n1["y"]) + 160]}}, ts=now_ts()))
    await p.wait_for_timeout(600)
    await p.evaluate(f"select('{sid}')"); await p.wait_for_timeout(200)
    await p.click("#showReplayBtn")
    # The replay plays in real time: a mark appears once the clock passes its step's t_ms. On a slow runner the stroke's
    # t_ms can be past a fixed 1.5 s wait (CI 21 Nov, 'replay 2 None'), so wait for the replay to reach its end instead.
    try:
        await p.wait_for_function("document.querySelector('#showReplay [data-play]')?.textContent.includes('Play again')", timeout=15000)
    except Exception:
        pass
    await p.wait_for_timeout(100)
    rm = {m["n"]: (m["x"], m["y"]) for m in await p.evaluate("NodachShow.replayMarks()")}
    a2, c2 = await box("D-001"), await box("D-002")
    ok = (f1 and f1.get("node") == "D-001" and f2 and steps[1].get("anchor", {}).get("node") == "D-002"
          and inside(live_badge, a_live) and inside(rm.get(1), a2) and inside(rm.get(2), c2) and not p.errors)
    return ok, (f"flow kept={bool(f1)} node={f1 and f1.get('node')}, stroke map path={bool(f2)} anchor={steps[1].get('anchor') if len(steps) > 1 else None}, "
                f"live badge {live_badge} on D-001 {a_live and (round(a_live['x']), round(a_live['y']))}={inside(live_badge, a_live)}, "
                f"replay 1 {rm.get(1)} on moved D-001={inside(rm.get(1), a2)}, replay 2 {rm.get(2)} on D-002={inside(rm.get(2), c2)}, errors={p.errors[:1]}")


async def s45_my_queue(b):
    """Back after a day away, opens My queue. Only what waits on him shows, oldest first: a decision pack, an unanswered
    question, a re-asked one and a finding in his lane. Answered items and Claude-lane items stay out; nothing is written (AS3)."""
    t = lambda h: f"2026-11-19T{h}:00:00.000Z"
    st = Store([
        ev("item.create", None, {"id": "Q-PACK-terms", "type": "decision-pack", "title": "PK1 pilot terms", "body": "a, b, c or d", "status": "draft-v1"}, ts=t("10")),
        ev("item.create", None, {"id": "Q-open1", "type": "question", "title": "Open one", "status": "open"}, ts=t("11")),
        ev("item.create", None, {"id": "Q-done1", "type": "question", "title": "Answered one", "status": "open"}, ts=t("09")),
        ev("answer", "Q-done1", {"code": "Q-done1", "text": "b"}, ts=t("12")),
        ev("item.create", None, {"id": "Q-reask", "type": "question", "title": "Re-asked one", "status": "open"}, ts=t("08")),
        ev("answer", "Q-reask", {"code": "Q-reask", "text": "a"}, ts=t("09")),
        ev("item.edit", "Q-reask", {"body": "re-posed with new options"}, ts=t("13")),
        ev("item.create", None, {"id": "F-mine", "type": "finding", "title": "Lane nowed finding", "status": "open", "lane": "nowed"}, ts=t("07")),
        ev("item.create", None, {"id": "Q-claude", "type": "question", "title": "Claude lane question", "status": "open", "lane": "claude"}, ts=t("07")),
        ev("item.create", None, {"id": "Q-settled", "type": "question", "title": "Settled one", "status": "done"}, ts=t("07")),
    ])
    p = await open_page(b, st, {})
    before = len(st.events)
    await p.click('#tabs button[data-v="queue"]'); await p.wait_for_timeout(300)
    ids = await p.evaluate("[...document.querySelectorAll('#queueList [data-q]')].map(x => x.dataset.q)")
    mine = [i for i in ids if i in ("F-mine", "Q-PACK-terms", "Q-open1", "Q-reask", "Q-done1", "Q-claude", "Q-settled")]
    want = ["F-mine", "Q-PACK-terms", "Q-open1", "Q-reask"]
    badge = await p.inner_text("#queueBadge")
    await p.click('#queueList [data-qopen="Q-PACK-terms"]'); await p.wait_for_timeout(200)
    opened = await p.evaluate("S.sel")
    ok = mine == want and badge.isdigit() and int(badge) == len(ids) and opened == "Q-PACK-terms" and len(st.events) == before and not p.errors
    return ok, f"queue={mine} (want {want}), badge={badge}/{len(ids)}, opened={opened}, writes={len(st.events)-before}, errors={p.errors[:1]}"


def lines_of(st, sid):
    return [e for e in st.events if e["kind"] == "live.line" and e["item"] == sid]


async def s46_live_session_stream(b):
    """Live session (Q-LIVE1): starts a session for one watcher, types a line, points at a tab and says the next line
    with that point, and says "task: ..." which becomes ONE draft change linked to the session (never auto-built). A
    line from the desktop client (voice, desktop point) and Claude's reply land in the same stream, in time order; the
    watcher sees it live; picking a point clicks nothing underneath; End keeps everything and sets the session open."""
    st = Store([ev("comment", "Q-layers", {"text": "hello"}, who="github:watcher1", label="Watcher")])
    p = await open_page(b, st, {})
    await p.click("#liveBtn"); await p.wait_for_timeout(200)
    await p.click("#liveAud summary"); await p.check('#livePanel [data-login="watcher1"]'); await p.click("#liveAud summary")
    await p.click("#liveStart")
    await until(lambda: any(e["kind"] == "item.create" and e["body"].get("source") == "live" for e in st.events))
    sid = next(e["body"]["id"] for e in st.events if e["kind"] == "item.create" and e["body"].get("source") == "live")
    await p.fill("#liveText", "Here is the list view"); await p.press("#liveText", "Enter")
    await p.click("#livePoint"); await p.click('#tabs button[data-v="ask"]'); await p.wait_for_timeout(150)
    view_after_pick = await p.evaluate("S.view")
    await p.fill("#liveText", "this tab needs a count"); await p.click("#liveSend")
    await p.fill("#liveText", "task: add a count badge to Ask"); await p.press("#liveText", "Enter")
    await until(lambda: any(e["kind"] == "item.create" and e["body"].get("type") == "change" for e in st.events))
    # the desktop client posts a voice line with a desktop point; Claude replies with a comment
    await st.add("events", {"_id": "lvdesk1", "ts": now_ts(), "kind": "live.line", "item": sid, "branch": "main",
                            "author": {"id": "u_nowed", "role": "owner", "label": "Nowed"},
                            "body": {"session": sid, "speaker": "Nowed", "text": "and this button in Excel", "ts": now_ts(), "via": "voice",
                                     "point": {"schema": "pointer.v1", "kind": "pointer.desktop", "id": "PE-261119-120000-abcd", "app": "EXCEL.EXE",
                                               "element": {"type": "ButtonControl", "name": "Sort"}}}})
    await st.add("events", ev("comment", sid, {"text": "On it: drafting the badge"}, who="claude", label="Claude", ts=now_ts()))
    await p.wait_for_timeout(300)
    rows = await p.evaluate("[...document.querySelectorAll('#liveStream li')].map(li => li.innerText.replace(/\\s+/g,' '))")
    w = await open_page(b, st, {"me": "github:watcher1", "owner": False})
    await w.evaluate(f"select('{sid}')"); await w.wait_for_timeout(300)
    w_lines = await w.locator("#inspLive li.line").count(); w_reply = await w.locator("#inspLive li.reply").count(); w_live = await exists(w, "#liveBadge")
    lines = lines_of(st, sid)
    pointed = [e for e in lines if e["body"].get("point")]
    drafts = [e for e in st.events if e["kind"] == "item.create" and e["body"].get("type") == "change"]
    task_line = next((e for e in lines if e["body"]["text"].startswith("task:")), None)
    grants = [e["body"] for e in st.events if e["kind"] == "access.grant"]
    await p.click("#liveEnd")
    await until(lambda: any(e["kind"] == "status" and e["item"] == sid for e in st.events))
    status = [e["body"]["status"] for e in st.events if e["kind"] == "status" and e["item"] == sid]
    ended = any(e["kind"] == "item.edit" and e["item"] == sid and (e["body"].get("live") or {}).get("ended") for e in st.events)
    d = drafts[0]["body"] if drafts else {}
    ok = (len(lines) == 4 and lines[0]["body"]["session"] == sid and lines[0]["body"]["speaker"] == "Nowed" and lines[0]["body"]["via"] == "typed"
          and len(pointed) == 2 and pointed[0]["body"]["point"]["part"] == "studio.tabs" and view_after_pick == "map"
          and len(drafts) == 1 and d.get("status") == "draft" and d.get("refs") == [sid] and task_line and d["meta"]["from_line"] == task_line["_id"]
          and d["meta"]["kind"] == "task" and d["title"] == "Task: add a count badge to Ask"
          and grants == [{"login": "watcher1", "items": [sid]}]
          and len(rows) == 5 and "Excel" in rows[3] and "EXCEL.EXE" in rows[3] and "On it" in rows[4] and "→ TK-" in rows[2]
          and w_lines == 4 and w_reply == 1 and w_live and status == ["open"] and ended and not p.errors and not w.errors)
    return ok, (f"lines={len(lines)}, pointed={len(pointed)}, view after pick={view_after_pick}, drafts={[x['body'].get('status') for x in drafts]}, "
                f"grants={grants}, stream rows={len(rows)} last={rows[-1][:40] if rows else ''!r}, watcher lines={w_lines} replies={w_reply} live={w_live}, "
                f"status={status}, ended={ended}, errors={(p.errors + w.errors)[:1]}")


async def s47_live_browser_speech_opt_in(b):
    """Browser speech is off by default: opening Live never starts recognition and the mic stays disabled. Only after
    ticking "Browser speech" does Listen start it; a finished phrase becomes a line marked via browser-speech."""
    st = Store([]); p = await open_page(b, st, {"fakeSpeech": True})
    await p.click("#liveBtn"); await p.wait_for_timeout(150)
    await p.click("#liveStart")
    await until(lambda: any(e["kind"] == "item.create" for e in st.events))
    sid = next(e["body"]["id"] for e in st.events if e["kind"] == "item.create")
    # The store sees the event before the page's write() resolves and before its snapshot folds it in; on a slow CI
    # runner a line spoken in that gap was refused as "Start a session first" (run 44745314132). Wait for the page.
    await p.wait_for_function("id => NodachLive.session() === id && F.items.get(id)?.status === 'live'", arg=sid, timeout=15000)
    unticked = not await p.is_checked("#liveSpeechOk"); mic_off = await p.locator("#liveMic").is_disabled()
    starts0 = await p.evaluate("window.__speech.starts")
    note = await p.inner_text("#liveSpeechNote")
    await p.check("#liveSpeechOk"); await p.click("#liveMic"); await p.wait_for_timeout(100)
    starts1 = await p.evaluate("window.__speech.starts")
    await p.evaluate("window.__speech.last.say('build: a voice line')")
    await until(lambda: len(lines_of(st, sid)) == 1)
    await p.uncheck("#liveSpeechOk"); await p.wait_for_timeout(100)
    listening = await p.evaluate("NodachLive.listening()")
    ln = lines_of(st, sid)
    ok = (unticked and mic_off and starts0 == 0 and starts1 == 1 and "Google" in note and "stays on your PC" in note
          and len(ln) == 1 and ln[0]["body"]["via"] == "browser-speech" and not listening and not p.errors)
    return ok, f"off by default={unticked}, mic disabled={mic_off}, starts {starts0}->{starts1}, lines={[x['body'] for x in ln]}, listening after untick={listening}, errors={p.errors[:1]}"


async def s48_live_member_lines(b):
    """A stakeholder given one session adds a "build:" line: it's kept as their line but they can't create items, so it
    shows "build?" and no draft is written for them. The owner sees a Draft button; pressing it twice makes one draft.
    A member gets no Start button."""
    sid = "LV-261119-120000-test"
    st = Store([ev("item.create", None, {"id": sid, "type": "idea", "title": "Live session", "status": "live", "source": "live",
                                         "live": {"schema": "live.v1", "started": "2026-11-19T12:00:00.000Z"}}, ts="2026-11-19T12:00:00.000Z")])
    m = await open_page(b, st, {"me": "github:stake1", "owner": False})
    await m.click("#liveBtn"); await m.wait_for_timeout(200)
    no_start = not await exists(m, "#liveStart")
    followed = await m.evaluate("NodachLive.session()")
    await m.fill("#liveText", "Build: a supplier page"); await m.press("#liveText", "Enter")
    await until(lambda: len(lines_of(st, sid)) == 1)
    member_creates = [e for e in st.events if e["kind"] == "item.create" and e["author"]["id"] == "github:stake1"]
    await m.wait_for_timeout(200)
    tag = await m.locator("#liveStream .chip.task").all_inner_texts()
    o = await open_page(b, st, {})
    await o.evaluate(f"select('{sid}')"); await o.wait_for_timeout(200)
    has_btn = await exists(o, "#inspLive [data-live-draft]")
    await o.click("#inspLive [data-live-draft]")
    await until(lambda: any(e["kind"] == "item.create" and e["body"].get("type") == "change" for e in st.events))
    await o.evaluate(f"NodachLive.draft('{sid}', '{lines_of(st, sid)[0]['_id']}')"); await o.wait_for_timeout(400)
    drafts = [e["body"] for e in st.events if e["kind"] == "item.create" and e["body"].get("type") == "change"]
    speaker = lines_of(st, sid)[0]["body"]["speaker"]
    ok = (no_start and followed == sid and not member_creates and tag == ["build?"] and has_btn and len(drafts) == 1
          and drafts[0]["status"] == "draft" and drafts[0]["meta"]["kind"] == "build" and speaker == "Member" and not m.errors and not o.errors)
    return ok, f"no start={no_start}, followed={followed}, member creates={len(member_creates)}, tag={tag}, owner button={has_btn}, drafts={len(drafts)}, speaker={speaker}, errors={(m.errors + o.errors)[:1]}"



SHIM = HERE.parent / "standalone.js"


async def open_hub_page(browser, docs, poll_ms=60000, fast_ms=600, me=None, width=1440, height=900, vendor=False, live_ms=0, cache=False):
    # BQ-load-comb: live pacing and the browser copy are off unless a scenario asks (live_ms, cache), so older scenarios
    # see the same requests as before
    extra_js = f"window.__nodachLiveMs={live_ms};" + ("" if cache else "window.__nodachNoCache=1;")
    """Studio as the hub serves it (D-171): the real host shim (standalone.js) over a stand-in hub API, so polling,
    sign-in and sign-out are the real code paths. docs: [{doc_id, event}]; append to H["docs"] to "write on the hub"."""
    import urllib.parse
    me = me or {"login": "Morami49", "id": "github:Morami49", "owner": True}
    H = {"docs": list(docs), "posts": [], "gets": 0, "visits": []}
    html = ('<!doctype html><html lang=en><head><meta charset=utf-8><meta name=viewport content="width=device-width,initial-scale=1">'
            '<style>:root{color-scheme:light}body{margin:0;font:14px system-ui}img{max-width:100%}[hidden]{display:none!important}</style>'
            f'<script>window.__nodachBuild="test";window.__nodachEnv="production";window.__nodachPollMs={poll_ms};window.__nodachFastPollMs={fast_ms};{extra_js}</script>'
            f'<script>{SHIM.read_text()}</script></head><body>{PAGE.read_text()}</body></html>')

    async def serve(route):
        req = route.request; u = urllib.parse.urlparse(req.url); path = u.path; q = urllib.parse.parse_qs(u.query)
        H["visits"].append(path)
        js = lambda v, status=200: route.fulfill(status=status, body=json.dumps(v), content_type="application/json")
        if path in ("/studio", "/studio/"):
            return await route.fulfill(body=html, content_type="text/html")
        if path in ("/studio/login", "/studio/logout"):
            return await route.fulfill(body=f"<!doctype html><title>{path}</title><p id=where>{path}</p>", content_type="text/html")
        if path == "/health":
            return await route.fulfill(body="ok test", content_type="text/plain")
        if vendor and path.startswith("/studio/vendor/"):   # BQ-load-comb: the canvas library, as the hub serves it
            f = PAGE.parent / "vendor" / path.rsplit("/", 1)[1]
            if f.exists(): return await route.fulfill(body=f.read_bytes(), content_type="text/javascript" if f.suffix == ".js" else "text/css")
        if path == "/studio/api/me":
            return await js(me)
        if path == "/studio/api/genesis":
            return await js(GENESIS)
        if path == "/studio/api/events" and req.method == "GET":
            H["gets"] += 1
            after, lim = int(q.get("after", ["0"])[0]), int(q.get("limit", ["500"])[0])
            H.setdefault("afters", []).append(after)
            page = H["docs"][after:after + lim]
            # like the real hub: what this person may no longer read is left out, the positions stay
            shown = [d for d in page if d["doc_id"] not in H.get("hidden", ())]
            return await js({"events": shown, "next": after + len(page), "total": len(H["docs"])})
        if path == "/studio/api/events" and req.method == "POST":
            b = json.loads(req.post_data or "{}"); H["posts"].append(b)
            if not any(d["doc_id"] == b["doc_id"] for d in H["docs"]):
                H["docs"].append({"doc_id": b["doc_id"], "event": b["event"]})
            return await js({"id": b["doc_id"], "imported": 1})
        if path == "/studio/api/private":
            return await js({"error": "no private store"}, 503)
        return await route.fulfill(status=404, body="")
    ctx = await browser.new_context(viewport={"width": width, "height": height})
    await ctx.add_init_script(nav_init(True))   # NAV-2: drives Studio through Classic tabs
    await ctx.route("http://hub.test/**", serve)
    page = await ctx.new_page()
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    await page.goto("http://hub.test/studio")
    await page.wait_for_timeout(1200)
    page.errors = errors; page.hub = H
    return page


def hub_doc(doc_id, kind, item, body, who="github:Morami49", label="Morami49", ts=None, via=None):
    e = {"ts": ts or now_ts(), "kind": kind, "item": item, "branch": "main", "body": body,
         "author": {"id": who, "label": label, "role": "owner"}}
    if via:
        e["via"] = via
    return {"doc_id": doc_id, "event": e}


async def s52_live_connector_reply_in_seconds(b):
    """F-live-replies-late (20 Nov, staging): Studio served by the hub, a live session open in the Live panel. A reply
    Claude writes through the connector (via claude-connector) shows in the stream within a few seconds, with no
    reload, although the normal poll is a minute here; closing the panel drops back to the normal poll."""
    sid = "LV-261120-190000-abcd"
    p = await open_hub_page(b, [hub_doc("d1", "item.create", None, {"id": sid, "type": "idea", "title": "Live session", "body": "x", "refs": [],
                                                                    "status": "live", "source": "live", "live": {"schema": "live.v1", "started": now_ts(), "audience": []}})])
    await p.evaluate(f"NodachLive.open('{sid}')"); await p.wait_for_timeout(300)
    fast = (await p.evaluate("NodachLive.state()"))["fast_poll_ms"]
    await p.fill("#liveText", "can you see this"); await p.press("#liveText", "Enter"); await p.wait_for_timeout(300)
    p.hub["docs"].append(hub_doc("hubreply1", "comment", sid, {"text": "Yes, I see your line"}, via="claude-connector"))
    import time
    t0 = time.monotonic(); seen = False
    while time.monotonic() - t0 < 5:
        txt = await p.evaluate("document.getElementById('liveStream')?.innerText || ''")
        if "Yes, I see your line" in txt:
            seen = True; break
        await p.wait_for_timeout(100)
    took = round(time.monotonic() - t0, 1)
    reply_row = await p.locator("#liveStream li.reply").count()
    await p.click("#liveClose"); await p.wait_for_timeout(200)
    after = (await p.evaluate("NodachLive.state()"))["fast_poll_ms"]
    lines = [x for x in p.hub["posts"] if x["event"]["kind"] == "live.line"]
    ok = seen and took < 4 and reply_row >= 1 and fast > 0 and after == 0 and len(lines) == 1 and not p.errors
    return ok, f"reply shown={seen} after {took}s, reply rows={reply_row}, fast poll={fast} ms then {after}, lines posted={len(lines)}, errors={p.errors[:1]}"


async def s53_live_states(b):
    """Live is an explicit state machine too: open (idle), start (live), the session is ended in another place (lost),
    pick another live session (select), End here (end), close. NodachLive.state() gives the state and the trace."""
    old = "LV-261120-170000-aaaa"
    st = Store([ev("item.create", None, {"id": old, "type": "idea", "title": "Live session", "body": "x", "refs": [], "status": "live", "source": "live",
                                         "live": {"schema": "live.v1", "started": "2026-11-20T17:00:00.000Z", "audience": []}}, ts="2026-11-20T17:00:00.000Z")])
    p = await open_page(b, st, {})
    seq = []
    async def s(): seq.append(await p.evaluate("NodachLive.state().state"))
    await s()
    await p.evaluate("NodachLive.open()"); await p.wait_for_timeout(200); await s()      # the old one is live: follows it
    await st.add("events", ev("status", old, {"status": "open"}, ts=now_ts())); await p.wait_for_timeout(300); await s()   # ended elsewhere
    await p.click("#liveStart")
    await until(lambda: sum(e["kind"] == "item.create" and e["body"].get("source") == "live" for e in st.events) == 2)
    await p.wait_for_timeout(200); await s()
    await p.click("#liveEnd")
    await until(lambda: sum(e["kind"] == "status" for e in st.events) == 2)
    await p.wait_for_timeout(200); await s()
    await p.click("#liveClose"); await p.wait_for_timeout(100); await s()
    tr = [(t["event"], t["to"]) for t in await p.evaluate("NodachLive.state().trace") if t["ok"]]
    want = [("open", "idle"), ("select", "live"), ("lost", "idle"), ("start", "live"), ("end", "idle"), ("close", "closed")]
    ok = seq == ["closed", "live", "idle", "live", "idle", "closed"] and tr == want and not p.errors
    return ok, f"states={seq}, trace={tr}, errors={p.errors[:1]}"


async def open_served_studio(browser, me, classic=True):
    """Studio as the hub serves it: the real host shim (standalone.js) over a stand-in hub with sign-in and sign-out.
    The stand-in keeps a session cookie; /studio/logout clears it, and /studio/api/* then answers 401."""
    import urllib.parse
    shim = (HERE.parent / "standalone.js").read_text()
    H = {"signed_in": True, "visits": []}
    html = ('<!doctype html><html lang=en><head><meta charset=utf-8><style>body{margin:0;font:14px system-ui}[hidden]{display:none!important}</style>'
            '<script>window.__nodachBuild="test";window.__nodachEnv="production";window.__nodachPollMs=60000;window.__nodachLiveMs=0;window.__nodachNoCache=1;</script>'
            f'<script>{shim}</script></head><body>{PAGE.read_text()}</body></html>')

    async def serve(route):
        req = route.request; path = urllib.parse.urlparse(req.url).path
        H["visits"].append(path)
        js = lambda v, status=200: route.fulfill(status=status, body=json.dumps(v), content_type="application/json")
        if path == "/studio/logout":
            H["signed_in"] = False
            return await route.fulfill(body="<!doctype html><p>Signed out</p>", content_type="text/html",
                                       headers={"set-cookie": "nodach_session=; Path=/; Max-Age=0"})
        if path == "/studio/login":
            return await route.fulfill(body="<!doctype html><title>Sign in</title><p id=login>Sign in</p>", content_type="text/html")
        if path == "/health":
            return await route.fulfill(body="ok test", content_type="text/plain")
        if path in ("/studio", "/studio/"):
            return await route.fulfill(body=html, content_type="text/html") if H["signed_in"] else await route.fulfill(status=302, headers={"location": "/studio/login"})
        if path.startswith("/studio/api/") and not H["signed_in"]:
            return await js({"error": "sign in"}, 401)
        if path == "/studio/api/me":
            return await js(me)
        if path == "/studio/api/genesis":
            return await js(GENESIS)
        if path == "/studio/api/events":
            return await js({"events": [], "next": 0, "total": 0}) if req.method == "GET" else await js({"imported": 1})
        if path == "/studio/api/private":
            return await js({"error": "no private store"}, 503)
        return await route.fulfill(status=404, body="")
    ctx = await browser.new_context(viewport={"width": 1440, "height": 900})
    await ctx.add_init_script(nav_init(classic))
    await ctx.route("http://hub.test/**", serve)
    page = await ctx.new_page()
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    await page.goto("http://hub.test/studio")
    await page.wait_for_timeout(1200)
    page.errors = errors; page.hub = H
    return page


async def s54_sign_out_switch_account(b):
    """Signed in through a linked email, wants to switch to another account: the header shows who is signed in (login
    and role, never an address) next to a Sign out / switch account link, which clears the session at /studio/logout
    and lands on the sign-in page. Inside claude.ai (no hub) the link isn't shown."""
    p = await open_served_studio(b, {"login": "Morami49", "id": "github:Morami49", "owner": True})
    acct = await p.inner_text("#acct") if await p.locator("#acct:visible").count() else ""
    shown = await p.locator("#signOut:visible").count() == 1
    await p.click("#signOut"); await p.wait_for_url("**/studio/login", timeout=5000)
    landed = p.url.endswith("/studio/login"); out = not p.hub["signed_in"]
    order = [v for v in p.hub["visits"] if v in ("/studio/logout", "/studio/login")]
    m = await open_served_studio(b, {"login": "email:0123456789abcdef", "id": "email:0123456789abcdef", "owner": False})
    macct = await m.inner_text("#acct")
    st = Store(); c = await open_page(b, st, {})
    hidden_in_claude = await c.locator("#signOut:visible").count() == 0
    ok = (acct == "Morami49 · owner" and shown and landed and out and order[:2] == ["/studio/logout", "/studio/login"]
          and macct == "email account · member" and hidden_in_claude and not p.errors and not m.errors)
    return ok, f"account={acct!r}, link shown={shown}, signed out={out}, went {order[:2]}, member shows {macct!r}, hidden in claude.ai={hidden_in_claude}, errors={(p.errors + m.errors)[:1]}"


# ---------------------------------------------------------------- NAV-2 (D-nav-hover, 101c a): the hover-reveal bar
NAV_STATE = """() => { const h = document.querySelector('#hdr'), r = el => el && el.getBoundingClientRect(), op = sel => +getComputedStyle(document.querySelector(sel)).opacity;
  return {open: h.dataset.open, sections: op('#sections'), word: op('.nb-word'), hint: op('.nb-hint'), bg: getComputedStyle(h).backgroundColor,
    border: getComputedStyle(h).borderBottomWidth, tabs: !!document.querySelector('#tabs').offsetParent,
    mark: r(document.querySelector('.nb-mark')).width > 20, avatar: r(document.querySelector('#avatarBtn')).width > 20,
    markColor: getComputedStyle(document.querySelector('.nb-lockup')).color, wordColor: getComputedStyle(document.querySelector('.nb-word')).color,
    order: ['.nb-mark', '.nb-word', '[data-s=explore]', '[data-s=private]', '[data-s=teams]', '[data-s=settings]', '#goAddr', '#avatarBtn'].map(s => Math.round(r(document.querySelector(s)).left)),
    menu: !document.querySelector('#avatarMenu').hidden}; }"""


TIMER_JS = """() => { const T = window.__navT = {}, h = document.querySelector('#hdr'), bar = document.querySelector('#navBar');
  bar.addEventListener('pointerenter', () => { T.enter ??= performance.now(); }); bar.addEventListener('pointerleave', () => { T.leave ??= performance.now(); });
  new MutationObserver(() => { T[h.dataset.open === 'true' ? 'open' : 'close'] ??= performance.now(); }).observe(h, {attributes: true, attributeFilter: ['data-open']}); }"""


async def nav_open(p):
    box = await p.locator(".nb-mark").bounding_box()
    await p.mouse.move(box["x"] + 5, box["y"] + 5); await p.wait_for_timeout(500)


async def s55_nav_collapsed_expanded(b):
    """NAV-2: Studio opens with a quiet bar (the N mark, three node dots, the avatar; no background or divider). Resting
    the pointer on it opens the full bar after 150 ms (lockup, Explore, Private, Teamspaces, Settings, Search, avatar, in
    that order, the lockup all green, cream in the dark theme); leaving it closes it 400 ms later."""
    st = Store(); p = await open_page(b, st, {"classic": False})
    c = await p.evaluate(NAV_STATE)
    collapsed = (c["open"] == "false" and c["sections"] == 0 and c["word"] == 0 and c["hint"] == 1 and c["mark"] and c["avatar"]
                 and not c["tabs"] and c["bg"] == "rgba(0, 0, 0, 0)" and c["border"] == "0px")
    # timings measured inside the page, so a slow runner can't make them flaky
    await p.evaluate(TIMER_JS)
    box = await p.locator(".nb-mark").bounding_box()
    await p.mouse.move(box["x"] + 5, box["y"] + 5); await p.wait_for_timeout(600)
    o = await p.evaluate(NAV_STATE)
    T = await p.evaluate("window.__navT")
    early = "false" if T.get("open") and T["open"] - T["enter"] >= 140 else "true"
    green = "rgb(14, 74, 61)"
    opened = (early == "false" and o["open"] == "true" and o["sections"] == 1 and o["word"] == 1 and o["hint"] == 0
              and o["order"] == sorted(o["order"]) and o["markColor"] == green and o["wordColor"] == green)
    await p.evaluate("window.scrollTo(0, 500); document.querySelector('#v-map').scrollTop = 400")
    still_clear = (await p.evaluate(NAV_STATE))["bg"] == "rgba(0, 0, 0, 0)"
    await p.mouse.move(700, 700); await p.wait_for_timeout(900)
    T = await p.evaluate("window.__navT")
    lingers = "true" if T.get("close") and T["close"] - T["leave"] >= 390 else "false"
    closed = (await p.evaluate(NAV_STATE))["open"]
    await p.evaluate("document.documentElement.dataset.theme = 'dark'")
    d = await p.evaluate(NAV_STATE); cream = "rgb(243, 227, 204)"
    await p.screenshot(path=str(OUT / "nav2-collapsed.png"))
    ok = collapsed and opened and still_clear and lingers == "true" and closed == "false" and d["markColor"] == cream and d["wordColor"] == cream and not p.errors
    return ok, (f"collapsed={collapsed}, opened early={early}, opened={opened} order={o['order']}, lockup {o['markColor']}/{o['wordColor']}, "
                f"clear on scroll={still_clear}, waited 400 ms to close={lingers}, closed later={closed == 'false'}, dark lockup={d['markColor']}, errors={p.errors[:1]}")


async def s56_sections_reach_views(b):
    """NAV-2: every one of the 15 views is reachable from the new bar. Private holds ActionMap, List, Version tree, My
    queue, Ask, Capture and Pack; Teamspaces holds Teamspaces (BQ-1 step 2), Builders, Money, Hub and Show; Settings holds Runs, Usage (BQ-1 step 3), Developer mode,
    theme, Point, branch and Classic tabs; Search goes to an address or adds a command (Command map); Explore is a
    placeholder; the avatar menu has the account and profiles (inside claude.ai there is no profile list, so the new-window
    entry is disabled there; s60 covers it served by the hub); as-of sits on the canvas."""
    st = Store(); p = await open_page(b, st, {"classic": False})
    want = {"private": ["map", "list", "tree", "queue", "ask", "capture", "pack"], "teams": ["spaces", "builders", "money", "hub"], "settings": ["runs", "usage", "self"]}
    reached, missing = [], []
    for sec, views in want.items():
        await nav_open(p); await p.click(f"#sections [data-s={sec}]"); await p.wait_for_timeout(150)
        for v in views:
            await p.click(f"#subnav [data-sv={v}]"); await p.wait_for_timeout(120)
            ok_v = await p.evaluate(f"S.view === '{v}' && !document.querySelector('#v-{v}').hidden && S.section === '{sec}'")
            (reached if ok_v else missing).append(v)
    show_in_teams = await p.evaluate("['#showBtn', '#liveBtn'].every(s => document.querySelector('#subnav [data-sub=teams] ' + s))")
    settings_ctl = await p.evaluate("['#theme','#pointBtn','#branch','#classicTabs','#conn'].every(s => document.querySelector('#subnav [data-sub=settings] ' + s))")
    dev_named = "Developer mode" in await p.inner_text("#v-self h2")
    await nav_open(p); await p.click("#sections [data-s=explore]"); await p.wait_for_timeout(150)
    explore = "Explore is being designed" in await p.inner_text("#v-explore")
    await nav_open(p); await p.fill("#goAddr", "D-001"); await p.press("#goAddr", "Enter"); await p.wait_for_timeout(300)
    went = await p.evaluate("S.sel") == "D-001"
    await p.fill("#goAddr", "capture idea venue list"); await p.press("#goAddr", "Enter"); await p.wait_for_timeout(500)
    cmd = await p.evaluate("S.view === 'command' && commands().length === 1 && commands()[0].raw === 'capture idea venue list'")
    reached += ["command"] if cmd else []
    await nav_open(p); await p.click("#sections [data-s=private]"); await p.click("#subnav [data-sv=map]"); await p.wait_for_timeout(100)
    asof_on_canvas = await p.evaluate("!!document.querySelector('#v-map #asof') && !!document.querySelector('#asof').offsetParent")
    await p.click("#avatarBtn"); await p.wait_for_timeout(150)
    menu = await p.evaluate("""() => { const m = document.querySelector('#avatarMenu'), w = document.querySelector('#profWindow');
      return !m.hidden && w.disabled && w.title === 'No profile to open' && m.querySelectorAll('#profList li').length >= 1 && !!m.querySelector('#signOut') && m.textContent.includes('Signed in'); }""")
    await p.keyboard.press("Escape"); await p.wait_for_timeout(100)
    ok = (not missing and len(reached) == 15 and show_in_teams and settings_ctl and dev_named and explore and went and cmd and asof_on_canvas and menu and not p.errors)
    return ok, (f"views reached={len(reached)}/15 missing={missing}, Live and Show in Teamspaces={show_in_teams}, Settings controls={settings_ctl}, Developer mode={dev_named}, "
                f"Explore placeholder={explore}, search address={went}, search command={cmd}, as-of on canvas={asof_on_canvas}, avatar menu={menu}, errors={p.errors[:1]}")


async def s57_esc_touch_keyboard(b):
    """NAV-2: keyboard focus opens the bar and Esc closes it (and the avatar menu); on a phone a tap on the bar opens
    and closes it; with reduced motion there is no fade."""
    st = Store(); p = await open_page(b, st, {"classic": False})
    await p.evaluate("document.activeElement?.blur(); document.body.focus()")
    for _ in range(4):
        await p.keyboard.press("Tab"); await p.wait_for_timeout(30)
        if await p.evaluate("document.querySelector('#navBar').contains(document.activeElement)"): break
    focus_opens = await p.evaluate("document.querySelector('#hdr').dataset.open") == "true"
    await p.keyboard.press("Escape"); await p.wait_for_timeout(100)
    esc_closes = await p.evaluate("document.querySelector('#hdr').dataset.open") == "false"
    await nav_open(p); await p.click("#avatarBtn"); await p.wait_for_timeout(100)
    menu_open = await p.evaluate("!document.querySelector('#avatarMenu').hidden")
    await p.keyboard.press("Escape"); await p.wait_for_timeout(100)
    menu_esc = await p.evaluate("document.querySelector('#avatarMenu').hidden && document.querySelector('#hdr').dataset.open === 'false'")
    t = await open_page(b, st, {"classic": False}, width=390, height=800, touch=True)
    await t.tap(".nb-hint", position={"x": 2, "y": 2}, force=True); await t.wait_for_timeout(100)
    tap_opens = await t.evaluate("document.querySelector('#hdr').dataset.open") == "true"
    await t.tap(".nb-lockup"); await t.wait_for_timeout(100)
    tap_closes = await t.evaluate("document.querySelector('#hdr').dataset.open") == "false"
    overflow = await t.evaluate("document.documentElement.scrollWidth > innerWidth")
    await t.screenshot(path=str(OUT / "nav2-phone.png"))
    r = await open_page(b, st, {"classic": False}, reduced=True)
    no_fade = await r.evaluate("getComputedStyle(document.querySelector('#sections')).transitionDuration") in ("0s", "0s, 0s")
    ok = focus_opens and esc_closes and menu_open and menu_esc and tap_opens and tap_closes and not overflow and no_fade and not (p.errors + t.errors + r.errors)
    return ok, (f"focus opens={focus_opens}, Esc closes={esc_closes}, avatar menu Esc={menu_open and menu_esc}, tap opens={tap_opens}, tap closes={tap_closes}, "
                f"phone overflow={overflow}, reduced motion no fade={no_fade}, errors={(p.errors + t.errors + r.errors)[:1]}")


async def s58_classic_tabs(b):
    """NAV-2: the old tab row stays reachable under Settings → Classic tabs until each move is verified: turning it on
    shows all 15 tabs (In flight joined, BQ-in-flight-briefs; Approvals, BQ-two-device-confirm) and the old rail (each works), the choice survives a reload, and turning it off brings the bar back."""
    st = Store(); p = await open_page(b, st, {"classic": False})
    await nav_open(p); await p.click("#sections [data-s=settings]"); await p.wait_for_timeout(100)
    await p.check("#classicTabs"); await p.wait_for_timeout(150)
    tabs = await p.evaluate("[...document.querySelectorAll('#tabs button')].map(x => x.dataset.v)")
    works = []
    for v in tabs:
        await p.click(f"#tabs button[data-v={v}]"); await p.wait_for_timeout(80)
        if await p.evaluate(f"S.view === '{v}' && !document.querySelector('#v-{v}').hidden"): works.append(v)
    in_rail = await p.evaluate("['#pointBtn','#showBtn','#liveBtn','#theme','#branch','#asof','#classicTabs'].every(s => document.querySelector('#rail ' + s))")
    await p.reload()
    # wait for the page to restore the choice instead of a fixed 900 ms (failed now and then in CI, 29 Nov)
    try: await p.wait_for_function("document.querySelector('#hdr') && document.querySelector('#hdr').classList.contains('classic') && !!document.querySelector('#tabs').offsetParent", timeout=6000)
    except Exception: pass
    kept = await p.evaluate("document.querySelector('#hdr').classList.contains('classic') && !!document.querySelector('#tabs').offsetParent")
    await p.uncheck("#classicTabs"); await p.wait_for_timeout(150)
    back = await p.evaluate("!document.querySelector('#tabs').offsetParent && !!document.querySelector('#subnav [data-sub=settings] #pointBtn') && !!document.querySelector('#v-map #asof')")
    ok = len(tabs) == 15 and works == tabs and in_rail and kept and back and not p.errors
    return ok, f"tabs={len(tabs)}, working={len(works)}, old rail={in_rail}, kept after reload={kept}, off restores bar={back}, errors={p.errors[:1]}"


async def s59_dev_mode_proposes(b):
    """NVS-4: in production a look or schema save from Developer mode no longer applies for everyone: it writes a
    proposal (a change item, status proposed, naming the setting and value) and nothing changes. On staging the
    proposal can be applied, which writes the setting version and marks the proposal shipped."""
    st = Store([]); p = await open_page(b, st, {"classic": False})
    await p.evaluate("show('self')"); await p.wait_for_timeout(150)
    await p.fill("#tyKey", "venue"); await p.fill("#tyLabel", "Venue"); await p.click("#tyAdd"); await p.wait_for_timeout(400)
    await p.evaluate("""() => { const i = document.querySelector('[data-tok="--accent"]'); i.value = '#aa0000'; i.dispatchEvent(new Event('input')); }""")
    await p.click("#lkSave"); await p.wait_for_timeout(400)
    props = await p.evaluate("[...F.items.values()].filter(i => i.type === 'change' && i.status === 'proposed' && i.meta?.target).map(i => i.meta.target).sort()")
    untouched = await p.evaluate("!F.items.has('SCHEMA-types') && !F.items.has('SET-ui-theme') && !('venue' in TYPES) && getComputedStyle(document.documentElement).getPropertyValue('--accent').trim() !== '#aa0000'")
    no_apply_here = await p.locator("[data-crapply]").count() == 0
    s = await open_page(b, st, {"classic": False, "env": "staging"})
    await s.evaluate("show('self')"); await s.wait_for_timeout(200)
    n_apply = await s.locator("[data-crapply]").count()
    cid = await s.evaluate("[...F.items.values()].find(i => i.type === 'change' && i.meta?.target === 'SCHEMA-types').id")
    await s.click(f'[data-crapply="{cid}"]'); await s.wait_for_timeout(400)
    applied = await s.evaluate(f"F.items.has('SCHEMA-types') && TYPES.venue === 'Venue' && F.items.get('{cid}').status === 'shipped'")
    ok = props == ["SCHEMA-types", "SET-ui-theme"] and untouched and no_apply_here and n_apply == 2 and applied and not (p.errors + s.errors)
    return ok, f"proposals={props}, nothing applied in production={untouched}, no apply button there={no_apply_here}, apply buttons on staging={n_apply}, applied on staging={applied}, errors={(p.errors + s.errors)[:1]}"

# ---------------------------------------------------------------- B-profile-windows (98b b): one profile per window
PROFILES = [{"id": "P-morami49", "kind": "personal", "label": "Personal", "implicit": True, "revoked": None},
            {"id": "P-work", "kind": "work", "label": "Lift work", "implicit": False, "revoked": None},
            {"id": "P-old", "kind": "venture", "label": "Old venture", "implicit": False, "revoked": "2026-11-20T10:00:00.000Z"}]


async def open_profile_hub(browser, query="", refuse=(), profiles=None, ctx=None):
    """Studio served by a stand-in hub that knows the signed-in person's profiles (/studio/api/profiles) and, like the
    real hub, refuses a write whose x-nodach-profile is in `refuse` with 403 {profile_mismatch} and the hub's words.
    Every window opened from the page shares the stand-in (same context), so new windows are real windows here."""
    import urllib.parse
    H = {"docs": [], "posts": [], "headers": [], "refused": [], "profiles": profiles or PROFILES, "refuse": set(refuse)}
    html = ('<!doctype html><html lang=en><head><meta charset=utf-8><style>:root{color-scheme:light}body{margin:0;font:14px system-ui}[hidden]{display:none!important}</style>'
            '<script>window.__nodachBuild="test";window.__nodachEnv="production";window.__nodachPollMs=60000;window.__nodachLiveMs=0;window.__nodachNoCache=1;</script>'
            f'<script>{SHIM.read_text()}</script></head><body>{PAGE.read_text()}</body></html>')

    async def serve(route):
        req = route.request; u = urllib.parse.urlparse(req.url); path = u.path; q = urllib.parse.parse_qs(u.query)
        js = lambda v, status=200: route.fulfill(status=status, body=json.dumps(v), content_type="application/json")
        if path in ("/studio", "/studio/"):
            return await route.fulfill(body=html, content_type="text/html")
        if path == "/health":
            return await route.fulfill(body="ok test", content_type="text/plain")
        if path == "/studio/api/me":
            return await js({"login": "Morami49", "id": "github:Morami49", "owner": True})
        if path == "/studio/api/profiles":
            return await js({"account": {"id": "acct:github:morami49"}, "profiles": H["profiles"], "connections": []})
        if path == "/studio/api/genesis":
            return await js(GENESIS)
        if path == "/studio/api/events" and req.method == "GET":
            after, lim = int(q.get("after", ["0"])[0]), int(q.get("limit", ["500"])[0])
            page = H["docs"][after:after + lim]
            return await js({"events": page, "next": after + len(page), "total": len(H["docs"])})
        if path.startswith("/studio/api/") and req.method == "POST":
            prof = req.headers.get("x-nodach-profile")
            b = json.loads(req.post_data or "{}")
            H["headers"].append(prof)
            if prof in H["refuse"]:
                H["refused"].append(prof)
                return await js({"error": f"profile {prof} isn't one of yours (signed in as Morami49); this window can only write as your own profiles. Nothing was saved.",
                                 "refused": True, "profile_mismatch": True}, 403)
            if path == "/studio/api/events":
                H["posts"].append(b)
                if not any(d["doc_id"] == b["doc_id"] for d in H["docs"]):
                    H["docs"].append({"doc_id": b["doc_id"], "event": b["event"]})
                return await js({"id": b["doc_id"], "imported": 1})
        if path == "/studio/api/private":
            return await js({"error": "no private store"}, 503)
        return await route.fulfill(status=404, body="")
    if ctx is None:
        ctx = await browser.new_context(viewport={"width": 1440, "height": 900})
        await ctx.add_init_script(nav_init(False))
        await ctx.route("http://hub.test/**", serve)
    page = await ctx.new_page()
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    await page.goto("http://hub.test/studio" + query)
    await page.wait_for_timeout(1200)
    page.errors = errors; page.hub = H; page.ctx = ctx
    return page


STRIP = """() => { const el = document.querySelector('#profStrip'); const c = el.hidden ? null : NodachProfile.colours(el.dataset.profile);
  return {shown: !el.hidden && el.getBoundingClientRect().height > 8, text: el.innerText, id: el.dataset.profile || null, bg: getComputedStyle(el).backgroundColor,
    fg: getComputedStyle(el).color, ratio: c && c.ratio, dark: c && c.dark, below: el.getBoundingClientRect().top >= document.querySelector('#navBar').getBoundingClientRect().bottom - 1,
    session: (() => { try { return sessionStorage.getItem('nodach.profile'); } catch (e) { return 'x'; } })(), url: location.search}; }"""


async def s60_profile_new_window(b):
    """B-profile-windows: like Chrome profiles, each profile opens in its own window. The avatar menu lists the person's
    own profiles (revoked ones left out), and "New window" opens Studio at ?profile=<id> in a new window that works as
    that profile, while the first window keeps its own. "Use here" switches the profile of this window only."""
    p = await open_profile_hub(b)
    await nav_open(p); await p.click("#avatarBtn"); await p.wait_for_timeout(150)
    listed = await p.evaluate("[...document.querySelectorAll('#profList [data-prof]')].map(x => x.dataset.prof)")
    first = (await p.evaluate(STRIP))["id"]
    btn_on = await p.evaluate("!document.querySelector('#profWindow').disabled")
    async with p.ctx.expect_page() as info:
        await p.click('[data-profwin="P-work"]')
    w = await info.value
    w.errors = []; w.on("pageerror", lambda e: w.errors.append(str(e)))
    await w.wait_for_load_state(); await w.wait_for_timeout(1300)
    ws = await w.evaluate(STRIP); ps = await p.evaluate(STRIP)
    # switching within the same window
    await nav_open(p); await p.click("#avatarBtn") if await p.evaluate("document.querySelector('#avatarMenu').hidden") else None
    await p.wait_for_timeout(100)
    await p.click('[data-profuse="P-work"]'); await p.wait_for_timeout(200)
    here = await p.evaluate(STRIP)
    await p.reload(); await p.wait_for_timeout(1300)
    kept = (await p.evaluate(STRIP))["id"]
    ok = (listed == ["P-morami49", "P-work"] and first == "P-morami49" and btn_on and "profile=P-work" in w.url and ws["id"] == "P-work"
          and ws["session"] == "P-work" and ps["id"] == "P-morami49" and here["id"] == "P-work" and here["url"] == "?profile=P-work" and kept == "P-work"
          and not (p.errors + w.errors))
    return ok, (f"listed={listed}, default={first}, button on={btn_on}, new window url={w.url[-20:]} works as {ws['id']} (tab keeps {ws['session']}), "
                f"first window still {ps['id']}, use here -> {here['id']} {here['url']}, after reload {kept}, errors={(p.errors + w.errors)[:1]}")


async def s61_profile_strip_shown(b):
    """B-profile-windows: a thin strip under the bar names the window's profile. Its colour is a stable hash of the
    profile id (the same id gets the same colour in every window, two profiles differ), the text is the --ink token
    at 4.5:1 or better, and it follows the dark theme. A profile in the URL that isn't the person's falls back to their
    first profile, with a note."""
    p = await open_profile_hub(b, "?profile=P-work")
    a = await p.evaluate(STRIP)
    q = await open_profile_hub(b, "?profile=P-work", ctx=p.ctx)
    same = (await q.evaluate(STRIP))["bg"] == a["bg"]
    r = await open_profile_hub(b, "?profile=P-morami49", ctx=p.ctx)
    differs = (await r.evaluate(STRIP))["bg"] != a["bg"]
    await p.evaluate("document.documentElement.dataset.theme = 'dark'"); await p.wait_for_timeout(150)
    d = await p.evaluate(STRIP)
    await p.screenshot(path=str(OUT / "profile-strip-dark.png"))
    x = await open_profile_hub(b, "?profile=P-someone-else", ctx=p.ctx)
    fb = await x.evaluate(STRIP); note = "isn't one of yours" in await visible_text(x)
    ok = (a["shown"] and "Lift work" in a["text"] and a["below"] and a["ratio"] >= 4.5 and not a["dark"] and same and differs
          and d["shown"] and d["dark"] and d["ratio"] >= 4.5 and d["bg"] != a["bg"] and fb["id"] == "P-morami49" and note
          and not (p.errors + q.errors + r.errors + x.errors))
    return ok, (f"strip={a['shown']} {a['text']!r} under bar={a['below']} contrast={a['ratio']}, same id same colour={same}, other profile differs={differs}, "
                f"dark={d['dark']} contrast={d['ratio']} {d['bg']}, unknown profile falls back to {fb['id']} with note={note}, errors={(p.errors + x.errors)[:1]}")


async def s62_write_carries_profile(b):
    """B-profile-windows: every write names the window's profile, in the x-nodach-profile header and in the event's
    author.profile, so the hub can check it and the record shows which profile wrote it. Two windows, two profiles."""
    p = await open_profile_hub(b, "?profile=P-work")
    w = await open_profile_hub(b, "?profile=P-morami49", ctx=p.ctx)
    for page, text in ((p, "from the work window"), (w, "from the personal window")):
        await page.evaluate(f"write('comment', 'D-001', {{text: {json.dumps(text)}}})"); await page.wait_for_timeout(300)
    H = p.hub if p.hub["posts"] else w.hub
    posts = p.hub["posts"] + w.hub["posts"]
    by_text = {x["event"]["body"]["text"]: x["event"]["author"].get("profile") for x in posts}
    hdrs = p.hub["headers"] + w.hub["headers"]
    ok = (by_text == {"from the work window": "P-work", "from the personal window": "P-morami49"} and sorted(hdrs) == ["P-morami49", "P-work"]
          and not (p.errors + w.errors))
    return ok, f"author.profile by write={by_text}, headers={hdrs}, errors={(p.errors + w.errors)[:1]}"


async def s63_refused_write_shows_message(b):
    """B-profile-windows: when the hub refuses a write because the window's profile isn't the signed-in account's
    (revoked in another window, or someone else's), the page shows the hub's words, saves nothing, and does not turn
    the whole Studio view-only: switching to an own profile writes again."""
    p = await open_profile_hub(b, "?profile=P-work", refuse={"P-work"})
    await p.evaluate("write('comment', 'D-001', {text: 'should be refused'})"); await p.wait_for_timeout(400)
    txt = await visible_text(p)
    shown = "isn't one of yours" in txt and "Nothing was saved" in txt
    saved = len(p.hub["posts"])
    still = await p.evaluate("S.canWrite !== false")
    flagged = await p.evaluate("document.querySelector('#profStrip').dataset.refused === 'true'")
    await p.evaluate("NodachProfile.use('P-morami49', true)")
    await p.evaluate("write('comment', 'D-001', {text: 'as personal'})"); await p.wait_for_timeout(400)
    ok = shown and saved == 0 and p.hub["refused"] == ["P-work"] and still and flagged and len(p.hub["posts"]) == 1 and not p.errors
    return ok, f"message shown={shown}, saved while refused={saved}, still writable={still}, strip marked={flagged}, then saved as personal={len(p.hub['posts'])}, errors={p.errors[:1]}"


# ---------------------------------------------------------------- BQ-1 step 2: teamspaces
async def open_teams_hub(browser, H, login, owner):
    """Studio served by a stand-in hub shared by several people (one browser context each, so each has its own
    session). H holds the record; every page reads all of it, so what a guest doesn't see is what the page itself
    hides (the real hub also filters; hub-core tests cover that). Like the real hub, the stand-in refuses a role
    change by anyone but the owner with 403 {teamspace_refused} and the rule in words."""
    import urllib.parse
    html = ('<!doctype html><html lang=en><head><meta charset=utf-8><style>:root{color-scheme:light}body{margin:0;font:14px system-ui}[hidden]{display:none!important}</style>'
            '<script>window.__nodachBuild="test";window.__nodachEnv="production";window.__nodachPollMs=60000;window.__nodachLiveMs=0;window.__nodachNoCache=1;</script>'
            f'<script>{SHIM.read_text()}</script></head><body>{PAGE.read_text()}</body></html>')
    # like the real hub (/studio/api/me), an email account (login e-<16 hex>) is named email:<login>
    me = {"login": login, "id": f"email:{login}" if login.startswith("e-") else f"github:{login}", "owner": owner}

    async def serve(route):
        req = route.request; u = urllib.parse.urlparse(req.url); path = u.path; q = urllib.parse.parse_qs(u.query)
        js = lambda v, status=200: route.fulfill(status=status, body=json.dumps(v), content_type="application/json")
        if path in ("/studio", "/studio/"):
            return await route.fulfill(body=html, content_type="text/html")
        if path == "/health":
            return await route.fulfill(body="ok test", content_type="text/plain")
        if path == "/studio/api/me":
            H["me_asks"] = H.get("me_asks", 0) + 1
            if H.get("me_hang", 0) > 0:   # s_signin_never_stuck: the ask never comes back (the page gives up on it)
                H["me_hang"] -= 1; await asyncio.sleep(3)
                try: return await js(me)
                except Exception: return
            return await js(me)
        if path == "/studio/api/profiles":
            return await js({"account": {"id": f"acct:github:{login.lower()}"}, "profiles": [{"id": f"P-{login.lower()}", "kind": "personal", "label": "Personal"}], "connections": []})
        if path == "/studio/api/genesis":   # strict: like the real hub, only the hub owner gets the genesis items
            return await js({"label": "genesis", "items": []} if H.get("strict") and not owner else GENESIS)
        if path == "/studio/api/events" and req.method == "GET":
            after, lim = int(q.get("after", ["0"])[0]), int(q.get("limit", ["500"])[0])
            page = H["docs"][after:after + lim]
            shown = [d for d in page if member_visible(H, login, d["event"])] if H.get("strict") and not owner else \
                [d for d in page if team_visible(H, login, d["event"])] if H.get("filter") else page
            return await js({"events": shown, "next": after + len(page), "total": len(H["docs"])})
        if path == "/studio/api/teamspaces":
            return await js(team_directory(H, login))
        if path == "/studio/api/events" and req.method == "POST":
            b = json.loads(req.post_data or "{}"); e = b.get("event", {})
            # hub_core::authorship::authored_by: every account, email ones included, writes as github:<login>
            if H.get("authors") and (e.get("author") or {}).get("id", "").lower() != f"github:{login.lower()}":
                H["refused"].append(e.get("kind"))
                return await js({"error": "you can only write events authored by yourself", "refused": True}, 403)
            if e.get("kind") == "member.role" and login.lower() != H["owner"]:
                H["refused"].append(e.get("kind"))
                return await js({"error": f"only an owner of {e.get('item')} can change roles", "refused": True, "teamspace_refused": True}, 403)
            if H.get("refuse_kinds") and (H["refuse_kinds"])(e):   # BQ-kinds-on-record: the hub's kinds.rs refusal, as it answers
                H["refused"].append(e.get("kind"))
                return await js({"error": H["refuse_kinds"](e), "refused": True, "kinds_refused": True}, 403)
            H["posts"].append(b)
            if not any(d["doc_id"] == b["doc_id"] for d in H["docs"]):
                H["docs"].append({"doc_id": b["doc_id"], "event": e})
            return await js({"id": b["doc_id"], "imported": 1})
        if path == "/studio/api/private":
            return await js({"error": "no private store"}, 503)
        if path == "/studio/api/usage" and "usage" in H:   # BQ-1 step 3: the hub's meters for this login
            H.setdefault("usage_hdr", []).append(req.headers.get("x-nodach-profile"))
            return await js(H["usage"](login) if callable(H["usage"]) else H["usage"])
        if path == "/studio/api/money" and "money" in H:   # BQ-1 step 4: the hub's ledger view for one teamspace
            return await js(H["money"](H, login, q.get("teamspace", [""])[0]))
        if path in ("/studio/api/money/checkout", "/studio/api/money/record", "/studio/api/money/check") and req.method == "POST" and "money" in H:
            b = json.loads(req.post_data or "{}")
            H.setdefault("money_posts", []).append({"path": path, "body": b, "hdr": req.headers.get("x-nodach-studio")})
            return await js(*money_post(H, login, path, b))
        if path == "/studio/api/run" and req.method == "POST" and "run" in H:
            H.setdefault("runs", []).append(json.loads(req.post_data or "{}"))
            return await js(H["run"](H["runs"][-1]) if callable(H["run"]) else H["run"])
        return await route.fulfill(status=404, body="")
    ctx = await browser.new_context(viewport={"width": 1440, "height": 900}, accept_downloads=True)
    await ctx.add_init_script(nav_init(False))
    await ctx.route("http://hub.test/**", serve)
    page = await ctx.new_page()
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    await page.goto("http://hub.test/studio")
    await page.wait_for_timeout(1200)
    page.errors = errors; page.ctx = ctx
    return page


def team_hub():
    return {"docs": [], "posts": [], "refused": [], "owner": "morami49"}


def _team_fold(H):
    """The stand-in's copy of hub_core::teamspaces, as far as reads go: members by login, nodes' teamspaces, support."""
    from datetime import datetime
    ms = lambda t: int(datetime.fromisoformat(t.replace("Z", "+00:00")).timestamp() * 1000)
    spaces, labels, owners, item_space, support = {}, {}, {}, {}, []
    for d in H["docs"]:
        e = d["event"]; b = e.get("body") or {}; who = (e.get("author") or {}).get("id", "").replace("github:", "").lower()
        k = e.get("kind")
        if k == "teamspace.create":
            spaces[b["id"]] = {who}; owners[b["id"]] = {who}; labels[b["id"]] = b.get("label", b["id"])
        elif k == "member.join" and b.get("teamspace") in spaces:
            spaces[b["teamspace"]].add(who)
        elif k == "item.create" and b.get("teamspace"):
            item_space[b.get("id")] = b["teamspace"]
        elif k == "support.access" and who == H["owner"] and b.get("teamspace") in spaces:
            support.append((b["teamspace"], who, ms(e["ts"])))
    return spaces, labels, owners, item_space, support


def _space_of(e, item_space):
    b = e.get("body") or {}; k = e.get("kind")
    if k == "teamspace.create": return b.get("id")
    if k in ("member.invite", "member.join", "member.role", "member.remove", "support.access",
             "role.create", "role.edit", "role.assign", "override.set", "agent.allow"): return b.get("teamspace") or e.get("item")
    if k == "node.share": return b.get("teamspace") or item_space.get(b.get("node") or e.get("item"))
    return item_space.get(e.get("item") or b.get("id"))


def team_visible(H, login, e):
    """114b a in the stand-in: the hub owner reads a teamspace he isn't in only while his support access (24 h) runs;
    a support.access is shown to the teamspace's owners. Other logins get everything (the page filters for them)."""
    import time
    login = login.lower(); who = (e.get("author") or {}).get("id", "").replace("github:", "").lower()
    if who == login: return True
    spaces, _, owners, item_space, support = _team_fold(H)
    ts = _space_of(e, item_space)
    if e.get("kind") == "support.access": return login in owners.get(ts, set())
    if login != H["owner"] or ts is None or ts not in spaces or login in spaces[ts]: return True
    now = time.time() * 1000
    return any(t == ts and w == login and at <= now < at + 24 * 3600 * 1000 for t, w, at in support)


def member_visible(H, login, e):
    """strict stand-in (U1, S2) for a login that isn't the hub owner, as hub_core::access::visible decides: their own
    writes, everything in a teamspace they have joined, and nodes shared with their profile. Nothing else: no home."""
    login = login.lower(); who = (e.get("author") or {}).get("id", "").replace("github:", "").lower()
    if who == login: return True
    spaces, _, _, item_space, _ = _team_fold(H)
    ts = _space_of(e, item_space)
    if ts in spaces and login in spaces[ts]: return True
    invited = {(d["event"].get("body") or {}).get("teamspace") for d in H["docs"]
               if d["event"].get("kind") == "member.invite" and (d["event"].get("body") or {}).get("profile") == f"P-{login}"}
    if ts in invited and e.get("kind") in ("teamspace.create", "member.invite", "member.join", "member.role", "member.remove"): return True   # an invitee sees the invitation
    node = (e.get("body") or {}).get("id") if e.get("kind") == "item.create" else e.get("item")
    return any(d["event"].get("kind") == "node.share" and (d["event"].get("body") or {}).get("node") == node
               and (d["event"].get("body") or {}).get("profile") == f"P-{login}" for d in H["docs"])


def team_directory(H, login):
    import time
    spaces, labels, _, _, support = _team_fold(H)
    login = login.lower()
    if login != H["owner"]: return {"teamspaces": [], "others": []}
    now = time.time() * 1000
    def until(ts):
        u = [at + 24 * 3600 * 1000 for t, w, at in support if t == ts and at <= now < at + 24 * 3600 * 1000]
        return datetime_iso(max(u)) if u else None
    # 117b a: ids only; the name comes with an open support access (hub_core::teamspaces::directory_for)
    return {"teamspaces": [], "others": [{"id": t, "label": labels[t] if until(t) else None, "support_until": until(t)} for t in spaces if login not in spaces[t]]}


def datetime_iso(ms):
    from datetime import datetime, timezone
    return datetime.fromtimestamp(ms / 1000, timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.") + f"{int(ms % 1000):03d}Z"


async def to_spaces(p):
    await nav_open(p); await p.click("#sections [data-s=teams]"); await p.wait_for_timeout(120)
    await p.click("#subnav [data-sv=spaces]"); await p.wait_for_timeout(200)


async def open_space(p, ts):
    """Teamspaces → the teamspace's Open button: its own page (the list of teamspaces steps aside)."""
    await to_spaces(p); await p.click(f"#tsList [data-tsopen='{ts}']"); await p.wait_for_timeout(250)


async def make_space(p, label="Insydr pilot"):
    await to_spaces(p)
    await p.fill("#tsLabel", label); await p.click("#tsCreate"); await p.wait_for_timeout(500)
    return await p.evaluate("S.ts")


async def s64_teamspace_create(b):
    """BQ-1 step 2: Nowed opens Teamspaces from the bar, types a name and clicks Create teamspace. The teamspace is an
    event signed as his window's profile, he is its owner, and a Money rules node (a placeholder, no payments) is made
    inside it. Inside claude.ai, where Studio can't sign teamspace events as him, the button is off and says where to go."""
    H = team_hub(); p = await open_teams_hub(b, H, "Morami49", True)
    ts = await make_space(p)
    kinds = [x["event"]["kind"] for x in H["posts"]]
    create = next((x["event"] for x in H["posts"] if x["event"]["kind"] == "teamspace.create"), {})
    money = next((x["event"] for x in H["posts"] if x["event"]["kind"] == "item.create"), {})
    listed = "Insydr pilot" in await p.inner_text("#tsList")
    members = await p.inner_text("#tsMembers")
    money_shown = "Money view" in await p.inner_text("#tsMoney") and await p.locator("#tsOpenMoney").count() == 1   # BQ-1 step 4: no longer a placeholder
    st = Store(); c = await open_page(b, st, {"classic": False})
    await c.evaluate("show('spaces')"); await c.wait_for_timeout(150)
    off = await c.evaluate("document.querySelector('#tsCreate').disabled") and "staging.nodach.com/studio" in await c.inner_text("#tsNote")
    ok = (kinds == ["teamspace.create", "item.create"] and create.get("item") == ts and create["body"].get("label") == "Insydr pilot"
          and create["author"].get("profile") == "P-morami49" and money["body"].get("teamspace") == ts and money["body"].get("meta", {}).get("money_rules")
          and listed and "P-morami49" in members and "owner" in members and money_shown and off and not (p.errors + c.errors))
    return ok, (f"writes={kinds}, teamspace={ts} profile={create.get('author', {}).get('profile')}, money node in it={money.get('body', {}).get('teamspace') == ts}, "
                f"listed={listed}, owner shown={'owner' in members}, money placeholder={money_shown}, off inside claude.ai={off}, errors={(p.errors + c.errors)[:1]}")


async def s65_teamspace_invite(b):
    """BQ-1 step 2: Nowed invites Nassar's profile as a guest. Nassar opens Teamspaces, sees the invitation and clicks
    Join; Nowed then makes him a member with Change role. Nassar is offered no role controls, and when a role change
    of his is forced through anyway, the hub's refusal is shown in words and Studio stays writable for him."""
    H = team_hub(); p = await open_teams_hub(b, H, "Morami49", True)
    ts = await make_space(p)
    await p.fill("#tsInvProf", "P-nassar"); await p.select_option("#tsInvRole", "guest"); await p.click("#tsInvite"); await p.wait_for_timeout(400)
    invited = "invited as guest" in await p.inner_text("#tsMembers")
    n = await open_teams_hub(b, H, "nassar", False)
    await to_spaces(n)
    inv_shown = await n.locator("#tsInvList [data-tsjoin]").count() == 1
    await n.click("#tsInvList [data-tsjoin]"); await n.wait_for_timeout(400)
    joined = await n.evaluate(f"TEAMS.roleOf('nassar', '{ts}')")
    no_controls = await n.locator("[data-tsrole], #tsInvite").count() == 0
    await n.evaluate(f"write('member.role', '{ts}', {{teamspace: '{ts}', profile: 'P-nassar', role: 'owner'}})"); await n.wait_for_timeout(400)
    refused_msg = "only an owner" in await visible_text(n); still = await n.evaluate("S.canWrite !== false")
    p2 = await open_teams_hub(b, H, "Morami49", True)
    await open_space(p2, ts)
    await p2.select_option('[data-tsrolesel="P-nassar"]', "member"); await p2.click('[data-tsrole="P-nassar"]'); await p2.wait_for_timeout(400)
    role_ev = [x["event"] for x in H["posts"] if x["event"]["kind"] == "member.role"]
    now_member = await p2.evaluate(f"TEAMS.roleOf('nassar', '{ts}')")
    ok = (invited and inv_shown and joined == "guest" and no_controls and refused_msg and still and H["refused"] == ["member.role"]
          and len(role_ev) == 1 and role_ev[0]["body"] == {"teamspace": ts, "profile": "P-nassar", "role": "member"} and now_member == "member"
          and not (p.errors + n.errors + p2.errors))
    return ok, (f"invite shown={invited}, invitation for Nassar={inv_shown}, joined as {joined}, no role controls for him={no_controls}, "
                f"forced change refused in words={refused_msg} (still writable={still}), owner's change={role_ev[-1]['body'] if role_ev else None} -> {now_member}, "
                f"errors={(p.errors + n.errors + p2.errors)[:1]}")


async def seeded_space(b, H):
    """Nowed's teamspace with two nodes (Plan, Quote) and Nassar as a guest who has joined; Quote is shared with him."""
    p = await open_teams_hub(b, H, "Morami49", True)
    ts = await make_space(p)
    for title in ("Plan", "Quote"):
        await p.fill("#tsNodeTitle", title); await p.click("#tsAddNode"); await p.wait_for_timeout(350)
    ids = await p.evaluate("Object.fromEntries([...F.items.values()].filter(i => TEAMS.itemSpace.get(i.id) === S.ts).map(i => [i.title, i.id]))")
    await p.fill("#tsInvProf", "P-nassar"); await p.select_option("#tsInvRole", "guest"); await p.click("#tsInvite"); await p.wait_for_timeout(350)
    await p.select_option("#tsShareNode", ids["Quote"]); await p.fill("#tsShareTo", "P-nassar"); await p.select_option("#tsShareLevel", "commenter")
    await p.click("#tsShare"); await p.wait_for_timeout(350)
    n = await open_teams_hub(b, H, "nassar", False)
    await to_spaces(n); await n.click("#tsInvList [data-tsjoin]"); await n.wait_for_timeout(400)
    return p, n, ts, ids


async def s66_guest_cant_see_unshared(b):
    """BQ-1 step 2: Nassar is a guest in Nowed's teamspace. He sees the teamspace, its members and the one node shared
    with him (Quote, as commenter), and nowhere sees the node that wasn't shared (Plan) or the Money rules node: not in
    the teamspace, not on the map, not by its address. Nowed, a member of it, sees both."""
    H = team_hub(); p, n, ts, ids = await seeded_space(b, H)
    n2 = await open_teams_hub(b, H, "nassar", False)
    await open_space(n2, ts)
    nodes = await n2.inner_text("#tsNodes")
    items = await n2.evaluate(f"[{json.dumps(ids['Plan'])}, {json.dumps(ids['Quote'])}].map(id => F.items.has(id))")
    money_hidden = await n2.evaluate("![...F.items.values()].some(i => i.meta?.money_rules)") and "isn't shared with you" in await n2.inner_text("#tsMoney")
    await n2.evaluate(f"show('list')"); await n2.wait_for_timeout(150)
    in_list = "Plan" in await n2.inner_text("#v-list")
    members_seen = await n2.evaluate(f"[...TEAMS.spaces.get('{ts}').members.keys()].sort()")
    no_add = await n2.locator("#tsAddNode").count() == 0
    owner_sees = await p.evaluate(f"[{json.dumps(ids['Plan'])}, {json.dumps(ids['Quote'])}].every(id => F.items.has(id))")
    ok = ("Quote" in nodes and "Plan" not in nodes and items == [False, True] and money_hidden and not in_list
          and members_seen == ["P-morami49", "P-nassar"] and no_add and owner_sees and not (p.errors + n.errors + n2.errors))
    return ok, (f"guest's teamspace nodes={nodes.strip()[:60]!r}, Plan/Quote loaded={items}, money node hidden={money_hidden}, Plan in his list={in_list}, "
                f"members={members_seen}, no add-node for guest={no_add}, owner sees both={owner_sees}, errors={(p.errors + n.errors + n2.errors)[:1]}")


async def s67_teamspace_export(b):
    """BQ-1 step 2: before leaving, Nowed (owner) clicks Export teamspace and gets a JSON download: every node members
    created in it (his and Nassar's), each with its full history (a retracted comment included), files as references
    only (asset id and name, never the contents), the membership events, and a node shared in from outside as a link
    only (no body, no history). Nassar, not an owner, has no Export button."""
    H = team_hub(); p, n, ts, ids = await seeded_space(b, H)
    await p.evaluate(f"write('member.role', '{ts}', {{teamspace: '{ts}', profile: 'P-nassar', role: 'member'}})"); await p.wait_for_timeout(300)
    n2 = await open_teams_hub(b, H, "nassar", False)
    await open_space(n2, ts)
    await n2.fill("#tsNodeTitle", "Nassar's site notes"); await n2.click("#tsAddNode"); await n2.wait_for_timeout(350)
    no_export_for_member = await n2.locator("#tsExport").count() == 0
    plan = ids["Plan"]
    p2 = await open_teams_hub(b, H, "Morami49", True)
    c1 = await p2.evaluate(f"write('comment', {json.dumps(plan)}, {{text: 'first thought'}})"); await p2.wait_for_timeout(250)
    await p2.evaluate(f"write('retract', {json.dumps(plan)}, {{of: {json.dumps(c1)}}})"); await p2.wait_for_timeout(250)
    await p2.evaluate(f"write('comment', {json.dumps(plan)}, {{text: 'Raw material: quote.pdf', raw: {{kind: 'document', asset: 'a77', name: 'quote.pdf', size: 1234, type: 'application/pdf', enc: 'aes-256-gcm/pbkdf2-sha256-310k'}}}})")
    await p2.wait_for_timeout(250)
    await p2.evaluate(f"write('node.share', 'D-001', {{node: 'D-001', teamspace: '{ts}', level: 'viewer'}})"); await p2.wait_for_timeout(300)
    await open_space(p2, ts)
    shared_listed = await p2.locator("#tsShared [data-node='D-001']").count() == 1
    async with p2.expect_download() as info:
        await p2.click("#tsExport")
    dl = await info.value
    path = await dl.path(); data = json.loads(Path(path).read_text())
    titles = sorted(x["title"] for x in data["nodes"])
    plan_n = next(x for x in data["nodes"] if x["id"] == plan)
    hist = [e["kind"] for e in plan_n["history"]]
    files = data["files"]
    shared = data["shared_in"]
    ev_kinds = sorted({e["kind"] for e in data["events"]})
    raw_text = json.dumps(data)
    ok = (dl.suggested_filename.startswith(f"teamspace-{ts}") and data["format"] == "nodach.teamspace-export/1" and data["teamspace"]["id"] == ts
          and "Nassar's site notes" in titles and "Plan" in titles and "Quote" in titles and any(t.startswith("Money rules") for t in titles)
          and hist == ["item.create", "comment", "retract", "comment"]
          and files == [{"node": plan, "event": files[0]["event"], "asset": "a77", "name": "quote.pdf", "type": "application/pdf", "size": 1234, "where": None, "sealed": True}]
          and [s["id"] for s in shared] == ["D-001"] and set(shared[0]) == {"id", "code", "title", "link", "level", "shared_by"} and shared[0]["link"] == "studio/D-001"
          and "D-001" not in [x["id"] for x in data["nodes"]]
          and {"teamspace.create", "member.invite", "member.join", "member.role"} <= set(ev_kinds)
          and data["teamspace"]["members"] == {"P-morami49": "owner", "P-nassar": "member"} and no_export_for_member and shared_listed
          and not (p.errors + n2.errors + p2.errors))
    return ok, (f"file={dl.suggested_filename}, nodes={titles}, Plan history={hist}, files={[(f.get('asset'), f.get('name')) for f in files]}, "
                f"shared in={[(s['id'], s['link']) for s in shared]}, events={ev_kinds}, members={data['teamspace']['members']}, "
                f"member has no export={no_export_for_member}, errors={(p.errors + n2.errors + p2.errors)[:1]}")


async def s68_owner_opens_created_teamspace(b):
    """F-teamspace-open (22 Nov, staging): Nowed, the hub owner, creates a teamspace, then a second one with the same
    name, goes back to all teamspaces and clicks Open on the first. Its own page opens at the top of the screen (the
    list and the create form step aside), says which teamspace it is and that he is its owner, and a Back button
    returns to the list. Before the fix Open only redrew a card below the list, off to the side of where he looked,
    so nothing seemed to happen."""
    H = team_hub(); p = await open_teams_hub(b, H, "Morami49", True)
    first = await make_space(p, "Test space")
    back = await p.locator("#tsBack").count()
    if back: await p.click("#tsBack"); await p.wait_for_timeout(250)
    second = await make_space(p, "Test space")
    if await p.locator("#tsBack").count(): await p.click("#tsBack"); await p.wait_for_timeout(250)
    await to_spaces(p)
    rows = await p.locator("#tsList [data-tsopen]").count()
    await p.click(f"#tsList [data-tsopen='{first}']"); await p.wait_for_timeout(300)
    page = await p.evaluate("""() => { const h = document.querySelector('#tsTitle') || document.querySelector('#tsOne h3');
        const r = h && h.getBoundingClientRect(), list = document.querySelector('#tsCreateCard'), lr = list.getBoundingClientRect();
        return {title: h ? h.innerText : '', top: r ? Math.round(r.top) : null, vh: innerHeight,
                list_on_screen: !!(list.offsetParent && lr.bottom > 0 && lr.top < innerHeight), focused: document.activeElement === h}; }""")
    opened = page["title"].startswith("Test space") and first in page["title"] and "you are owner" in page["title"]
    in_view = page["top"] is not None and 0 <= page["top"] < page["vh"] / 2
    went_back = False
    if await p.locator("#tsBack").count():
        await p.click("#tsBack"); await p.wait_for_timeout(250)
        went_back = await p.locator("#tsCreateCard").is_visible() and await p.locator("#tsTitle").count() == 0
    ids_listed = first in await p.inner_text("#tsList") and second in await p.inner_text("#tsList")
    ok = opened and in_view and not page["list_on_screen"] and page["focused"] and went_back and rows == 2 and ids_listed and first != second and not p.errors
    return ok, (f"opened={opened} ({page['title'][:48]!r}), heading top={page['top']}px of {page['vh']}, list still on screen={page['list_on_screen']}, "
                f"focused={page['focused']}, back to list={went_back}, rows={rows}, ids listed={ids_listed}, errors={p.errors[:1]}")


async def s69_support_access(b):
    """114b a: Nassar has his own teamspace with a node in it. Nowed, the hub owner, isn't in it: Teamspaces lists it
    under Other teamspaces by name only and the node isn't on his record. He clicks Request support access, types why
    and clicks Open with support access: a support.access {teamspace, reason} event is written, the teamspace opens
    read only (no Add node, no Leave) with its node, and says it closes after 24 hours. Nassar, its owner, sees the
    entry with the reason in the teamspace's Support access log."""
    H = team_hub(); H["filter"] = True
    n = await open_teams_hub(b, H, "nassar", False)
    ts = await make_space(n, "Insydr internal")
    await n.fill("#tsNodeTitle", "Margins"); await n.click("#tsAddNode"); await n.wait_for_timeout(350)
    o = await open_teams_hub(b, H, "Morami49", True)
    await to_spaces(o); await o.wait_for_timeout(300)
    listed = ts in await o.inner_text("#tsOthers") and "Insydr internal" not in await o.inner_text("#tsOthers")   # 117b a: id only
    hidden_before = await o.evaluate("![...F.items.values()].some(i => i.title === 'Margins')")
    await o.click(f"[data-tssupport='{ts}']"); await o.click(f"[data-tssupgo='{ts}']"); await o.wait_for_timeout(200)
    asked_reason = "Say why" in await o.inner_text("#tsOtherNote")
    await o.fill(f"[data-tssupwhy='{ts}']", "Nassar asked for help with an import"); await o.click(f"[data-tssupgo='{ts}']"); await o.wait_for_timeout(900)
    sup = [x["event"] for x in H["posts"] if x["event"]["kind"] == "support.access"]
    title = await o.inner_text("#tsTitle") if await o.locator("#tsTitle").count() else ""
    nodes = await o.inner_text("#tsNodes") if await o.locator("#tsNodes").count() else ""
    read_only = await o.locator("#tsAddNode, #tsLeave, #tsInvite, #tsExport").count() == 0 and await o.locator("#tsSupportNote").count() == 1
    n2 = await open_teams_hub(b, H, "nassar", False)
    await open_space(n2, ts)
    log = await n2.inner_text("#tsSupportLog") if await n2.locator("#tsSupportLog").count() else ""
    ok = (listed and hidden_before and asked_reason and len(sup) == 1 and sup[0]["body"] == {"teamspace": ts, "reason": "Nassar asked for help with an import"}
          and "support access until" in title and "Margins" in nodes and read_only
          and "morami49" in log and "Nassar asked for help with an import" in log and "open now" in log and not (n.errors + o.errors + n2.errors))
    return ok, (f"listed by id only={listed}, node hidden before={hidden_before}, reason required={asked_reason}, events={[e['body'] for e in sup]}, "
                f"title={title[:70]!r}, node readable={'Margins' in nodes}, read only={read_only}, owner's log={log.strip()[:90]!r}, errors={(n.errors + o.errors + n2.errors)[:1]}")

# ---------------------------------------------------------------- BQ-1 step 3: usage meter and free limits
REFUSAL = "Monthly free limit reached; a top-up will be available soon"


def meter(label, used, limit, enforced=True):
    pct = used * 100 // limit if limit else (100 if used else 0)
    return {"label": label, "used": used, "limit": limit, "pct": pct, "enforced": enforced, "refused": enforced and used >= limit}


def usage_view(login):
    """What the hub's /studio/api/usage gives (hub_core::usage::State::view_for): Nowed's Personal profile at 80% of
    AI calls, his Developer profile (exempt), and the Insydr pilot teamspace at its run limit."""
    lim = {"ai_calls": 500, "runs": 2000, "storage_bytes": 1000000000, "node": None, "version": 0}
    rows = [
        {"scope": f"P-{login.lower()}", "kind": "profile", "label": "Personal", "profile_kind": "personal", "active": True, "exempt": False, "notices": [],
         "meters": {"ai_calls": meter("AI calls", 400, 500), "runs": meter("flow runs", 120, 2000), "storage_bytes": meter("stored bytes", 52_000_000, 1_000_000_000, False)}},
        {"scope": "P-dev", "kind": "profile", "label": "Developer", "profile_kind": "developer", "active": False, "exempt": True, "notices": [],
         "meters": {"ai_calls": meter("AI calls", 900, 500), "runs": meter("flow runs", 10, 2000), "storage_bytes": meter("stored bytes", 1000, 1_000_000_000, False)}},
        {"scope": "TS-pilot", "kind": "teamspace", "label": "Insydr pilot", "role": "owner", "exempt": False, "notices": [],
         "meters": {"ai_calls": meter("AI calls", 20, 500), "runs": meter("flow runs", 2000, 2000), "storage_bytes": meter("stored bytes", 900_000_000, 1_000_000_000, False)}},
    ]
    return {"month": "2026-11", "limits": lim, "limits_node": "PLAN-limits", "refusal": REFUSAL, "warn_pct": 80, "meters": rows}


async def to_usage(p):
    await nav_open(p); await p.click("#sections [data-s=settings]"); await p.wait_for_timeout(120)
    await p.click("#subnav [data-sv=usage]"); await p.wait_for_timeout(500)


async def s70_usage_bars(b):
    """BQ-1 step 3: Nowed opens Settings → Usage. He sees one card per meter scope: his Personal profile first (this
    window's), with AI calls at 80% (amber, "notice sent"), his Developer profile marked exempt, and the Insydr pilot
    teamspace with runs at the limit (red, "refused"). The free limits read 500 AI calls, 2,000 runs, 1 GB (Nowed's
    decided limits, with no "placeholder" label), and the hub was asked as this window's profile."""
    H = team_hub(); H["usage"] = usage_view
    p = await open_teams_hub(b, H, "Morami49", True)
    await to_usage(p)
    scopes = await p.evaluate("[...document.querySelectorAll('#useMeters [data-scope]')].map(c => c.dataset.scope)")
    ai = await p.evaluate("document.querySelector('[data-scope=P-morami49] [data-meter=ai_calls] .ubar').className")
    ai_txt = await p.inner_text("[data-scope=P-morami49] [data-meter=ai_calls]")
    runs_cls = await p.evaluate("document.querySelector('[data-scope=TS-pilot] [data-meter=runs] .ubar').className")
    runs_txt = await p.inner_text("[data-scope=TS-pilot] [data-meter=runs]")
    dev = await p.inner_text("[data-scope=P-dev]")
    store_txt = await p.inner_text("[data-scope=TS-pilot] [data-meter=storage_bytes]")
    nums = await p.inner_text("#useNums"); placeholder = await p.locator("#usePlaceholder").count() == 0 and "placeholder" not in (await p.inner_text("#useLimits")).lower()
    hdr = H.get("usage_hdr", [])
    ok = (scopes == ["P-morami49", "P-dev", "TS-pilot"] and "warn" in ai and "400 / 500" in ai_txt and "notice sent" in ai_txt
          and "full" in runs_cls and "refused" in runs_txt and "exempt" in dev and "warn only" not in store_txt and "900.0 MB" in store_txt
          and "500 AI calls" in nums and "2,000 flow runs" in nums and "1 GB" in nums and placeholder and hdr and hdr[-1] == "P-morami49" and not p.errors)
    return ok, (f"cards={scopes}, AI bar={ai!r} {ai_txt.strip()!r}, team runs={runs_cls!r} {runs_txt.strip()!r}, dev exempt={'exempt' in dev}, "
                f"limits={nums!r} no placeholder label={placeholder}, asked as={hdr[-1:] }, errors={p.errors[:1]}")


async def s71_usage_notice_in_queue(b):
    """BQ-1 step 3: the hub raised an urgent notice for Nowed (AI calls at 80% in his Personal profile). It sits at the
    top of his My queue marked urgent, with a Usage button that opens the meters and Mark seen, which writes one status
    and takes it out of the queue. Nassar, whose queue it isn't, never sees it in his."""
    H = team_hub(); H["usage"] = usage_view
    notice = {"id": "USE-2026-11-ai_calls-80-P-morami49", "type": "notice", "title": "Usage: AI calls at 80% of the monthly free limit in profile Personal",
              "body": "400 of 500 AI calls used in 2026-11 (UTC).", "status": "open", "refs": ["FUN-1", "PLAN-limits"],
              "meta": {"queue": ["morami49"], "urgent": True, "lane": "owner", "usage": {"scope": "P-morami49", "meter": "ai_calls", "threshold": 80, "used": 400, "limit": 500, "month": "2026-11"}}}
    H["docs"].append({"doc_id": "Q-older", "event": {"ts": "2026-11-01T09:00:00.000Z", "kind": "item.create", "item": None, "branch": "main",
        "body": {"id": "Q-older", "type": "question", "title": "An older question", "status": "open"}, "author": {"id": "github:Morami49", "label": "Morami49", "role": "owner"}}})
    H["docs"].append({"doc_id": "hub-notice", "event": {"ts": "2026-11-22T10:00:00.000Z", "kind": "item.create", "item": None, "branch": "main", "body": notice,
        "author": {"id": "flow:runner", "label": "Flow runner (for usage meter)", "role": "agent"}, "via": "flow-runner"}})
    p = await open_teams_hub(b, H, "Morami49", True)
    await nav_open(p); await p.click("#sections [data-s=private]"); await p.wait_for_timeout(120)
    await p.click("#subnav [data-sv=queue]"); await p.wait_for_timeout(300)
    first = await p.evaluate("document.querySelector('#queueList li[data-q]')?.dataset.q")
    urgent = await p.locator(f"#queueList li[data-q='{notice['id']}'] [data-urgent]").count() == 1
    await p.click(f"#queueList li[data-q='{notice['id']}'] [data-qusage]"); await p.wait_for_timeout(400)
    to_usage_view = await p.evaluate("S.view") == "usage"
    await p.evaluate("show('queue')"); await p.wait_for_timeout(200)
    await p.click(f"#queueList li[data-q='{notice['id']}'] [data-qdone]"); await p.wait_for_timeout(400)
    st_ev = [x["event"] for x in H["posts"] if x["event"]["kind"] == "status"]
    gone = await p.locator(f"#queueList li[data-q='{notice['id']}']").count() == 0
    n = await open_teams_hub(b, H, "nassar", False)
    await n.evaluate("show('queue')"); await n.wait_for_timeout(250)
    not_his = await n.locator(f"#queueList li[data-q='{notice['id']}']").count() == 0
    ok = (first == notice["id"] and urgent and to_usage_view and len(st_ev) == 1 and st_ev[0]["item"] == notice["id"] and st_ev[0]["body"]["status"] == "done"
          and gone and not_his and not (p.errors + n.errors))
    return ok, (f"top of queue={first}, urgent={urgent}, Usage button opens meters={to_usage_view}, mark seen wrote={[(e['item'], e['body']) for e in st_ev]}, "
                f"left queue={gone}, not in Nassar's queue={not_his}, errors={(p.errors + n.errors)[:1]}")


async def s72_limits_change_is_a_proposal(b):
    """BQ-1 step 3: the limits are a node. Nowed (hub owner) clicks Create the limits node: PLAN-limits is made with the
    default limits (500, 2,000, 1 GB; no placeholder mark) and the card links to it. He then types 800 AI calls and clicks Propose
    new limits: on production that writes a change proposal (status proposed, target PLAN-limits) and the limits
    themselves stay as they were. Nassar, not an owner, gets no create or propose controls."""
    H = team_hub(); H["usage"] = usage_view
    p = await open_teams_hub(b, H, "Morami49", True)
    await to_usage(p)
    await p.click("#useMakeLimits"); await p.wait_for_timeout(500)
    made = next((x["event"] for x in H["posts"] if x["event"]["kind"] == "item.create" and x["event"]["body"].get("id") == "PLAN-limits"), None)
    val = json.loads(made["body"]["value"]) if made else {}
    linked = await p.locator("#useOpenLimits").count() == 1
    await p.fill("#useAi", "800"); await p.click("#usePropose"); await p.wait_for_timeout(500)
    cr = next((x["event"] for x in H["posts"] if x["event"]["kind"] == "item.create" and x["event"]["body"].get("type") == "change"), None)
    edits = [x for x in H["posts"] if x["event"]["kind"] == "item.edit" and x["event"].get("item") == "PLAN-limits"]
    still = await p.inner_text("#useNums")
    await p.click("#useOpenLimits"); await p.wait_for_timeout(300)
    opened = await p.evaluate("S.sel") == "PLAN-limits"
    n = await open_teams_hub(b, H, "nassar", False)
    await to_usage(n)
    no_controls = await n.locator("#useMakeLimits, #usePropose").count() == 0
    ok = (made and val == {"ai_calls": 500, "runs": 2000, "storage_bytes": 1000000000} and "placeholder" not in made["body"].get("body", "").lower() and made["body"].get("type") == "setting"
          and linked and cr and cr["body"]["status"] == "proposed" and cr["body"]["meta"]["target"] == "PLAN-limits"
          and json.loads(cr["body"]["meta"]["value"])["ai_calls"] == 800 and not edits and "500 AI calls" in still and opened and no_controls
          and not (p.errors + n.errors))
    return ok, (f"node made={bool(made)} value={val}, linked={linked}, proposal={cr and (cr['body']['status'], cr['body']['meta']['target'])}, "
                f"direct edits={len(edits)}, limits still={still!r}, opens node={opened}, no controls for Nassar={no_controls}, errors={(p.errors + n.errors)[:1]}")


async def s73_run_refused_at_limit(b):
    """BQ-1 step 3: at the monthly limit Nowed presses Run from here on a step. The hub refuses the run, and the step
    panel says so in the hub's words ("Monthly free limit reached; a top-up will be available soon"); Studio stays
    writable and nothing else is written by the page."""
    H = team_hub(); H["run"] = {"ok": False, "error": REFUSAL, "refused_limit": True, "scope": "P-morami49", "steps": []}
    p = await open_teams_hub(b, H, "Morami49", True)
    sid = "S-fetch1"
    await p.evaluate(f"write('flow.node', null, {{board: BOARD, id: '{sid}', step: 'fetch', title: 'Reed', config: {{url: 'https://www.reed.co.uk/api/1.0/search'}}, x: 0, y: 0}})")
    await p.wait_for_timeout(300)
    await p.evaluate(f"selectStep('{sid}')"); await p.wait_for_selector("#stRun", timeout=10000)
    before = len(H["posts"])
    await p.click("#stRun"); await p.wait_for_timeout(600)
    out = await p.inner_text("#stOut")
    still = await p.evaluate("S.canWrite !== false")
    ok = REFUSAL in out and "stopped" in out and len(H.get("runs", [])) == 1 and H["runs"][0].get("start") == sid and len(H["posts"]) == before and still and not p.errors
    return ok, f"panel says={out.strip()[:90]!r}, runs asked={len(H.get('runs', []))}, writes by the page={len(H['posts']) - before}, writable={still}, errors={p.errors[:1]}"


# ---------------------------------------------------------------- BQ-1 step 4: money v1
NO_KEY = "Stripe test mode isn't set up yet (NODE_SECRET_STRIPE_TEST): invoices, recorded payments and the ledger still work; card links don't."
FEE_DEFAULT = {"nodach_bps": 450, "min_fee": 30, "co_vendor_bps": 0, "own_provider_bps": 100, "plans": {"free": 0}, "default_plan": "free", "stripe_estimate_bps": 150,
               "stripe_estimate_fixed": 20, "overrides": {}, "placeholders": ["own_provider_bps", "plans"], "node": None, "version": 0}
MONEY_KINDS = ("invoice.create", "invoice.checkout", "payment.received", "fee.charged", "refund", "money.charging", "money.account")


def tev(author, kind, item, body, n):
    return {"ts": f"2026-11-22T12:00:{n:02d}.000Z", "kind": kind, "item": item, "branch": "main", "body": body,
            "author": {"id": f"github:{author}", "label": author, "role": "owner" if author == "Morami49" else "member", "profile": f"P-{author.lower()}"}}


def runner_doc(kind, item, body, n):
    return {"doc_id": f"hub-{kind}-{n}", "event": {"ts": f"2026-11-22T12:10:{n:02d}.000Z", "kind": kind, "item": item, "branch": "main", "body": body,
            "author": {"id": "flow:runner", "label": "Flow runner (for stripe webhook)", "role": "agent"}, "via": "flow-runner"}}


def money_hub():
    """Nowed's teamspace TS-pilot (Insydr pilot) with Nassar as a member who has joined; the stand-in hub's money view
    is folded from H's docs the way hub_core::money does (amounts in pence; fee lines are the hub's, never the page's)."""
    H = team_hub()
    for i, (a, k, b) in enumerate([("Morami49", "teamspace.create", {"id": "TS-pilot", "label": "Insydr pilot"}),
                                   ("Morami49", "member.invite", {"teamspace": "TS-pilot", "profile": "P-nassar", "role": "member"}),
                                   ("nassar", "member.join", {"teamspace": "TS-pilot", "profile": "P-nassar"})]):
        H["docs"].append({"doc_id": f"t{i}", "event": tev(a, k, "TS-pilot", b, i)})
    H["money"] = money_view
    return H


def money_view(H, login, ts):
    evs = [d for d in H["docs"] if d["event"]["kind"] in MONEY_KINDS and (d["event"]["body"].get("teamspace") or d["event"].get("item")) == ts]
    inv, pays, fees, refunds, charging, acct = {}, [], [], [], {"on": False}, None
    for d in evs:
        e = d["event"]; b = e["body"]; k = e["kind"]
        if k == "invoice.create":
            inv[b["id"]] = {"id": b["id"], "teamspace": ts, "client": b["client"], "lines": b["lines"], "total": b["total"], "co_vendor": b.get("co_vendor", False),
                            "paid": 0, "refunded": 0, "status": "open", "checkout_url": None}
        elif k == "invoice.checkout": inv[b["invoice"]]["checkout_url"] = b["url"]
        elif k == "payment.received": pays.append(b); inv[b["invoice"]]["paid"] += b["amount"]
        elif k == "fee.charged": fees.append(b)
        elif k == "refund": refunds.append(b); inv[b["invoice"]]["refunded"] += b["amount"]
        elif k == "money.charging": charging = {"on": b["on"], "since": e["ts"], "by": e["author"]["id"].split(":")[1].lower()}
        elif k == "money.account": acct = b["account"]
    for i in inv.values():
        net = i["paid"] - i["refunded"]; i["status"] = "paid" if net >= i["total"] else "part paid" if net > 0 else "open"
    pf = sum(f["amount"] for f in fees if f["line"] == "platform_fee"); pc = sum(f["amount"] for f in fees if f["line"] == "provider_cost" and f.get("payer") != "vendor")
    spc = sum(f["amount"] for f in fees if f["line"] == "provider_cost" and f.get("payer") == "vendor")
    rec = sum(x["amount"] for x in pays); rf = sum(x["amount"] for x in refunds)
    owner = login.lower() == "morami49"
    return {"teamspace": ts, "label": "Insydr pilot", "role": "owner" if owner else "member", "owner": owner, "charging": charging, "account": acct,
            "rules": FEE_DEFAULT, "rules_node": "FEE-rules", "override": None, "example_100": {"platform_fee": 450, "provider_cost": 170, "nodach_net": 280},
            "invoices": list(inv.values()), "ledger": [{"doc_id": d["doc_id"], "ts": d["event"]["ts"], "kind": d["event"]["kind"], "body": d["event"]["body"]} for d in evs],
            "totals": {"invoiced": sum(i["total"] for i in inv.values()), "received": rec, "refunded": rf, "platform_fees": pf, "provider_costs": pc, "seller_provider_costs": spc,
                       "nodach_net": pf - pc, "vendor_net": rec - rf - pf - spc, "outstanding": sum(max(0, i["total"] - i["paid"] + i["refunded"]) for i in inv.values())},
            "stripe": {"ready": bool(H.get("stripe_ready")), "note": None if H.get("stripe_ready") else NO_KEY, "mode": "test", "webhook_ready": bool(H.get("stripe_ready"))}}


def money_post(H, login, path, b):
    if path.endswith("/check"):   # bug 122: the hub asks Stripe about the invoice's session; H["stripe_paid"] = what Stripe says was paid
        paid = H.get("stripe_paid", {}).get(b["invoice"])
        if not paid:
            return {"outcome": "ok: nothing new", "paid": False}, 200
        if any(d["event"]["kind"] == "payment.received" and d["event"]["body"].get("invoice") == b["invoice"] for d in H["docs"]):
            return {"outcome": "ok: nothing new", "paid": True}, 200
        n = len(H["docs"]); fee = (paid * 450 + 5000) // 10000
        H["docs"].append(runner_doc("payment.received", b["invoice"], {"id": f"PAY-{n}", "invoice": b["invoice"], "teamspace": "TS-pilot", "amount": paid, "method": "card", "provider_ref": f"pi_test_{n}"}, n))
        H["docs"].append(runner_doc("fee.charged", b["invoice"], {"payment": f"PAY-{n}", "invoice": b["invoice"], "teamspace": "TS-pilot", "line": "platform_fee", "rate_bps": 450, "amount": fee, "payer": "vendor", "basis": "through Nodach"}, n + 1))
        H["docs"].append(runner_doc("fee.charged", b["invoice"], {"payment": f"PAY-{n}", "invoice": b["invoice"], "teamspace": "TS-pilot", "line": "provider_cost", "rate_bps": 0, "amount": 170, "payer": "nodach", "basis": "Stripe's processing fee"}, n + 2))
        return {"outcome": "ok: 3 written", "paid": True}, 200
    if path.endswith("/checkout"):
        if not H.get("stripe_ready"):
            return {"error": NO_KEY, "stripe_ready": False}, 503
        url = f"https://checkout.stripe.com/c/pay/cs_test_{b['invoice']}"
        H["docs"].append(runner_doc("invoice.checkout", b["invoice"], {"invoice": b["invoice"], "teamspace": "TS-pilot", "provider": "stripe", "mode": "test", "url": url}, len(H["docs"])))
        return {"url": url, "session": "cs_test_1"}, 200
    if login.lower() != "morami49":
        return {"error": "only an owner of TS-pilot records payments there"}, 403
    n = len(H["docs"])
    H["docs"].append(runner_doc("payment.received", b["invoice"], {"id": f"PAY-{n}", "invoice": b["invoice"], "teamspace": "TS-pilot", "amount": b["amount"], "method": b["method"], "provider_ref": "recorded", "recorded_by": login}, n))
    H["docs"].append(runner_doc("fee.charged", b["invoice"], {"payment": f"PAY-{n}", "invoice": b["invoice"], "teamspace": "TS-pilot", "line": "platform_fee", "rate_bps": 0, "amount": 0, "payer": "vendor", "basis": "recorded bank transfer, plan free (placeholder rate)"}, n + 1))
    return {"written": [f"PAY-{n}"]}, 200


async def to_money(p):
    await nav_open(p); await p.click("#sections [data-s=teams]"); await p.wait_for_timeout(120)
    await p.click("#subnav [data-sv=money]"); await p.wait_for_timeout(600)


async def s74_money_create_invoice(b):
    """BQ-1 step 4: Nassar (a member) opens Teams → Money for the Insydr pilot, types a client and two lines (4 chairs
    at £25.00, fitting £19.99) and clicks Create invoice. One invoice.create is written as his window's profile, in the
    teamspace, in GBP, with the total in pence equal to its lines (£119.99). Stripe's test key isn't set up, so the page
    says so in one line, the card-link button is off, and the invoice is still listed as open."""
    H = money_hub(); p = await open_teams_hub(b, H, "nassar", False)
    await to_money(p)
    stripe_line = await p.inner_text("#monStripe")
    await p.fill("#invClient", "Acme Offices")
    await p.fill('[data-ldesc="0"]', "Desk chairs"); await p.fill('[data-lqty="0"]', "4"); await p.fill('[data-lunit="0"]', "25")
    await p.click("#invAddLine"); await p.fill('[data-ldesc="1"]', "Fitting"); await p.fill('[data-lunit="1"]', "19.99")
    total_shown = await p.inner_text("#invTotal")
    await p.click("#invCreate"); await p.wait_for_timeout(700)
    made = [x["event"] for x in H["posts"] if x["event"]["kind"] == "invoice.create"]
    e = made[0] if made else {"body": {}, "author": {}}
    listed = await p.inner_text("#monInvoices")
    pay_off = await p.evaluate("document.querySelector('[data-invpay]')?.disabled")
    no_owner_controls = await p.locator("#monCharge, [data-invrec], #monAcctSave").count() == 0
    ok = (NO_KEY in stripe_line and total_shown == "£119.99" and len(made) == 1 and e["item"] == e["body"].get("id") and e["body"].get("teamspace") == "TS-pilot"
          and e["body"].get("currency") == "GBP" and e["body"].get("total") == 11999 and e["body"].get("lines") == [{"desc": "Desk chairs", "qty": 4, "unit": 2500}, {"desc": "Fitting", "qty": 1, "unit": 1999}]
          and e["author"].get("profile") == "P-nassar" and "Acme Offices" in listed and "open" in listed and pay_off and no_owner_controls and not p.errors)
    return ok, (f"stripe line={stripe_line.strip()[:50]!r}, total shown={total_shown}, writes={len(made)} body={ {k: e['body'].get(k) for k in ('teamspace', 'total', 'currency')} }, "
                f"profile={e['author'].get('profile')}, listed={'Acme Offices' in listed}, card link off={pay_off}, no owner controls={no_owner_controls}, errors={p.errors[:1]}")


async def s75_money_ledger_and_nodach_net(b):
    """BQ-1 step 4: a £100.00 invoice was paid by test card; the hub wrote the payment, Nodach's 4.5% (£4.50) and
    Stripe's fee (£1.70, paid by Nodach) as separate lines. Nowed sees, in order: invoice, charging, payment, both fee
    lines, and totals that make Nodach's net visible: £4.50 − £1.70 = £2.80; the vendor keeps £95.50; nothing is
    outstanding. Someone who isn't in the teamspace gets no teamspace to choose."""
    H = money_hub()
    H["docs"].append({"doc_id": "d-inv", "event": tev("nassar", "invoice.create", "INV-1", {"id": "INV-1", "teamspace": "TS-pilot", "client": "Acme Offices", "currency": "GBP",
                      "lines": [{"desc": "Desk chairs", "qty": 4, "unit": 2500}], "total": 10000}, 10)})
    H["docs"].append({"doc_id": "d-ch", "event": tev("Morami49", "money.charging", "TS-pilot", {"teamspace": "TS-pilot", "on": True, "note": "first test passed"}, 11)})
    H["docs"].append(runner_doc("payment.received", "INV-1", {"id": "PAY-1", "invoice": "INV-1", "teamspace": "TS-pilot", "amount": 10000, "method": "card", "provider_ref": "pi_test_1"}, 20))
    H["docs"].append(runner_doc("fee.charged", "INV-1", {"payment": "PAY-1", "invoice": "INV-1", "teamspace": "TS-pilot", "line": "platform_fee", "rate_bps": 450, "amount": 450, "payer": "vendor", "basis": "through Nodach (Nodach pays Stripe's fee out of it)"}, 21))
    H["docs"].append(runner_doc("fee.charged", "INV-1", {"payment": "PAY-1", "invoice": "INV-1", "teamspace": "TS-pilot", "line": "provider_cost", "rate_bps": 0, "amount": 170, "payer": "nodach", "basis": "Stripe's processing fee", "estimated": False}, 22))
    H["stripe_ready"] = True
    p = await open_teams_hub(b, H, "Morami49", True)
    await to_money(p)
    kinds = await p.evaluate("[...document.querySelectorAll('#monLedger [data-kind]')].map(l => l.dataset.kind)")
    led = await p.inner_text("#monLedger")
    t = await p.evaluate("Object.fromEntries([...document.querySelectorAll('#monTotals [data-t]')].map(x => [x.dataset.t, x.textContent]))")
    paid = await p.inner_text("[data-invoice=INV-1] [data-status]")
    charging = await p.inner_text("#monChargeState")
    rate = await p.inner_text("#monRate")
    ready = "4242 4242 4242 4242" in await p.inner_text("#monStripe")
    s = await open_teams_hub(b, H, "stranger", False)
    await to_money(s)
    stranger_none = await s.evaluate("document.querySelector('#monTs').disabled") and "not a member of any teamspace" in await s.inner_text("#monBody")
    ok = (kinds == ["invoice.create", "money.charging", "payment.received", "fee.charged", "fee.charged"] and "Stripe's fee £1.70, paid by Nodach" in led and "Nodach's fee £4.50 (4.5%)" in led
          and t.get("received") == "£100.00" and t.get("platform_fees") == "£4.50" and t.get("provider_costs") == "£1.70" and t.get("nodach_net") == "£2.80"
          and t.get("vendor_net") == "£95.50" and t.get("outstanding") == "£0.00" and paid == "paid" and "Charging started" in charging and rate == "4.5%" and ready
          and stranger_none and not (p.errors + s.errors))
    return ok, (f"ledger={kinds}, totals={t}, invoice={paid}, charging={charging.strip()[:30]!r}, rate={rate}, test card shown={ready}, stranger has none={stranger_none}, "
                f"errors={(p.errors + s.errors)[:1]}")


async def s76_money_card_link_test_mode(b):
    """BQ-1 step 4: with Stripe test mode set up, Nassar clicks Card link (test) on an open invoice. Studio asks the hub
    (POST /studio/api/money/checkout with the x-nodach-studio header and nothing but the invoice id: the page never
    sends an amount or a key), and shows the test card link and how to pay with 4242 4242 4242 4242."""
    H = money_hub(); H["stripe_ready"] = True
    H["docs"].append({"doc_id": "d-inv", "event": tev("nassar", "invoice.create", "INV-2", {"id": "INV-2", "teamspace": "TS-pilot", "client": "Acme Offices", "currency": "GBP",
                      "lines": [{"desc": "Survey", "qty": 1, "unit": 5000}], "total": 5000}, 10)})
    p = await open_teams_hub(b, H, "nassar", False)
    await to_money(p)
    on = await p.evaluate("!document.querySelector('[data-invpay=INV-2]').disabled")
    await p.click("[data-invpay=INV-2]"); await p.wait_for_timeout(900)
    posts = H.get("money_posts", [])
    href = await p.evaluate("document.querySelector('[data-paylink=INV-2]')?.href || ''")
    note = await p.inner_text("#monNote")
    ok = (on and len(posts) == 1 and posts[0]["path"] == "/studio/api/money/checkout" and posts[0]["body"] == {"invoice": "INV-2"} and posts[0]["hdr"] == "1"
          and href == "https://checkout.stripe.com/c/pay/cs_test_INV-2" and "4242 4242 4242 4242" in note and not p.errors)
    return ok, f"button on={on}, asked the hub={[(x['path'], x['body']) for x in posts]}, link={href[-30:]!r}, note={note.strip()[:60]!r}, errors={p.errors[:1]}"


async def s78_money_lost_webhook_found(b):
    """Bug 122 (BQ-thin-slice-insydr): Nowed paid £100 by test card on 23 Nov; Stripe took it but its webhook never
    reached the hub, so the ledger showed the invoice and card link while every total stayed £0. Opening Money now asks
    the hub to check the unpaid card link at Stripe once (POST /studio/api/money/check, the invoice id only); the hub
    records the payment and both fee lines, and the totals and the teamspace's Money tile move from £0 to £4.50."""
    H = money_hub(); H["stripe_ready"] = True
    H["docs"].append({"doc_id": "d-ch", "event": tev("Morami49", "money.charging", "TS-pilot", {"teamspace": "TS-pilot", "on": True, "note": "first test passed"}, 9)})
    H["docs"].append({"doc_id": "d-inv", "event": tev("Morami49", "invoice.create", "INV-122", {"id": "INV-122", "teamspace": "TS-pilot", "client": "Dummy", "currency": "GBP",
                      "lines": [{"desc": "test", "qty": 1, "unit": 10000}], "total": 10000}, 10)})
    H["docs"].append(runner_doc("invoice.checkout", "INV-122", {"invoice": "INV-122", "teamspace": "TS-pilot", "provider": "stripe", "mode": "test", "session": "cs_test_122",
                      "url": "https://checkout.stripe.com/c/pay/cs_test_122"}, 11))
    H["stripe_paid"] = {"INV-122": 10000}
    p = await open_teams_hub(b, H, "Morami49", True)
    await to_money(p); await p.wait_for_timeout(900)
    checks = [x for x in H.get("money_posts", []) if x["path"].endswith("/check")]
    fees = await p.inner_text('#monTotals [data-t="platform_fees"]'); rec = await p.inner_text('#monTotals [data-t="received"]')
    status = await p.inner_text("[data-invoice=INV-122] [data-status]")
    await to_money(p); await p.wait_for_timeout(700)
    again = len([x for x in H.get("money_posts", []) if x["path"].endswith("/check")])
    await to_spaces(p); await p.click("#tsList [data-tsopen='TS-pilot']"); await p.wait_for_timeout(700)
    tile = await p.inner_text("#tsMoneyTotals")
    ok = (len(checks) == 1 and checks[0]["body"] == {"invoice": "INV-122"} and checks[0]["hdr"] == "1" and again == 1 and rec == "£100.00" and fees == "£4.50"
          and status == "paid" and "£4.50" in tile and "£100.00" in tile and not p.errors)
    return ok, f"checks={[c['body'] for c in checks]} (after reopening: {again}), received={rec}, fees={fees}, invoice={status}, tile={tile.strip()[:70]!r}, errors={p.errors[:1]}"


async def s77_money_charging_and_recorded_payment(b):
    """BQ-1 step 4: Nowed (the teamspace's owner) clicks First test passed: start charging, which writes one
    money.charging {on: true}; then records a £60.00 bank transfer on the invoice with Record a payment, which goes to
    the hub (the hub writes the payment and its fee line, the page writes no ledger lines itself). The invoice shows
    part paid. Nassar, a member, gets neither control."""
    H = money_hub()
    H["docs"].append({"doc_id": "d-inv", "event": tev("nassar", "invoice.create", "INV-3", {"id": "INV-3", "teamspace": "TS-pilot", "client": "Acme Offices", "currency": "GBP",
                      "lines": [{"desc": "Survey", "qty": 1, "unit": 12000}], "total": 12000}, 10)})
    p = await open_teams_hub(b, H, "Morami49", True)
    await to_money(p)
    await p.click("#monCharge"); await p.wait_for_timeout(700)
    ch = [x["event"] for x in H["posts"] if x["event"]["kind"] == "money.charging"]
    state = await p.inner_text("#monChargeState")
    await p.fill("[data-recamt=INV-3]", "60"); await p.select_option("[data-recmeth=INV-3]", "recorded_bank_transfer")
    await p.click("[data-invrec=INV-3]"); await p.wait_for_timeout(900)
    rec = [x for x in H.get("money_posts", []) if x["path"].endswith("/record")]
    status = await p.inner_text("[data-invoice=INV-3] [data-status]")
    page_ledger_writes = [x["event"]["kind"] for x in H["posts"] if x["event"]["kind"] in ("payment.received", "fee.charged", "refund")]
    n = await open_teams_hub(b, H, "nassar", False)
    await to_money(n)
    no_controls = await n.locator("#monCharge, [data-invrec], #monAcctSave").count() == 0
    ok = (len(ch) == 1 and ch[0]["item"] == "TS-pilot" and ch[0]["body"] == {"teamspace": "TS-pilot", "on": True, "note": "first test passed"} and "Charging started" in state
          and len(rec) == 1 and rec[0]["body"] == {"invoice": "INV-3", "amount": 6000, "method": "recorded_bank_transfer", "ref": ""} and status == "part paid"
          and not page_ledger_writes and no_controls and not (p.errors + n.errors))
    return ok, (f"charging writes={[c['body'] for c in ch]}, state={state.strip()[:30]!r}, record asked={[r['body'] for r in rec]}, invoice={status}, "
                f"ledger lines written by the page={page_ledger_writes}, no controls for Nassar={no_controls}, errors={(p.errors + n.errors)[:1]}")


SCENARIOS = [s01_tired_misclick, s02_undo, s03_stable_codes, s04_past_view_lock, s05_branch_awareness, s06_view_only_client,
             s07_names, s08_long_history, s09_ai_relay, s10_keyboard_list, s11_offline_capture, s12_member_rights,
             s13_two_people_at_once, s14_phone, s15_undo_old_status, s16_overwhelm, s17_disagreement, s18_clock_skew, s19_private_area,
             s20_addresses, s21_money_settings, s22_duplicate_id, s23_same_order_everywhere,
             s24_hub_sync, s25_more_than_1000, s26_hub_not_connected, s27_read_on_open, s28_push_after_clean_runs, s29_runs_timeline, s30_builder_pipeline, s31_content_cycles, s32_private_files_and_views, s33_studio_edits_studio, s34_command_map, s35_history_words, s36_canvas, s37_classic_map_fallback, s38_runnable_steps, s39_scheduled_steps, s40_point_mode,
             s41_multi_point, s42_show_record_save, s43_show_pause, s44_show_replay, s45_my_queue,
             s46_live_session_stream, s47_live_browser_speech_opt_in, s48_live_member_lines,
             s49_show_pause_clock, s50_show_states, s51_show_marks_follow_canvas,
             s52_live_connector_reply_in_seconds, s53_live_states,
             s54_sign_out_switch_account, s55_nav_collapsed_expanded, s56_sections_reach_views, s57_esc_touch_keyboard, s58_classic_tabs,
             s59_dev_mode_proposes, s60_profile_new_window, s61_profile_strip_shown, s62_write_carries_profile, s63_refused_write_shows_message,
             s64_teamspace_create, s65_teamspace_invite, s66_guest_cant_see_unshared, s67_teamspace_export,
             s68_owner_opens_created_teamspace, s69_support_access,
             s70_usage_bars, s71_usage_notice_in_queue, s72_limits_change_is_a_proposal, s73_run_refused_at_limit,
             s74_money_create_invoice, s75_money_ledger_and_nodach_net, s76_money_card_link_test_mode, s77_money_charging_and_recorded_payment,
             s78_money_lost_webhook_found]

# ---------------------------------------------------------------- B-teamspace-graph: Open teamspace → its area of the graph
async def open_teams_canvas(b, H, login, owner):
    """open_teams_hub with the canvas bundle served (/studio/vendor/...), as the real hub serves it."""
    p = await open_teams_hub(b, H, login, owner)

    async def vendor(route):
        # STUDIO_SLOW_CANVAS=3 serves the canvas module 3 s late, as a slow runner does (F-s92-back-flaky)
        if os.environ.get("STUDIO_SLOW_CANVAS"): await asyncio.sleep(float(os.environ["STUDIO_SLOW_CANVAS"]))
        f = VENDOR / route.request.url.split("?")[0].rsplit("/", 1)[-1]
        if f.exists():
            return await route.fulfill(body=f.read_bytes(), content_type="text/javascript" if f.suffix == ".js" else "text/css")
        return await route.fulfill(status=404, body="")
    await p.ctx.route("http://hub.test/studio/vendor/**", vendor)
    await p.reload(); await p.wait_for_timeout(1200)
    await p.wait_for_function("!!window.NodachCanvas", timeout=20000)
    return p


async def canvas_ids(p):
    return await p.evaluate("[...document.querySelectorAll('#canvas .react-flow__node')].map(n => n.dataset.id)")


async def click_node(p, cid):
    await p.locator(f'.react-flow__node[data-id="{cid}"]').click(); await p.wait_for_timeout(450)


async def s82_ids_only_for_others(b):
    """117b a: Nassar has a teamspace Nowed, the hub owner, isn't in. Under Other teamspaces on this hub Nowed sees its
    id and not its name, and the name is nowhere on his page; once he opens support access, its name shows."""
    H = team_hub(); H["filter"] = True
    n = await open_teams_hub(b, H, "nassar", False)
    ts = await make_space(n, "Insydr internal")
    o = await open_teams_hub(b, H, "Morami49", True)
    await to_spaces(o); await o.wait_for_timeout(300)
    others = await o.inner_text("#tsOthers")
    nowhere = await o.evaluate("!document.body.innerText.includes('Insydr internal') && !JSON.stringify(S.tsDir).includes('Insydr internal') && !JSON.stringify(S.events).includes('Insydr internal')")
    says_ids = "only their ids" in others
    await o.click(f"[data-tssupport='{ts}']"); await o.fill(f"[data-tssupwhy='{ts}']", "Nassar asked for help"); await o.click(f"[data-tssupgo='{ts}']"); await o.wait_for_timeout(900)
    await o.click("#tsBack"); await o.wait_for_timeout(300)
    named = "Insydr internal" in await o.inner_text("#tsOthers")
    ok = ts in others and "Insydr internal" not in others and nowhere and says_ids and named and not (n.errors + o.errors)
    return ok, (f"listed={others.strip()[:80]!r}, name nowhere on his page={nowhere}, says ids only={says_ids}, named after support access={named}, errors={(n.errors + o.errors)[:1]}")


SCENARIOS += [s82_ids_only_for_others]   # s78-s81 tested the teamspace map of #79, replaced by W1 (s93-s96)


# ---------------------------------------------------------------- BQ-slice-home-insydr U2: one map you travel
async def shot(p, name):
    """G-review-visible: STUDIO_SHOTS=1 saves a screenshot of this moment to <OUT>/shots/<name>.png for the PR."""
    if os.environ.get("STUDIO_SHOTS"):
        (OUT / "shots").mkdir(parents=True, exist_ok=True); await p.screenshot(path=str(OUT / "shots" / f"{name}.png"))


async def world_ids(p):
    """Places on the map: systems, planets and nodes (not cluster frames, not W1b control nodes)."""
    return sorted(i for i in await canvas_ids(p) if not i.startswith("cl:") and not i.startswith("ctl:"))


async def open_ctl(p, cid):
    """W1b: click a control node so it grows open; returns its text."""
    await click_node(p, cid); await p.wait_for_timeout(400)
    return await p.inner_text(f'[data-ctl="{cid}"]')


async def act(p, cid, name, wait=700):
    await p.click(f'[data-ctl="{cid}"] [data-act="{name}"]'); await p.wait_for_timeout(wait)


async def s90_galaxy_travel_as_owner(b):
    """U2 (S1): Nowed opens the map and clicks Galaxy. He sees two systems, Home and his Insydr pilot, each drawn as a
    cluster of planets. He clicks Insydr and flies in: Members, Money and Ideas around the star. He lands on Ideas,
    opens Plan (its own panel), and the bar reads Galaxy > Insydr pilot > Ideas > the node. Galaxy in the bar takes
    him back out. Set to a moment before the teamspace existed, the galaxy has only Home. Nothing is written."""
    H = team_hub(); p, n, ts, ids = await seeded_space(b, H)
    o = await open_teams_canvas(b, H, "Morami49", True)
    await nav_open(o); await o.click("#sections [data-s=private]"); await o.wait_for_timeout(300)
    posts0 = len(H["posts"])
    await o.click("#worldGo"); await o.wait_for_selector('.react-flow__node[data-id="sys:home"]', timeout=8000); await o.wait_for_timeout(400)
    galaxy = await world_ids(o)
    systems = sorted(i for i in galaxy if i.startswith("sys:"))
    clusters = sorted(i for i in await canvas_ids(o) if i.startswith("cl:"))
    await shot(o, "s90-1-galaxy")
    await click_node(o, f"sys:{ts}"); await o.wait_for_timeout(700)
    system = await world_ids(o)
    await shot(o, "s90-2-system")
    await click_node(o, f"pl:{ts}:t:idea"); await o.wait_for_timeout(700)
    planet = await world_ids(o)
    await click_node(o, ids["Plan"]); await o.wait_for_timeout(400)
    crumbs = await o.inner_text("#worldCrumbs")
    await shot(o, "s90-3-planet-node")
    panel = await o.evaluate("S.sel")
    await o.click('#worldCrumbs [data-wgo=""]'); await o.wait_for_timeout(700)
    back = sorted(i for i in await world_ids(o) if i.startswith("sys:"))
    await o.evaluate("S.asof = '2000-01-01T00:00:00.000Z'; refresh();"); await o.wait_for_timeout(500)
    past = sorted(i for i in await world_ids(o) if i.startswith("sys:"))
    await o.evaluate("S.asof = null; refresh();"); await o.wait_for_timeout(300)
    whole = await o.evaluate("!document.querySelector('#worldLeave') && !!document.querySelector('#worldBar')")   # no Whole graph (201)
    ok = (systems == sorted(["sys:home", f"sys:{ts}"]) and clusters == sorted(["cl:home", f"cl:{ts}"])
          and set(system) == {f"sys:{ts}", f"pl:{ts}:members", f"pl:{ts}:roles", f"pl:{ts}:money", f"pl:{ts}:t:idea"}
          and set(planet) == {ids["Plan"], ids["Quote"]} and panel == ids["Plan"]
          and all(x in crumbs for x in ("Galaxy", "Insydr pilot", "Ideas", ids["Plan"])) and back == systems and past == ["sys:home"]
          and whole and len(H["posts"]) == posts0 and not (p.errors + n.errors + o.errors))
    return ok, (f"systems={systems}, clusters={clusters}, system={system}, planet={planet}, panel={panel}, crumbs={crumbs!r}, "
                f"back out={back}, as of 2000={past}, no Whole graph button={whole}, writes={len(H['posts']) - posts0}, errors={(p.errors + n.errors + o.errors)[:1]}")


async def s91_insydr_member_sees_only_insydr(b):
    """U1 + U2 (S2): an Insydr member signs in to a hub that filters reads like the real one. Nowed's home and
    Nassar's own teamspace exist on the same hub. In the galaxy the member sees one system, Insydr pilot, with its
    nodes; there is no Home system and the other teamspace's name is nowhere on the page. Nowed, on the same hub, sees
    Home and Insydr pilot, and not Nassar's teamspace (he isn't in it)."""
    H = team_hub(); H["strict"] = True; H["filter"] = True
    p = await open_teams_hub(b, H, "Morami49", True)
    ts = await make_space(p, "Insydr pilot")
    await p.fill("#tsNodeTitle", "Plan"); await p.click("#tsAddNode"); await p.wait_for_timeout(350)
    await p.fill("#tsInvProf", "P-insydr-tester"); await p.select_option("#tsInvRole", "member"); await p.click("#tsInvite"); await p.wait_for_timeout(350)
    n = await open_teams_hub(b, H, "nassar", False)
    other = await make_space(n, "Other venture")
    m = await open_teams_canvas(b, H, "insydr-tester", False)
    await to_spaces(m); await open_ctl(m, f"ctl:inv:{ts}"); await act(m, f"ctl:inv:{ts}", "join", 900)   # W1b: the invitation is a node on the Galaxy; joining flies in
    await m.locator('#worldCrumbs [data-wgo=""]').click(); await m.wait_for_selector(f'.react-flow__node[data-id="sys:{ts}"]', timeout=8000); await m.wait_for_timeout(400)
    seen = sorted(i for i in await world_ids(m) if i.startswith("sys:"))
    await shot(m, "s91-1-member-galaxy")
    hidden = await m.evaluate("!document.body.innerText.includes('Other venture') && !JSON.stringify(S.events).includes('Other venture') && ![...F.items.keys()].some(k => k.startsWith('D-'))")
    await click_node(m, f"sys:{ts}"); await m.wait_for_timeout(600)
    planets = await world_ids(m)
    await shot(m, "s91-2-member-system")
    o = await open_teams_canvas(b, H, "Morami49", True)
    await nav_open(o); await o.click("#sections [data-s=private]"); await o.wait_for_timeout(300)
    await o.click("#worldGo"); await o.wait_for_selector('.react-flow__node[data-id="sys:home"]', timeout=8000); await o.wait_for_timeout(400)
    nowed = sorted(i for i in await world_ids(o) if i.startswith("sys:"))
    await shot(o, "s91-3-owner-galaxy")
    ok = (seen == [f"sys:{ts}"] and hidden and f"pl:{ts}:t:idea" in planets and f"pl:{ts}:money" in planets
          and nowed == sorted(["sys:home", f"sys:{ts}"]) and f"sys:{other}" not in nowed and not (p.errors + n.errors + m.errors + o.errors))
    return ok, (f"member sees={seen}, home and other teamspace hidden={hidden}, member's planets={planets}, Nowed sees={nowed}, "
                f"errors={(p.errors + n.errors + m.errors + o.errors)[:1]}")


SCENARIOS += [s90_galaxy_travel_as_owner, s91_insydr_member_sees_only_insydr]

# ---------------------------------------------------------------- PLAN-world-ui W0: the map is a place you're in
async def settle(p, cond, at_least, timeout=15000):
    """Wait until cond holds in the page (up to timeout ms, then carry on so the check reports what it saw), but never
    less than at_least ms, so a step that passed before still gives the page the same time to settle."""
    t0 = time.monotonic()
    try: await p.wait_for_function(cond, timeout=timeout)
    except Exception: pass
    left = at_least - (time.monotonic() - t0) * 1000
    if left > 0: await p.wait_for_timeout(left)


async def s92_galaxy_is_home_and_places_have_links(b):
    """W0: with no choice saved, the map opens on the Galaxy. Each place Nowed flies to gets an address (#/system,
    #/system/planet, #/system/planet/node); Back goes to where he was, reload keeps him there, and a pasted link to a
    node opens at that node with its panel. An item address (#id) flies to where the node lives. With nothing selected
    Tab reaches each node on the map and Enter goes there (W1b: no side panel). There is no Whole graph
    (R-261125-201): Galaxy in the bar goes back out, and a Whole graph choice saved before is ignored."""
    H = team_hub(); p, n, ts, ids = await seeded_space(b, H)
    o = await open_teams_canvas(b, H, "Morami49", True)
    await o.evaluate("localStorage.removeItem('studio.test.wholeGraph'); localStorage.setItem('studio.view', 'map')")
    await o.reload(); await o.wait_for_function("!!window.NodachCanvas", timeout=20000)
    await o.wait_for_selector('.react-flow__node[data-id="sys:home"]', timeout=10000); await o.wait_for_timeout(500)
    first = await o.evaluate("({hash: location.hash, bar: !!document.querySelector('#worldBar')})")
    here = await o.locator(f'.react-flow__node[data-id="sys:{ts}"]').all_text_contents()
    await shot(o, "s92-1-opens-on-galaxy")
    await o.locator(f'.react-flow__node[data-id="sys:{ts}"]').focus(); await o.keyboard.press("Enter")
    await settle(o, f"location.hash === {json.dumps('#/' + ts)}", 700)
    by_keys = await o.evaluate("location.hash")
    await shot(o, "s92-2-keyboard-flies-to-system")
    await click_node(o, f"pl:{ts}:t:idea"); await o.wait_for_timeout(600)
    await click_node(o, ids["Plan"]); await o.wait_for_timeout(500)
    deep = await o.evaluate("location.hash")
    await shot(o, "s92-3-address-deepens-to-node")
    # Back is asynchronous (hashchange, then the canvas redraws): wait for the address rather than a fixed pause, which
    # made this scenario fail now and then in CI and silently skip production deploys (AUD-process-261127, 29 Nov)
    async def back_to(want):
        await o.go_back()
        try: await o.wait_for_function(f"location.hash === {json.dumps(want)}", timeout=5000)
        except Exception: pass
        await o.wait_for_timeout(400)
    await back_to(f"#/{ts}/idea")
    back1 = await o.evaluate("({hash: location.hash, node: S.world && S.world.node, sel: S.sel})")
    await back_to(f"#/{ts}")
    back2 = await o.evaluate("location.hash")
    await shot(o, "s92-4-back-twice-to-system")
    # F-s92-back-flaky: a reload and a pasted link are full page loads; on a slow runner the canvas module and the data
    # land later than the fixed 2.6-2.8 s this used to wait, so wait for the place itself (the page now waits for both)
    await o.reload(); await settle(o, f"!!S.world && S.world.sys === {json.dumps(ts)}", 2600)
    kept = await o.evaluate("({hash: location.hash, sys: S.world && S.world.sys})")
    await o.goto(f"http://hub.test/studio#/{ts}/idea/{ids['Plan']}")
    await settle(o, f"S.sel === {json.dumps(ids['Plan'])} && (document.querySelector('#worldCrumbs') || {{}}).innerText?.includes('Ideas')", 2800)
    pasted = await o.evaluate("({sel: S.sel, crumbs: (document.querySelector('#worldCrumbs') || {}).innerText || ''})")
    await shot(o, "s92-5-pasted-link-opens-node")
    await o.locator('#worldCrumbs [data-wgo=""]').click(); await o.wait_for_timeout(600)
    await o.evaluate(f"location.hash = {json.dumps('#' + ids['Quote'])}"); await o.wait_for_timeout(900)
    item = await o.evaluate("({sel: S.sel, sys: S.world && S.world.sys, planet: S.world && S.world.planet})")
    await o.locator('#worldCrumbs [data-wgo=""]').click(); await o.wait_for_timeout(600)
    again = await o.evaluate("!!S.world && !S.world.sys && location.hash === '#/'")
    await o.evaluate("localStorage.setItem('studio.map.lens', 'graph')"); await o.reload(); await o.wait_for_timeout(2600)
    graph = await o.evaluate("!!S.world && !!document.querySelector('#worldBar') && !document.querySelector('#worldLeave')"
                             " && ![...document.querySelectorAll('button')].some(x => /whole graph/i.test(x.textContent))")
    await shot(o, "s92-6-no-whole-graph")
    ok = (first == {"hash": "#/", "bar": True} and any("Insydr pilot" in x for x in here) and by_keys == f"#/{ts}"
          and deep == f"#/{ts}/idea/{ids['Plan']}" and back1["hash"] == f"#/{ts}/idea" and not back1["node"] and not back1["sel"]
          and back2 == f"#/{ts}" and kept == {"hash": f"#/{ts}", "sys": ts}
          and pasted["sel"] == ids["Plan"] and "Ideas" in pasted["crumbs"]
          and item == {"sel": ids["Quote"], "sys": ts, "planet": "t:idea"} and again and graph and not (p.errors + n.errors + o.errors))
    return ok, (f"first={first}, here={here[:3]}, keyboard Enter -> {by_keys}, deep={deep}, back={back1}, back again={back2}, reload kept={kept}, "
                f"pasted link={pasted}, #item={item}, back to galaxy={again}, old Whole graph choice ignored={graph}, errors={(p.errors + n.errors + o.errors)[:1]}")


SCENARIOS += [s92_galaxy_is_home_and_places_have_links]


# ---------------------------------------------------------------- PLAN-world-ui W1 + W1b: teamspaces are systems, controls are nodes
async def to_teams_galaxy(p):
    """Teamspaces in the bar: with the map loaded, that is the Galaxy (W1)."""
    await nav_open(p); await p.click("#sections [data-s=teams]"); await p.wait_for_timeout(150)
    await p.click("#subnav [data-sv=spaces]"); await p.wait_for_timeout(800)


async def fly_to_system(p, ts):
    await to_teams_galaxy(p)
    await click_node(p, f"sys:{ts}"); await p.wait_for_timeout(800)


async def no_panel(p):
    return await p.evaluate("document.querySelector('main').classList.contains('nopanel') && getComputedStyle(document.querySelector('#inspector')).display === 'none'")


async def s93_teamspaces_is_the_galaxy(b):
    """W1 + W1b (205c c): Nowed clicks Teamspaces. The Galaxy opens with Teamspaces lit in the bar, and there is no
    side panel. A dashed + New teamspace node sits beside the systems; he clicks it, it grows open, he types Insydr
    pilot and clicks Create. The teamspace and its Money rules node are written as before and he flies to the new
    system (#/<id>). Dashed + Invite, + Add node and + Share nodes sit beside it. He clicks the star: it grows open
    with that he is owner, Export teamspace and the support log. Galaxy in the bar shows it next to Home."""
    H = team_hub(); o = await open_teams_canvas(b, H, "Morami49", True)
    await to_teams_galaxy(o)
    first = await o.evaluate("({view: S.view, sys: S.world && S.world.sys, lit: document.querySelector('#subnav [data-sv=spaces]').getAttribute('aria-current'),"
                             " section: S.section, page: !document.querySelector('#v-spaces').hidden, hash: location.hash})")
    panel_gone = await no_panel(o)
    await shot(o, "s93-1-teamspaces-opens-galaxy")
    card = await open_ctl(o, "ctl:new")
    await shot(o, "s93-2-new-teamspace-node-open")
    await o.fill("#wcLabel", "Insydr pilot"); await act(o, "ctl:new", "create", 1300)
    kinds = [x["event"]["kind"] for x in H["posts"]]
    ts = next((x["event"]["item"] for x in H["posts"] if x["event"]["kind"] == "teamspace.create"), None)
    at = await o.evaluate("({sys: S.world && S.world.sys, planet: S.world && S.world.planet, hash: location.hash})")
    ids = await canvas_ids(o)
    star = await open_ctl(o, f"sys:{ts}")
    star_ok = "You are owner here" in star and await o.locator(f'[data-ctl="sys:{ts}"] [data-act="export"]').count() == 1 and "Support access log" in star
    still_no_panel = await no_panel(o)
    await shot(o, "s93-3-star-open-with-controls")
    await o.locator('#worldCrumbs [data-wgo=""]').click(); await o.wait_for_timeout(700)
    systems = sorted(i for i in await world_ids(o) if i.startswith("sys:"))
    ok = (first == {"view": "map", "sys": None, "lit": "true", "section": "teams", "page": False, "hash": "#/"} and panel_gone and "Create" in card
          and kinds == ["teamspace.create", "item.create"] and at == {"sys": ts, "planet": None, "hash": f"#/{ts}"}
          and {f"sys:{ts}", f"pl:{ts}:members", f"pl:{ts}:money", "ctl:invite", "ctl:node", "ctl:step", "ctl:share"} <= set(ids) and "ctl:money" not in ids
          and star_ok and still_no_panel and systems == sorted(["sys:home", f"sys:{ts}"]) and not o.errors)
    return ok, (f"first={first}, no side panel={panel_gone}, new node card={card.strip()[:40]!r}, writes={kinds}, landed at={at}, on map={sorted(ids)}, "
                f"star controls={star_ok}, still no panel={still_no_panel}, galaxy={systems}, errors={o.errors[:1]}")


async def s94_member_roles_on_the_node(b):
    """W1b: in Insydr pilot Nowed opens + Invite and half types a name; the map redraws and what he typed is still
    there. He lands on Members and clicks Nassar: the node grows open with Nassar's role (guest) and Change role, and
    the address names it. He makes him a member; the node now says member. Nassar, a guest, opening his own node
    sees his role and no controls. Esc closes an open node."""
    H = team_hub(); p, n, ts, ids = await seeded_space(b, H)
    o = await open_teams_canvas(b, H, "Morami49", True)
    await fly_to_system(o, ts)
    await open_ctl(o, "ctl:invite")
    await o.fill("#wcInvProf", "P-half-typed"); await o.evaluate("refreshView()"); await o.wait_for_timeout(400)
    kept = await o.input_value("#wcInvProf")
    await click_node(o, f"pl:{ts}:members"); await o.wait_for_timeout(600)
    card = await open_ctl(o, "prof:P-nassar")
    hash_ = await o.evaluate("location.hash")
    await shot(o, "s94-1-person-node-open")
    await o.select_option("#wcRole", "member"); await act(o, "prof:P-nassar", "role", 800)
    role_ev = [x["event"]["body"] for x in H["posts"] if x["event"]["kind"] == "member.role"]
    now = await o.evaluate(f"TEAMS.roleOf('nassar', {json.dumps(ts)})")
    shown = await o.inner_text("#wpRoleNow")
    await o.keyboard.press("Escape"); await o.wait_for_timeout(400)
    closed = await o.evaluate("S.worldOpen === null") and await o.locator("#wpRoleNow").count() == 0
    g = await open_teams_canvas(b, H, "nassar", False)
    await fly_to_system(g, ts)
    await click_node(g, f"pl:{ts}:members"); await g.wait_for_timeout(600)
    guest = await open_ctl(g, "prof:P-nassar")
    guest_none = await g.locator("#wcRole, [data-act=role], [data-act=remove]").count() == 0 and "Only owners change roles" in guest
    ok = (kept == "P-half-typed" and "PROFILE" in card and "guest" in card and hash_ == f"#/{ts}/members/prof%3AP-nassar"
          and role_ev == [{"teamspace": ts, "profile": "P-nassar", "role": "member"}] and now == "member" and shown == "member" and closed
          and guest_none and not (p.errors + n.errors + o.errors + g.errors))
    return ok, (f"typed kept={kept!r}, card={card.strip()[:60]!r}, address={hash_}, change={role_ev} -> {now} (shown {shown!r}), Esc closed={closed}, "
                f"guest sees none={guest_none}, errors={(p.errors + n.errors + o.errors + g.errors)[:1]}")


async def s95_invite_join_leave_on_the_galaxy(b):
    """W1b: Nowed creates Insydr pilot, adds Plan with + Add node and invites Nassar with + Invite. Nassar clicks
    Teamspaces: an invitation node is on his Galaxy. He opens it and clicks Join, and flies to the system, which has
    Plan (made before he joined). Later he opens the star and clicks Leave teamspace: he is back on the Galaxy and
    the system is gone from it."""
    H = team_hub(); o = await open_teams_canvas(b, H, "Morami49", True)
    await to_teams_galaxy(o); await open_ctl(o, "ctl:new"); await o.fill("#wcLabel", "Insydr pilot"); await act(o, "ctl:new", "create", 1300)
    ts = await o.evaluate("S.world.sys")
    await open_ctl(o, "ctl:node"); await o.fill("#wcNodeTitle", "Plan"); await act(o, "ctl:node", "addnode")
    await open_ctl(o, "ctl:invite"); await o.fill("#wcInvProf", "P-nassar"); await o.select_option("#wcInvRole", "member"); await act(o, "ctl:invite", "invite")
    n = await open_teams_canvas(b, H, "nassar", False)
    await to_teams_galaxy(n)
    before = sorted(i for i in await world_ids(n) if i.startswith("sys:"))
    inv = await open_ctl(n, f"ctl:inv:{ts}")
    await shot(n, "s95-1-invitation-node-on-galaxy")
    await act(n, f"ctl:inv:{ts}", "join", 1300)
    joined = await n.evaluate("({sys: S.world && S.world.sys, hash: location.hash, role: TEAMS.roleOf('nassar', S.world && S.world.sys)})")
    plan_seen = await n.evaluate("[...F.items.values()].some(i => i.title === 'Plan')")
    await shot(n, "s95-2-joined-system")
    await open_ctl(n, f"sys:{ts}"); await act(n, f"sys:{ts}", "leave", 1100)
    left = await n.evaluate("({sys: S.world && S.world.sys, hash: location.hash})")
    after = sorted(i for i in await world_ids(n) if i.startswith("sys:"))
    writes = [x["event"]["kind"] for x in H["posts"]]
    ok = (f"sys:{ts}" not in before and "Insydr pilot" in inv and joined == {"sys": ts, "hash": f"#/{ts}", "role": "member"} and plan_seen
          and left == {"sys": None, "hash": "#/"} and f"sys:{ts}" not in after
          and writes == ["teamspace.create", "item.create", "item.create", "member.invite", "member.join", "member.remove"] and not (o.errors + n.errors))
    return ok, (f"before={before}, invitation={inv.strip()[:50]!r}, joined={joined}, Plan seen={plan_seen}, left={left}, after={after}, writes={writes}, "
                f"errors={(o.errors + n.errors)[:1]}")


async def s96_support_access_from_the_galaxy(b):
    """W1b + 114b a: Nassar has a teamspace Nowed, the hub owner, isn't in. On Nowed's Galaxy it is a dim node named by
    its id only. He opens it, gives a reason and clicks Open with support access, and flies to its system, read only:
    the star says support access until when, and there are no + Invite, + Add node or + Share nodes, no Export and no
    Leave."""
    H = team_hub(); H["filter"] = True
    n = await open_teams_hub(b, H, "nassar", False)
    ts = await make_space(n, "Insydr internal")
    await n.fill("#tsNodeTitle", "Margins"); await n.click("#tsAddNode"); await n.wait_for_timeout(350)
    o = await open_teams_canvas(b, H, "Morami49", True)
    await to_teams_galaxy(o); await o.wait_for_timeout(600)
    card = await open_ctl(o, f"ctl:other:{ts}")
    listed = ts in card and "Insydr internal" not in await o.evaluate("document.body.innerText")
    await act(o, f"ctl:other:{ts}", "support", 300)
    asked = "Say why" in await o.inner_text(f'[data-ctl="ctl:other:{ts}"]')
    await o.fill(f"#wcWhy-{ts}", "Nassar asked for help with an import"); await act(o, f"ctl:other:{ts}", "support", 1600)
    sup = [x["event"]["body"] for x in H["posts"] if x["event"]["kind"] == "support.access"]
    at = await o.evaluate("location.hash")
    star = await open_ctl(o, f"sys:{ts}")
    ids = await canvas_ids(o)
    read_only = (not {"ctl:invite", "ctl:node", "ctl:step", "ctl:share", "ctl:money"} & set(ids) and await o.locator("[data-act=export], [data-act=leave]").count() == 0
                 and await o.locator("#tsSupportNote").count() == 1)
    margins = await o.evaluate("[...F.items.values()].some(i => i.title === 'Margins')")
    await shot(o, "s96-1-support-access-star")
    ok = (listed and asked and sup == [{"teamspace": ts, "reason": "Nassar asked for help with an import"}] and at == f"#/{ts}"
          and "Support access until" in star and read_only and margins and not (n.errors + o.errors))
    return ok, (f"listed by id={listed}, reason asked={asked}, events={sup}, at={at}, star={star.strip()[:70]!r}, read only={read_only}, "
                f"Margins readable={margins}, errors={(n.errors + o.errors)[:1]}")


SCENARIOS += [s93_teamspaces_is_the_galaxy, s94_member_roles_on_the_node, s95_invite_join_leave_on_the_galaxy, s96_support_access_from_the_galaxy]


# ---------------------------------------------------------------- Friday onboarding: an email account (F-email-author)
async def s97_email_account_joins_and_writes(b):
    """Nassar signs in by email link (his work address isn't a Google account), so the hub names him email:e-<hash>
    and keys him as github:e-<hash> internally. Nowed invites P-e-<hash> to Insydr pilot. Nassar clicks Teamspaces,
    sees the invitation node, joins, and adds a node in the teamspace. Every write he makes is authored the way the
    hub checks (github:<login>), so none is refused."""
    H = team_hub(); H["authors"] = True
    nassar = "e-48c506ac9edcd4f7"
    o = await open_teams_canvas(b, H, "Morami49", True)
    await to_teams_galaxy(o); await open_ctl(o, "ctl:new"); await o.fill("#wcLabel", "Insydr pilot"); await act(o, "ctl:new", "create", 1300)
    ts = await o.evaluate("S.world.sys")
    await open_ctl(o, "ctl:invite"); await o.fill("#wcInvProf", f"P-{nassar}"); await o.select_option("#wcInvRole", "member"); await act(o, "ctl:invite", "invite")
    n = await open_teams_canvas(b, H, nassar, False)
    await to_teams_galaxy(n)
    who = await n.evaluate("({me: S.me, login: myLogin()})")
    seen = await n.locator(f'.react-flow__node[data-id="ctl:inv:{ts}"]').count() == 1
    await shot(n, "s97-1-email-account-invitation")
    joined = None
    if seen:
        await open_ctl(n, f"ctl:inv:{ts}"); await act(n, f"ctl:inv:{ts}", "join", 1300)
        joined = await n.evaluate(f"TEAMS.roleOf(myLogin(), {json.dumps(ts)})")
        if joined:
            await open_ctl(n, "ctl:node"); await n.fill("#wcNodeTitle", "Insydr intake form"); await act(n, "ctl:node", "addnode")
    mine = [x["event"] for x in H["posts"] if (x["event"].get("author") or {}).get("id", "").endswith(nassar)]
    await shot(n, "s97-2-email-account-joined")
    ok = (who == {"me": f"github:{nassar}", "login": nassar} and seen and joined == "member" and not H["refused"]
          and [e["kind"] for e in mine] == ["member.join", "item.create"] and all(e["author"]["id"] == f"github:{nassar}" for e in mine)
          and not (o.errors + n.errors))
    return ok, (f"who={who}, invitation seen={seen}, joined as={joined}, his writes={[(e['kind'], e['author']['id']) for e in mine]}, refused={H['refused']}, "
                f"errors={(o.errors + n.errors)[:1]}")


SCENARIOS += [s97_email_account_joins_and_writes]



# ---------------------------------------------------------------- W1c (208b c): map work in a teamspace, detail as a node card
async def s98_map_a_project_and_plan_a_step(b):
    """Friday with Nassar: Insydr pilot has its six stages on the Stories planet, linked in order. Nassar (an email
    account, member) lands on Stories and sees them with their links. He opens + Node, adds 'Order: lighting' as a
    Lead linked under 4 · Procurement. He drags from 2 · Costing's right dot to 6 · Close-out and picks 'relates to'.
    He opens + Step, plans 'Fetch from a source: supplier delivery dates' under 4 · Procurement; it lands on a new
    Automation planet. He clicks 4 · Procurement: its detail opens inside the node (no side panel), he comments there,
    and Esc closes the card."""
    H = team_hub(); H["authors"] = True
    nassar = "e-48c506ac9edcd4f7"
    o = await open_teams_canvas(b, H, "Morami49", True)
    await to_teams_galaxy(o); await open_ctl(o, "ctl:new"); await o.fill("#wcLabel", "Insydr pilot"); await act(o, "ctl:new", "create", 1300)
    ts = await o.evaluate("S.world.sys")
    stages = ["1 · Opportunity", "2 · Costing", "3 · Project won", "4 · Procurement", "5 · Deliver and install", "6 · Close-out"]
    for i, t in enumerate(stages):
        nxt = [f"IP-stage-{i + 2}"] if i < 5 else []
        await o.evaluate(f"write('item.create', null, {{id: 'IP-stage-{i + 1}', type: 'story', title: {json.dumps(t)}, status: 'open', teamspace: {json.dumps(ts)}, refs: {json.dumps(nxt)}}})")
        await o.wait_for_timeout(120)
    await open_ctl(o, "ctl:invite"); await o.fill("#wcInvProf", f"P-{nassar}"); await o.select_option("#wcInvRole", "member"); await act(o, "ctl:invite", "invite")
    n = await open_teams_canvas(b, H, nassar, False)
    await to_teams_galaxy(n); await open_ctl(n, f"ctl:inv:{ts}"); await act(n, f"ctl:inv:{ts}", "join", 1300)
    await click_node(n, f"pl:{ts}:t:story"); await n.wait_for_timeout(800)
    on = await world_ids(n)
    edges = await n.evaluate("[...document.querySelectorAll('#canvas .react-flow__edge')].length")
    await shot(n, "s98-1-six-stages")
    await open_ctl(n, "ctl:node"); await n.fill("#wcNodeTitle", "Order: lighting"); await n.select_option("#wcNodeType", "lead")
    await n.select_option("#wcNodeLink", "IP-stage-4"); await act(n, "ctl:node", "addnode", 900)
    made = next((x["event"] for x in H["posts"] if x["event"]["kind"] == "item.create" and x["event"]["body"].get("title") == "Order: lighting"), {})
    # drag to link: from Costing's right dot to Close-out's left dot, then pick the link type
    # 309c a: the stages now lay out as one row in their order, wider than the window after + Node: fit the view first
    await n.locator(".react-flow__controls-fitview").click(); await n.wait_for_timeout(500)
    src = n.locator('.react-flow__node[data-id="IP-stage-2"] .react-flow__handle-right'); dst = n.locator('.react-flow__node[data-id="IP-stage-6"] .react-flow__handle-left')
    a, z = await src.bounding_box(), await dst.bounding_box()
    await n.mouse.move(a["x"] + a["width"] / 2, a["y"] + a["height"] / 2); await n.mouse.down()
    await n.mouse.move(z["x"] + z["width"] / 2, z["y"] + z["height"] / 2, steps=12)
    await n.mouse.up(); await n.wait_for_timeout(400)
    picker = await n.locator(".nd-pick").count() == 1
    if picker: await n.locator(".nd-pick button", has_text="relates to").click(); await n.wait_for_timeout(700)
    link = [x["event"] for x in H["posts"] if x["event"]["kind"] == "link" and x["event"].get("item") == "IP-stage-2"]
    await open_ctl(n, "ctl:step"); await n.select_option("#wcStepKind", "fetch"); await n.fill("#wcStepWhat", "supplier delivery dates")
    await n.select_option("#wcStepLink", "IP-stage-4"); await act(n, "ctl:step", "addstep", 900)
    step = next((x["event"] for x in H["posts"] if x["event"]["kind"] == "item.create" and (x["event"]["body"].get("meta") or {}).get("step")), {})
    auto = await n.evaluate(f"!!document.querySelector('.react-flow__node[data-id=\"pl:{ts}:steps\"]') || worldPlanets(worldModel().find(x => x.id === {json.dumps(ts)})).some(p => p.key === 'steps')")
    await click_node(n, "IP-stage-4"); await n.wait_for_timeout(700)
    card = await n.evaluate("({inCard: !!document.querySelector('[data-ctl=\"IP-stage-4\"] [data-host] #insp'), panel: getComputedStyle(document.querySelector('#inspector')).display,"
                            " title: (document.querySelector('[data-ctl=\"IP-stage-4\"] #insp h2') || {}).innerText || ''})")
    await shot(n, "s98-2-node-card-open")
    await n.fill("#reply", "Lighting order chased on Tuesday"); await n.click("#sendAnswer"); await n.wait_for_timeout(600)
    comment = [x["event"] for x in H["posts"] if x["event"]["kind"] == "comment" and x["event"].get("item") == "IP-stage-4"]
    await n.keyboard.press("Escape"); await n.wait_for_timeout(500)
    closed = await n.evaluate("S.sel === null && !document.querySelector('[data-ctl=\"IP-stage-4\"]') && document.querySelector('#inspector').contains(document.querySelector('#insp'))")
    ok = ({f"IP-stage-{i}" for i in range(1, 7)} <= set(on) and edges >= 5
          and made.get("body", {}).get("type") == "lead" and made["body"].get("refs") == ["IP-stage-4"] and made["body"].get("teamspace") == ts
          and picker and link and link[-1]["body"] == {"refs": ["IP-stage-6"], "rel": "relates"}
          and step.get("body", {}).get("meta") == {"step": "fetch", "planned": True} and step["body"].get("refs") == ["IP-stage-4"] and auto
          and card == {"inCard": True, "panel": "none", "title": "4 · Procurement"} and len(comment) == 1 and closed
          and not H["refused"] and not (o.errors + n.errors))
    return ok, (f"stages on planet={sorted(x for x in on if x.startswith('IP-'))}, edges={edges}, new node={made.get('body', {}).get('type')} refs={made.get('body', {}).get('refs')}, "
                f"picker={picker}, link={link[-1]['body'] if link else None}, step={step.get('body', {}).get('meta')} automation planet={auto}, card={card}, "
                f"comment={len(comment)}, Esc closed={closed}, refused={H['refused']}, errors={(o.errors + n.errors)[:1]}")


SCENARIOS += [s98_map_a_project_and_plan_a_step]


# ---------------------------------------------------------------- BQ-access-model step 2: the Roles planet
async def s99_roles_planet(b):
    """BQ-access-model step 2: in Insydr pilot Nowed lands on the Roles planet: Owner, Member, Guest and Everyone are
    nodes, highest first. He opens + Role, names it Steward at place 50 with Invite people and Manage roles, and
    creates it; he opens Steward and gives it to Nassar (a guest). With + Override he lets Everyone read Plan. Nassar
    now reads Plan, which he couldn't before; on his Roles planet he can change Guest (below him) but not Steward
    (his own highest), and he can't give switches he doesn't hold."""
    H = team_hub(); p, n, ts, ids = await seeded_space(b, H)
    plan = ids["Plan"]
    o = await open_teams_canvas(b, H, "Morami49", True)
    await fly_to_system(o, ts)
    planets = sorted(i for i in await world_ids(o) if i.startswith("pl:"))
    await click_node(o, f"pl:{ts}:roles"); await o.wait_for_timeout(600)
    order = [i for i in await canvas_ids(o) if i.startswith("role:")]
    await shot(o, "s99-1-roles-planet")
    owner_card = await open_ctl(o, "role:owner")
    await open_ctl(o, "ctl:role")
    await o.fill("#wcRoleName", "Steward"); await o.fill("#wcRolePos", "50")
    await o.check("#wcRoleSw-invite"); await o.check("#wcRoleSw-manage_roles")
    await o.evaluate("refreshView()"); await o.wait_for_timeout(400)   # what he ticked survives a redraw
    kept = await o.is_checked("#wcRoleSw-invite") and await o.is_checked("#wcRoleSw-manage_roles") and not await o.is_checked("#wcRoleSw-read")
    await act(o, "ctl:role", "rolecreate", 900)
    made = [x["event"]["body"] for x in H["posts"] if x["event"]["kind"] == "role.create"]
    card = await open_ctl(o, "role:steward")
    await shot(o, "s99-2-steward-card")
    await o.select_option("#wcR-steward-give", "P-nassar"); await act(o, "role:steward", "rolegive", 900)
    given = [x["event"]["body"] for x in H["posts"] if x["event"]["kind"] == "role.assign"]
    held = await o.evaluate(f"TEAMS.held('nassar', {json.dumps(ts)})")
    before = await n.evaluate(f"F.items.has({json.dumps(plan)})")
    await open_ctl(o, "ctl:override")
    await o.select_option("#wcOvRole", "everyone"); await o.select_option("#wcOvTarget", f"node:{plan}")
    await o.select_option("#wcOvEffect", "allow"); await o.select_option("#wcOvSwitch", "read")
    await act(o, "ctl:override", "override", 900)
    ov = [x["event"]["body"] for x in H["posts"] if x["event"]["kind"] == "override.set"]
    await o.keyboard.press("Escape"); await o.wait_for_timeout(400)
    ev_card = await open_ctl(o, "role:everyone")
    g = await open_teams_canvas(b, H, "nassar", False)
    reads_plan = await g.evaluate(f"F.items.has({json.dumps(plan)})")
    await fly_to_system(g, ts); await click_node(g, f"pl:{ts}:roles"); await g.wait_for_timeout(600)
    g_ids = await canvas_ids(g)
    st = await open_ctl(g, "role:steward")
    await g.keyboard.press("Escape"); await g.wait_for_timeout(400)
    gu = await open_ctl(g, "role:guest")
    gu_save = await g.locator('[data-ctl="role:guest"] [data-act="rolesave"]').count() == 1
    no_money = await g.is_disabled("#wcR-guest-money") and not await g.is_disabled("#wcR-guest-invite")
    await shot(g, "s99-3-nassar-roles")
    ok = (f"pl:{ts}:roles" in planets and order == ["role:owner", "role:member", "role:guest", "role:everyone"]
          and "Every switch" in owner_card and kept
          and made == [{"teamspace": ts, "role": "steward", "name": "Steward", "switches": ["invite", "manage_roles"], "hidden": False, "position": 50}]
          and "Nobody holds it yet" in card and given == [{"teamspace": ts, "role": "steward", "profile": "P-nassar", "on": True}]
          and "steward" in held and not before
          and ov == [{"teamspace": ts, "target": f"node:{plan}", "role": "everyone", "allow": ["read"], "deny": []}]
          and "allows Read" in ev_card and reads_plan
          and "ctl:role" in g_ids and "ranked at or above" in st and gu_save and no_money
          and not (p.errors + n.errors + o.errors + g.errors))
    return ok, (f"planets={planets}, order={order}, ticks kept={kept}, made={made}, given={given}, held={held}, plan before/after={before}/{reads_plan}, "
                f"override={ov}, nassar controls={'ctl:role' in g_ids}, steward locked={'ranked at or above' in st}, guest editable={gu_save}, "
                f"money off={no_money}, errors={(p.errors + n.errors + o.errors + g.errors)[:1]}")


SCENARIOS += [s99_roles_planet]


# ---------------------------------------------------------------- BQ-in-flight-briefs: Briefs and In flight
async def s100_brief_in_flight_pause_redirect(b):
    """BQ-in-flight-briefs: Nowed opens In flight in Foundry and writes a Brief for the agent Sam: goal, done means,
    may touch scripts/, low risk, a 2-hour budget, a deadline. Sam's session picks it up and reports what it did and
    why. Nowed sees Sam holding it and the report, redirects it ('only touch smoke_hub.py') and pauses it; the card
    then says Paused and offers Resume. Nassar, a member without Run agents, sees the Brief but no controls."""
    H = team_hub(); H["authors"] = True
    o = await open_teams_hub(b, H, "Morami49", True)
    ts = await make_space(o, "Foundry")
    for who in ("sam", "nassar"):
        await o.fill("#tsInvProf", f"P-{who}"); await o.select_option("#tsInvRole", "member"); await o.click("#tsInvite"); await o.wait_for_timeout(350)
        m = await open_teams_hub(b, H, who, False)
        await to_spaces(m); await m.click("#tsInvList [data-tsjoin]"); await m.wait_for_timeout(400)
    o = await open_teams_hub(b, H, "Morami49", True)
    await o.evaluate("show('flight')"); await o.wait_for_timeout(200)
    tab = await o.locator("#subnav [data-sv=flight]").count() == 1
    empty = "Nothing in flight" in await o.inner_text("#flightList")
    await o.click("#briefNew summary")
    await o.fill("#bfTitle", "Fix the deploy check"); await o.fill("#bfGoal", "The deploy check goes green")
    await o.fill("#bfDone", "RUNS-hub-deploy shows a pass"); await o.fill("#bfTouch", "scripts/")
    await o.fill("#bfHolder", "agent:sam"); await o.fill("#bfBudget", "2 hours"); await o.fill("#bfDeadline", "2026-11-28")
    await o.select_option("#bfSpace", ts)
    await shot(o, "s100-1-new-brief")
    await o.click("#bfCreate"); await o.wait_for_timeout(500)
    made = next((x["event"] for x in H["posts"] if x["event"]["kind"] == "item.create" and x["event"]["body"].get("type") == "brief"), {})
    bid = made.get("body", {}).get("id", "")
    # Sam's session picks it up (begin_answer with brief) and reports under it
    s = await open_teams_hub(b, H, "sam", False)
    await s.evaluate(f"write('session.claim', null, {{session: 'S-sam00000001', role: 'builder', items: [], fingerprint: 'f', branch: 'main', brief: {json.dumps(bid)}, until_ms: Date.now() + 15 * 60000}})")
    await s.wait_for_timeout(200)
    await s.evaluate(f"write('comment', {json.dumps(bid)}, {{text: 'Ran the smoke test: it fails on the staging host', report: {{did: 'ran scripts/smoke_hub.py', why: 'baseline before changing it'}}}})")
    await s.wait_for_timeout(300)
    o = await open_teams_hub(b, H, "Morami49", True)
    await o.evaluate("show('flight')"); await o.wait_for_timeout(300)
    card = o.locator(f'#flightList [data-brief="{bid}"]')
    held = await card.locator("[data-bclaims]").inner_text()
    report = await card.locator("[data-breport]").inner_text()
    await shot(o, "s100-2-in-flight-held-and-reported")
    await card.locator("[data-bredir]").fill("Only touch smoke_hub.py"); await card.locator("[data-bredirgo]").click(); await o.wait_for_timeout(400)
    await o.locator(f'#flightList [data-brief="{bid}"] [data-bsteer="paused"]').click(); await o.wait_for_timeout(400)
    card = o.locator(f'#flightList [data-brief="{bid}"]')
    state = await card.locator("[data-bstate]").inner_text()
    resume = await card.locator('[data-bsteer="running"]').count() == 1
    redirect_shown = "Only touch smoke_hub.py" in await card.locator("[data-bredirect]").inner_text()
    await shot(o, "s100-3-redirected-and-paused")
    steer = [x["event"] for x in H["posts"] if x["event"].get("item") == bid and x["event"]["kind"] in ("status", "comment")]
    n = await open_teams_hub(b, H, "nassar", False)
    await n.evaluate("show('flight')"); await n.wait_for_timeout(300)
    n_card = n.locator(f'#flightList [data-brief="{bid}"]')
    n_sees = await n_card.count() == 1
    n_no_controls = n_sees and await n_card.locator("[data-bsteer]").count() == 0 and await n_card.locator("[data-bnosteer]").count() == 1
    await shot(n, "s100-4-member-sees-no-controls")
    meta = made.get("body", {}).get("meta", {})
    ok = (tab and empty and bid.startswith("BRIEF-") and made["body"].get("teamspace") == ts
          and meta == {"goal": "The deploy check goes green", "done_means": "RUNS-hub-deploy shows a pass", "limits": {"touch": ["scripts/"], "risk": "low"},
                       "holder": "agent:sam", "budget": "2 hours", "deadline": "2026-11-28"}
          and "sam" in held and "S-sam00000001" in held and "ran scripts/smoke_hub.py" in report and "baseline" in report
          and [(e["kind"], e["body"].get("redirect"), e["body"].get("status")) for e in steer][-2:] == [("comment", True, None), ("status", None, "paused")]
          and state == "Paused" and resume and redirect_shown and n_no_controls
          and not H["refused"] and not (o.errors + s.errors + n.errors))
    return ok, (f"tab={tab}, empty first={empty}, brief={bid} in {made.get('body', {}).get('teamspace')}, meta={meta}, held={held!r}, report={report[:60]!r}, "
                f"steer={[(e['kind'], e['body'].get('redirect'), e['body'].get('status')) for e in steer]}, state={state}, resume offered={resume}, "
                f"redirect shown={redirect_shown}, member sees/no controls={n_sees}/{n_no_controls}, refused={H['refused']}, errors={(o.errors + s.errors + n.errors)[:1]}")


SCENARIOS += [s100_brief_in_flight_pause_redirect]


async def s101_money_all_in_fee(b):
    """288a a and 288b a: Insydr pilot has its own Stripe account and the seller is the merchant, but Nodach's fee is
    all in: on a £100.00 card payment Nodach's £4.50 pays Stripe's £1.70 (Nodach's own ledger line), so Nodach keeps
    £2.80 and the seller keeps £95.50. The fee rules say 'at least £0.30' and 'the seller is the merchant'."""
    H = money_hub()
    H["docs"].append({"doc_id": "d-acct", "event": tev("Morami49", "money.account", "TS-pilot", {"teamspace": "TS-pilot", "provider": "stripe", "account": "acct_1TestPilot"}, 9)})
    H["docs"].append({"doc_id": "d-inv", "event": tev("nassar", "invoice.create", "INV-1", {"id": "INV-1", "teamspace": "TS-pilot", "client": "Acme Offices", "currency": "GBP",
                      "lines": [{"desc": "Desk chairs", "qty": 4, "unit": 2500}], "total": 10000}, 10)})
    H["docs"].append({"doc_id": "d-ch", "event": tev("Morami49", "money.charging", "TS-pilot", {"teamspace": "TS-pilot", "on": True, "note": "first test passed"}, 11)})
    H["docs"].append(runner_doc("payment.received", "INV-1", {"id": "PAY-1", "invoice": "INV-1", "teamspace": "TS-pilot", "amount": 10000, "method": "card", "provider_ref": "pi_test_1"}, 20))
    H["docs"].append(runner_doc("fee.charged", "INV-1", {"payment": "PAY-1", "invoice": "INV-1", "teamspace": "TS-pilot", "line": "platform_fee", "rate_bps": 450, "amount": 450, "payer": "vendor", "basis": "through Nodach, all in (Nodach pays Stripe's fee out of it)"}, 21))
    H["docs"].append(runner_doc("fee.charged", "INV-1", {"payment": "PAY-1", "invoice": "INV-1", "teamspace": "TS-pilot", "line": "provider_cost", "rate_bps": 0, "amount": 170, "payer": "nodach", "basis": "Stripe's processing fee, paid by Nodach out of its fee", "estimated": False}, 22))
    H["stripe_ready"] = True
    p = await open_teams_hub(b, H, "Morami49", True)
    await to_money(p)
    led = await p.inner_text("#monLedger")
    t = await p.evaluate("Object.fromEntries([...document.querySelectorAll('#monTotals [data-t]')].map(x => [x.dataset.t, x.textContent]))")
    rules = await p.inner_text("#monRules")
    await shot(p, "s101-1-all-in-fee")
    ok = ("Stripe's fee £1.70, paid by Nodach" in led and t.get("nodach_net") == "£2.80" and t.get("vendor_net") == "£95.50"
          and "seller_provider_costs" not in t and "at least £0.30" in rules and "The seller is the merchant" in rules and not p.errors)
    return ok, f"totals={t}, Nodach pays Stripe={'paid by Nodach' in led}, rules minimum={'at least £0.30' in rules}, merchant={'The seller is the merchant' in rules}, errors={p.errors[:1]}"


SCENARIOS += [s101_money_all_in_fee]


async def s102_money_setup_checked_by_the_hub(b):
    """307a a: nobody has to remember which Stripe steps were done. Money shows a set-up list the hub checked itself:
    here the test key, the platform webhook and its secret are done, the connected-accounts webhook can't be told apart
    by Stripe, its secret is missing, and the teamspace has no payouts account yet; the list starts open."""
    H = money_hub(); H["stripe_ready"] = True
    steps = [{"id": "key", "label": "Stripe test key on the hub", "state": "done", "note": ""},
             {"id": "endpoint", "label": "Stripe sends this account's payment events to https://staging.nodach.com/stripe/webhook", "state": "done", "note": ""},
             {"id": "webhook_secret", "label": "Its signing secret on the hub", "state": "done", "note": ""},
             {"id": "connect_endpoint", "label": "Stripe sends connected accounts' events there too", "state": "unknown", "note": "Stripe doesn't say which endpoint covers connected accounts; 1 endpoint(s) point at this hub"},
             {"id": "connect_secret", "label": "That endpoint's signing secret on the hub", "state": "missing", "note": ""},
             {"id": "account", "label": "This teamspace's payouts account", "state": "missing", "note": "no payouts account yet: Set up payouts"}]
    base = H["money"]
    H["money"] = lambda H2, login, ts: {**base(H2, login, ts), "setup": {"steps": steps, "done": 3, "of": 6}}
    p = await open_teams_hub(b, H, "Morami49", True)
    await to_money(p)
    states = await p.evaluate("[...document.querySelectorAll('#monSetup [data-setup]')].map(x => x.dataset.state)")
    head = await p.inner_text("#monSetup summary")
    is_open = await p.evaluate("document.querySelector('#monSetup').open")
    await shot(p, "s102-1-setup-list")
    ok = states == ["done", "done", "done", "unknown", "missing", "missing"] and "3 of 6 done" in head and is_open and not p.errors
    return ok, f"states={states}, summary={head!r}, open={is_open}, errors={p.errors[:1]}"


SCENARIOS += [s102_money_setup_checked_by_the_hub]
# ---------------------------------------------------------------- BQ-resource-ledger: usage against each Brief's budget
async def s_resource_ledger_gauge(b):
    """BQ-resource-ledger slice 1: Nowed writes a Brief with a 1-hour budget. Its agent logs model use as amounts only
    (300k tokens measured on one model, 40k estimated on another, 50 minutes of work outside a session). In flight shows
    the card's gauge at 83% (warned) and the week's total by model; an entry carrying text is ignored. Ten more minutes
    take it to 100%: the card says the agent is stopped. Nowed raises meta.allowance to 2 h and it is back to ok."""
    H = team_hub(); H["authors"] = True
    o = await open_teams_hub(b, H, "Morami49", True)
    await o.evaluate("show('flight')"); await o.wait_for_timeout(200)
    await o.click("#briefNew summary")
    await o.fill("#bfTitle", "Usage ledger, slice 1"); await o.fill("#bfGoal", "See where model usage goes")
    await o.fill("#bfHolder", "agent:claude-code"); await o.fill("#bfBudget", "1 h")
    await o.click("#bfCreate"); await o.wait_for_timeout(500)
    await o.click("#briefNew summary")  # fold the form so the shots show the gauge
    bid = next((x["event"]["body"]["id"] for x in H["posts"] if x["event"]["kind"] == "item.create" and x["event"]["body"].get("type") == "brief"), "")
    for u in ({"tokens": 300000, "model": "claude-opus-5-5", "source": "measured"},
              {"tokens": 40000, "model": "gemini-2.5-flash", "source": "estimated", "minutes": 50}):
        await o.evaluate(f"write('comment', {json.dumps(bid)}, {{usage: {json.dumps(u)}}})"); await o.wait_for_timeout(150)
    await o.evaluate(f"write('comment', {json.dumps(bid)}, {{text: 'a note', usage: {{tokens: 999999, source: 'measured'}}}})"); await o.wait_for_timeout(150)
    await o.evaluate("show('list')"); await o.evaluate("show('flight')"); await o.wait_for_timeout(300)
    card = o.locator(f'#flightList [data-brief="{bid}"]')
    warn = await card.locator('[data-bledger="warn"]').count() == 1
    pct = await card.locator("[data-bpct]").inner_text() if warn else ""
    used = await card.locator("[data-bledger]").inner_text()
    week = await o.inner_text("#flightWeek")
    await o.locator(f'#flightList [data-brief="{bid}"] [data-bledger]').scroll_into_view_if_needed()
    await shot(o, "s_resource_ledger-1-warned-at-83")
    await o.evaluate(f"write('comment', {json.dumps(bid)}, {{usage: {{minutes: 10, source: 'estimated'}}}})"); await o.wait_for_timeout(150)
    await o.evaluate("show('list')"); await o.evaluate("show('flight')"); await o.wait_for_timeout(300)
    stop = await o.locator(f'#flightList [data-brief="{bid}"] [data-bledger="stop"]').count() == 1
    stop_text = await o.locator(f'#flightList [data-brief="{bid}"] [data-bledger]').inner_text()
    await o.locator(f'#flightList [data-brief="{bid}"] [data-bledger]').scroll_into_view_if_needed()
    await shot(o, "s_resource_ledger-2-stopped-at-100")
    await o.evaluate(f"write('item.edit', {json.dumps(bid)}, {{meta: {{allowance: {{minutes: 120}}}}}})"); await o.wait_for_timeout(150)
    await o.evaluate("show('list')"); await o.evaluate("show('flight')"); await o.wait_for_timeout(300)
    back = await o.locator(f'#flightList [data-brief="{bid}"] [data-bledger="ok"]').count() == 1
    await o.locator(f'#flightList [data-brief="{bid}"] [data-bledger]').scroll_into_view_if_needed()
    await shot(o, "s_resource_ledger-3-extended")
    ok = (bid.startswith("BRIEF-") and warn and pct == "83%" and "340k" in used and "50 min of 1 h" in used and "40k estimated" in used
          and "claude-opus-5-5 300k" in week and "gemini-2.5-flash 40k" in week and "340k tokens" in week
          and stop and "stopped until the owner extends it" in stop_text and back and not (o.errors))
    return ok, f"brief={bid}, warn={warn} {pct!r}, used={used!r}, week={week!r}, stop={stop} {stop_text[:80]!r}, extended ok={back}, errors={o.errors[:1]}"


SCENARIOS += [s_resource_ledger_gauge]


# ---------------------------------------------------------------- BQ-ai-model-port: which service saw which item
async def s_ai_model_port_log(b):
    """BQ-ai-model-port slice 1: the AI port writes one line per call on LOG-ai-port, ids and numbers only, and a
    measured usage entry on the Brief it works for. Studio shows them in words: an answered routine call on public
    data (Gemini saw BQ-x), a judgment call on Nodach's own work (Claude), and a refused call on personal data that
    reached no service. The Brief's history reads 'used 128 tokens on claude-sonnet-5-5 (measured)'."""
    H = team_hub(); H["authors"] = True
    o = await open_teams_hub(b, H, "Morami49", True)
    calls = [{"task_kind": "routine", "data_class": "public", "service": "gemini", "model": "gemini-flash-latest", "items": ["BQ-x"], "brief": None,
              "teamspace": None, "tokens_in": 40, "tokens_out": 2, "outcome": "answered"},
             {"task_kind": "judgment", "data_class": "nodach_work", "service": "claude", "model": "claude-sonnet-5-5", "items": ["BQ-ai-model-port"],
              "brief": "BRIEF-port", "teamspace": None, "tokens_in": 120, "tokens_out": 8, "outcome": "answered"},
             {"task_kind": "routine", "data_class": "personal", "service": None, "model": None, "items": ["PS-1"], "brief": None,
              "teamspace": None, "tokens_in": 0, "tokens_out": 0, "outcome": "refused"}]
    await o.evaluate("""write('item.create', null, {id: 'LOG-ai-port', type: 'log', title: 'AI port: which service saw which items',
        body: 'One line per AI call (BQ-ai-model-port): task kind, data class, service, model, item ids, tokens. Never the prompt or the answer.', status: 'open'})""")
    await o.evaluate("write('item.create', null, {id: 'BRIEF-port', type: 'brief', title: 'AI model port', body: 'x', status: 'open', meta: {budget: '2 h, 2M tokens'}})")
    await o.wait_for_timeout(200)
    for c in calls:
        await o.evaluate(f"write('comment', 'LOG-ai-port', {{ai_call: {json.dumps(c)}}})"); await o.wait_for_timeout(120)
    await o.evaluate("write('comment', 'BRIEF-port', {usage: {tokens: 128, model: 'claude-sonnet-5-5', source: 'measured'}})"); await o.wait_for_timeout(150)
    await o.evaluate("show('list'); select('LOG-ai-port')"); await o.wait_for_timeout(300)
    hist = await o.inner_text('[data-nodach-part="item.history"]')
    n_ans = await o.locator('[data-ai-call="answered"]').count()
    n_ref = await o.locator('[data-ai-call="refused"]').count()
    await o.locator('[data-nodach-part="item.history"]').scroll_into_view_if_needed()
    await shot(o, "s_ai_model_port-1-log")
    await o.evaluate("select('BRIEF-port')"); await o.wait_for_timeout(250)
    brief = await o.inner_text('[data-nodach-part="item.history"]')
    await shot(o, "s_ai_model_port-2-brief-usage")
    ok = (n_ans == 2 and n_ref == 1 and "gemini (gemini-flash-latest) saw BQ-x · 42 tokens" in hist
          and "judgment work, nodach work data · claude" in hist and "refused: no service may take it, so nothing was sent (PS-1)" in hist
          and "used 128 tokens on claude-sonnet-5-5 (measured)" in brief and not o.errors)
    return ok, f"answered={n_ans} refused={n_ref} hist={hist[-400:]!r} brief={brief[-120:]!r} errors={o.errors[:1]}"


SCENARIOS += [s_ai_model_port_log]


# ---------------------------------------------------------------- BQ-ai-free-routes: Groq and Workers AI in the log
async def s_ai_free_routes_log(b):
    """BQ-ai-free-routes: with the free routes switched on in SET-ai-routing (caps 3,000 a month each), routine work
    goes to Workers AI or Groq before Gemini. Studio's LOG-ai-port reads which free service saw which item: Workers AI
    took personal data (it neither learns from nor keeps it), Groq took Nodach's own work, and a personal call with
    Workers AI at its cap was refused, so nothing was sent."""
    H = team_hub(); H["authors"] = True
    o = await open_teams_hub(b, H, "Morami49", True)
    routing = {"switches": {"gemini": True, "groq": True, "workers-ai": True}, "caps": {"groq": 3000, "workers-ai": 3000}}
    calls = [{"task_kind": "routine", "data_class": "personal", "service": "workers-ai", "model": "@cf/openai/gpt-oss-20b", "items": ["PS-1"],
              "brief": "BRIEF-261211-free-routes", "teamspace": None, "tokens_in": 60, "tokens_out": 3, "outcome": "answered"},
             {"task_kind": "routine", "data_class": "nodach_work", "service": "groq", "model": "openai/gpt-oss-20b", "items": ["BQ-x"],
              "brief": None, "teamspace": None, "tokens_in": 210, "tokens_out": 14, "outcome": "answered",
              "tried": [{"service": "workers-ai", "model": "@cf/meta/llama-3.1-8b-instruct-fp8", "status": 410, "why": "Model has been deprecated"}]},
             {"task_kind": "routine", "data_class": "personal", "service": None, "model": None, "items": ["PS-2"], "brief": None,
              "teamspace": None, "tokens_in": 0, "tokens_out": 0, "outcome": "refused"}]
    await o.evaluate(f"""write('item.create', null, {{id: 'SET-ai-routing', type: 'setting', title: 'AI port routing',
        body: 'Free routes on (BQ-ai-free-routes): routine work to Workers AI, then Groq, then Gemini. Caps: 3,000 calls a month each.',
        status: 'open', meta: {{routing: {json.dumps(routing)}}}}})""")
    await o.evaluate("""write('item.create', null, {id: 'LOG-ai-port', type: 'log', title: 'AI port: which service saw which items',
        body: 'One line per AI call (BQ-ai-model-port): task kind, data class, service, model, item ids, tokens. Never the prompt or the answer.', status: 'open'})""")
    await o.wait_for_timeout(200)
    for c in calls:
        await o.evaluate(f"write('comment', 'LOG-ai-port', {{ai_call: {json.dumps(c)}}})"); await o.wait_for_timeout(120)
    await o.evaluate("show('list'); select('LOG-ai-port')"); await o.wait_for_timeout(300)
    hist = await o.inner_text('[data-nodach-part="item.history"]')
    await o.locator('[data-nodach-part="item.history"]').scroll_into_view_if_needed()
    await shot(o, "s_ai_free_routes-1-log")
    await o.evaluate("select('SET-ai-routing')"); await o.wait_for_timeout(250)
    setting = await o.inner_text("#inspector")
    await shot(o, "s_ai_free_routes-2-routing")
    ok = ("workers-ai (@cf/openai/gpt-oss-20b) saw PS-1 · 63 tokens" in hist and "personal data · workers-ai" in hist
          and "nodach work data · groq (openai/gpt-oss-20b) saw BQ-x" in hist and "refused: no service may take it, so nothing was sent (PS-2)" in hist
          and "tried first: workers-ai 410: Model has been deprecated" in hist
          and "Workers AI, then Groq, then Gemini" in setting and not o.errors)
    return ok, f"hist={hist[-500:]!r} setting={setting[:200]!r} errors={o.errors[:1]}"


SCENARIOS += [s_ai_free_routes_log]


# ---------------------------------------------------------------- BQ-connector-flows slice 2: person and approval steps
async def s_connector_flows_person_step(b):
    """BQ-connector-flows slice 2 (446c a): a flow can hold a step a person does. '+ Step' offers person and approval;
    the step form asks who does it and what to ask them; after a run reaches it, the step shows 'waiting for Morami49
    on ASK-…', and the ask item is an ordinary question node, marked agreed to let the flow go on."""
    st = Store([]); p = await open_canvas_page(b, st, {})
    await p.get_by_role("button", name="+ Step").click()
    await p.locator(".nd-menu button", has_text="person").click()
    for _ in range(40):
        if any(e["kind"] == "flow.node" and e["body"].get("step") == "person" for e in st.events): break
        await p.wait_for_timeout(150)
    sid = next(e["body"]["id"] for e in st.events if e["kind"] == "flow.node" and e["body"].get("step") == "person")
    ask = f"ASK-main-{sid}-1"
    await p.evaluate(f"""write('flow.node', null, {{board: BOARD, id: '{sid}', step: 'person', title: 'Put the keys in GitHub',
        config: {{who: 'Morami49', ask: 'Are the three keys in GitHub?'}}}})""")
    await p.evaluate(f"""write('item.create', null, {{id: '{ask}', type: 'question', status: 'open', title: 'Are the three keys in GitHub?',
        body: 'Flow main, step {sid} (person), waits for Morami49.', meta: {{ask: {{board: 'main', step: '{sid}', kind: 'person', who: 'Morami49', items: []}}}}}})""")
    await p.evaluate(f"""write('flow.run', null, {{board: BOARD, start: '{sid}', ok: true, by: 'Morami49', waiting_on: '{ask}',
        steps: [{{id: '{sid}', step: 'person', ok: true, waiting: true, ask: '{ask}', who: 'Morami49'}}]}})""")
    await p.wait_for_timeout(300)
    await p.evaluate(f"selectStep('{sid}')"); await p.wait_for_selector("#stWho", timeout=10000)
    form = await p.inner_text("#inspector")
    await shot(p, "s_connector_flows-1-person-step")
    ok = ("STEP · PERSON" in form and "Who does it" in form and "Are the three keys in GitHub?" in await p.input_value("#stAsk")
          and "waiting for Morami49 on " + ask in form and "Last run is waiting on " + ask in form and not p.errors)
    # 450c a: the one step model shows on the step, and a person step can say where it happens and carry on by itself
    await p.select_option("#stWhere", "GitHub"); await p.check("#stCarry")
    await p.get_by_role("button", name="Save step").click(); await p.wait_for_timeout(300)
    saved = [e for e in st.events if e["kind"] == "flow.node" and e["body"].get("id") == sid][-1]["body"].get("config", {})
    await p.evaluate(f"selectStep('{sid}')"); await p.wait_for_timeout(300)
    model = await p.inner_text("[data-step-model]")
    await shot(p, "s_connector_flows-2-step-model")
    ok = ok and "Who acts: person · where: GitHub · step type: action" in model and saved.get("where") == "GitHub" and saved.get("carry_on") == "auto"
    # 504a a: the same step can be done by an agent
    await p.select_option("#stActs", "agent"); await p.get_by_role("button", name="Save step").click(); await p.wait_for_timeout(300)
    await p.evaluate(f"selectStep('{sid}')"); await p.wait_for_timeout(300)
    agent_model = await p.inner_text("[data-step-model]")
    saved2 = [e for e in st.events if e["kind"] == "flow.node" and e["body"].get("id") == sid][-1]["body"].get("config", {})
    ok = ok and saved2.get("acts") == "agent" and "Who acts: agent" in agent_model
    return ok, f"form={form[:300]!r} model={model!r} saved={saved} errors={p.errors[:1]}"


SCENARIOS += [s_connector_flows_person_step]


async def s_resource_ledger_budget_default(b):
    """400b a: the + Brief form starts with the budget '2 h, 2M tokens'. Nowed changes it to 'one session' (no number):
    the first click warns that the ledger could never stop it and writes nothing; a second click keeps it. A Brief
    made with the default carries it, and the form goes back to the default afterwards."""
    H = team_hub(); H["authors"] = True
    o = await open_teams_hub(b, H, "Morami49", True)
    await o.evaluate("show('flight')"); await o.wait_for_timeout(200)
    await o.click("#briefNew summary")
    default = await o.input_value("#bfBudget")
    await o.fill("#bfTitle", "Plain budget"); await o.fill("#bfGoal", "Goal one")
    await o.click("#bfCreate"); await o.wait_for_timeout(400)
    reset = await o.input_value("#bfBudget")
    await o.fill("#bfTitle", "No number"); await o.fill("#bfGoal", "Goal two"); await o.fill("#bfBudget", "one session")
    await o.click("#bfCreate"); await o.wait_for_timeout(300)
    warned = await o.locator("#bfNote [data-bfnonumber]").count() == 1
    before = len([x for x in H["posts"] if x["event"]["kind"] == "item.create"])
    await shot(o, "s_resource_ledger_budget_default-1-no-number-warned")
    await o.click("#bfCreate"); await o.wait_for_timeout(400)
    made = [x["event"]["body"] for x in H["posts"] if x["event"]["kind"] == "item.create" and x["event"]["body"].get("type") == "brief"]
    budgets = [m["meta"]["budget"] for m in made]
    ok = (default == "2 h, 2M tokens" and reset == "2 h, 2M tokens" and warned and before == 1
          and budgets == ["2 h, 2M tokens", "one session"] and not o.errors)
    return ok, f"default={default!r}, reset={reset!r}, warned={warned}, creates before 2nd click={before}, budgets={budgets}, errors={o.errors[:1]}"


SCENARIOS += [s_resource_ledger_budget_default]


async def s103_delivery_chain(b):
    """310a a: Nowed opens Home → Delivery. The deploy records the hub keeps show as a chain left to right: #99
    deployed, #100 not deployed (the checks on main failed), #102 deployed and live. Clicking the red node says why."""
    H = team_hub(); H["authors"] = True
    n = [0]
    def add(kind, item, body, who="Morami49"):
        n[0] += 1
        H["docs"].append({"doc_id": f"dl{n[0]}", "event": {"ts": f"2026-11-27T1{n[0]}:00:00.000Z", "kind": kind, "item": item, "body": body, "branch": "main",
                          "author": {"id": f"github:{who}", "label": who, "role": "owner"}}})
    add("item.create", None, {"id": "RUNS-hub-deploy", "type": "asset", "title": "Hub deploys", "status": "built", "refs": []})
    add("comment", "RUNS-hub-deploy", {"text": "Deployed 73078f8 (replaced f5762b5); health ok.", "outcome": "success", "build": "73078f8", "title": "Merge pull request #99"})
    add("comment", "RUNS-hub-deploy", {"text": "Not deployed: the checks on main ended 'failure' for 3b2e947. Production stays on 73078f8.", "outcome": "skipped", "build": "3b2e947", "title": "Merge pull request #100", "run_url": "https://github.com/x/y/actions/runs/1"})
    add("comment", "RUNS-hub-deploy", {"text": "Deployed 974e6eb (replaced 73078f8); health ok.", "outcome": "success", "build": "974e6eb", "title": "Merge pull request #102"})
    o = await open_teams_canvas(b, H, "Morami49", True)
    await fly_to_system(o, "home")
    planets = [i for i in await world_ids(o) if i.startswith("pl:home:")]
    await click_node(o, "pl:home:delivery"); await o.wait_for_timeout(800)
    nodes = [i for i in await canvas_ids(o) if i.startswith("dl:")]
    labels = await o.evaluate("[...document.querySelectorAll('.react-flow__node[data-id^=\"dl:\"]')].map(x => x.innerText.split('\\n')[0])")
    await shot(o, "s103-1-delivery-chain")
    body = await open_ctl(o, nodes[1]) if len(nodes) > 1 else ""
    ok = ("pl:home:delivery" in planets and len(nodes) == 3 and labels[0].startswith("DEPLOYED · 73078f8") and labels[1].startswith("NOT DEPLOYED · 3b2e947")
          and labels[2].startswith("LIVE · 974e6eb") and "checks on main ended" in body and not o.errors)
    return ok, f"planets={planets}, nodes={len(nodes)}, labels={labels}, red node says why={'checks on main ended' in body}, errors={o.errors[:1]}"


SCENARIOS += [s103_delivery_chain]


async def s104_definitions_planet(b):
    """BQ-definitions-planet: Nowed opens Home → Definitions. Each glossary term is one node, in the glossary's order,
    showing its meaning; terms that build on others are laid out by those links; an old Terms link lands here too."""
    H = team_hub(); H["authors"] = True
    n = [0]
    def add(kind, item, body):
        n[0] += 1
        H["docs"].append({"doc_id": f"df{n[0]}", "event": {"ts": f"2026-11-29T2{n[0] % 10}:00:00.000Z", "kind": kind, "item": item, "body": body, "branch": "main",
                          "author": {"id": "github:Morami49", "label": "Morami49", "role": "owner"}}})
    for i, (slug, term, meaning, refs) in enumerate([("node", "Node", "Anything on the map.", ["DEF-peer"]), ("fact", "Fact", "Something that happened.", []),
                                                     ("peer", "Peer", "Any running copy of the core.", [])]):
        add("item.create", None, {"id": "DEF-" + slug, "type": "term", "title": term, "body": meaning, "status": "agreed", "refs": refs,
                                  "meta": {"term": term, "section": "Where", "order": [2, 1, 3][i]}})
    o = await open_teams_canvas(b, H, "Morami49", True)
    await fly_to_system(o, "home")
    planets = [i for i in await world_ids(o) if i.startswith("pl:home:")]
    await click_node(o, "pl:home:definitions"); await o.wait_for_timeout(800)
    nodes = [i for i in await canvas_ids(o) if i.startswith("DEF-")]
    text = await o.evaluate("(document.querySelector('.react-flow__node[data-id=\"DEF-fact\"]') || {}).innerText || ''")
    pos = await o.evaluate("Object.fromEntries([...document.querySelectorAll('.react-flow__node[data-id^=\"DEF-\"]')].map(x => [x.dataset.id, x.getBoundingClientRect().x]))")
    addr = await o.evaluate("location.hash")
    await shot(o, "s104-1-definitions-planet")
    await o.evaluate("location.hash = '#/home/term'"); await o.wait_for_timeout(600)
    old = await o.evaluate("location.hash")
    ok = ("pl:home:definitions" in planets and not any(p.startswith("pl:home:t:term") for p in planets) and sorted(nodes) == ["DEF-fact", "DEF-node", "DEF-peer"]
          and "Something that happened" in text and pos.get("DEF-node", 0) < pos.get("DEF-peer", 0) and addr == "#/home/definitions"
          and old == "#/home/definitions" and not o.errors)
    return ok, f"planets={planets}, nodes={nodes}, fact says meaning={'Something that happened' in text}, node left of peer={pos}, address={addr}, old link={old}, errors={o.errors[:1]}"


SCENARIOS += [s104_definitions_planet]


async def s105_switch_a_layout(b):
    """BQ-switches slice 1: Nowed makes a switch on Home → Switches; it forks a record branch and turns on. He drags a
    node on the Definitions planet: the move is written to the switch's branch, he sees it, Nassar still sees main.
    Off shows main again; merge makes it everyone's. A switch whose end date has passed shows as ended and its
    layout isn't applied."""
    H = team_hub(); H["authors"] = True
    n = [0]
    def add(kind, item, body, branch="main"):
        n[0] += 1
        H["docs"].append({"doc_id": f"sw{n[0]}", "event": {"ts": f"2026-11-29T10:{n[0]:02d}:00.000Z", "kind": kind, "item": item, "body": body, "branch": branch,
                          "author": {"id": "github:Morami49", "label": "Morami49", "role": "owner"}}})
    for slug in ("alpha", "beta"):
        add("item.create", None, {"id": "DEF-" + slug, "type": "term", "title": slug.title(), "body": "A test term.", "status": "agreed", "refs": []})
    # an old switch whose end date has passed, with a layout on its branch
    add("branch.create", None, {"name": "sw-old", "fork_ts": "2026-11-29T10:02:30.000Z", "from": "main"})
    add("item.create", None, {"id": "SW-old", "type": "setting", "title": "Old try", "status": "on", "refs": [],
                              "meta": {"rswitch": {"branch": "sw-old", "owner": "github:Morami49", "audience": "owner", "touches": "layouts", "ends": "2026-01-01"}}})
    add("canvas.layout", None, {"board": "planet:home:definitions", "moves": {"DEF-beta": [900, 900]}}, branch="sw-old")
    pos = lambda p, i: p.evaluate(f"(document.querySelector('.react-flow__node[data-id=\"{i}\"]') || {{style:{{}}}}).style.transform || ''")
    async def defs(p):
        await click_node(p, "pl:home:definitions"); await p.wait_for_timeout(700)
    o = await open_teams_canvas(b, H, "Morami49", True)
    await fly_to_system(o, "home")
    await click_node(o, "pl:home:switches"); await o.wait_for_timeout(600)
    old_label = await o.evaluate("(document.querySelector('[data-id=\"sw:SW-old\"]') || {}).innerText || ''")
    await open_ctl(o, "ctl:switch")
    await o.fill("#wcSwTitle", "Definitions in a new order")
    await act(o, "ctl:switch", "swnew", 900)
    made = [(x["event"]["kind"], x["event"].get("branch"), (x["event"]["body"].get("meta") or {}).get("rswitch", {}).get("branch") or x["event"]["body"].get("name")) for x in H["posts"]]
    sid = next((x["event"]["body"]["id"] for x in H["posts"] if x["event"]["kind"] == "item.create"), "")
    br = next((x["event"]["body"]["name"] for x in H["posts"] if x["event"]["kind"] == "branch.create"), "")
    banner = await o.locator("#swBanner").count()
    await o.click('#worldCrumbs [data-wgo="home"]:not([data-wpl])'); await o.wait_for_timeout(600)
    await defs(o)
    a0, b0 = await pos(o, "DEF-alpha"), await pos(o, "DEF-beta")
    box = await o.locator('.react-flow__node[data-id="DEF-alpha"]').bounding_box()
    await o.mouse.move(box["x"] + box["width"] / 2, box["y"] + box["height"] / 2); await o.mouse.down()
    await o.mouse.move(box["x"] + box["width"] / 2 + 260, box["y"] + box["height"] / 2 + 40, steps=12); await o.mouse.up()
    await o.wait_for_timeout(900)
    lay = [x["event"] for x in H["posts"] if x["event"]["kind"] == "canvas.layout"]
    a1 = await pos(o, "DEF-alpha")
    await shot(o, "s105-1-switch-on-moved")
    # Nassar sees main
    nn = await open_teams_canvas(b, H, "nassar", False)
    await fly_to_system(nn, "home"); await defs(nn)
    a_other = await pos(nn, "DEF-alpha")
    # off: Nowed sees main again
    await o.click("#swBannerOff"); await o.wait_for_timeout(900)
    a_off = await pos(o, "DEF-alpha")
    # on, then merge: everyone sees it
    await o.click('#worldCrumbs [data-wgo="home"]:not([data-wpl])'); await o.wait_for_timeout(500)
    await click_node(o, "pl:home:switches"); await o.wait_for_timeout(500)
    await open_ctl(o, "sw:" + sid); await act(o, "sw:" + sid, "swon", 900)
    await open_ctl(o, "sw:" + sid); await act(o, "sw:" + sid, "swmerge", 900)
    kinds = [x["event"]["kind"] + ":" + str(x["event"]["body"].get("status") or x["event"]["body"].get("name") or "") for x in H["posts"]]
    m2 = await open_teams_canvas(b, H, "nassar", False)
    await fly_to_system(m2, "home"); await defs(m2)
    a_merged = await pos(m2, "DEF-alpha")
    await shot(o, "s105-2-merged")
    ok = (("branch.create", "main", br) in made and sid.startswith("SW-") and br.startswith("sw-") and banner == 1
          and len(lay) == 1 and lay[0].get("branch") == br and lay[0]["body"].get("board") == "planet:home:definitions"
          and a1 != a0 and a_other == a0 and a_off == a0 and "status:off" in kinds and "status:on" in kinds
          and f"branch.merge:{br}" in kinds and "status:merged" in kinds and a_merged == a1
          and "ENDED (date passed)" in old_label and b0 and "900" not in b0 and not o.errors and not nn.errors)
    return ok, (f"made={made}, banner={banner}, layout={[(e.get('branch'), e['body'].get('board')) for e in lay]}, before={a0}, moved={a1}, "
                f"nassar={a_other}, off={a_off}, merged for nassar={a_merged}, kinds={kinds}, old={old_label!r}, beta={b0}, errors={(o.errors + nn.errors)[:2]}")


SCENARIOS += [s105_switch_a_layout]


# ---------------------------------------------------------------- BQ-k1-host: the tiny host runs code nodes from the record
def k1_code(source, owner="github:Morami49"):
    import hashlib
    return {"lang": "js", "api": 1, "source": source, "sha256": hashlib.sha256(source.encode()).hexdigest(), "owner": owner}


def k1_add(H, kind, item, body, branch="main", via=None, who="Morami49"):
    n = len(H["docs"]) + 1
    e = {"ts": f"2026-12-08T{10 + n // 60:02d}:{n % 60:02d}:00.000Z", "kind": kind, "item": item, "body": body, "branch": branch,
         "author": {"id": f"github:{who}", "label": who, "role": "owner"}}
    if via:
        e["via"] = via
    H["docs"].append({"doc_id": f"k1d{n}", "event": e})


K1_HELLO = r"""let view = "";
nodach.on("prop", async () => {
  const r = await nodach.propose({kind: "comment", item: "DEF-alpha", body: {text: "Hello from CODE-hello"}});
  nodach.draw(view + '<p id="said">' + (r && r.ok ? "written" : "not written") + '</p>');
});
nodach.ready(async ctx => {
  const terms = await nodach.read({type: "term"});
  let net = "blocked"; try { await fetch("http://hub.test/health"); net = "reached"; } catch (e) {}
  const page = typeof document === "undefined" && typeof parent === "undefined" ? "sealed" : "open";
  const store = typeof localStorage === "undefined" ? "sealed" : "open";
  const rtc = typeof RTCPeerConnection === "undefined" ? "none" : "there";
  view = '<b id="hello">Hello from the record</b><p id="facts">' + terms.length + ' terms · network ' + net + ' · page ' + page + ' · storage ' + store + ' · webrtc ' + rtc + '</p>'
    + '<button id="prop" data-act="prop">Suggest a comment</button>'
    + '<a id="leak" href="http://hub.test/leak?x=1">a link out</a><img id="pic" src="http://hub.test/pic.png" alt="outside image">'
    + '<span id="tricky" onclick="parent.postMessage(1, \'*\')">no handlers</span><script>parent.postMessage({k1:1, t:"ack"}, "*")</script>';
  nodach.draw(view);
});"""


async def k1_text(p, sel):
    """What a running code node's panel box drew. 23 Dec (BQ-k1-map): no floating dock; the panel box runs unseen in #k1Keep."""
    try:
        return await p.frame_locator("#k1Keep iframe").first.locator(sel).inner_text(timeout=4000)
    except Exception:
        return ""


async def s108_k1_code_node_under_switch(b):
    """BQ-k1-host: an agent writes CODE-hello through the connector onto Nowed's switch that touches code, and even
    'approves' it there. Nothing runs: the connector's approval doesn't count. Nowed reads the source in the dock and
    approves; it runs sealed (no network, no page, no storage, no WebRTC; what it draws loses links, outside images,
    handlers and scripts) and draws its panel; it proposes a comment, which is written only when he confirms. Nassar
    sees nothing of it until the switch is merged; then it runs for him too. 23 Dec: no dock. Only on his switch's
    branch, it has no node on main, so it gets a node of its own on the Code planet, badged, and he works in its card;
    My queue lists it too."""
    H = team_hub(); H["authors"] = True
    for slug in ("alpha", "beta"):
        k1_add(H, "item.create", None, {"id": "DEF-" + slug, "type": "term", "title": slug.title(), "body": "A test term.", "status": "agreed", "refs": []})
    k1_add(H, "branch.create", None, {"name": "sw-k1", "fork_ts": "2026-12-08T10:03:00.000Z", "from": "main", "switch": "SW-k1"})
    k1_add(H, "item.create", None, {"id": "SW-k1", "type": "setting", "title": "Try CODE-hello", "status": "on", "refs": ["D-switches"],
                                    "meta": {"rswitch": {"branch": "sw-k1", "owner": "github:Morami49", "audience": "owner", "touches": "code", "ends": "2099-01-01"}}})
    code = k1_code(K1_HELLO)
    k1_add(H, "item.create", None, {"id": "CODE-hello", "type": "code", "title": "Hello panel", "status": "open", "refs": ["BQ-k1-host"],
                                    "meta": {"code": code}}, branch="sw-k1", via="claude-connector")
    k1_add(H, "status", "CODE-hello", {"status": "approved", "sha256": code["sha256"]}, branch="sw-k1", via="claude-connector")
    o = await open_teams_canvas(b, H, "Morami49", True)
    asked = []
    o.ctx.on("request", lambda r: asked.append(r.url) if "/leak" in r.url or "/pic.png" in r.url or r.url.endswith("/health") else None)
    await o.wait_for_timeout(600)
    queued = await o.evaluate("myQueue().map(x => x.i.id)")
    await fly_to_system(o, "home"); await click_node(o, "pl:home:code"); await o.wait_for_timeout(600)
    face = await o.evaluate("(document.querySelector('.react-flow__node[data-id=\"k1:CODE-hello\"]') || {}).innerText || ''")
    await click_node(o, "k1:CODE-hello"); await o.wait_for_timeout(600)
    C = '[data-k1slot="CODE-hello"][data-k1surface="card"]'
    waiting = await o.evaluate(f"(document.querySelector('{C}') || {{}}).innerText || ''")
    ran_before = await o.evaluate("NodachK1.state().running.length")
    await shot(o, "s108-1-waiting-for-approval")
    n0 = await open_teams_hub(b, H, "nassar", False)
    nassar_before = await n0.evaluate("[NodachK1.device().attention.length > 0, NodachK1.state().running.length]")
    await o.click(f'{C} [data-k1="approve"]'); await o.wait_for_timeout(1500)
    appr = [x["event"] for x in H["posts"] if x["event"]["kind"] == "status" and x["event"].get("item") == "CODE-hello"]
    hello = await k1_text(o, "#hello"); facts = await k1_text(o, "#facts")
    state = await o.evaluate("NodachK1.state()")
    box = o.frame_locator(f"{C} iframe").first
    stripped = await box.locator("#root").evaluate("r => [r.querySelectorAll('a,script,img[src]').length, r.querySelector('#tricky')?.getAttribute('onclick')]")
    await k1_click(o, C, "#tricky"); await o.wait_for_timeout(200)
    await shot(o, "s108-2-running-sealed")
    await k1_click(o, C, "#prop"); await o.wait_for_timeout(500)
    ask = await o.evaluate(f"(document.querySelector('{C} [data-k1ask]') || {{}}).innerText || ''")
    no_write_yet = not any(x["event"]["kind"] == "comment" for x in H["posts"])
    await shot(o, "s108-3-proposal-asks-first")
    await o.click(f'{C} [data-k1="yes"]'); await o.wait_for_timeout(900)
    com = [x["event"] for x in H["posts"] if x["event"]["kind"] == "comment"]
    said = await k1_in(o, C, "#said")
    # merge (the switch's merge button is s105's; here the record gets the same two events)
    k1_add(H, "branch.merge", None, {"name": "sw-k1", "into": "main", "switch": "SW-k1"})
    k1_add(H, "status", "SW-k1", {"status": "merged"})
    n1 = await open_teams_hub(b, H, "nassar", False)
    await n1.wait_for_timeout(1200)
    nassar_after = await k1_text(n1, "#hello")
    await shot(n1, "s108-4-merged-runs-for-nassar")
    ok = ("waiting for your approval" in waiting and ran_before == 0 and "CODE-hello" in queued and "Needs your approval" in face and nassar_before == [False, 0]
          and len(appr) == 1 and appr[0].get("branch") == "sw-k1" and appr[0]["body"].get("sha256") == code["sha256"] and not appr[0].get("via")
          and hello == "Hello from the record" and facts.split(" terms")[0].isdigit() and int(facts.split(" terms")[0]) >= 2 and "network blocked" in facts and "page sealed" in facts and "storage sealed" in facts and "webrtc none" in facts
          and stripped == [0, None] and not asked
          and state["running"] and state["running"][0]["sha"] == code["sha256"]
          and "proposes a comment on DEF-alpha" in ask and no_write_yet
          and len(com) == 1 and com[0]["item"] == "DEF-alpha" and com[0]["body"]["text"] == "Hello from CODE-hello" and com[0]["branch"] == "main" and said == "written"
          and nassar_after == "Hello from the record" and not o.errors and not n0.errors and not n1.errors)
    return ok, (f"queued={queued}, face={face[:60]!r}, waiting={'waiting for your approval' in waiting}, ran before approval={ran_before}, nassar before={nassar_before}, approval={[(e.get('branch'), e.get('via')) for e in appr]}, "
                f"hello={hello!r}, facts={facts!r}, stripped={stripped}, outside requests={asked}, running={state['running']}, ask={ask[:80]!r}, no write before confirm={no_write_yet}, comments={[(e['item'], e['body'].get('text')) for e in com]}, "
                f"said={said!r}, nassar after merge={nassar_after!r}, errors={(o.errors + n0.errors + n1.errors)[:2]}")


async def s109_k1_broken_version_falls_back(b):
    """BQ-k1-host: CODE-count v1 runs for Nowed on main. He approves v2, which throws soon after it starts: his device
    goes back to v1 by itself and a finding lands on the record. v3 never answers the host's hello: back to v1
    again, a second finding. After a reload the device still runs v1 and doesn't retry the bad versions; the code node's
    card says what fell and why. 'Pause on this device' stops every module here (the control node's switch, see
    s_k1_map_device_node_pauses)."""
    H = team_hub(); H["authors"] = True
    vs = [k1_code(src) for src in (
        "nodach.ready(() => nodach.draw('<b id=\"v\">v1 works</b>'));",
        "nodach.ready(() => { nodach.draw('<b id=\"v\">v2</b>'); setTimeout(() => { throw new Error('v2 broke'); }, 200); });",
        "nodach.draw('v3 never calls nodach.ready');",
    )]
    k1_add(H, "item.create", None, {"id": "CODE-count", "type": "code", "title": "Counter", "status": "open", "refs": [], "meta": {"code": vs[0]}})
    k1_add(H, "status", "CODE-count", {"status": "approved", "sha256": vs[0]["sha256"]})
    o = await open_teams_hub(b, H, "Morami49", True)
    await o.ctx.add_init_script("window.__k1Timing = {hello: 1500, health: 2500};")
    await o.reload(); await o.wait_for_timeout(3500)
    v1 = await k1_text(o, "#v")
    slots1 = await o.evaluate("NodachK1.state().slots['CODE-count']")
    k1_add(H, "item.edit", "CODE-count", {"meta": {"code": vs[1]}})
    k1_add(H, "status", "CODE-count", {"status": "approved", "sha256": vs[1]["sha256"]})
    await o.reload(); await o.wait_for_timeout(2500)
    after2 = await o.evaluate("NodachK1.state()")
    v_after2 = await k1_text(o, "#v")
    await o.evaluate("select('CODE-count')"); await o.wait_for_timeout(500)
    fell = await o.evaluate("(document.querySelector('[data-k1slot=\"CODE-count\"] [data-k1fell]') || {}).innerText || ''")
    await shot(o, "s109-1-fell-back-with-finding")
    k1_add(H, "item.edit", "CODE-count", {"meta": {"code": vs[2]}})
    k1_add(H, "status", "CODE-count", {"status": "approved", "sha256": vs[2]["sha256"]})
    await o.reload(); await o.wait_for_timeout(3500)
    after3 = await o.evaluate("NodachK1.state()")
    await o.reload(); await o.wait_for_timeout(1500)
    after_reload = await o.evaluate("NodachK1.state()")
    v_reload = await k1_text(o, "#v")
    finds = [x["event"]["body"] for x in H["posts"] if x["event"]["kind"] == "item.create" and x["event"]["body"].get("type") == "finding"]
    await o.evaluate("NodachK1.pause(true)"); await o.wait_for_timeout(500)
    paused = await o.evaluate("[NodachK1.state().running.length, document.querySelectorAll('iframe.k1-box').length]")
    sha8 = [v["sha256"][:8] for v in vs]
    ok = (v1 == "v1 works" and slots1["current"]["sha"] == vs[0]["sha256"]
          and after2["running"] and after2["running"][0]["sha"] == vs[0]["sha256"] and vs[1]["sha256"] in after2["slots"]["CODE-count"]["bad"]
          and v_after2 == "v1 works" and sha8[1] in fell and "v2 broke" in fell and sha8[0] in fell
          and after3["running"] and after3["running"][0]["sha"] == vs[0]["sha256"] and vs[2]["sha256"] in after3["slots"]["CODE-count"]["bad"]
          and after_reload["running"] and after_reload["running"][0]["sha"] == vs[0]["sha256"] and v_reload == "v1 works"
          and sorted(f["id"] for f in finds) == sorted([f"F-k1-count-{sha8[1]}", f"F-k1-count-{sha8[2]}"])
          and all("CODE-count" in f["refs"] for f in finds) and any("didn't answer" in f["body"] for f in finds)
          and paused == [0, 0] and not [e for e in o.errors if "v2 broke" not in e])
    return ok, (f"v1={v1!r}, after v2 running={after2['running']}, shown={v_after2!r}, fell={fell[:120]!r}, after v3 running={after3['running']}, "
                f"after reload={after_reload['running']} shown={v_reload!r}, findings={[(f['id'], f['body'][:140]) for f in finds]}, paused={paused}, errors={o.errors[:2]}")


SCENARIOS += [s108_k1_code_node_under_switch, s109_k1_broken_version_falls_back]


async def s_load_comb_k1_stall_after_hello(b):
    """BQ-load-comb: as in CI (F-k1-count-e054380e), the page stalls for 1.8 s right after it sends a box its hello,
    longer than the 1.5 s window, so the box (on the same thread) can't answer until the stall ends. The host counts
    only time it could listen, so the working version keeps running; a version that never answers still fails."""
    H = team_hub(); H["authors"] = True
    good = k1_code("nodach.ready(() => nodach.draw('<b id=\"v\">v1 works</b>'));")
    k1_add(H, "item.create", None, {"id": "CODE-count", "type": "code", "title": "Counter", "status": "open", "refs": [], "meta": {"code": good}})
    k1_add(H, "status", "CODE-count", {"status": "approved", "sha256": good["sha256"]})
    o = await open_teams_hub(b, H, "Morami49", True)
    # after K1's own listener has sent the hello (bubble phase, registered later), block the page's thread
    await o.ctx.add_init_script("""window.__k1Timing = {hello: 1500, health: 2500};
      addEventListener("load", () => addEventListener("message", e => { if (e.data && e.data.t === "loaded") { const t = performance.now() + 1800; while (performance.now() < t) {} } }));""")
    await o.reload(); await o.wait_for_timeout(5000)
    st = await o.evaluate("NodachK1.state()")
    shown = await k1_text(o, "#v")
    bad = st["slots"]["CODE-count"].get("bad") or []
    mute = k1_code("nodach.draw('never calls nodach.ready');")
    k1_add(H, "item.edit", "CODE-count", {"meta": {"code": mute}})
    k1_add(H, "status", "CODE-count", {"status": "approved", "sha256": mute["sha256"]})
    await o.reload(); await o.wait_for_timeout(7000)
    st2 = await o.evaluate("NodachK1.state()")
    finds = [x["event"]["body"] for x in H["posts"] if x["event"]["kind"] == "item.create" and x["event"]["body"].get("type") == "finding"]
    mute_bad = mute["sha256"] in (st2["slots"]["CODE-count"].get("bad") or [])
    ok = (shown == "v1 works" and not bad and not [f for f in finds if good["sha256"][:8] in f["id"]]
          and mute_bad and any("didn't answer" in f["body"] for f in finds))
    return ok, (f"stalled page: shown={shown!r}, bad={[x[:8] for x in bad]}, running={[(r['sha'][:8], r['state']) for r in st['running']]}; "
                f"silent version bad={mute_bad}, findings={[(f['id'], f['body'][90:150]) for f in finds]}, errors={o.errors[:1]}")


SCENARIOS += [s_load_comb_k1_stall_after_hello]



# ---------------------------------------------------------------- BQ-k1-map: code nodes draw on their own node; approvals read plainly
K1_MAP = r"""nodach.on("prop", async () => {
  const r = await nodach.propose({kind: "comment", item: "DEF-alpha", body: {text: "From the card of CODE-terms"}});
  nodach.draw('<p id="said">' + (r && r.ok ? "written" : "not written") + '</p>');
});
nodach.ready(async ctx => {
  const terms = await nodach.read({type: "term"}), decisions = await nodach.read({type: "decision"}), all = await nodach.read({});
  const others = all.filter(n => n.type !== "term").length;
  if (ctx.surface === "node") nodach.draw('<b id="n">' + terms.length + ' terms</b>');
  else if (ctx.surface === "card") nodach.draw('<b id="c">Card: ' + terms.length + ' terms · ' + decisions.length + ' decisions · ' + others + ' others</b><button id="prop" data-act="prop">Suggest a comment</button>');
  else nodach.draw('<b id="p">Panel: ' + terms.length + ' terms</b>');
});"""


async def k1_in(p, slot_sel, sel):
    try:
        return await p.frame_locator(f"{slot_sel} iframe").first.locator(sel).inner_text(timeout=5000)
    except Exception:
        return ""


async def k1_click(p, slot_sel, sel):
    """Click inside a box the way a person does, at its place on screen. Playwright's own click inside a frame misses
    when the map is zoomed (the frame is scaled), so it goes through the mouse."""
    inner = await p.frame_locator(f"{slot_sel} iframe").first.locator(sel).evaluate("e => { const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; }")
    x, y = await p.evaluate("([s, ix, iy]) => { const f = document.querySelector(s + ' iframe'), r = f.getBoundingClientRect(), k = r.width / f.offsetWidth;"
                            " return [r.x + (f.clientLeft + ix) * k, r.y + (f.clientTop + iy) * k]; }", [slot_sel, inner[0], inner[1]])
    await p.mouse.click(x, y)


async def click_node_top(p, cid):
    """A code node's face is a sealed box that takes its own clicks: open the node by its label, at the top."""
    await p.locator(f'.react-flow__node[data-id="{cid}"]').click(position={"x": 30, "y": 8}); await p.wait_for_timeout(700)


def k1_map_hub():
    H = team_hub(); H["authors"] = True
    for slug in ("alpha", "beta"):
        k1_add(H, "item.create", None, {"id": "DEF-" + slug, "type": "term", "title": slug.title(), "body": "A test term.", "status": "agreed", "refs": []})
    k1_add(H, "item.create", None, {"id": "D-secret", "type": "decision", "title": "Not for code nodes", "body": "x", "status": "agreed", "refs": []})
    return H


async def s_k1_map_draws_in_node(b):
    """BQ-k1-map: CODE-terms, approved by Nowed with the reads it names (terms only), sits on the Definitions planet
    as meta.code.planet says. It draws its count of terms inside its own node there, sealed like the dock's panel.
    He opens it: the open card holds a bigger box of its own, where it reads terms but gets no decisions or anything
    else, whatever it asks for. From the card it proposes a comment, which is written only when he confirms. A code
    node that names no planet sits on the Code planet. Closing the card takes its box away."""
    H = k1_map_hub()
    code = k1_code(K1_MAP); code.update({"planet": "term", "reads": ["term"], "summary": "Counts the terms on the Definitions planet."})
    k1_add(H, "item.create", None, {"id": "CODE-terms", "type": "code", "title": "Term counter", "status": "open", "refs": ["BQ-k1-map"], "meta": {"code": code}}, via="claude-connector")
    k1_add(H, "status", "CODE-terms", {"status": "approved", "sha256": code["sha256"], "reads": ["term"]})
    lone = k1_code("nodach.ready(ctx => nodach.draw('<b id=\"n\">lone ' + ctx.surface + '</b>'));")
    k1_add(H, "item.create", None, {"id": "CODE-lone", "type": "code", "title": "No planet named", "status": "open", "refs": [], "meta": {"code": lone}})
    k1_add(H, "status", "CODE-lone", {"status": "approved", "sha256": lone["sha256"]})
    o = await open_teams_canvas(b, H, "Morami49", True)
    await fly_to_system(o, "home")
    planets = await world_ids(o)
    await click_node(o, "pl:home:definitions"); await o.wait_for_timeout(1500)
    on_defs = await world_ids(o)
    face = await k1_in(o, '[data-k1slot="CODE-terms"][data-k1surface="node"]', "#n")
    face_sandbox = await o.evaluate("(document.querySelector('[data-k1slot=\"CODE-terms\"][data-k1surface=\"node\"] iframe') || {}).getAttribute?.('sandbox') || ''")
    await shot(o, "s_k1_map-1-draws-in-its-node")
    await click_node_top(o, "CODE-terms"); await o.wait_for_timeout(1500)
    card = await k1_in(o, '[data-k1slot="CODE-terms"][data-k1surface="card"]', "#c")
    card_info = await o.evaluate("(document.querySelector('[data-k1slot=\"CODE-terms\"][data-k1surface=\"card\"] .k1-cinfo') || {}).innerText || ''")
    state = await o.evaluate("NodachK1.state()")
    await shot(o, "s_k1_map-2-draws-in-its-open-card")
    await k1_click(o, '[data-k1slot="CODE-terms"][data-k1surface="card"]', "#prop"); await o.wait_for_timeout(600)
    ask = await o.evaluate("(document.querySelector('[data-k1slot=\"CODE-terms\"] [data-k1ask]') || {}).innerText || ''")
    no_write_yet = not any(x["event"]["kind"] == "comment" for x in H["posts"])
    await shot(o, "s_k1_map-3-card-proposal-asks-first")
    await o.click('[data-k1slot="CODE-terms"][data-k1surface="card"] [data-k1="yes"]'); await o.wait_for_timeout(900)
    com = [x["event"] for x in H["posts"] if x["event"]["kind"] == "comment"]
    said = await k1_in(o, '[data-k1slot="CODE-terms"][data-k1surface="card"]', "#said")
    await click_node_top(o, "CODE-terms"); await o.wait_for_timeout(700)   # closes the card
    after_close = await o.evaluate("NodachK1.state().boxes.map(b => b.surface).sort()")
    await fly_to_system(o, "home")
    await click_node(o, "pl:home:code"); await o.wait_for_timeout(1500)
    lone_face = await k1_in(o, '[data-k1slot="CODE-lone"][data-k1surface="node"]', "#n")
    n_terms = int(face.split(" ")[0]) if face.split(" ")[0].isdigit() else -1
    c = card.replace("Card: ", "").split(" · ")
    ok = ("pl:home:definitions" in planets and "pl:home:code" in planets and "CODE-terms" in on_defs and "CODE-lone" not in on_defs
          and n_terms >= 2 and face_sandbox == "allow-scripts"
          and len(c) == 3 and c[0] == f"{n_terms} terms" and c[1] == "0 decisions" and c[2] == "0 others"
          and "Running here, sealed" in card_info
          and sorted(set(x["surface"] for x in state["boxes"] if x["id"] == "CODE-terms")) == ["card", "panel"]
          and state["running"] and next(r for r in state["running"] if r["id"] == "CODE-terms")["reads"] == ["term"]
          and "proposes a comment on DEF-alpha" in ask and no_write_yet
          and len(com) == 1 and com[0]["item"] == "DEF-alpha" and com[0]["body"]["text"] == "From the card of CODE-terms" and said == "written"
          and "card" not in after_close and lone_face == "lone node" and not o.errors)
    return ok, (f"planets={[x for x in planets if x.startswith('pl:home')]}, on definitions={[x for x in on_defs if x.startswith('CODE')]}, face={face!r} sandbox={face_sandbox!r}, card={card!r}, "
                f"card info={card_info[:60]!r}, boxes={state['boxes']}, ask={ask[:70]!r}, no write before confirm={no_write_yet}, comments={[(e['item'], e['body'].get('text')) for e in com]}, said={said!r}, "
                f"after close={after_close}, lone={lone_face!r}, errors={o.errors[:2]}")


async def s_k1_map_approval_shows_tests(b):
    """BQ-k1-map: an agent writes CODE-agenda and its testing Brief reports that both scenarios passed on its branch
    for that exact version (an older version's failing report doesn't count). Nowed opens the code node on the map:
    the approval says in plain words what it does, that it may read terms and nothing else, and that all 2 scenarios
    passed in BRIEF-agenda-tests; the source is folded away, one click opens it. He approves in the card: the
    approval names the reads, and the node starts drawing. The agent then widens the reads without changing the
    source: the device keeps the approved reads and asks again. Without a summary, test results or declared reads, the
    approval says so; with a failed scenario it says which, and the button reads Approve anyway."""
    H = k1_map_hub()
    code = k1_code(K1_MAP); code.update({"reads": ["term"], "summary": "Counts the terms and shows the count in its node."})
    k1_add(H, "item.create", None, {"id": "CODE-agenda", "type": "code", "title": "Agenda", "status": "open", "refs": ["BQ-k1-map"], "meta": {"code": code}}, via="claude-connector")
    k1_add(H, "item.create", None, {"id": "BRIEF-agenda-tests", "type": "brief", "title": "Test CODE-agenda", "body": "Run its scenarios", "status": "done", "refs": ["CODE-agenda"],
                                    "meta": {"goal": "test it", "tests": {"code": "CODE-agenda", "sha256": code["sha256"], "branch": "sw-agenda"}}}, via="claude-connector")
    k1_add(H, "comment", "BRIEF-agenda-tests", {"text": "Ran both", "report": {"did": "ran the scenarios", "why": "testing Brief", "results": [
        {"scenario": "s_k1_agenda_draws_count", "passed": True}, {"scenario": "s_k1_agenda_reads_terms_only", "passed": True, "note": "0 decisions seen"}]}}, via="claude-connector")
    k1_add(H, "item.create", None, {"id": "BRIEF-agenda-old", "type": "brief", "title": "Test an older CODE-agenda", "body": "x", "status": "done", "refs": [],
                                    "meta": {"tests": {"code": "CODE-agenda", "sha256": "0" * 64, "branch": "sw-old"}}}, via="claude-connector")
    k1_add(H, "comment", "BRIEF-agenda-old", {"text": "old", "report": {"did": "x", "why": "x", "results": [{"scenario": "s_old_broke", "passed": False}]}}, via="claude-connector")
    bare = k1_code("nodach.ready(() => nodach.draw('bare'));")
    k1_add(H, "item.create", None, {"id": "CODE-bare", "type": "code", "title": "Bare", "status": "open", "refs": [], "meta": {"code": bare}}, via="claude-connector")
    risky = k1_code("nodach.ready(() => nodach.draw('risky'));"); risky.update({"reads": [], "summary": "Shows a word."})
    k1_add(H, "item.create", None, {"id": "CODE-risky", "type": "code", "title": "Risky", "status": "open", "refs": [], "meta": {"code": risky}}, via="claude-connector")
    k1_add(H, "item.create", None, {"id": "BRIEF-risky-tests", "type": "brief", "title": "Test CODE-risky", "body": "x", "status": "done", "refs": [],
                                    "meta": {"tests": {"code": "CODE-risky", "sha256": risky["sha256"], "branch": "sw-risky"}}}, via="claude-connector")
    k1_add(H, "comment", "BRIEF-risky-tests", {"text": "one failed", "report": {"did": "x", "why": "x", "results": [
        {"scenario": "s_k1_risky_draws", "passed": True}, {"scenario": "s_k1_risky_on_phone", "passed": False, "note": "box too tall"}]}}, via="claude-connector")
    o = await open_teams_canvas(b, H, "Morami49", True)
    await fly_to_system(o, "home"); await click_node(o, "pl:home:code"); await o.wait_for_timeout(900)
    await click_node_top(o, "CODE-agenda"); await o.wait_for_timeout(900)
    S = '[data-k1slot="CODE-agenda"][data-k1surface="card"]'
    card = await o.evaluate(f"(document.querySelector('{S} [data-k1approve]') || {{}}).innerText || ''")
    parts = await o.evaluate(f"""(() => {{ const q = s => (document.querySelector('{S} ' + s) || {{}}); return {{
        summary: q('[data-k1summary]').innerText, reads: q('[data-k1reads]').innerText, tests: q('[data-k1tests]').dataset?.k1tests,
        rows: [...document.querySelectorAll('{S} [data-k1test]')].map(x => x.innerText), folded: !q('[data-k1src]').open,
        button: q('[data-k1=approve]').innerText }}; }})()""")
    face_before = await o.evaluate("!!document.querySelector('[data-k1slot=\"CODE-agenda\"] iframe')")
    await shot(o, "s_k1_map-4-approval-in-plain-words")
    await o.click(f"{S} [data-k1src] summary"); await o.wait_for_timeout(200)
    src_open = await o.evaluate(f"(() => {{ const d = document.querySelector('{S} [data-k1src]'); return d.open && d.innerText.includes('nodach.ready'); }})()")
    await shot(o, "s_k1_map-5-source-one-click-away")
    await o.click(f'{S} [data-k1="approve"]'); await o.wait_for_timeout(1800)
    appr = [x["event"] for x in H["posts"] if x["event"]["kind"] == "status" and x["event"].get("item") == "CODE-agenda"]
    card_runs = await k1_in(o, S, "#c")
    await shot(o, "s_k1_map-6-approved-runs-in-card")
    # the agent widens the reads, same source: the device keeps the approved reads and asks again
    wide = dict(code); wide["reads"] = ["decision", "term"]
    k1_add(H, "item.edit", "CODE-agenda", {"meta": {"code": wide}}, via="claude-connector")
    await o.reload(); await o.wait_for_timeout(2000)
    st_wide = await o.evaluate("NodachK1.state().running.filter(r => r.id === 'CODE-agenda')")
    async def approval_in_card(cid, sel=""):   # 23 Dec: no dock; each approval is in its code node's card
        await o.evaluate(f"select('{cid}')"); await o.wait_for_timeout(900)
        return await o.evaluate(f"(document.querySelector('[data-k1slot=\"{cid}\"][data-k1surface=\"card\"] [data-k1approve=\"{cid}\"] {sel}') || {{}}).innerText || ''")
    dock = await approval_in_card("CODE-agenda", "[data-k1reads]")
    bare_t = await approval_in_card("CODE-bare")
    risky_t = await approval_in_card("CODE-risky")
    await shot(o, "s_k1_map-7-card-failed-test")
    ok = ("Counts the terms" in parts["summary"] and parts["reads"].strip() == "Terms, nothing else" and parts["tests"] == "passed"
          and "All 2 scenarios passed in BRIEF-agenda-tests" in card and "sw-agenda" in card and "s_old_broke" not in card
          and parts["rows"] == ["Passed · s_k1_agenda_draws_count", "Passed · s_k1_agenda_reads_terms_only 0 decisions seen"]
          and parts["folded"] and src_open and parts["button"] == "Approve and run" and not face_before
          and len(appr) == 1 and appr[0]["body"].get("reads") == ["term"] and appr[0]["body"].get("sha256") == code["sha256"] and not appr[0].get("via")
          and card_runs.startswith("Card: ") and "0 decisions" in card_runs
          and len(st_wide) == 1 and st_wide[0]["reads"] == ["term"] and dock.strip() == "Decisions, Terms, nothing else"
          and "Its author didn't say" in bare_t and "everything you can read" in bare_t and "No testing Brief has reported" in bare_t and "Approve without test results" in bare_t
          and "1 of 2 scenarios failed" in risky_t and "Failed · s_k1_risky_on_phone box too tall" in risky_t and "nothing on the record" in risky_t and "Approve anyway" in risky_t
          and not o.errors)
    return ok, (f"parts={parts}, card has tests={'All 2 scenarios passed' in card}, source opens={src_open}, face before={face_before}, approval={[(e['body'].get('reads'), e.get('via')) for e in appr]}, "
                f"card runs={card_runs!r}, after widening={st_wide}, dock reads={dock!r}, bare={bare_t[:160]!r}, risky={risky_t[:200]!r}, errors={o.errors[:2]}")


SCENARIOS += [s_k1_map_draws_in_node, s_k1_map_approval_shows_tests]


# ---------------------------------------------------------------- BQ-k1-map (23 Dec): no floating dock; a control node instead
def k1_device_hub(H=None):
    """One code node running for Nowed (CODE-count) and one whose new version waits for his approval (CODE-new)."""
    H = H or team_hub(); H["authors"] = True; H.setdefault("docs", [])
    run = k1_code("nodach.ready(ctx => nodach.draw('<b id=\"v\">counting · ' + ctx.surface + '</b>'));")
    k1_add(H, "item.create", None, {"id": "CODE-count", "type": "code", "title": "Counter", "status": "open", "refs": [], "meta": {"code": run}})
    k1_add(H, "status", "CODE-count", {"status": "approved", "sha256": run["sha256"]})
    new = k1_code("nodach.ready(() => nodach.draw('new'));"); new.update({"reads": ["term"], "summary": "Shows a word."})
    k1_add(H, "item.create", None, {"id": "CODE-new", "type": "code", "title": "Newcomer", "status": "open", "refs": [], "meta": {"code": new}}, via="claude-connector")
    return H


async def s_k1_map_no_dock(b):
    """23 Dec: on Nowed's phone the K1 dock floated over the Confirm button in Approvals. Now there is no dock: with a
    code node running and another waiting for his approval, Approvals' Confirm is what a tap at its centre lands on.
    The running box is kept alive unseen (it takes no space), and the waiting version reaches him through My queue,
    whose badge counts it and whose card says what to do."""
    H = k1_device_hub(ap_hub())
    p = await open_ap_device(b, H, "phone", phone=True)
    await p.wait_for_timeout(2500)
    await p.evaluate("document.querySelector('.apConfirm')?.scrollIntoView({block: 'center'})"); await p.wait_for_timeout(200)
    hit = await p.evaluate("""(() => { const c = document.querySelector('.apConfirm'); if (!c) return 'no confirm button';
      const r = c.getBoundingClientRect(), e = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
      return e && (e === c || c.contains(e)) ? 'confirm' : (e ? e.tagName + '#' + e.id + '.' + e.className : 'nothing'); })()""")
    page = await p.evaluate("""(() => { const k = document.getElementById('k1Keep'), r = k ? k.getBoundingClientRect() : null;
      return {dock: !!document.getElementById('k1Dock'), keep: r ? [r.width, r.height] : null, inert: !!k?.inert,
              state: NodachK1.state(), badge: document.getElementById('queueBadge').hidden ? '' : document.getElementById('queueBadge').textContent,
              queued: myQueue().map(x => x.i.id)}; })()""")
    await shot(p, "s_k1_map_no_dock-1-phone-approvals-confirm-clear")
    await p.evaluate("show('queue')"); await p.wait_for_timeout(400)
    queue = await p.evaluate("(document.querySelector('[data-q=\"CODE-new\"]') || {}).innerText || ''")
    await p.evaluate("document.querySelector('[data-q=\"CODE-new\"]')?.scrollIntoView({block: 'center'})"); await p.wait_for_timeout(200)
    await shot(p, "s_k1_map_no_dock-2-phone-my-queue-asks-approval")
    running = [r["id"] for r in page["state"]["running"]]
    ok = (hit == "confirm" and not page["dock"] and page["keep"] is not None and page["keep"][0] <= 1 and page["keep"][1] <= 1 and page["inert"]
          and running == ["CODE-count"] and any(x["surface"] == "panel" for x in page["state"]["boxes"])
          and "CODE-new" in page["queued"] and "CODE-count" not in page["queued"] and page["badge"] == str(len(page["queued"]))
          and "waits for your approval" in queue and not p.errors)
    return ok, f"tap at Confirm's centre hits {hit!r}, dock={page['dock']}, keeper size={page['keep']} inert={page['inert']}, running={running}, queue badge={page['badge']!r}, queue card={queue[:90]!r}, errors={p.errors[:2]}"


async def s_k1_map_device_node_pauses(b):
    """23 Dec: the dock's device-wide controls are a control node on the Code planet, "Code nodes on this device". It
    says how many run here and links to each; the code node waiting for his approval wears a badge on its node. Its
    switch pauses every code node on this device (a local setting: nothing is written, and it holds after a reload),
    and turns them back on."""
    H = k1_device_hub()
    o = await open_teams_canvas(b, H, "Morami49", True)
    await fly_to_system(o, "home"); await click_node(o, "pl:home:code"); await o.wait_for_timeout(1800)
    ids = await canvas_ids(o)
    badge = await o.evaluate("(document.querySelector('[data-k1badge=\"CODE-new\"]') || {}).innerText || ''")
    no_badge = await o.evaluate("!document.querySelector('[data-k1badge=\"CODE-count\"]')")
    card = await open_ctl(o, "ctl:k1device")
    links = await o.evaluate("[...document.querySelectorAll('[data-ctl=\"ctl:k1device\"] [data-k1running]')].map(x => x.dataset.k1running)")
    waits = await o.evaluate("[...document.querySelectorAll('[data-ctl=\"ctl:k1device\"] [data-k1waiting]')].map(x => x.dataset.k1waiting)")
    await shot(o, "s_k1_map_device_node-1-control-node-and-badge")
    posts0 = len(H["posts"])
    await act(o, "ctl:k1device", "k1pause", 900)
    paused = await o.evaluate("[NodachK1.state().running.length, document.querySelectorAll('iframe.k1-box').length, localStorage.getItem('nodach.k1.off')]")
    paused_card = await o.inner_text('[data-ctl="ctl:k1device"]')
    await shot(o, "s_k1_map_device_node-2-paused")
    await o.reload(); await o.wait_for_timeout(1500)
    after_reload = await o.evaluate("NodachK1.state().running.length")
    await fly_to_system(o, "home"); await click_node(o, "pl:home:code"); await o.wait_for_timeout(600)
    await open_ctl(o, "ctl:k1device")
    await act(o, "ctl:k1device", "k1pause", 1800)
    resumed = await o.evaluate("NodachK1.state().running.map(r => r.id)")
    resumed_card = await o.inner_text('[data-ctl="ctl:k1device"]')
    await o.click('[data-ctl="ctl:k1device"] [data-act="k1open"][data-id="CODE-count"]'); await o.wait_for_timeout(900)
    opened = await o.evaluate("S.sel")
    await shot(o, "s_k1_map_device_node-3-on-again-link-opens-node")
    ok = ("ctl:k1device" in ids and "CODE-count" in ids and "CODE-new" in ids and badge == "Needs your approval" and no_badge
          and "1 code node running on this device" in card and "Pause on this device" in card and links == ["CODE-count"] and waits == ["CODE-new"]
          and paused == [0, 0, "true"] and "Paused on this device" in paused_card and "Turn on here" in paused_card
          and after_reload == 0 and resumed == ["CODE-count"] and "Pause on this device" in resumed_card
          and opened == "CODE-count" and len(H["posts"]) == posts0 and not o.errors)
    return ok, (f"ids has control={'ctl:k1device' in ids}, badge={badge!r} (none on the running one: {no_badge}), card={card[:80]!r}, links={links}, waiting={waits}, "
                f"paused={paused}, paused card={paused_card[:60]!r}, after reload running={after_reload}, resumed={resumed}, opened={opened!r}, writes={len(H['posts']) - posts0}, errors={o.errors[:2]}")


SCENARIOS += [s_k1_map_no_dock, s_k1_map_device_node_pauses]


async def s106_old_words_keep_their_meaning(b):
    """BQ-term-dating (357a a): 'capability' became 'permission' on 8 Dec. Nowed opens a reply from 18 Nov that says
    'capability': under its text Studio says what the word meant on that date and links the node that holds that
    meaning now. A reply written after the change gets no note. The context pack lists the word that changed."""
    H = team_hub(); H["authors"] = True
    n = [0]
    def add(kind, item, body, ts):
        n[0] += 1
        H["docs"].append({"doc_id": f"tm{n[0]}", "event": {"ts": ts, "kind": kind, "item": item, "body": body, "branch": "main",
                          "author": {"id": "github:Morami49", "label": "Morami49", "role": "owner"}}})
    add("item.create", None, {"id": "R-old", "type": "idea", "title": "Grants", "body": "A grant hands over a capability."}, "2026-11-18T10:00:00.000Z")
    add("item.create", None, {"id": "DEF-capability", "type": "term", "title": "Capability", "body": "What a key may do.", "status": "agreed"}, "2026-11-29T22:40:00.000Z")
    add("item.create", None, {"id": "DEF-permission", "type": "term", "title": "Permission", "body": "What a key may do.", "status": "agreed",
                              "meta": {"formerly": [{"word": "capability", "until": "2026-12-08"}]}}, "2026-12-08T15:40:00.000Z")
    add("item.edit", "DEF-capability", {"body": "An underlying function of Nodach."}, "2026-12-08T15:40:01.000Z")
    add("item.create", None, {"id": "R-new", "type": "idea", "title": "Relays", "body": "A new capability: relays."}, "2026-12-09T10:00:00.000Z")
    o = await open_teams_canvas(b, H, "Morami49", True)
    async def note(i):
        await o.evaluate(f"select({json.dumps(i)})"); await o.wait_for_timeout(500)
        return await o.evaluate("(document.querySelector('#inspTerms') || {}).innerText || ''")
    old, new = await note("R-old"), await note("R-new")
    await note("R-old"); await shot(o, "s108-1-old-word-note")
    pack = await o.evaluate("renderPack(), document.querySelector('#pack').textContent")
    ok = ("capability meant Permission: What a key may do." in old and "DEF-permission" in old and "2026-11-18" in old and new == ""
          and '"capability" until 2026-12-08 meant: Permission' in pack and not o.errors)
    return ok, f"old={old!r}, new={new!r}, pack has it={'until 2026-12-08' in pack}, errors={o.errors[:1]}"


SCENARIOS += [s106_old_words_keep_their_meaning]


# ---------------------------------------------------------------- BQ-two-device-confirm slice 1: approvals on the hub
AP_SHA = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678"


def ap_hub():
    """A stand-in hub for approvals, shared by several browser contexts (each context is one device: like the real
    hub's device cookie, its registration belongs to that browser). It applies the same rules as hub_core::approvals
    (same device twice, an expired first confirm, someone else); the Rust tests prove the rules, this proves the page."""
    return {"now": 1_796_800_000_000, "window": 10 * 60 * 1000, "devices": {}, "posts": [], "approvals": [{
        "id": "APPROVAL-pr-121", "title": "Merge #121: Two-device confirm, slice 1", "state": "waiting", "window_ms": 600000,
        "target": {"kind": "pr", "repo": "Morami49/nodach-studio", "pr": 121, "sha": AP_SHA, "url": "https://github.com/Morami49/nodach-studio/pull/121"},
        "review_url": "https://claude.ai/code/artifact/two-device-review",
        "checks": [{"name": "no-hold-label", "conclusion": "failure", "url": ""}] + [{"name": n, "conclusion": "success", "url": f"https://github.com/x/runs/{n}"}
                   for n in ["engine", "hub", "studio", "actionmap", "scripts"]],
        "tests": {"summary": "5 of 5 test suites passed", "url": "https://github.com/x/runs/engine", "passed": True},
        "first": None, "approved": None, "merged": None}]}


async def open_ap_device(b, H, name, login="Morami49", owner=True, phone=False):
    import urllib.parse
    html = ('<!doctype html><html lang=en><head><meta charset=utf-8><style>:root{color-scheme:light}body{margin:0;font:14px system-ui}[hidden]{display:none!important}</style>'
            '<script>window.__nodachBuild="test";window.__nodachEnv="staging";window.__nodachPollMs=60000;window.__nodachLiveMs=0;window.__nodachNoCache=1;</script>'
            f'<script>{SHIM.read_text()}</script></head><body>{PAGE.read_text()}</body></html>')

    async def serve(route):
        req = route.request; path = urllib.parse.urlparse(req.url).path
        js = lambda v, status=200: route.fulfill(status=status, body=json.dumps(v), content_type="application/json")
        dev = H["devices"].get(name)
        if path in ("/studio", "/studio/"): return await route.fulfill(body=html, content_type="text/html")
        if path == "/health": return await route.fulfill(body="ok test", content_type="text/plain")
        if path == "/studio/api/me": return await js({"login": login, "id": f"github:{login}", "owner": owner})
        if path == "/studio/api/profiles": return await js({"account": {"id": f"acct:github:{login.lower()}"}, "profiles": PROFILES, "connections": []})
        if path == "/studio/api/genesis": return await js(GENESIS)
        if path == "/studio/api/events" and req.method == "GET":   # empty unless a scenario puts a record in H["docs"]
            d = H.get("docs", []); after = int(urllib.parse.parse_qs(urllib.parse.urlparse(req.url).query).get("after", ["0"])[0]); page = d[after:after + 500]
            return await js({"events": page, "next": after + len(page), "total": len(d)})
        if path == "/studio/api/approvals":
            H["gets"] = H.get("gets", 0) + 1
            return await js({"approvals": H["approvals"], "device": dev, "approver": owner, "now": "x", "now_ms": H["now"]})
        if path == "/studio/api/approvals/device":
            b_ = json.loads(req.post_data or "{}")
            if b_.get("forget"): H["devices"].pop(name, None); return await js({"device": None})
            H["devices"][name] = {"id": f"dev-{name}", "label": b_.get("label") or name}
            return await js({"device": H["devices"][name]})
        if path == "/studio/api/approvals/confirm":
            b_ = json.loads(req.post_data or "{}"); H["posts"].append((name, b_)); now = H["now"]
            a = next((x for x in H["approvals"] if x["id"] == b_.get("item")), H["approvals"][0])
            if H.get("confirm_delay_ms"):   # BQ-approvals-misfire: the real confirm waits 5-12 s on the code host
                import asyncio
                await asyncio.sleep(H["confirm_delay_ms"] / 1000)
            refuse = lambda e: js({"error": e, "refused": True}, 403)
            if req.headers.get("x-nodach-studio") != "1": return await refuse("missing x-nodach-studio header")
            if not owner: return await refuse(f"only an approver confirms {a['id']}; {login} isn't one (someone else can't approve for Nowed)")
            if not dev: return await refuse("this browser isn't a registered device yet")
            if a.get("withdrawn"): return await refuse(f"{a['id']} was withdrawn: reopen it first, then confirm again from two devices")
            sha = a["target"]["sha"]   # rule 6 (hub_core::approvals::decide): only the head the card showed
            if not b_.get("sha"): return await refuse("this confirm doesn't say which version its card showed: reload Approvals")
            if b_["sha"] != sha: return await refuse(f"your card showed #{a['target']['pr']} at {b_['sha'][:7]}, but its head is now {sha[:7]}: reload Approvals, look at the new version, then confirm")
            f, note = a["first"], ""
            if f and now > f["at"] + H["window"]:
                note = f"The confirm from {f['label']} expired: this counts as a new first confirm."; f = None
            if f and f["device"] == dev["id"]:
                return await refuse(f"same device twice: {f['label']} already confirmed {a['id']}. Confirm on your other device.")
            c = {"login": login, "device": dev["id"], "label": dev["label"], "sha": sha, "at": now}
            a["stale"] = None
            if f: a["approved"] = [f, c]; a["state"] = "approved"; return await js({"step": 2, "note": "", "approval": a})
            a["first"] = c; a["state"] = "confirmed-once"; return await js({"step": 1, "note": note, "approval": a})
        if path == "/studio/api/approvals/withdraw":
            b_ = json.loads(req.post_data or "{}"); H.setdefault("withdraws", []).append((name, b_))
            a = next(x for x in H["approvals"] if x["id"] == b_.get("item"))
            if not owner: return await js({"error": "only a hub owner withdraws an approval", "refused": True}, 403)
            if b_.get("reopen"): a["withdrawn"] = None; a["state"] = "waiting"
            else: a.update(withdrawn={"by": f"github:{login}", "at": "x", "why": b_.get("why", "")}, first=None, approved=None, stale=None, state="withdrawn")
            return await js({"status": "open" if b_.get("reopen") else "withdrawn", "approval": a, "hold": {"lines": ["#121: hold back on"]}})
        if path == "/studio/api/private": return await js({"error": "no private store"}, 503)
        return await route.fulfill(status=404, body="")
    ctx = await b.new_context(**({"viewport": {"width": 390, "height": 844}, "is_mobile": True, "has_touch": True} if phone else {"viewport": {"width": 1280, "height": 900}}))
    await ctx.add_init_script(nav_init(False))
    await ctx.route("http://hub.test/**", serve)
    page = await ctx.new_page(); errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    await page.goto("http://hub.test/studio"); await page.wait_for_timeout(1000)
    await page.evaluate("show('approvals')"); await page.wait_for_timeout(400)
    page.errors = errors
    return page


async def ap_card(p):
    return await p.evaluate("""() => { const c = document.querySelector('[data-approval="APPROVAL-pr-121"]'); if (!c) return null;
      return {state: c.dataset.state, text: c.querySelector('[data-ap-state]').innerText, review: c.querySelector('[data-review]')?.href || '',
        sha: c.querySelector('[data-sha]').innerText, checks: [...c.querySelectorAll('[data-check]')].map(x => x.dataset.check),
        tests: c.querySelector('[data-tests]')?.innerText || '', note: c.querySelector('.apNote')?.innerText || '',
        btn: c.querySelector('.apConfirm') ? {text: c.querySelector('.apConfirm').innerText, disabled: c.querySelector('.apConfirm').disabled} : null}; }""")


async def s_two_device_confirm_two_devices_approve(b):
    """Nowed approves a held PR from his laptop, tries again on the laptop by mistake and is told to use his other
    device, then confirms on his phone: the approval shows the review page, the exact head, checks and tests, and ends Approved."""
    H = ap_hub()
    lap = await open_ap_device(b, H, "laptop")
    before = await ap_card(lap)
    await shot(lap, "two-device-1-waiting")
    await lap.fill("#apLabel", "Laptop"); await lap.click("#apRegister"); await lap.wait_for_timeout(300)
    await lap.click(".apConfirm"); await lap.wait_for_timeout(400)
    once = await ap_card(lap)
    await shot(lap, "two-device-2-first-confirm")
    # the page won't offer a second confirm here; a stale page (or a crafted request) that sends one is refused by the hub
    stale = await lap.evaluate("""async () => { const r = await apPost('/studio/api/approvals/confirm', {item:'APPROVAL-pr-121', sha:'a1b2c3d4e5f60718293a4b5c6d7e8f9012345678'});
      return {status: r.status, body: await r.json()}; }""")
    twice = dict(once, note=stale["body"].get("error", "") if stale["status"] == 403 else "")
    H["now"] += 3 * 60 * 1000
    phone = await open_ap_device(b, H, "phone")
    await phone.fill("#apLabel", "Phone"); await phone.click("#apRegister"); await phone.wait_for_timeout(300)
    await phone.click(".apConfirm"); await phone.wait_for_timeout(400)
    done = await ap_card(phone)
    await shot(phone, "two-device-4-approved-on-phone")
    ok = (before and before["btn"] and before["btn"]["disabled"] and before["review"].endswith("/artifact/two-device-review")
          and before["sha"] == AP_SHA[:7] and before["checks"][:2] == ["no-hold-label", "engine"] and "5 of 5" in before["tests"]
          and once["state"] == "confirmed-once" and "1 of 2" in once["text"] and "Laptop" in once["text"]
          and once["btn"]["disabled"] and "use your other device" in once["btn"]["text"]
          and "same device twice" in twice["note"] and twice["state"] == "confirmed-once"
          and done["state"] == "approved" and "Laptop and Phone" in done["text"] and done["btn"] is None
          and len(H["posts"]) == 3 and not lap.errors and not phone.errors)
    return ok, f"before={before and before['btn']}, once={once and once['text'][:40]!r}, twice={twice and twice['note'][:40]!r}, done={done and done['text'][:50]!r}, errors={(lap.errors + phone.errors)[:1]}"


async def s_two_device_confirm_refusals_shown(b):
    """Someone else (a member, not an approver) sees the approval but the hub refuses their confirm and the page says
    why; and when Nowed's second confirm comes after the 10 minutes, it starts again as a new first confirm."""
    H = ap_hub()
    H["devices"]["friend"] = {"id": "dev-friend", "label": "Friend laptop"}
    fr = await open_ap_device(b, H, "friend", login="friend", owner=False)
    notice = await fr.evaluate("document.querySelector('#apDevice').innerText")
    await fr.click(".apConfirm"); await fr.wait_for_timeout(400)
    other = await ap_card(fr)
    await shot(fr, "two-device-5-someone-else-refused")
    H["devices"]["laptop"] = {"id": "dev-laptop", "label": "Laptop"}; H["devices"]["phone"] = {"id": "dev-phone", "label": "Phone"}
    lap = await open_ap_device(b, H, "laptop")
    await lap.click(".apConfirm"); await lap.wait_for_timeout(400)
    H["now"] += 11 * 60 * 1000
    phone = await open_ap_device(b, H, "phone")
    await phone.click(".apConfirm"); await phone.wait_for_timeout(400)
    late = await ap_card(phone)
    toast = await phone.evaluate("document.querySelector('.toast')?.innerText || ''")
    await shot(phone, "two-device-6-expired-starts-again")
    ok = ("not an approver" in notice and "someone else" in other["note"] and other["state"] == "waiting"
          and late["state"] == "confirmed-once" and "Phone" in late["text"] and "expired" in toast and not fr.errors and not phone.errors)
    return ok, f"notice={'not an approver' in notice}, other={other['note'][:50]!r}, late={late['text'][:40]!r}, toast={toast[:50]!r}"


SCENARIOS += [s_two_device_confirm_two_devices_approve, s_two_device_confirm_refusals_shown]


# ---------------------------------------------------------------- BQ-approvals-misfire: confirm taps land only where meant
def ap_second(pr, sha_char, title):
    """Another held PR's approval, shaped like ap_hub's."""
    a = json.loads(json.dumps(ap_hub()["approvals"][0]))
    a.update(id=f"APPROVAL-pr-{pr}", title=f"Merge #{pr}: {title}")
    a["target"].update(pr=pr, sha=sha_char * 40, title=title, url=f"https://github.com/Morami49/nodach-studio/pull/{pr}")
    return a


async def s_approvals_misfire_ten_fast_taps_on_a_shifting_list(b):
    """18 Dec again, on purpose: Nowed taps Confirm on #121 ten times in two seconds while each confirm takes 2.5 s,
    and meanwhile a new held PR (#98) lands at the top of the list, so the card under his finger would change. One
    confirm goes out, for #121 at the head its card showed; the button says 'Confirming #121…' at once and every other
    Confirm is off; the list doesn't move until the hub answers; nothing is recorded on #98."""
    H = ap_hub(); H["confirm_delay_ms"] = 2500
    for a in H["approvals"]: a["target"]["title"] = "Two-device confirm, slice 1"
    H["devices"]["phone"] = {"id": "dev-phone", "label": "Phone"}
    ph = await open_ap_device(b, H, "phone", phone=True)
    box = await ph.evaluate("""(() => { const r = document.querySelector('[data-approval="APPROVAL-pr-121"] .apConfirm').getBoundingClientRect();
      return {x: r.x + r.width / 2, y: r.y + r.height / 2}; })()""")
    named = await ph.evaluate("document.querySelector('[data-approval=\"APPROVAL-pr-121\"] .apConfirm').innerText")
    H["approvals"].insert(0, ap_second(98, "9", "Hub wake rows"))   # the hub's list shifts under the finger
    await ph.mouse.click(box["x"], box["y"])
    await ph.wait_for_timeout(100)
    pending = await ph.evaluate("""(() => { const b = [...document.querySelectorAll('.apConfirm')];
      return {texts: b.map(x => x.innerText), off: b.every(x => x.disabled), busy: document.querySelector('[aria-busy="true"]')?.dataset.id || '',
              note: document.querySelector('[data-approval="APPROVAL-pr-121"] .apNote').innerText, cards: [...document.querySelectorAll('[data-approval]')].map(c => c.dataset.approval)}; })()""")
    await shot(ph, "approvals-misfire-1-confirming-on-phone")
    for _ in range(9):   # nine more taps at the same spot, and a redraw request in between (a poll, a sync)
        await ph.mouse.click(box["x"], box["y"]); await ph.wait_for_timeout(120)
    await ph.evaluate("renderApprovals(true)")
    during = await ph.evaluate("[...document.querySelectorAll('[data-approval]')].map(c => c.dataset.approval)")
    await ph.wait_for_timeout(3000)
    after = await ph.evaluate("[...document.querySelectorAll('[data-approval]')].map(c => [c.dataset.approval, c.dataset.state])")
    await shot(ph, "approvals-misfire-2-one-confirm-landed")
    posts = [p for _, p in H["posts"]]
    ok = (named.startswith("Confirm #121 on Phone") and len(posts) == 1 and posts[0]["item"] == "APPROVAL-pr-121" and posts[0]["sha"] == AP_SHA
          and posts[0]["pr"] == 121 and pending["off"] and pending["busy"] == "APPROVAL-pr-121" and "Confirming #121" in pending["texts"][0]
          and "Don't tap again" in pending["note"] and pending["cards"] == ["APPROVAL-pr-121"] and during == ["APPROVAL-pr-121"]
          and after == [["APPROVAL-pr-98", "waiting"], ["APPROVAL-pr-121", "confirmed-once"]] and not ph.errors)
    return ok, f"named={named!r}, posts={posts}, pending={pending}, during={during}, after={after}, errors={ph.errors[:1]}"


async def s_approvals_misfire_names_the_pr_and_refuses_an_old_card(b):
    """The second device sees which PR it confirms (number and title) before tapping. A card drawn before the head
    moved is refused by the hub, the page says why and shows the new head; the approval reads Stale with both heads."""
    H = ap_hub()
    for a in H["approvals"]: a["target"]["title"] = "Two-device confirm, slice 1"
    H["devices"]["laptop"] = {"id": "dev-laptop", "label": "Laptop"}; H["devices"]["phone"] = {"id": "dev-phone", "label": "Phone"}
    lap = await open_ap_device(b, H, "laptop")
    await lap.click(".apConfirm"); await lap.wait_for_timeout(400)
    phone = await open_ap_device(b, H, "phone", phone=True)
    seen = await phone.evaluate("""(() => { const c = document.querySelector('[data-approval="APPROVAL-pr-121"]');
      return {name: c.querySelector('[data-ap-name]').innerText, btn: c.querySelector('.apConfirm').innerText, state: c.querySelector('[data-ap-state]').innerText}; })()""")
    await shot(phone, "approvals-misfire-3-second-device-names-the-pr")
    # keep-fresh merges main into #121 while the phone's card still shows the old head
    a = H["approvals"][0]; old = a["target"]["sha"]; new = "f" * 40
    a["target"]["sha"] = new; a["first"] = None; a["state"] = "stale"; a["stale"] = {"sha": old, "now": new, "had": "confirmed-once", "at": "x"}
    await phone.click(".apConfirm"); await phone.wait_for_timeout(600)
    refused = await ap_card(phone)
    await shot(phone, "approvals-misfire-4-old-card-refused-now-stale")
    ok = (seen["name"] == "#121: Two-device confirm, slice 1" and seen["btn"].startswith("Confirm #121 on Phone") and "#121 confirmed on Laptop" in seen["state"]
          and len(H["posts"]) == 2 and H["posts"][1][1]["sha"] == old and refused["state"] == "stale" and "Stale" in refused["text"]
          and old[:7] in refused["text"] and new[:7] in refused["text"] and refused["sha"] == new[:7] and refused["btn"]["disabled"] is False
          and a["approved"] is None and not lap.errors and not phone.errors)
    return ok, f"seen={seen}, posts={len(H['posts'])}, refused={refused}"


async def s_approvals_misfire_withdraw_and_reopen(b):
    """Nowed takes back an approval he didn't mean (the 18 Dec ones had to be voided by hand): Withdraw asks once more
    in place, naming the PR, then the card reads Withdrawn, Confirm is gone and hold is back on. Reopen brings Confirm
    back with no confirms carried over."""
    H = ap_hub()
    a = H["approvals"][0]; a["target"]["title"] = "Two-device confirm, slice 1"
    a["first"] = {"login": "Morami49", "device": "dev-phone", "label": "Phone", "sha": AP_SHA, "at": H["now"]}
    a["approved"] = [a["first"], dict(a["first"], device="dev-laptop", label="Laptop")]; a["state"] = "approved"
    H["devices"]["laptop"] = {"id": "dev-laptop", "label": "Laptop"}
    lap = await open_ap_device(b, H, "laptop")
    await lap.click(".apWithdraw"); await lap.wait_for_timeout(200)
    armed = await lap.evaluate("document.querySelector('.apWithdraw').innerText")
    await shot(lap, "approvals-misfire-5-withdraw-asks-once-more")
    sent_early = len(H.get("withdraws", []))
    await lap.click(".apWithdraw"); await lap.wait_for_timeout(500)
    gone = await ap_card(lap)
    reopen = await lap.evaluate("!!document.querySelector('.apReopen')")
    await shot(lap, "approvals-misfire-6-withdrawn")
    await lap.click(".apReopen"); await lap.wait_for_timeout(500)
    back = await ap_card(lap)
    ok = (armed == "Yes, withdraw #121" and sent_early == 0 and H["withdraws"][0][1] == {"item": "APPROVAL-pr-121"}
          and gone["state"] == "withdrawn" and "Withdrawn" in gone["text"] and "hold is back on" in gone["text"] and gone["btn"] is None and reopen
          and H["withdraws"][1][1] == {"item": "APPROVAL-pr-121", "reopen": True} and back["state"] == "waiting" and back["btn"] and not back["btn"]["disabled"]
          and not lap.errors)
    return ok, f"armed={armed!r}, withdraws={H.get('withdraws')}, gone={gone}, back={back}"


SCENARIOS += [s_approvals_misfire_ten_fast_taps_on_a_shifting_list, s_approvals_misfire_names_the_pr_and_refuses_an_old_card,
              s_approvals_misfire_withdraw_and_reopen]


# ---------------------------------------------------------------- BQ-kinds-on-record: kinds made through Nodach, as a code node
K1_KINDS = (Path(__file__).parent / "code_kinds.js").read_text()


async def s_kinds_on_record_payment_stage(b):
    """BQ-kinds-on-record: CODE-kinds (the Kinds editor, a code node approved by Nowed to read kinds only) runs in
    its code node's card (23 Dec: no dock). Nowed's switch SW-kinds touches kinds. He defines Payment stage there: a field left without a data
    class is caught before anything is proposed; with every field classed, the proposal asks first and is written
    to the switch's branch only. He makes a node of it (Deposit, GBP 500.00), sees its fields and actions, and marks
    it due through its declared action, again confirmed. Nassar runs the same editor and sees no kinds: the switch's
    branch is Nowed's until he merges it."""
    H = team_hub(); H["authors"] = True
    k1_add(H, "branch.create", None, {"name": "sw-kinds", "fork_ts": "2026-12-08T10:01:00.000Z", "from": "main", "switch": "SW-kinds"})
    k1_add(H, "item.create", None, {"id": "SW-kinds", "type": "setting", "title": "Try kinds: Payment stage", "status": "on", "refs": ["D-switches", "BQ-kinds-on-record"],
                                    "meta": {"rswitch": {"branch": "sw-kinds", "owner": "github:Morami49", "audience": "owner", "touches": "kinds", "ends": "2099-01-01"}}})
    code = k1_code(K1_KINDS); code.update({"reads": ["kinds"], "summary": "The Kinds editor: define kinds, make their nodes, take their actions."})
    k1_add(H, "item.create", None, {"id": "CODE-kinds", "type": "code", "title": "Kinds", "status": "open", "refs": ["BQ-kinds-on-record"], "meta": {"code": code}}, via="claude-connector")
    k1_add(H, "status", "CODE-kinds", {"status": "approved", "sha256": code["sha256"], "reads": ["kinds"]})
    o = await open_teams_hub(b, H, "Morami49", True)
    await o.wait_for_timeout(1500)
    await o.evaluate("select('CODE-kinds')"); await o.wait_for_timeout(1200)
    C = '[data-k1slot="CODE-kinds"][data-k1surface="card"]'
    box = o.frame_locator(f"{C} iframe").first
    k1_text = lambda p, sel: k1_in(p, C, sel)   # what the card's box drew (the box this test works in)
    empty = await k1_text(o, "#root")
    await box.locator('button[data-act="tab"][data-value="new"]').click(); await o.wait_for_timeout(500)
    await box.locator("#nk_name").fill("payment_stage"); await box.locator("#nk_label").fill("Payment stage")
    await box.locator("#nk_statuses").fill("planned, due, paid")
    await box.locator("#f0_key").fill("amount"); await box.locator("#f0_type").select_option("money"); await box.locator("#f0_class").select_option("business"); await box.locator("#f0_req").check()
    await box.locator("#f1_key").fill("payer"); await box.locator("#f1_type").select_option("text")
    await box.locator("#a0_id").fill("mark_due"); await box.locator("#a0_op").select_option("set_status"); await box.locator("#a0_to").fill("due")
    await box.locator('button[data-act="adda"]').click(); await o.wait_for_timeout(400)
    await box.locator("#a1_id").fill("mark_paid"); await box.locator("#a1_to").fill("paid"); await box.locator("#a1_needs").select_option("money"); await box.locator("#a1_risk").select_option("high")
    await box.locator('button[data-act="mkkind"]').click(); await o.wait_for_timeout(500)
    caught = await k1_text(o, "#said")
    none_yet = not any(x["event"].get("body", {}).get("type") == "kind" for x in H["posts"])
    await box.locator("#f1_class").select_option("personal")
    await box.locator('button[data-act="mkkind"]').click(); await o.wait_for_timeout(600)
    ask = await o.evaluate(f"(document.querySelector('{C} [data-k1ask]') || {{}}).innerText || ''")
    await o.evaluate(f"document.querySelector('{C} [data-k1ask]')?.scrollIntoView({{block: 'end'}})")
    await shot(o, "s_kinds_on_record-1-define-asks-first")
    await o.click(f'{C} [data-k1="yes"]'); await o.wait_for_timeout(1200)
    kinds = [x["event"] for x in H["posts"] if x["event"].get("body", {}).get("type") == "kind"]
    said1 = await k1_text(o, "#said")
    await shot(o, "s_kinds_on_record-2-kind-defined")
    await box.locator('button[data-act="open"]').first.click(); await o.wait_for_timeout(600)
    await box.locator("#nn_id").fill("PS-1"); await box.locator("#nn_title").fill("Deposit")
    await box.locator("#nv_amount__amt").fill("500"); await box.locator("#nv_payer").fill("Acme Ltd")
    await box.locator('button[data-act="mknode"]').click(); await o.wait_for_timeout(600)
    await o.click(f'{C} [data-k1="yes"]'); await o.wait_for_timeout(1200)
    made = [x["event"] for x in H["posts"] if x["event"].get("body", {}).get("type") == "payment_stage"]
    card = await k1_text(o, ".node")
    await shot(o, "s_kinds_on_record-3-node-with-its-fields-and-actions")
    await box.locator('button[data-act="do"][data-value="PS-1|mark_due"]').click(); await o.wait_for_timeout(600)
    ask2 = await o.evaluate(f"(document.querySelector('{C} [data-k1ask]') || {{}}).innerText || ''")
    await o.click(f'{C} [data-k1="yes"]'); await o.wait_for_timeout(1200)
    due = [x["event"] for x in H["posts"] if x["event"]["kind"] == "status" and x["event"].get("item") == "PS-1"]
    card2 = await k1_text(o, ".node")
    await shot(o, "s_kinds_on_record-4-marked-due")
    # 403a a: Edit kind opens the form filled in; proposing writes a new version on the same branch
    await box.locator('button[data-act="tab"][data-value="kinds"]').click(); await o.wait_for_timeout(500)
    await box.locator('button[data-act="edit"]').first.click(); await o.wait_for_timeout(500)
    filled = await box.locator("#f0_key").input_value(), await box.locator("#f1_class").input_value()
    await box.locator("#f2_key").fill("due_on"); await box.locator("#f2_type").select_option("date"); await box.locator("#f2_class").select_option("business")
    await shot(o, "s_kinds_on_record-5-edit-kind")
    await box.locator('button[data-act="mkkind"]').click(); await o.wait_for_timeout(600)
    await o.click(f'{C} [data-k1="yes"]'); await o.wait_for_timeout(1200)
    edits = [x["event"] for x in H["posts"] if x["event"]["kind"] == "item.edit" and x["event"].get("item") == "KIND-payment_stage"]
    # the hub refuses a version (an action sets a status the kind doesn't list): the panel says the hub's reason, Studio stays writable
    H["refuse_kinds"] = lambda e: "action mark_due sets status \"due\", which isn't one of open, done, closed" if e.get("kind") == "item.edit" and e.get("item") == "KIND-payment_stage" else None
    await box.locator('button[data-act="edit"]').first.click(); await o.wait_for_timeout(500)
    await box.locator('button[data-act="mkkind"]').click(); await o.wait_for_timeout(600)
    await o.click(f'{C} [data-k1="yes"]'); await o.wait_for_timeout(1200)
    refused_said = await k1_text(o, "#said")
    still_writable = await o.evaluate("S.canWrite !== false")
    H["refuse_kinds"] = None
    n = await open_teams_hub(b, H, "nassar", False)
    await n.wait_for_timeout(1500)
    await n.evaluate("select('CODE-kinds')"); await n.wait_for_timeout(1200)
    nassar = await k1_text(n, "#root")
    ok = ("No kinds yet" in empty and "needs a data class" in caught and none_yet
          and "new kind" in ask and "Payment stage" in ask and "sw-kinds" in ask
          and len(kinds) == 1 and kinds[0]["branch"] == "sw-kinds" and kinds[0]["body"]["id"] == "KIND-payment_stage"
          and [f["data_class"] for f in kinds[0]["body"]["meta"]["kind"]["fields"]] == ["business", "personal"]
          and said1.startswith("Kind Payment stage written")
          and len(made) == 1 and made[0]["branch"] == "sw-kinds" and made[0]["body"]["meta"]["fields"]["amount"] == {"amount": 50000, "currency": "GBP"}
          and "GBP 500.00" in card and "Acme Ltd" in card and "planned" in card
          and "status becomes due" in ask2 and len(due) == 1 and due[0]["body"]["status"] == "due" and due[0]["branch"] == "sw-kinds"
          and "due" in card2 and "No kinds yet" in nassar and not o.errors
          and filled == ("amount", "personal") and len(edits) == 1 and edits[0]["branch"] == "sw-kinds"
          and [f["key"] for f in edits[0]["body"]["meta"]["kind"]["fields"]] == ["amount", "payer", "due_on"]
          and "isn't one of open, done, closed" in refused_said and still_writable)
    return ok, (f"empty={empty[:40]!r}, caught={caught!r}, none before confirm={none_yet}, ask={ask[:120]!r}, kinds={[(k['branch'], k['body']['id']) for k in kinds]}, said={said1!r}, "
                f"made={[(m['branch'], m['body'].get('meta')) for m in made]}, card={card[:120]!r}, ask2={ask2[:90]!r}, due={[(d['branch'], d['body']) for d in due]}, "
                f"card2={card2[:60]!r}, nassar={nassar[:60]!r}, refused={refused_said!r} writable={still_writable}, filled={filled}, edits={[(x['branch'], [f['key'] for f in x['body']['meta']['kind']['fields']]) for x in edits]}, errors={o.errors[:2]}")

SCENARIOS += [s_kinds_on_record_payment_stage]


async def s_reply_number_reserve_addendum_inside_reply(b):
    """BQ-reply-number-reserve (4, 412a a): two chats answer jointly. The lead writes R-261211-417; the other adds a
    comment with {addendum: true}. Opening the reply shows the addendum inside it, under the body, marked 'Added by
    other chats'; a plain comment stays in the history only. Taking the addendum back removes it from the reply."""
    H = team_hub(); H["authors"] = True
    o = await open_teams_hub(b, H, "Morami49", True)
    rid = "R-261211-417"
    await o.evaluate(f"write('item.create', null, {{id: {json.dumps(rid)}, type: 'reply', title: 'Lead reply', body: '417.1 The lead answer.'}})"); await o.wait_for_timeout(150)
    add = await o.evaluate(f"write('comment', {json.dumps(rid)}, {{text: '417.1 also: the costs side', addendum: true}})"); await o.wait_for_timeout(150)
    await o.evaluate(f"write('comment', {json.dumps(rid)}, {{text: 'a plain note'}})"); await o.wait_for_timeout(150)
    await o.evaluate("show('list')"); await o.evaluate(f"select({json.dumps(rid)})"); await o.wait_for_timeout(300)
    box = o.locator('#insp [data-nodach-part="item.addenda"]')
    shown = await box.count() == 1
    text = await box.inner_text() if shown else ""
    hist = await o.inner_text('#insp [data-nodach-part="item.history"]')
    above = await o.evaluate("""() => { const a = document.querySelector('#insp [data-nodach-part="item.addenda"]'), b = document.querySelector('#inspBody');
        return !!(a && b && (b.compareDocumentPosition(a) & Node.DOCUMENT_POSITION_FOLLOWING)); }""")
    if shown: await box.scroll_into_view_if_needed()
    await shot(o, "s_reply_number_reserve-1-addendum-inside-reply")
    await o.evaluate(f"revert({json.dumps(add)})")
    await o.wait_for_timeout(200); await o.evaluate(f"select({json.dumps(rid)})"); await o.wait_for_timeout(200)
    gone = await o.locator('#insp [data-nodach-part="item.addenda"]').count() == 0
    ok = (shown and "added by other chats · 1" in text.lower() and "the costs side" in text and "a plain note" not in text and above
          and "added to this reply" in hist and gone and not o.errors)
    return ok, f"shown={shown} text={text[:120]!r} after_body={above} hist_has={'added to this reply' in hist} gone_after_take_back={gone} errors={o.errors[:1]}"


SCENARIOS += [s_reply_number_reserve_addendum_inside_reply]



# ---------------------------------------------------------------- BQ-studio-side-by-side: Studio beside any AI chat app
def side_docs():
    """A record with a little going on: a Brief with a session at work and a step report naming a PR, a reply, a
    developer node and a personal-developer node."""
    until = int(time.time() * 1000) + 30 * 60 * 1000
    return [
        hub_doc("sd1", "item.create", None, {"id": "BQ-demo-side", "type": "build", "title": "A developer node", "body": "Line one.\nLine two.", "refs": [], "status": "queued"}),
        hub_doc("sd2", "item.create", None, {"id": "BRIEF-demo-side", "type": "brief", "title": "Demo Brief", "body": "x", "refs": ["BQ-demo-side"], "status": "open",
                                              "meta": {"goal": "g", "budget": "1 h", "limits": {"risk": "low", "touch": ["studio/"]}}}),
        hub_doc("sd3", "session.claim", None, {"session": "S-demo1", "role": "builder", "brief": "BRIEF-demo-side", "items": ["BQ-demo-side"], "until_ms": until},
                via="claude-connector"),
        hub_doc("sd4", "comment", "BRIEF-demo-side", {"text": "step 1", "report": {"did": "Built the strip", "why": "done-means 3", "files": ["studio/index.html"], "prs": [140]}},
                via="claude-connector"),
        hub_doc("sd5", "item.create", None, {"id": "R-261211-999", "type": "reply", "title": "A demo reply", "body": "999.1 hi", "refs": [], "status": "open"}, via="claude-connector"),
        hub_doc("sd6", "item.create", None, {"id": "IDEA-demo-personal", "type": "idea", "title": "Ask my landlord about the boiler", "body": "My flat, my landlord's number.",
                                              "refs": [], "status": "open", "meta": {"compartment": "personal-developer"}}),
    ]


async def side_page(b, width):
    p = await open_hub_page(b, side_docs(), width=width, height=820)
    await p.goto("http://hub.test/studio?side=1"); await p.wait_for_timeout(1400)
    return p


async def s_studio_side_by_side_live_strip(b):
    """BQ-studio-side-by-side (1)(2)(3): Nowed opens Studio with ?side=1 in half a 1920 px screen. It's in side mode
    and pulls fast; the strip lists the session at work, the step report, its PR and the new reply. Claude then
    comments through the connector: within a few seconds it shows in the strip as NEW, 'Claude via connector', and
    the open node flashes. A click on a row opens its node. Turning it off drops back to the normal poll and the URL."""
    p = await side_page(b, 960)
    st = await p.evaluate("NodachSide.state()")
    kinds = [r["kind"] for r in st["rows"]]
    side_cls = await p.evaluate("document.body.classList.contains('side')")
    await p.evaluate("select('BQ-demo-side')"); await p.wait_for_timeout(200)
    p.hub["docs"].append(hub_doc("sd7", "comment", "BQ-demo-side", {"text": "Started on this"}, via="claude-connector"))
    t0 = time.monotonic(); row = None
    while time.monotonic() - t0 < 5:
        rows = (await p.evaluate("NodachSide.state()"))["rows"]
        row = next((r for r in rows if r["kind"] == "change" and r["go"] == "BQ-demo-side"), None)
        if row: break
        await p.wait_for_timeout(100)
    took = round(time.monotonic() - t0, 1)
    flash = await p.evaluate("document.getElementById('insp').classList.contains('side-fresh')")
    new_badge = await p.locator("#sideFeed .side-new").count()
    await shot(p, "s_studio_side_by_side-1-960-live-strip")
    await p.click('#sideFeed [data-side-kind="reply"]'); await p.wait_for_timeout(200)
    opened = await p.evaluate("S.sel")
    await p.evaluate("NodachSide.set(false)"); await p.wait_for_timeout(100)
    off = await p.evaluate("NodachSide.state()")
    url = await p.evaluate("location.search")
    ok = (side_cls and st["on"] and st["fast_poll_ms"] > 0 and kinds[:1] == ["working"] and {"report", "pr", "reply"} <= set(kinds)
          and row and row["new"] and row["who"] == "Claude via connector" and took < 4 and flash and new_badge >= 1
          and opened == "R-261211-999" and not off["on"] and off["fast_poll_ms"] == 0 and "side" not in url and not p.errors)
    return ok, (f"side={side_cls} fast={st['fast_poll_ms']} kinds={kinds} new row={row} after {took}s flash={flash} badges={new_badge} "
                f"opened={opened} off={off['on']},{off['fast_poll_ms']} url={url!r} errors={p.errors[:1]}")


async def s_studio_side_by_side_narrow(b):
    """BQ-studio-side-by-side (1)(5): a stakeholder on a small laptop gives Studio a 400 px strip of the screen. Nothing
    scrolls sideways, the strip and the ◧ toggle are on screen, and the split-screen how-to opens with steps for
    Windows, Chrome/Edge and Mac. The ◧ button turns side mode off and on again, and the choice is remembered."""
    p = await side_page(b, 400)
    over = await p.evaluate("document.documentElement.scrollWidth - innerWidth")
    vis = await p.evaluate("""() => { const r = e => { const x = document.querySelector(e)?.getBoundingClientRect(); return !!x && x.width > 0 && x.right <= innerWidth + 1; };
        return {strip: r('#sideStrip'), btn: r('#sideBtn')}; }""")
    await p.click("#sideHow summary"); await p.wait_for_timeout(150)
    how = await p.inner_text("#sideHow")
    await shot(p, "s_studio_side_by_side-2-400-howto")
    await p.click("#sideHow summary")
    await p.evaluate("select('BQ-demo-side')"); await p.wait_for_timeout(250)
    over2 = await p.evaluate("document.documentElement.scrollWidth - innerWidth")
    await shot(p, "s_studio_side_by_side-3-400-node")
    await p.evaluate("document.getElementById('sideBtn').click()"); await p.wait_for_timeout(100)
    off = await p.evaluate("[NodachSide.on(), localStorage.getItem('studio.side')]")
    await p.evaluate("document.getElementById('sideBtn').click()"); await p.wait_for_timeout(100)
    back = await p.evaluate("[NodachSide.on(), localStorage.getItem('studio.side')]")
    ok = (over <= 0 and over2 <= 0 and vis["strip"] and vis["btn"] and all(w in how for w in ("Windows", "Chrome or Edge", "Mac", "Send to chat"))
          and off == [False, None] and back == [True, "1"] and not p.errors)
    return ok, f"overflow={over},{over2} visible={vis} how has all={all(w in how for w in ('Windows', 'Chrome or Edge', 'Mac'))} off={off} back={back} errors={p.errors[:1]}"


async def s_studio_side_by_side_send_to_chat(b):
    """BQ-studio-side-by-side (4): 'Send to chat' on a developer node copies a block any chat app takes: id, title, a
    link that opens the node, a short body, and how a connector reads the rest. On a personal-developer node it copies
    nothing at first: a warning names the node and who will see it; 'id and link only' copies no title or body."""
    p = await side_page(b, 960)
    await p.context.grant_permissions(["clipboard-read", "clipboard-write"])
    await p.evaluate("select('BQ-demo-side')"); await p.wait_for_timeout(200)
    await p.click("#sendChat"); await p.wait_for_timeout(200)
    dev = (await p.evaluate("NodachSide.state()"))["last"] or ""
    warn_dev = await p.evaluate("!document.getElementById('sendWarn').hidden")
    await p.evaluate("select('IDEA-demo-personal')"); await p.wait_for_timeout(200)
    await p.click("#sendChat"); await p.wait_for_timeout(200)
    warned = await p.evaluate("!document.getElementById('sendWarn').hidden")
    warn_text = await p.inner_text("#sendWarn") if warned else ""
    still = (await p.evaluate("NodachSide.state()"))["last"]
    await shot(p, "s_studio_side_by_side-4-960-personal-warning")
    await p.click("#sendIdOnly"); await p.wait_for_timeout(200)
    only = (await p.evaluate("NodachSide.state()"))["last"] or ""
    ok = (dev.startswith("[Nodach] BQ-demo-side · A developer node") and "Link: http://hub.test/studio#BQ-demo-side" in dev and "Line one." in dev
          and 'read_item "BQ-demo-side"' in dev and not warn_dev and warned and "personal-developer" in warn_text and "IDEA-demo-personal" in warn_text
          and still == dev and "IDEA-demo-personal" in only and "landlord" not in only and "boiler" not in only and not p.errors)
    return ok, f"dev block={dev[:90]!r} warned={warned} kept={still == dev} id-only={only[:80]!r} errors={p.errors[:1]}"


SCENARIOS += [s_studio_side_by_side_live_strip, s_studio_side_by_side_narrow, s_studio_side_by_side_send_to_chat]


# ---------------------------------------------------------------- BQ-in-flight-briefs, 486a a (F-wh-261213-done-vanishes)
async def s_in_flight_briefs_done_stays_visible(b):
    """486a a: Nowed clicks Mark done on a Brief in In flight. The card doesn't just vanish: it stays in place marked
    'Done ✓' for a moment, then moves to an open 'Finished' group below, still clickable, with Reopen. Reopen puts it
    back in flight. (13 Dec: two Briefs marked done and Nowed couldn't tell anything had happened.)"""
    docs = [hub_doc("bd1", "item.create", None, {"id": "BRIEF-demo-done", "type": "brief", "title": "Demo Brief", "body": "g", "refs": [], "status": "open",
                                                 "meta": {"goal": "g", "budget": "1 h", "limits": {"risk": "low", "touch": ["studio/"]}}})]
    p = await open_hub_page(b, docs, width=1100)
    await p.evaluate("show('flight')"); await p.wait_for_timeout(400)
    await p.click('#flightList [data-brief="BRIEF-demo-done"] [data-bsteer="done"]'); await p.wait_for_timeout(400)
    settling = await p.locator('#flightList [data-bsettling="done"]').count()
    pill = await p.inner_text('#flightList [data-bsettling="done"] .pill') if settling else ""
    await shot(p, "s_in_flight_briefs-1-done-in-place")
    await p.wait_for_timeout(2700)
    still = await p.locator('#flightList [data-brief="BRIEF-demo-done"]').count()
    row = await p.locator('#flightDone details[open] [data-bfinished="BRIEF-demo-done"]').count()
    summary = await p.inner_text('#flightDone summary') if row else ""
    await shot(p, "s_in_flight_briefs-2-finished-group")
    await p.click('#flightDone [data-bfinished="BRIEF-demo-done"] [data-breopen]'); await p.wait_for_timeout(500)
    back = await p.locator('#flightList [data-brief="BRIEF-demo-done"] [data-bsteer]').count()
    posts = [x["event"]["body"].get("status") for x in p.hub["posts"] if x["event"]["kind"] == "status"]
    ok = settling == 1 and "Done" in pill and still == 0 and row == 1 and "Finished" in summary and back > 0 and posts == ["done", "running"] and not p.errors
    return ok, f"settling={settling} pill={pill!r} then in list={still} finished row={row} summary={summary!r} reopened={back} statuses={posts} errors={p.errors[:1]}"


SCENARIOS += [s_in_flight_briefs_done_stays_visible]


async def s_load_comb_one_visit_few_requests(b):
    """BQ-load-comb: Nowed opens Studio on a record of 4,200 events. The page fetches it in pages of 2000 (3 round trips,
    not 9), takes the whole record in one subscription (no second pass for 'older' pages), asks for the teamspaces list
    at most once, and doesn't load the old map library at all. Every event is folded: the version line counts them all.
    (17 Dec: 13 event pages and 6 teamspaces calls took 17 s on production before the page showed the record.)"""
    docs = [hub_doc(f"lc{i:05d}", "item.create" if i % 5 == 0 else "comment", None if i % 5 == 0 else f"LC-{i // 5 * 5}",
                    {"id": f"LC-{i}", "type": "idea", "title": f"Node {i}", "body": "x", "refs": [], "status": "open"} if i % 5 == 0 else {"text": f"c{i}"},
                    ts=f"2026-12-17T{(i // 3600) % 24:02d}:{(i // 60) % 60:02d}:{i % 60:02d}.000Z") for i in range(4200)]
    p = await open_hub_page(b, docs, vendor=True)
    for _ in range(40):
        if "4200 changes" in await p.inner_text("#ver"): break
        await p.wait_for_timeout(200)
    ver = await p.inner_text("#ver")
    gets = p.hub["gets"]
    ts_calls = p.hub["visits"].count("/studio/api/teamspaces")
    cy = await p.evaluate("!!window.cytoscape || !!document.querySelector('script[src*=cytoscape]')")
    await shot(p, "s_load_comb-1-whole-record")
    ok = "4200 changes" in ver and gets <= 4 and ts_calls <= 1 and not cy and not p.errors
    return ok, f"version line '{ver}', event GETs {gets} (3 pages + one poll at most), teamspaces calls {ts_calls}, cytoscape loaded {cy}, errors {p.errors[:1]}"


async def s_load_comb_old_map_loads_its_library_on_demand(b):
    """BQ-load-comb: the old map renderer (cytoscape) no longer loads in the page head. When something does ask for it
    (the classic map, or a page where the canvas can't load), the library is fetched then and the map draws."""
    p = await open_hub_page(b, vendor=True, docs=[hub_doc("om1", "item.create", None, {"id": "D-om", "type": "decision", "title": "Old map node", "body": "x", "refs": [], "status": "open"})])
    before = await p.evaluate("!!window.cytoscape")
    await p.evaluate("S.classicMap = true; S.world = null; localStorage.setItem('studio.test.wholeGraph', '1'); show('map'); renderMap(true)")
    for _ in range(40):
        if await p.evaluate("!!window.cytoscape && !!document.querySelector('#cy canvas')"): break
        await p.wait_for_timeout(250)
    after = await p.evaluate("!!window.cytoscape && !!document.querySelector('#cy canvas')")
    ok = not before and after and not p.errors
    return ok, f"loaded before asked {before}, drawn after asked {after}, errors {p.errors[:1]}"


async def s_load_comb_k1_busy_page_keeps_working_version(b):
    """BQ-load-comb: the record now arrives while the page may still be starting up. A code node's box is made, then the
    page is busy for 4 s (a slow phone parsing the canvas library). The working version must still run: its hello is
    timed from when the host sends it, not from when the frame was made, so the device doesn't mark it bad and fall back
    (what F-k1-kinds-e002bbe7 recorded on a real device)."""
    H = team_hub(); H["authors"] = True
    v = k1_code("nodach.ready(() => nodach.draw('<b id=\"v\">works</b>'));")
    k1_add(H, "item.create", None, {"id": "CODE-busy", "type": "code", "title": "Busy", "status": "open", "refs": [], "meta": {"code": v}})
    k1_add(H, "status", "CODE-busy", {"status": "approved", "sha256": v["sha256"]})
    o = await open_teams_hub(b, H, "Morami49", True)
    # the first sealed box to be made blocks the page for 4 s, longer than the 3 s hello
    await o.ctx.add_init_script("""(() => { const ce = Document.prototype.createElement; let done = false;
      Document.prototype.createElement = function(t){ const el = ce.apply(this, arguments);
        if (!done && String(t).toLowerCase() === "iframe"){ done = true; setTimeout(() => { const t0 = Date.now(); while (Date.now() - t0 < 4000){} }, 0); }
        return el; }; })();""")
    await o.reload(); await o.wait_for_timeout(7000)
    st = await o.evaluate("NodachK1.state()")
    shown = await k1_text(o, "#v")
    bad = st["slots"]["CODE-busy"]["bad"]
    ok = shown == "works" and not bad and st["running"] and st["running"][0]["sha"] == v["sha256"] and not o.errors
    return ok, f"shown '{shown}', marked bad {bad}, running {[(x['id'], x['state']) for x in st['running']]}, errors {o.errors[:1]}"


def _lc_docs(n, prefix="lc"):
    return [hub_doc(f"{prefix}{i:05d}", "item.create" if i % 5 == 0 else "comment", None if i % 5 == 0 else f"LC-{i // 5 * 5}",
                    {"id": f"LC-{i}", "type": "idea", "title": f"Node {i}", "body": "x", "refs": [], "status": "open"} if i % 5 == 0 else {"text": f"c{i}"},
                    ts=f"2026-12-17T{(i // 3600) % 24:02d}:{(i // 60) % 60:02d}:{i % 60:02d}.000Z") for i in range(n)]


async def _lc_wait_ver(p, text, tries=40):
    for _ in range(tries):
        if text in await p.inner_text("#ver"): return True
        await p.wait_for_timeout(200)
    return False


async def s_load_comb_return_visit_uses_browser_copy(b):
    """499a a: Nowed opens Studio a second time. The record shows from this browser's copy and the hub is asked only
    for what's new (from where the copy ends, not from event 0). Later the same visit re-reads the record once: a node
    whose access was taken away meanwhile disappears from the page and from the copy. Signing out deletes the copy."""
    p = await open_hub_page(b, _lc_docs(3000), vendor=True, cache=True)
    await p.context.add_init_script("window.__nodachRevalidateMs = 600;")
    first = await _lc_wait_ver(p, "3000 changes")
    await p.wait_for_timeout(900)   # the copy is saved shortly after a pull
    p.hub["afters"] = []
    p.hub["hidden"] = {f"lc{i:05d}" for i in range(2995, 3000)}   # five events this person may no longer read
    p.hub["docs"].append(hub_doc("lcnew", "comment", "LC-0", {"text": "written while away"}))
    await p.reload()
    shown_from_copy = await _lc_wait_ver(p, "changes", 10)
    asked = list(p.hub["afters"])
    await p.wait_for_timeout(2500)   # the once-per-visit re-read
    ver_after = await p.inner_text("#ver")
    await shot(p, "s_load_comb-2-return-visit")
    await p.evaluate("signOut()"); await p.wait_for_timeout(600)
    dbs = await p.evaluate("indexedDB.databases ? indexedDB.databases().then(l => l.map(d => d.name)) : []")
    ok = (first and shown_from_copy and asked and asked[0] == 3000 and "2996 changes" in ver_after and "nodach-record" not in dbs and not p.errors)
    return ok, f"first visit whole={first}, hub asked from {asked[:3]} (copy ends at 3000), after re-read '{ver_after}' (2995 kept + 1 new), databases after sign-out {dbs}, errors {p.errors[:1]}"


async def s_load_comb_live_change_appears_by_itself(b):
    """499a a: Nowed has Studio open and does nothing. Someone else writes a comment on the hub. It appears on his page
    within seconds, like a whiteboard, with no reload and no click."""
    p = await open_hub_page(b, _lc_docs(50), live_ms=500)
    await _lc_wait_ver(p, "50 changes")
    p.hub["docs"].append(hub_doc("lclive", "comment", "LC-0", {"text": "from Nassar"}, who="github:nassar", label="nassar"))
    appeared = await _lc_wait_ver(p, "51 changes", 15)
    ver = await p.inner_text("#ver")
    ok = appeared and not p.errors
    return ok, f"appeared without reload={appeared}, version line '{ver}', errors {p.errors[:1]}"


SCENARIOS += [s_load_comb_one_visit_few_requests, s_load_comb_old_map_loads_its_library_on_demand, s_load_comb_k1_busy_page_keeps_working_version, s_load_comb_return_visit_uses_browser_copy, s_load_comb_live_change_appears_by_itself]


async def s_resource_ledger_extend_button(b):
    """F-wh-261218-no-extend (18 Dec): a Brief's agent stopped at 100% of its budget, and In flight said 'stopped
    until the owner extends it', with no way to do that. Now the card has Add 1 h and Add 2 h. Nowed clicks Add 1 h:
    the allowance rises by an hour and the gauge leaves 'stop'."""
    docs = [hub_doc("be1", "item.create", None, {"id": "BRIEF-demo-extend", "type": "brief", "title": "Demo Brief", "body": "g", "refs": [], "status": "open",
                                                 "meta": {"goal": "g", "budget": "30 min", "limits": {"risk": "low", "touch": ["studio/"]}}}),
            hub_doc("be2", "comment", "BRIEF-demo-extend", {"usage": {"minutes": 40, "source": "measured"}})]
    p = await open_hub_page(b, docs, width=1100)
    await p.evaluate("show('flight')"); await p.wait_for_timeout(400)
    card = '#flightList [data-brief="BRIEF-demo-extend"]'
    before = await p.get_attribute(card + " [data-bledger]", "data-bledger")
    await shot(p, "s_resource_ledger_extend-1-stopped")
    await p.click(card + ' [data-bmore="60"]'); await p.wait_for_timeout(500)
    after = await p.get_attribute(card + " [data-bledger]", "data-bledger")
    edits = [x["event"]["body"] for x in p.hub["posts"] if x["event"]["kind"] == "item.edit" and x["event"]["item"] == "BRIEF-demo-extend"]
    await shot(p, "s_resource_ledger_extend-2-extended")
    ok = before == "stop" and after in ("ok", "warn") and edits and edits[-1].get("meta", {}).get("allowance", {}).get("minutes") == 90 and not p.errors
    return ok, f"before={before}, after={after}, edit={edits[-1:] }, errors={p.errors[:1]}"


SCENARIOS += [s_resource_ledger_extend_button]


def scenario_id(name: str) -> str:
    """A scenario's id. Old scenarios are numbered (s58_classic_tabs → s58); new ones are named after their BQ item
    (G-test-names: s_k1_map_code_node → s_k1_map_code_node), so parallel sessions never race for the next number."""
    head = name.split("_")[0]
    return name if head == "s" else head


def selected(name: str, only: str | None) -> bool:
    """STUDIO_ONLY is a comma list. A numbered id matches exactly (s1 is not s10); for a named scenario a token matches
    its whole name or a prefix ending at an underscore, so STUDIO_ONLY=s_k1 runs every s_k1_… scenario."""
    if not only:
        return True
    sid = scenario_id(name)
    for tok in (t.strip() for t in only.split(",")):
        if tok and (tok == sid or (sid == name and name.startswith(tok + "_"))):
            return True
    return False


def check_names(scenarios) -> list[str]:
    """Problems with the scenario list: a name that is neither sNN_… nor s_<bq>_…, or two scenarios with one id."""
    seen, bad = {}, []
    for sc in scenarios:
        n = sc.__name__
        head = n.split("_")[0]
        if not (head == "s" and len(n) > 2) and not (head[:1] == "s" and head[1:].isdigit()):
            bad.append(f"{n}: name it s_<bq item>_<what it checks> (G-test-names)")
        sid = scenario_id(n)
        if sid in seen:
            bad.append(f"{n}: id {sid} is taken by {seen[sid]}; name new scenarios after their BQ item (G-test-names)")
        seen.setdefault(sid, n)
    return bad


async def main():
    results = []
    bad = check_names(SCENARIOS)
    if bad:
        print("Scenario names clash:\n  " + "\n  ".join(bad))
        sys.exit(1)
    async with async_playwright() as pw:
        # STUDIO_CHROME: use an installed Chrome instead of Playwright's (e.g. where its download is blocked)
        b = await pw.chromium.launch(executable_path=os.environ["STUDIO_CHROME"]) if os.environ.get("STUDIO_CHROME") else await pw.chromium.launch()
        only = os.environ.get("STUDIO_ONLY")
        # STUDIO_THROTTLE=6 slows every page's CPU sixfold, like a busy CI runner: the way to make timing flakes show
        # up locally (#54, F-s92-back-flaky, F-s58-classic-lost) before trusting a fix
        if os.environ.get("STUDIO_THROTTLE"):
            rate, new_context = float(os.environ["STUDIO_THROTTLE"]), b.new_context
            async def throttled_context(*a, **k):
                ctx = await new_context(*a, **k)
                async def slow(page):
                    try: await (await ctx.new_cdp_session(page)).send("Emulation.setCPUThrottlingRate", {"rate": rate})
                    except Exception: pass
                ctx.on("page", lambda page: asyncio.ensure_future(slow(page)))
                return ctx
            b.new_context = throttled_context
        for sc in [x for x in SCENARIOS if selected(x.__name__, only)]:
            try:
                ok, note = await sc(b)
            except Exception as e:
                ok, note = False, f"crashed: {type(e).__name__}: {str(e)[:140]}"
            results.append({"id": scenario_id(sc.__name__), "who": sc.__doc__.strip().split(".")[0], "pass": bool(ok), "note": note})
            print(("PASS " if ok else "FAIL ") + sc.__name__ + " — " + note)
        await b.close()
    (OUT / "results.json").write_text(json.dumps(results, indent=1, ensure_ascii=False))
    print(f"\n{sum(r['pass'] for r in results)}/{len(results)} passed")
    if not all(r["pass"] for r in results):
        sys.exit(1)   # a failing scenario must fail CI (D-061)


# ---------------------------------------------------------------- BQ-load-comb: approvals asked once per load
async def s_load_comb_approvals_once_per_load(b):
    """Nowed opens Studio on Approvals while the record streams in: 12 redraws (one per event page) ask the hub for
    approvals once between them, not 12 times. A confirm from his other device still shows: opening the view again asks
    afresh, and so does a redraw once the answer is older than 15 s."""
    H = ap_hub()
    lap = await open_ap_device(b, H, "laptop")
    opened = H.get("gets", 0)
    await lap.evaluate("for (let i = 0; i < 12; i++) refreshView()"); await lap.wait_for_timeout(500)
    burst = H.get("gets", 0) - opened
    # the phone confirms; the laptop's next plain redraw within 15 s keeps its answer, opening the view asks again
    H["devices"]["phone"] = {"id": "dev-phone", "label": "Phone"}
    H["approvals"][0]["first"] = {"login": "Morami49", "device": "dev-phone", "label": "Phone", "sha": AP_SHA, "at": H["now"]}
    H["approvals"][0]["state"] = "confirmed-once"
    await lap.evaluate("refreshView()"); await lap.wait_for_timeout(300)
    cached = (await ap_card(lap))["state"]
    await lap.evaluate("show('list'); show('approvals')"); await lap.wait_for_timeout(400)
    reopened = (await ap_card(lap))["state"]
    before_stale = H.get("gets", 0)
    await lap.evaluate("APPROVALS_AT = Date.now() - 16000; refreshView()"); await lap.wait_for_timeout(300)
    stale = H.get("gets", 0) - before_stale
    await shot(lap, "load-comb-approvals-once")
    ok = (opened >= 1 and burst == 0 and cached == "waiting" and reopened == "confirmed-once" and stale == 1 and not lap.errors)
    return ok, f"opened={opened}, burst={burst}, cached={cached}, reopened={reopened}, stale={stale}, errors={lap.errors[:1]}"


SCENARIOS += [s_load_comb_approvals_once_per_load]

# ---------------------------------------------------------------- BQ-canvas-boards (512a c): every flow board on the map
def canvas_boards_hub():
    """The two boards an agent drew through the connector, as production holds them: proc-free-routes (13 steps, run
    once end to end, 18 Dec) and agent-demo (a run waiting on a person), plus a one-step main board."""
    H = team_hub(); H["authors"] = True
    n = [0]
    def add(kind, item, body, who="Morami49", via=None):
        n[0] += 1
        e = {"ts": f"2026-12-18T{10 + n[0] // 60:02d}:{n[0] % 60:02d}:00.000Z", "kind": kind, "item": item, "body": body, "branch": "main",
             "author": {"id": f"github:{who}", "label": who, "role": "owner"}}
        if via: e["via"] = via
        H["docs"].append({"doc_id": f"cb{n[0]}", "event": e})
    add("item.create", None, {"id": "BQ-canvas-boards", "type": "lead", "title": "Every flow board on the canvas", "status": "queued", "refs": []})
    add("flow.node", None, {"board": "main", "id": "S-scout", "step": "fetch", "title": "Reed: London temp jobs", "config": {"url": "https://example.org"}, "x": 0, "y": 0})
    P = [("s01", "person", "Nowed says go", {"acts": "person", "who": "Morami49", "where": "claude.ai"}),
         ("s02", "person", "Plan the free routes", {"acts": "agent", "where": "Studio"}),
         ("s03", "person", "Write the AI port", {"acts": "agent", "where": "GitHub"}),
         ("s04", "person", "Test the routes", {"acts": "agent", "where": "other"}),
         ("s05", "person", "Open the PR", {"acts": "agent", "where": "GitHub"}),
         ("s06", "person", "Write the review page", {"acts": "agent", "where": "claude.ai"}),
         ("s07", "person", "Screenshots on the page", {"acts": "agent", "where": "other"}),
         ("s08", "person", "Post progress on the hub", {"acts": "agent", "where": "Studio"}),
         ("s09", "person", "Groq key", {"acts": "person", "who": "Morami49", "where": "other", "ask": "Is the Groq key saved?"}),
         ("s10", "person", "Cloudflare token", {"acts": "person", "who": "Morami49", "where": "other"}),
         ("s11", "person", "GitHub secrets", {"acts": "person", "who": "Morami49", "where": "GitHub"}),
         ("s12", "approval", "Merge #133", {"who": "Morami49", "where": "GitHub", "ask": "Merge #133?"}),
         ("s13", "person", "Calls answered on production", {"acts": "agent", "where": "Studio"})]
    for sid, step, title, cfg in P:   # an agent draws every step at the same spot: the map lays them out itself
        add("flow.node", None, {"board": "proc-free-routes", "id": sid, "step": step, "title": title, "config": cfg, "x": 40, "y": 80}, via="claude-connector")
    for a, b2 in zip(P, P[1:]):
        add("flow.wire", None, {"board": "proc-free-routes", "id": f"w-{a[0]}-{b2[0]}", "from": a[0], "to": b2[0]}, via="claude-connector")
    for sid, step, title, cfg in P:
        ask = f"ASK-proc-free-routes-{sid}-1"
        add("item.create", None, {"id": ask, "type": "question", "status": "closed", "title": cfg.get("ask", title),
                                  "body": f"Flow proc-free-routes, step {sid} ({step}).", "meta": {"ask": {"board": "proc-free-routes", "step": sid, "kind": step, "who": cfg.get("who", ""), "items": []}}})
    # an earlier run stopped at s09 waiting for Nowed; the run of 18 Dec went from s01 to s13
    add("flow.run", None, {"board": "proc-free-routes", "start": "s01", "ok": True, "by": "Morami49", "waiting_on": "ASK-proc-free-routes-s09-1",
                           "steps": [{"id": "s09", "step": "person", "ok": True, "waiting": True, "ask": "ASK-proc-free-routes-s09-1", "who": "Morami49"}]
                           + [{"id": s[0], "step": s[1], "waiting": True} for s in P[9:]]}, who="flow-runner")
    add("flow.run", None, {"board": "proc-free-routes", "start": "s01", "ok": True, "by": "Morami49",
                           "steps": [{"id": sid, "step": step, "ok": True, "count": 0, "ask": f"ASK-proc-free-routes-{sid}-1",
                                      "by": "Morami49", **({"agent": True} if cfg.get("acts") == "agent" else {})} for sid, step, _, cfg in P]}, who="flow-runner")
    # agent-demo: fetched, then waits for Nowed to check the tags; the post isn't reached
    for sid, step, title, cfg in [("items", "fetch", "Fetch the list", {"url": "https://example.org/list.json"}),
                                  ("check", "person", "Check the tags", {"who": "Morami49", "ask": "Do these tags look right?"}),
                                  ("post", "post", "Post to the lobby", {"item": "LOBBY-agent-demo", "text": "{{title}}"})]:
        add("flow.node", None, {"board": "agent-demo", "id": sid, "step": step, "title": title, "config": cfg, "x": 40, "y": 80}, via="claude-connector")
    add("flow.wire", None, {"board": "agent-demo", "id": "w1", "from": "items", "to": "check"}, via="claude-connector")
    add("flow.wire", None, {"board": "agent-demo", "id": "w2", "from": "check", "to": "post"}, via="claude-connector")
    add("item.create", None, {"id": "ASK-agent-demo-check-1", "type": "question", "status": "open", "title": "Do these tags look right?",
                              "body": "Flow agent-demo, step check (person), waits for Morami49.", "meta": {"ask": {"board": "agent-demo", "step": "check", "kind": "person", "who": "Morami49", "items": []}}})
    add("flow.run", None, {"board": "agent-demo", "start": "items", "ok": True, "by": "Morami49", "waiting_on": "ASK-agent-demo-check-1",
                           "steps": [{"id": "items", "step": "fetch", "ok": True, "count": 3}, {"id": "check", "step": "person", "ok": True, "waiting": True, "ask": "ASK-agent-demo-check-1"},
                                     {"id": "post", "step": "post", "waiting": True}]}, who="flow-runner")
    return H


async def s_canvas_boards_flows_planet(b):
    """BQ-canvas-boards (512a c): Nowed opens Home. A Flows planet lists every board with flow steps, main first. He
    clicks proc-free-routes: its 13 steps show in run order (numbered 01-13, five to a row), each saying who acts and
    where, all done. Clicking step 12 (the merge) says person @ GitHub, approval, answered by Morami49, and opens its ask.
    On agent-demo the person step shows it is waiting on its ask, and the post after it isn't reached yet. The address
    names the board, so a pasted link opens it. Nothing is written."""
    H = canvas_boards_hub(); before = len(H["docs"])
    o = await open_teams_canvas(b, H, "Morami49", True)
    await fly_to_system(o, "home")
    ring = [i for i in await world_ids(o) if i.startswith("pl:home:")]
    await shot(o, "s_canvas_boards-1-home-has-flows")
    await click_node(o, "pl:home:flows"); await o.wait_for_timeout(800)
    boards = await o.evaluate("[...document.querySelectorAll('.react-flow__node[data-id^=\"fb:\"]')].map(x => x.dataset.id)")
    board_text = await o.evaluate("[...document.querySelectorAll('.react-flow__node[data-id^=\"fb:\"]')].map(x => x.innerText.replace(/\\n/g, ' | '))")
    await shot(o, "s_canvas_boards-2-flows-lists-boards")
    await click_node(o, "fb:proc-free-routes"); await o.wait_for_timeout(900)
    addr = await o.evaluate("location.hash")
    crumbs = await o.inner_text("#worldCrumbs")
    labels = await o.evaluate("[...document.querySelectorAll('.react-flow__node[data-id^=\"fs:\"]')].map(x => x.innerText.split('\\n')[0])")
    titles = await o.evaluate("[...document.querySelectorAll('.react-flow__node[data-id^=\"fs:\"]')].map(x => x.innerText.split('\\n')[1] || '')")
    pos = await o.evaluate("Object.fromEntries([...document.querySelectorAll('.react-flow__node[data-id^=\"fs:\"]')].map(x => [x.dataset.id, x.getBoundingClientRect().top]))")
    await shot(o, "s_canvas_boards-3-thirteen-steps")
    body = await open_ctl(o, "fs:s12")
    step_addr = await o.evaluate("location.hash")
    await shot(o, "s_canvas_boards-4-step-twelve")
    await o.locator('[data-ctl="fs:s12"] [data-act="openask"]').click(); await o.wait_for_timeout(900)
    opened = await o.evaluate("S.sel")
    ok_proc = (len(labels) == 13 and labels[0].startswith("01 · PERSON · person @ claude.ai") and labels[11].startswith("12 · APPROVAL · person @ GitHub")
               and labels[12].startswith("13 · PERSON · agent @ Studio") and all(t.startswith("✓") for t in titles)
               and pos.get("fs:s01", 0) < pos.get("fs:s06", 0) and abs(pos.get("fs:s01", 0) - pos.get("fs:s05", 1)) < 2
               and "Who acts: person (Morami49) · where: GitHub · step type: approval" in body and "answered by Morami49" in body
               and opened == "ASK-proc-free-routes-s12-1" and addr == "#/home/flow-proc-free-routes" and step_addr == "#/home/flow-proc-free-routes/fs%3As12")
    # agent-demo: waiting on a person, and the step after it not reached
    await o.goto("http://hub.test/studio#/home/flow-agent-demo")
    await settle(o, "document.querySelectorAll('.react-flow__node[data-id^=\"fs:\"]').length === 3", 2800)
    demo = await o.evaluate("[...document.querySelectorAll('.react-flow__node[data-id^=\"fs:\"]')].map(x => x.innerText.replace(/\\n/g, ' | '))")
    wbody = await open_ctl(o, "fs:check")
    await shot(o, "s_canvas_boards-5-agent-demo-waiting")
    await o.locator('[data-ctl="fs:check"] [data-act="openask"]').click(); await o.wait_for_timeout(900)
    opened2 = await o.evaluate("S.sel")
    ok_demo = (len(demo) == 3 and demo[1].startswith("02 · PERSON · person @ Studio | ⏸") and demo[2].startswith("03 · POST · automation @ Studio | ·")
               and "waiting for Morami49 on ASK-agent-demo-check-1" in wbody and "not reached" not in wbody and opened2 == "ASK-agent-demo-check-1")
    ok = (ring and "pl:home:flows" in ring and not any(i.startswith("pl:home:flow:") for i in ring)
          and boards == ["fb:main", "fb:proc-free-routes", "fb:agent-demo"] and "FLOW · main · default" in board_text[0]
          and "13 steps" in board_text[1] and "13 of 13 done" in board_text[1] and "waiting on ASK-agent-demo-check-1" in board_text[2]
          and "Flows" in crumbs and "Flow · proc-free-routes" in crumbs
          and ok_proc and ok_demo and len(H["docs"]) == before and not o.errors)
    return ok, (f"pos={pos}, wb={'waiting for Morami49 on ASK-agent-demo-check-1' in wbody}, ring={ring}, boards={boards}, board_text={board_text}, addr={addr}, step_addr={step_addr}, crumbs={crumbs!r}, labels={labels}, "
                f"titles={titles}, body={body[:300]!r}, opened={opened}, demo={demo}, wbody={wbody[:200]!r}, opened2={opened2}, "
                f"writes={len(H['docs']) - before}, errors={o.errors[:1]}")


SCENARIOS += [s_canvas_boards_flows_planet]


# ---------------------------------------------------------------- BQ-job-replay slice 1 (482b a): a replay read from the record
def job_replay_hub():
    """canvas_boards_hub plus what the record holds for the free-routes job of 11-13 Dec: the reply Nowed answered, the
    Brief and its reports, the 13 step nodes (PROC-build-free-routes-NN) with their status events, two would-have-helped
    findings, and REPLAY-build-free-routes-1 with the same meta.replay production holds (fixtures/replay_free_routes_1.json)."""
    H = canvas_boards_hub()
    rp = json.loads((Path(__file__).parent / "fixtures" / "replay_free_routes_1.json").read_text())
    n = [0]
    def add(ts, kind, item, body, who="Morami49"):
        n[0] += 1
        H["docs"].append({"doc_id": f"jr{n[0]}", "event": {"ts": ts, "kind": kind, "item": item, "body": body, "branch": "main",
                                                            "author": {"id": f"github:{who}", "label": who, "role": "owner"}}})
    add("2026-12-11T16:46:57.256Z", "item.create", None, {"id": "BQ-ai-free-routes", "type": "build", "title": "AI port: free routes first", "status": "queued", "refs": []})
    add("2026-12-11T16:47:02.106Z", "item.create", None, {"id": "R-261211-427", "type": "reply", "title": "No paid AI keys; free routes queued", "status": "open", "refs": []})
    add("2026-12-11T17:12:43.590Z", "answer", "R-261211-427", {"code": "427a a", "text": "Next AI step: free routes."})
    add("2026-12-11T17:12:52.768Z", "item.create", None, {"id": "BRIEF-261211-free-routes", "type": "brief", "title": "AI port: free routes", "status": "open", "refs": []})
    add("2026-12-12T01:47:24.956Z", "comment", "BRIEF-261211-free-routes", {"text": "Step 1 done: terms checked."})
    add("2026-12-12T01:51:40.983Z", "comment", "BRIEF-261211-free-routes", {"text": "Step 2 done: adapters built and tested."})
    add("2026-12-12T02:29:45.515Z", "comment", "BRIEF-261211-free-routes", {"text": "Step 3 done: PR #133 opened, CI set run."})
    add("2026-12-12T02:29:51.064Z", "comment", "BQ-ai-free-routes", {"text": "Built in PR #133. Review page linked."})
    add("2026-12-12T02:29:54.097Z", "item.create", None, {"id": "R-261212-435", "type": "reply", "title": "Free AI routes built (PR #133, hold)", "status": "open", "refs": []})
    actors = {1: ("Nowed (person)", "outside", "a go in a chat"), 9: ("Nowed (person)", "outside", "a key copied by hand"),
              10: ("Nowed (person)", "outside", "two values copied by hand"), 11: ("Nowed (person)", "outside", "GitHub Actions puts them on both Workers"),
              12: ("Nowed (person), then GitHub Actions", "outside", "new hubs with the adapters"), 13: ("Nowed or Claude (435b)", "inside", "the process ends: free routes live")}
    for k in range(1, 14):
        actor, where, hand = actors.get(k, ("Claude Code (agent)", "inside" if k in (2, 8) else "outside", f"what step {k} made"))
        add(f"2026-12-12T16:40:{k:02d}.000Z", "item.create", None, {"id": f"PROC-build-free-routes-{k:02d}", "type": "story", "title": f"{k:02d} step {k}", "status": "open",
            "refs": ["PROC-build-free-routes"], "meta": {"step": {"actor": actor, "where": where, "handoff": hand, "n": k, "tool": "GitHub" if k in (11, 12) else "the hub"}}})
    add("2026-12-12T16:59:52.319Z", "status", "PROC-build-free-routes-09", {"status": "done", "text": "Nowed copied the Groq key."})
    add("2026-12-12T16:59:55.925Z", "comment", "PROC-build-free-routes-10", {"text": "In progress: Nowed is on Cloudflare's Create token screen."})
    add("2026-12-12T17:13:41.098Z", "status", "PROC-build-free-routes-10", {"status": "done"})
    add("2026-12-12T17:13:43.784Z", "status", "PROC-build-free-routes-11", {"status": "done"})
    add("2026-12-12T18:20:47.851Z", "status", "PROC-build-free-routes-12", {"status": "done", "text": "#133 merged."})
    add("2026-12-12T18:20:51.812Z", "comment", "PROC-build-free-routes-13", {"text": "Switched on; first calls come from the 07:01 schedule."})
    add("2026-12-13T07:25:15.103Z", "status", "PROC-build-free-routes-13", {"status": "done"})
    add("2026-12-13T14:47:29.492Z", "item.create", None, {"id": "REPLAY-build-free-routes-1", "type": "story", "status": "open",
        "title": "Replay 1 of the free-routes job, from the record", "body": "Timeline (UTC), written by hand on 13 Dec.", "refs": ["PROC-build-free-routes"],
        "meta": {"replay": {k: v for k, v in rp.items() if k != "steps"}}})
    add("2026-12-13T14:47:32.506Z", "item.create", None, {"id": "F-wh-261213-switch-on-wait", "type": "finding", "status": "fixed", "meta": {"kind": "would-have-helped"},
        "title": "Would have helped: on for 12.7 hours before any call", "refs": ["PROC-build-free-routes-13", "REPLAY-build-free-routes-1"]})
    add("2026-12-13T14:47:35.445Z", "item.create", None, {"id": "F-wh-261213-staging-loop", "type": "finding", "status": "open", "meta": {"kind": "would-have-helped"},
        "title": "Would have helped: four replies on whether to use staging", "refs": ["REPLAY-build-free-routes-1"]})
    # slice 1 adds the step map to the replay as one edit, the way production gets it
    add("2026-12-18T20:00:00.000Z", "item.edit", "REPLAY-build-free-routes-1", {"meta": {"replay": rp}})
    return H


async def s_job_replay_report_from_record(b):
    """BQ-job-replay slice 1 (482b a): Nowed opens the free-routes board (#/home/flow-proc-free-routes). Under its 13
    steps sits REPLAY-build-free-routes-1. Opened, it reads the job from the record only: 11 Dec 16:47 to 13 Dec 07:25
    (38.6 h), 13 steps and all 17 times found; the longest waits named (14.5 h between 08 and 09, waiting on Nowed;
    13.1 h inside 13; 8.6 h between 02 and 03); three person-agent hand-offs; where each step happened; each time opens
    the item it came from. The would-have-helped note on step 13 shows on that step, the one tied to no step shows below.
    Step 09's own card says when it ran in the replay. The REPLAY item's side panel shows the same report. A time whose
    event isn't on the record is never shown. Nothing is written."""
    H = job_replay_hub(); before = len(H["docs"])
    o = await open_teams_canvas(b, H, "Morami49", True)
    await o.goto("http://hub.test/studio#/home/flow-proc-free-routes")
    await settle(o, "document.querySelectorAll('.react-flow__node[data-id^=\"rp:\"]').length === 1", 2800)
    rp_nodes = await o.evaluate("[...document.querySelectorAll('.react-flow__node[data-id^=\"rp:\"]')].map(x => x.dataset.id + ' | ' + x.innerText.replace(/\\n/g, ' | '))")
    await shot(o, "s_job_replay-1-board-with-replay")
    body = await open_ctl(o, "rp:REPLAY-build-free-routes-1")
    addr = await o.evaluate("location.hash")
    longest = await o.evaluate("[...document.querySelectorAll('[data-replay-longest] li')].map(x => x.innerText)")
    hand = await o.evaluate("[...document.querySelectorAll('[data-replay-handoffs] li')].map(x => x.innerText)")
    await shot(o, "s_job_replay-2-report-open")
    await o.locator('[data-ctl="rp:REPLAY-build-free-routes-1"] [data-replay-steps] summary').click(); await o.wait_for_timeout(500)
    s13 = await o.inner_text('[data-ctl="rp:REPLAY-build-free-routes-1"] [data-replay-step="s13"]')
    s09 = await o.inner_text('[data-ctl="rp:REPLAY-build-free-routes-1"] [data-replay-step="s09"]')
    await shot(o, "s_job_replay-2b-steps-open")
    await o.locator('[data-ctl="rp:REPLAY-build-free-routes-1"] [data-replay-step="s10"] [data-ask="PROC-build-free-routes-10"]').first.click(); await o.wait_for_timeout(900)
    opened = await o.evaluate("S.sel")
    # step 09's own card on the board says when it ran in the replay
    await o.goto("http://hub.test/studio#/home/flow-proc-free-routes")
    await settle(o, "document.querySelectorAll('.react-flow__node[data-id^=\"fs:\"]').length === 13", 2000)
    step9 = await open_ctl(o, "fs:s09")
    await shot(o, "s_job_replay-3-step-nine")
    # a ref whose event isn't on the record shows as missing, never as a time
    miss = await o.evaluate("""(() => { const m = replayModel({id:'X', meta:{replay:{board:'proc-free-routes', steps:[{step:'s01', node:'PROC-build-free-routes-01',
        start:{item:'R-261211-427', ts:'2026-12-11T16:47:02.106Z'}, end:{item:'R-261211-427', ts:'2026-12-11T18:00:00.000Z'}}]}}});
        return [m.found, m.refs, m.rows[0].end, m.rows[0].missing.length]; })()""")
    # the REPLAY item's own panel shows the same report
    await o.evaluate("select('REPLAY-build-free-routes-1')"); await o.wait_for_timeout(900)
    panel = await o.evaluate("(document.querySelector('#insp [data-replay]') || {}).innerText || ''")
    await shot(o, "s_job_replay-4-item-panel")
    ok = (len(rp_nodes) == 1 and "REPLAY · 38.6 h · from the record" in rp_nodes[0]
          and "11 Dec 16:47 → 13 Dec 07:25: 38.6 h" in body and "13 steps" in body and "3 hand-offs" in body
          and "17 of 17 times found" in body and "not found on the record" not in body
          and len(longest) == 3 and longest[0].startswith("14.5 h between 08 and 09: waiting on Nowed (person)")
          and longest[1].startswith("13.1 h inside 13") and longest[2].startswith("8.6 h between 02 and 03")
          and len(hand) == 3 and hand[0].startswith("01 → 02: person to agent") and hand[1].startswith("08 → 09: agent to person") and hand[2].startswith("12 → 13: person to agent")
          and "F-wh-261213-switch-on-wait" in s13 and "took 13.1 h" in s13
          and "12 Dec 16:59 (one event)" in s09 and "waited 14.5 h before it" in s09 and "where: outside Nodach" in s09
          and "Would have helped, not tied to a step: F-wh-261213-staging-loop" in body
          and addr == "#/home/flow-proc-free-routes/rp%3AREPLAY-build-free-routes-1" and opened == "PROC-build-free-routes-10"
          and "In REPLAY-build-free-routes-1: 12 Dec 16:59 (one event on the record) · waited 14.5 h before it" in step9
          and miss == [1, 2, None, 1] and "17 of 17 times found" in panel and "14.5 h between 08 and 09" in panel
          and len(H["docs"]) == before and not o.errors)
    return ok, (f"rp_nodes={rp_nodes}, addr={addr}, longest={longest}, hand={hand}, s13={s13!r}, s09={s09!r}, opened={opened}, step9={step9[-200:]!r}, "
                f"miss={miss}, panel={panel[:160]!r}, body={body[:500]!r}, writes={len(H['docs']) - before}, errors={o.errors[:1]}")


SCENARIOS += [s_job_replay_report_from_record]

# ---------------------------------------------------------------- BQ-route-health (504b a): a stopped route needs you
async def s_route_health_needs_you(b):
    """BQ-route-health: Workers AI failed its daily check two days running (410, model deprecated), so the hub raised
    F-route-workers-ai-261219 for Nowed. It sits in his My queue marked urgent, saying what to do, with a button to
    SET-ai-routing. Once the route answers again the hub marks it fixed, and it leaves his queue. Nassar never sees it."""
    H = team_hub()
    who = lambda w: {"id": f"github:{w}", "label": w, "role": "owner"} if w == "Morami49" else {"id": "flow:runner", "label": "Flow runner (for route health)", "role": "agent"}
    def add(ts, kind, item, body, w="flow"):
        H["docs"].append({"doc_id": f"rh{len(H['docs'])}", "event": {"ts": ts, "kind": kind, "item": item, "branch": "main", "body": body, "author": who(w)}})
    add("2026-12-12T18:20:00.000Z", "item.create", None, {"id": "SET-ai-routing", "type": "setting", "title": "AI routing", "status": "open",
        "meta": {"routing": {"switches": {"workers-ai": True}}}}, "Morami49")
    todo = "Cloudflare Workers AI (free allocation)'s model @cf/openai/gpt-oss-20b was deprecated or removed: pick another model for it in SET-ai-routing (models)."
    finding = {"id": "F-route-workers-ai-261219", "type": "finding", "status": "open", "title": "Cloudflare Workers AI (free allocation) stopped answering: two daily checks failed",
               "body": "Cloudflare Workers AI (free allocation) failed its daily check on 2026-12-18 (410 AiError: Model has been deprecated) and again on 2026-12-19 (410: AiError: Model has been deprecated). " + todo,
               "refs": ["BQ-route-health", "SET-ai-routing", "LOG-ai-port"],
               "meta": {"kind": "route-health", "queue": ["Morami49"], "urgent": True, "lane": "owner",
                        "route_health": {"service": "workers-ai", "model": "@cf/openai/gpt-oss-20b", "status": 410, "why": "AiError: Model has been deprecated", "since": "2026-12-18", "what_to_do": todo}}}
    add("2026-12-19T01:00:00.000Z", "item.create", None, finding)
    p = await open_teams_hub(b, H, "Morami49", True)
    await p.evaluate("show('queue')"); await p.wait_for_timeout(400)
    card = f"#queueList li[data-q='{finding['id']}']"
    first = await p.evaluate("document.querySelector('#queueList li[data-q]')?.dataset.q")
    urgent = await p.locator(f"{card} [data-urgent]").count() == 1
    todo_txt = await p.inner_text(f"{card} [data-qtodo]")
    await shot(p, "s_route_health-1-needs-you")
    await p.click(f"{card} [data-qopen='SET-ai-routing']"); await p.wait_for_timeout(500)
    opened = await p.evaluate("S.sel")
    n = await open_teams_hub(b, H, "nassar", False)
    await n.evaluate("show('queue')"); await n.wait_for_timeout(300)
    not_his = await n.locator(card).count() == 0
    # the route answers again: the hub's status closes the finding, and it leaves the queue
    add("2026-12-21T01:00:00.000Z", "status", finding["id"], {"status": "fixed", "text": "Cloudflare Workers AI (free allocation) answered the daily check again on 2026-12-21."})
    q = await open_teams_hub(b, H, "Morami49", True)
    await q.evaluate("show('queue')"); await q.wait_for_timeout(400)
    gone = await q.locator(card).count() == 0
    await shot(q, "s_route_health-2-closed-by-itself")
    ok = (first == finding["id"] and urgent and "What to do:" in todo_txt and "pick another model for it in SET-ai-routing" in todo_txt
          and opened == "SET-ai-routing" and not_his and gone and not (p.errors + n.errors + q.errors))
    return ok, f"first={first}, urgent={urgent}, todo={todo_txt!r}, opened={opened}, not_his={not_his}, gone={gone}, errors={(p.errors + n.errors + q.errors)[:1]}"


SCENARIOS += [s_route_health_needs_you]


async def s_job_replay_compare_with_rehearsal(b):
    """BQ-job-replay (2)-(3), 535b a: since replay 1, step 09 (the Groq key) moved into Studio on the board, and Nowed
    rehearsed the job playing his own steps: 01 and 09 on pretend asks, the rest by stand-ins, over three runs. The
    REPLAY node now compares: steps inside Nodach 3 then → 4 now, hand-offs 3 → 3, 09 moved inside Nodach, and his
    played steps timed (01: 5 min now, 26 min then; 09: 14 min now, then it waited 14.5 h before it ran). Before any
    rehearsal it says how to start one. Nothing is written."""
    H = job_replay_hub()
    o = await open_teams_canvas(b, H, "Morami49", True)
    await o.goto("http://hub.test/studio#/home/flow-proc-free-routes")
    await settle(o, "document.querySelectorAll('.react-flow__node[data-id^=\"rp:\"]').length === 1", 2800)
    empty = await open_ctl(o, "rp:REPLAY-build-free-routes-1")
    n = [0]
    def add(ts, kind, item, body, who="flow"):
        n[0] += 1
        a = {"id": "flow:runner", "label": "Flow runner (for Morami49)", "role": "agent"} if who == "flow" else {"id": f"github:{who}", "label": who, "role": "owner"}
        H["docs"].append({"doc_id": f"jc{n[0]}", "event": {"ts": ts, "kind": kind, "item": item, "body": body, "branch": "main", "author": a}})
    add("2026-12-23T18:00:00.000Z", "flow.node", None, {"board": "proc-free-routes", "id": "s09", "step": "person", "title": "Groq key",
        "config": {"acts": "person", "who": "Morami49", "where": "Studio", "ask": "Is the Groq key saved?"}, "x": 40, "y": 80}, "Morami49")
    ask = lambda st: {"id": f"ASK-proc-free-routes-{st}-r1", "type": "question", "status": "open", "title": "Rehearsal: " + st,
                      "meta": {"pretend": True, "ask": {"board": "proc-free-routes", "step": st, "kind": "person", "who": "Morami49", "items": [], "rehearsal": True, "player": "Morami49"}}}
    si = lambda st, acts, where: {"id": st, "step": "person", "ok": True, "count": 0, "stand_in": {"acts": acts, "who": "x", "where": where, "tool": where, "would": "w"}}
    agents = {"s02": "Studio", "s03": "GitHub", "s04": "other", "s05": "GitHub", "s06": "claude.ai", "s07": "other", "s08": "Studio"}
    add("2026-12-24T09:00:00.000Z", "item.create", None, ask("s01"))
    add("2026-12-24T09:00:00.000Z", "flow.run", None, {"board": "proc-free-routes", "start": "s01", "ok": True, "rehearsal": True, "pretend": True, "play_self": True,
        "steps": [{"id": "s01", "step": "person", "ok": True, "waiting": True, "ask": "ASK-proc-free-routes-s01-r1"}]})
    add("2026-12-24T09:05:00.000Z", "status", "ASK-proc-free-routes-s01-r1", {"status": "agreed"}, "Morami49")
    add("2026-12-24T09:06:00.000Z", "item.create", None, ask("s09"))
    add("2026-12-24T09:06:00.000Z", "flow.run", None, {"board": "proc-free-routes", "start": "s01", "ok": True, "rehearsal": True, "pretend": True, "play_self": True,
        "steps": [{"id": "s01", "step": "person", "ok": True, "ask": "ASK-proc-free-routes-s01-r1", "by": "Morami49", "played": True}]
                 + [si(k, "agent", w) for k, w in agents.items()] + [{"id": "s09", "step": "person", "ok": True, "waiting": True, "ask": "ASK-proc-free-routes-s09-r1"}]})
    add("2026-12-24T09:20:00.000Z", "status", "ASK-proc-free-routes-s09-r1", {"status": "agreed"}, "Morami49")
    add("2026-12-24T09:21:00.000Z", "flow.run", None, {"board": "proc-free-routes", "start": "s09", "ok": True, "rehearsal": True, "pretend": True, "play_self": True,
        "steps": [{"id": "s09", "step": "person", "ok": True, "ask": "ASK-proc-free-routes-s09-r1", "by": "Morami49", "played": True},
                  si("s10", "person", "other"), si("s11", "person", "GitHub"), {**si("s12", "person", "GitHub"), "step": "approval"}, si("s13", "agent", "Studio")]})
    before = len(H["docs"])
    await o.goto("http://hub.test/studio#/home/flow-proc-free-routes")
    await settle(o, "document.querySelectorAll('.react-flow__node[data-id^=\"rp:\"]').length === 1", 2800)
    body = await open_ctl(o, "rp:REPLAY-build-free-routes-1")
    cmp_txt = await o.inner_text('[data-ctl="rp:REPLAY-build-free-routes-1"] [data-replay-compare]')
    await o.locator('[data-ctl="rp:REPLAY-build-free-routes-1"] [data-replay-compare]').scroll_into_view_if_needed()
    await shot(o, "s_job_replay-5-compare-with-rehearsal")
    ok = ("No rehearsal of board proc-free-routes yet" in empty
          and "Rehearsed 24 Dec 09:00 to 24 Dec 09:21, in 3 runs" in cmp_txt
          and "Steps inside Nodach: 3 then → 4 now" in cmp_txt and "Hand-offs between a person and an agent: 3 then → 3 now" in cmp_txt
          and "Moved inside Nodach:" in cmp_txt and "09 Groq key: now in Studio" in cmp_txt
          and "01: you took 5 min to play it now; it took 26 min then" in cmp_txt
          and "09: you took 14 min to play it now; then it waited 14.5 h before it ran" in cmp_txt
          and len(H["docs"]) == before and not o.errors)
    return ok, f"empty={'No rehearsal' in empty}, cmp={cmp_txt!r}, errors={o.errors[:1]}"


SCENARIOS += [s_job_replay_compare_with_rehearsal]


# ---------------------------------------------------------------- BQ-rehearsal-mode slice 1 (441a a): a pretend run
async def s_rehearsal_mode_board_rehearse(b):
    """BQ-rehearsal-mode: on the free-routes board (#/home/flow-proc-free-routes) Nowed opens step 01 and clicks
    Rehearse from here. Studio asks the hub for a rehearsal (rehearsal: true). The hub plays all 13 steps with stand-ins
    and records a pretend flow.run. Afterwards step 09 still shows its real last run (done, answered by Morami49), and
    under it a pretend line: would ask Morami49 to do “Get a free Groq key”, where: other. The board says when it was
    last rehearsed. No ask is opened and nothing else is written by Studio itself."""
    H = canvas_boards_hub()
    P = {}
    for d in H["docs"]:
        e = d["event"]
        if e["kind"] == "flow.node" and e["body"]["board"] == "proc-free-routes": P[e["body"]["id"]] = e["body"]
    def run(req):
        steps = []
        for sid, nb in P.items():
            c = nb["config"]; who = c.get("who") or ("any hub owner" if nb["step"] == "approval" else "anyone who can write here")
            acts = c.get("acts", "person"); verb = "approve" if nb["step"] == "approval" else ("do (an agent)" if acts == "agent" else "do")
            ask = c.get("ask") or nb["title"]
            steps.append({"id": sid, "step": nb["step"], "ok": True, "count": 0, "sample": [],
                          "stand_in": {"acts": acts, "who": who, "where": c.get("where", "Studio"), "tool": c.get("where", "Studio"),
                                       "would": f"ask {who} to {verb}: \u201c{ask}\u201d; a stand-in answered yes"}})
        res = {"board": req["board"], "start": req["start"], "ok": True, "by": "Morami49", "steps": steps, "rehearsal": True, "pretend": True}
        H["docs"].append({"doc_id": f"rh-run{len(H['docs'])}", "event": {"ts": "2026-12-23T16:00:00.000Z", "kind": "flow.run", "item": None, "body": res,
            "branch": "main", "author": {"id": "flow:runner", "label": "Flow runner (for Morami49)", "role": "agent"}, "via": "flow-runner"}})
        return res
    H["run"] = run
    o = await open_teams_canvas(b, H, "Morami49", True)
    await o.goto("http://hub.test/studio#/home/flow-proc-free-routes")
    await settle(o, "document.querySelectorAll('.react-flow__node[data-id^=\"fs:\"]').length === 13", 2800)
    before = len([x for x in H.get("posts", [])])
    await open_ctl(o, "fs:s01")
    await shot(o, "s_rehearsal_mode-1-step-one")
    await o.locator('[data-ctl="fs:s01"] [data-act="rehearse"]:not([data-play])').click(); await o.wait_for_timeout(1800)
    toast_txt = await o.evaluate("[...document.querySelectorAll('.toast, #toast')].map(x => x.innerText).join(' ')")
    sent = H.get("runs", [])
    await o.goto("http://hub.test/studio#/home/flow-proc-free-routes")
    await settle(o, "document.querySelectorAll('.react-flow__node[data-id^=\"fs:\"]').length === 13", 2800)
    s09 = await open_ctl(o, "fs:s09")
    await shot(o, "s_rehearsal_mode-2-step-nine-pretend")
    await o.goto("http://hub.test/studio#/home/flows")
    await settle(o, "document.querySelectorAll('.react-flow__node[data-id^=\"fb:\"]').length === 3", 2000)
    boards = await o.evaluate("[...document.querySelectorAll('.react-flow__node[data-id^=\"fb:\"]')].map(x => x.innerText.replace(/\\n/g, ' | '))")
    writes = [x for x in H.get("posts", [])][before:]
    ok = (sent == [{"board": "proc-free-routes", "start": "s01", "rehearsal": True}]
          and "Rehearsed 13 steps from s01 (pretend): 13 played by stand-ins, nothing left Nodach." in toast_txt
          and "Last run: ✓ done · answered by Morami49" in s09
          and "pretend" in s09 and "would ask Morami49 to do: \u201cIs the Groq key saved?\u201d; a stand-in answered yes" in s09 and "tool: other" in s09
          and any("13 of 13 done" in t and "last rehearsal 2026-12-23" in t for t in boards)
          and not writes and not o.errors)
    return ok, f"sent={sent}, toast={toast_txt!r}, s09={s09[-400:]!r}, boards={boards}, writes={writes}, errors={o.errors[:1]}"


SCENARIOS += [s_rehearsal_mode_board_rehearse]


async def s_rehearsal_mode_play_and_go(b):
    """BQ-rehearsal-mode slice 2: on step 01 of the free-routes board Nowed clicks Rehearse, playing my steps. The hub
    stops the rehearsal at step 01 (his) on a pretend ask, ASK-proc-free-routes-s01-r1. The note says so; the ask sits in
    his My queue marked pretend; step 01 says the rehearsal waits for him to play it, with a button to the ask. Then, on
    agent-demo's post step, Go for real, step by step asks the hub for a real run (step_by_step, no rehearsal), which
    waits on his go: ASK-agent-demo-post-go1."""
    H = canvas_boards_hub()
    def add(e):
        H["docs"].append({"doc_id": f"pg{len(H['docs'])}", "event": {"ts": "2026-12-23T17:00:00.000Z", "item": None, "branch": "main",
            "author": {"id": "flow:runner", "label": "Flow runner (for Morami49)", "role": "agent"}, "via": "flow-runner", **e}})
    def run(req):
        if req.get("play_self"):
            ask = "ASK-proc-free-routes-s01-r1"
            add({"kind": "item.create", "body": {"id": ask, "type": "question", "status": "open", "title": "Rehearsal: Start the free-routes job?",
                 "body": "Pretend (rehearsal of flow proc-free-routes): step s01 is yours to play.",
                 "meta": {"pretend": True, "ask": {"board": "proc-free-routes", "step": "s01", "kind": "person", "who": "Morami49", "items": [], "rehearsal": True, "player": "Morami49"}}}})
            res = {"board": "proc-free-routes", "start": "s01", "ok": True, "rehearsal": True, "pretend": True, "play_self": True, "waiting_on": ask,
                   "steps": [{"id": "s01", "step": "person", "ok": True, "waiting": True, "ask": ask}] + [{"id": f"s{k:02d}", "step": "person", "waiting": True} for k in range(2, 14)]}
        else:
            ask = "ASK-agent-demo-post-go1"
            add({"kind": "item.create", "body": {"id": ask, "type": "question", "status": "open", "title": "Go for real? Post to the lobby",
                 "meta": {"urgent": True, "ask": {"board": "agent-demo", "step": "post", "kind": "post", "who": "", "items": [], "go": True, "would": "post 3 line(s) to LOBBY-agent-demo"}}}})
            res = {"board": "agent-demo", "start": "post", "ok": True, "step_by_step": True, "waiting_on": ask, "steps": [{"id": "post", "step": "post", "ok": True, "waiting": True, "ask": ask}]}
        add({"kind": "flow.run", "body": res})
        return res
    H["run"] = run
    o = await open_teams_canvas(b, H, "Morami49", True)
    await o.goto("http://hub.test/studio#/home/flow-proc-free-routes")
    await settle(o, "document.querySelectorAll('.react-flow__node[data-id^=\"fs:\"]').length === 13", 2800)
    await open_ctl(o, "fs:s01")
    await o.locator('[data-ctl="fs:s01"] [data-act="rehearse"][data-play]').click(); await o.wait_for_timeout(1800)
    toast1 = await o.evaluate("[...document.querySelectorAll('.toast, #toast')].map(x => x.innerText).join(' ')")
    await o.goto("http://hub.test/studio#/home/flow-proc-free-routes")
    await settle(o, "document.querySelectorAll('.react-flow__node[data-id^=\"fs:\"]').length === 13", 2800)
    s01 = await open_ctl(o, "fs:s01")
    await shot(o, "s_rehearsal_mode-3-waiting-to-play")
    await o.evaluate("show('queue')"); await o.wait_for_timeout(400)
    card = "#queueList li[data-q='ASK-proc-free-routes-s01-r1']"
    pretend_in_queue = await o.locator(f"{card} [data-pretend]").count() == 1
    if pretend_in_queue: await o.locator(card).scroll_into_view_if_needed(); await o.wait_for_timeout(200)
    await shot(o, "s_rehearsal_mode-4-queue-pretend")
    await o.goto("http://hub.test/studio#/home/flow-agent-demo")
    await settle(o, "document.querySelectorAll('.react-flow__node[data-id^=\"fs:\"]').length === 3", 2800)
    await open_ctl(o, "fs:post")
    await o.locator('[data-ctl="fs:post"] [data-act="gofor"]').click(); await o.wait_for_timeout(1800)
    toast2 = await o.evaluate("[...document.querySelectorAll('.toast, #toast')].map(x => x.innerText).join(' ')")
    await shot(o, "s_rehearsal_mode-5-go-for-real")
    sent = H.get("runs", [])
    ok = (sent == [{"board": "proc-free-routes", "start": "s01", "rehearsal": True, "play_self": True}, {"board": "agent-demo", "start": "post", "step_by_step": True}]
          and "Rehearsal started from s01 (pretend), nothing left Nodach. Waiting for you to play s01 on ASK-proc-free-routes-s01-r1 (in My queue)." in toast1
          and "Last rehearsal is waiting for you to play this step on ASK-proc-free-routes-s01-r1" in s01 and "Play it: open ASK-proc-free-routes-s01-r1" in s01
          and pretend_in_queue
          and "now waiting for your go on ASK-agent-demo-post-go1" in toast2 and not o.errors)
    return ok, f"sent={sent}, toast1={toast1!r}, s01={s01[-300:]!r}, pretend_in_queue={pretend_in_queue}, toast2={toast2!r}, errors={o.errors[:1]}"


SCENARIOS += [s_rehearsal_mode_play_and_go]


async def s_signin_never_stuck_retries_me(b):
    """548 (23 Dec): opening a Studio link sat on 'signing in…' for good: the page's first ask (/studio/api/me) never
    came back and nothing asked again, so nothing loaded. Now each ask gives up after a while and the next one goes
    out: with the first two asks hanging, the third signs in and the record loads."""
    H = canvas_boards_hub()
    p = await open_teams_hub(b, H, "Morami49", True)
    await p.ctx.add_init_script("window.__nodachMeMs = 400;")
    H["me_hang"] = 2; H["me_asks"] = 0
    await p.goto("http://hub.test/studio?profile=P-morami49#ASK-proc-free-routes-s01-r1"); await p.reload()
    await p.wait_for_timeout(3500)
    st = await p.evaluate("({me: S.me, n: F.items.size, stuck: !!document.getElementById('bootStuck')})")
    ok = st["me"] == "github:Morami49" and st["n"] > 0 and not st["stuck"] and H["me_asks"] >= 3 and not p.errors
    return ok, f"state={st}, asks={H['me_asks']}, errors={p.errors[:1]}"


async def s_signin_never_stuck_says_so(b):
    """548: when the hub can't be reached at all, the page says so with a Reload button instead of 'signing in…'."""
    H = canvas_boards_hub()
    p = await open_teams_hub(b, H, "Morami49", True)
    await p.ctx.add_init_script("window.__nodachMeMs = 300;")
    H["me_hang"] = 99
    await p.reload()
    await p.wait_for_timeout(2500)
    banner = await p.evaluate("document.getElementById('bootStuck')?.innerText || ''")
    await p.evaluate("renderAvatarMenu()")
    acct = await p.evaluate("document.querySelector('#acctName')?.textContent || ''")
    await shot(p, "s_signin_never_stuck-1-says-so")
    H["me_hang"] = 0
    ok = "couldn't reach the hub" in banner and "Reload" in banner and acct == "couldn't reach the hub: reload" and not p.errors
    return ok, f"banner={banner!r}, acct={acct!r}, errors={p.errors[:1]}"


SCENARIOS += [s_signin_never_stuck_retries_me, s_signin_never_stuck_says_so]


async def s_rehearsal_mode_pretend_ask_on_top(b):
    """BQ-rehearsal-mode (543a, 23 Dec): Nowed clicked Rehearse, playing my steps and opened My queue, but it lists
    oldest first, so the pretend ask for step 01 sat below every open question back to November. A pretend ask now
    comes first, under anything urgent, and the older questions keep their order after it."""
    H = canvas_boards_hub()
    def add(ts, body):
        H["docs"].append({"doc_id": f"pa{len(H['docs'])}", "event": {"ts": ts, "item": None, "branch": "main", "kind": "item.create",
            "author": {"id": "github:Morami49", "label": "Morami49", "role": "owner"}, "body": body}})
    add("2026-11-04T10:00:00.000Z", {"id": "Q-old-one", "type": "question", "status": "open", "title": "An old question", "refs": []})
    add("2026-11-05T10:00:00.000Z", {"id": "Q-old-two", "type": "question", "status": "open", "title": "Another old question", "refs": []})
    add("2026-12-23T17:03:25.000Z", {"id": "ASK-proc-free-routes-s01-r1", "type": "question", "status": "open", "title": "Rehearsal: Start the free-routes job?",
        "body": "Pretend (rehearsal of flow proc-free-routes): step s01 is yours to play.",
        "meta": {"pretend": True, "ask": {"board": "proc-free-routes", "step": "s01", "kind": "person", "who": "Morami49", "items": [], "rehearsal": True, "player": "Morami49"}}})
    add("2026-12-23T17:04:00.000Z", {"id": "Q-urgent-now", "type": "question", "status": "open", "title": "Something urgent", "refs": [], "meta": {"urgent": True}})
    o = await open_teams_canvas(b, H, "Morami49", True)
    await o.evaluate("show('queue')"); await o.wait_for_timeout(500)
    order = await o.evaluate("[...document.querySelectorAll('#queueList li[data-q]')].map(li => li.dataset.q)")
    await shot(o, "s_rehearsal_mode-6-pretend-ask-on-top")
    pick = [q for q in order if q in ("Q-urgent-now", "ASK-proc-free-routes-s01-r1", "Q-old-one", "Q-old-two")]
    ok = pick == ["Q-urgent-now", "ASK-proc-free-routes-s01-r1", "Q-old-one", "Q-old-two"] and order[:2] == pick[:2] and not o.errors
    return ok, f"order={order[:6]}, errors={o.errors[:1]}"


SCENARIOS += [s_rehearsal_mode_pretend_ask_on_top]

if __name__ == "__main__":
    asyncio.run(main())

