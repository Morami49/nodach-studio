//! hub-core (D-089, D-095): one record that survives any single provider.
//!
//! A hub is a node that is always on and serves the record to others. This crate holds everything
//! a hub does that does not depend on where it runs, so Cloudflare, the PC node, Oracle and friends'
//! nodes all behave identically (D-091) and the rules live only in the engine (D-094).
//!
//! - `push`  : accept events in any order; the engine checks signatures, chains and authority.
//! - `pull`  : serve events after a cursor (this node's arrival order), so any node can catch up.
//! - `import`: Studio Web → hub. Each Studio Web event is wrapped as a signed fact by the hub's
//!             importer key, keeping the Studio doc id for dedupe.
//! - `to_studio`: hub → Studio Web (D-095 revised, Q44 "C now"). Writes made on other nodes
//!             (kind `studio.write`) come back as Studio Web events with doc id `hub-<event id>`.
//!             `import` skips those ids, so nothing loops (D-101). Both sides order by (ts, doc id).

use foundation_core::event::{Event, Id, KeyPair, Realm};
use foundation_core::store::{Reject, Store};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub mod mcp;
pub mod oauth;
pub mod session;
pub mod flows;
pub mod drill;
pub mod private;
pub mod profiles;
pub mod guard;
pub mod briefs;
pub mod ledger;
pub mod model_port;
pub mod catchup;
pub mod access;
pub mod digest;
pub mod terms;
pub mod authorship;
pub mod teamspaces;
pub mod roles;
pub mod usage;
pub mod money;
pub mod approvals;
pub mod kinds;
pub mod code_host;
pub mod route_health;
pub mod chunks;

pub const IMPORT_KIND: &str = "studio.event";
/// A Studio-shaped write made on a node other than Studio Web (PC, phone, an AI via the hub).
pub const WRITE_KIND: &str = "studio.write";

/// The Studio Web doc id a hub write gets. Deterministic, so every node exports the same id.
pub fn studio_doc_id(event_id: &str) -> String {
    format!("hub-{}", &event_id[..event_id.len().min(32)])
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Default)]
pub struct PushResult {
    /// Accepted now, in the order they were stored (persist these, in this order).
    pub added: Vec<Id>,
    /// Already held: harmless, so re-sending is always safe.
    pub duplicates: usize,
    /// Not accepted, with the engine's reason. Missing parents / unauthorised may succeed later.
    pub refused: Vec<(Id, String)>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Page {
    pub events: Vec<Event>,
    /// Pass back as `after` to continue. Equal to `total` when caught up.
    pub next: usize,
    pub total: usize,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Status {
    pub events: usize,
    pub imported_studio_events: usize,
    pub verified: bool,
    pub detail: String,
}

#[derive(Default)]
pub struct Hub {
    store: Store,
    imported: HashSet<String>,
    /// Studio doc ids of this record's own `studio.write` facts: never re-imported (no loops).
    exported: HashSet<String>,
    /// F-48: a write's idempotency key → the Studio doc id it produced, so a repeated write is a no-op.
    idem: HashMap<String, String>,
    /// F-47: item ids this record knows (created in Studio or through the hub), to warn on unknown targets.
    items: HashSet<String>,
    /// A1 d: owner logins (from the hub's settings); empty means everyone signed in is an owner, as before.
    owners: Vec<String>,
    /// BQ-load-comb: the access rules folded once per change, not once per request. Keyed by how many events the
    /// record holds and who the owners are; the record only grows, so a new event or new owners mean a fresh fold.
    access_cache: std::cell::RefCell<Option<(usize, Vec<String>, access::State)>>,
    /// BQ-load-comb: the approvals fold, kept the same way (keyed by the record's length and the confirm key), so
    /// Studio's approvals reads no longer refold the whole record in front of its event pages.
    approvals_cache: std::cell::RefCell<Option<(usize, [u8; 32], approvals::State)>>,
    /// BQ-first-visit-speed: every Studio-shaped event built once (see Built), instead of once per page.
    built: std::cell::RefCell<Built>,
    /// BQ-first-visit-speed: each login's read verdicts over `built`, kept between requests (see Seen).
    seen: std::cell::RefCell<HashMap<String, Seen>>,
}

/// BQ-first-visit-speed: the record's Studio-shaped events as `{doc_id, event}`, built once each, in record order,
/// with each one's place in the record and its JSON text. The record only grows (facts are only ever appended), so a
/// new fact is built and appended; nothing built before changes.
#[derive(Default)]
struct Built {
    /// how many facts of the record have been looked at
    facts: usize,
    /// for each doc, its fact's place in the record (ascending)
    pos: Vec<usize>,
    docs: Vec<Value>,
    /// each doc as JSON text, so a page is joined, not serialised again
    text: Vec<String>,
}

impl Built {
    /// The docs whose facts sit in [start, end) of the record.
    fn range(&self, start: usize, end: usize) -> (usize, usize) {
        (self.pos.partition_point(|&p| p < start), self.pos.partition_point(|&p| p < end))
    }
}

/// BQ-first-visit-speed: one login's verdict on every built doc. Kept only while the answer can't have changed: the
/// same record length (a new event, e.g. a grant, can change who sees older ones), the same owners, and a clock inside
/// [from, to), the span where no support access opens or closes (114b a), so the clock is still judged per request.
struct Seen {
    facts: usize,
    owners: Vec<String>,
    from: i64,
    to: i64,
    visible: Vec<bool>,
}

/// How many logins' verdicts are kept at once; past this the kept verdicts are dropped and rebuilt as needed.
const SEEN_LOGINS: usize = 256;

impl Hub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuild from persisted events (cold start). Persisted order is arrival order, so it always fits.
    pub fn restore(events: Vec<Event>) -> (Self, PushResult) {
        let mut h = Self::new();
        let r = h.push(events);
        (h, r)
    }

    pub fn push(&mut self, events: Vec<Event>) -> PushResult {
        let before = self.store.order.len();
        let mut dup = 0;
        let mut fresh = vec![];
        let mut seen = HashSet::new();
        for e in events {
            if self.store.events.contains_key(&e.id) || !seen.insert(e.id.clone()) {
                dup += 1;
            } else {
                fresh.push(e);
            }
        }
        let (_, refused) = self.store.add_all(fresh);
        let added: Vec<Id> = self.store.order[before..].to_vec();
        for id in added.clone() {
            self.index(&id);
        }
        PushResult { added, duplicates: dup, refused }
    }

    /// Keep the lookup sets in step with one stored fact (used on push, restore, import and write).
    fn index(&mut self, id: &str) {
        let ev = &self.store.events[id];
        let studio = match ev.u.kind.as_str() {
            k if k == WRITE_KIND => {
                let doc = studio_doc_id(id);
                if let Some(key) = ev.u.body.get("idem").and_then(Value::as_str) {
                    self.idem.insert(key.to_string(), doc.clone());
                }
                self.exported.insert(doc);
                Some(&ev.u.body)
            }
            k if k == IMPORT_KIND => {
                if let Some(d) = ev.u.body.get("doc_id").and_then(Value::as_str) {
                    self.imported.insert(d.to_string());
                }
                ev.u.body.get("event")
            }
            _ => None,
        };
        if let Some(se) = studio {
            if se.get("kind").and_then(Value::as_str) == Some("item.create") {
                if let Some(item) = se.pointer("/body/id").and_then(Value::as_str) {
                    self.items.insert(item.to_string());
                }
            }
        }
    }

    /// Whether an item id is known to this record (F-47).
    pub fn knows_item(&self, id: &str) -> bool {
        self.items.contains(id)
    }

    /// The doc id an earlier write with this idempotency key produced, if any (F-48).
    pub fn written_with(&self, key: &str) -> Option<&String> {
        self.idem.get(key)
    }

    pub fn pull(&self, after: usize, limit: usize) -> Page {
        let total = self.store.order.len();
        let start = after.min(total);
        let end = start.saturating_add(limit.max(1)).min(total); // F-46: never overflow, whatever limit is asked
        let events = self.store.order[start..end].iter().map(|id| self.store.events[id].clone()).collect();
        Page { events, next: end, total }
    }

    pub fn get(&self, id: &str) -> Option<&Event> {
        self.store.events.get(id)
    }

    /// Hub → Studio Web: `studio.write` facts after the cursor, as (doc id, Studio event) pairs.
    /// Each Studio event keeps its own ts/kind/item/body/author and gains `origin` (the signer).
    pub fn to_studio(&self, after: usize, limit: usize) -> (Vec<(String, Value)>, usize) {
        let page = self.pull(after, limit);
        let docs = page.events.iter().filter(|e| e.u.kind == WRITE_KIND).map(|e| {
            let mut v = e.u.body.clone();
            if let Some(o) = v.as_object_mut() {
                o.insert("origin".into(), json!(e.u.author));
            }
            (studio_doc_id(&e.id), v)
        }).collect();
        (docs, page.next)
    }

    /// Studio-shaped events after the cursor, as `{doc_id, event}` objects: imported Studio Web events plus
    /// writes made on other nodes. Returns (docs, next cursor, total, facts skipped because they are not
    /// Studio events, e.g. a key's identity fact). Serves the connector's `read_events` and Studio served
    /// by the hub (D-171), so both see exactly the same record.
    pub fn studio_events(&self, after: usize, limit: usize) -> (Vec<Value>, usize, usize, usize) {
        let (lo, hi, next, total, skipped) = self.page(after, limit);
        (self.built.borrow().docs[lo..hi].to_vec(), next, total, skipped)
    }

    /// BQ-first-visit-speed: build any facts added since the last call (see Built).
    fn build(&self) {
        let total = self.store.order.len();
        let mut b = self.built.borrow_mut();
        if b.facts > total { *b = Built::default(); } // never happens (the record only grows); rebuild if it ever did
        for i in b.facts..total {
            let e = &self.store.events[&self.store.order[i]];
            let d = match e.u.kind.as_str() {
                k if k == IMPORT_KIND => json!({"doc_id": e.u.body.get("doc_id"), "event": e.u.body.get("event")}),
                k if k == WRITE_KIND => json!({"doc_id": studio_doc_id(&e.id), "event": e.u.body}),
                _ => continue,
            };
            b.text.push(d.to_string());
            b.pos.push(i);
            b.docs.push(d);
        }
        b.facts = total;
    }

    /// The built docs of one page, as (first doc, end doc, next cursor, total, facts skipped as not Studio events).
    fn page(&self, after: usize, limit: usize) -> (usize, usize, usize, usize, usize) {
        self.build();
        let total = self.store.order.len();
        let start = after.min(total);
        let end = start.saturating_add(limit.max(1)).min(total); // F-46: never overflow, whatever limit is asked
        let (lo, hi) = self.built.borrow().range(start, end);
        (lo, hi, end, total, (end - start) - (hi - lo))
    }

    /// BQ-first-visit-speed: make sure `login`'s verdicts are kept for this record, these owners and this clock.
    fn ensure_seen(&self, login: &str, now: i64) {
        self.build();
        let facts = self.store.order.len();
        if let Some(s) = self.seen.borrow().get(login) {
            if s.facts == facts && s.owners == self.owners && s.from <= now && now < s.to { return; }
        }
        let acc = self.access_at(Some(now));
        let (from, to) = acc.clock_window(now);
        let visible = self.built.borrow().docs.iter().map(|d| d.get("event").is_some_and(|e| acc.visible(login, e))).collect();
        let mut seen = self.seen.borrow_mut();
        if seen.len() >= SEEN_LOGINS && !seen.contains_key(login) { seen.clear(); }
        seen.insert(login.to_string(), Seen { facts, owners: self.owners.clone(), from, to, visible });
    }

    /// The built docs of one page that `login` may see at `now`, as indexes into `built`, with (next, total, skipped).
    fn visible_page(&self, login: &str, after: usize, limit: usize, now: i64) -> (Vec<usize>, usize, usize, usize) {
        let (lo, hi, next, total, skipped) = self.page(after, limit);
        self.ensure_seen(login, now);
        let seen = self.seen.borrow();
        let v = &seen[login].visible;
        ((lo..hi).filter(|&i| v[i]).collect(), next, total, skipped)
    }

    /// BQ-first-visit-speed: one page as Studio's /studio/api/events answers it, `{"events":[...],"next":N,"total":T}`,
    /// joined from each doc's kept JSON text. Exactly the text of `json!({"events", "next", "total"})` over
    /// studio_events_for, without building or serialising any event again.
    pub fn studio_page_json(&self, login: &str, after: usize, limit: usize, now: i64) -> String {
        let (idx, next, total, _) = self.visible_page(login, after, limit, now);
        let b = self.built.borrow();
        let mut out = String::with_capacity(32 + idx.iter().map(|&i| b.text[i].len() + 1).sum::<usize>());
        out.push_str("{\"events\":[");
        for (n, &i) in idx.iter().enumerate() {
            if n > 0 { out.push(','); }
            out.push_str(&b.text[i]);
        }
        out.push_str(&format!("],\"next\":{next},\"total\":{total}}}"));
        out
    }

    /// Accounts, profiles, item ownership and connections (I2), folded from every Studio-shaped event in order.
    pub fn profiles(&self) -> profiles::State {
        let (docs, _, _, _) = self.studio_events(0, usize::MAX);
        let mut st = profiles::State::default();
        for d in &docs {
            if let (Some(id), Some(ev)) = (d.get("doc_id").and_then(Value::as_str), d.get("event")) {
                st.observe(id, ev);
            }
        }
        st
    }

    /// A1 d: set the owner logins (the worker reads them from OWNER_GITHUB_LOGINS).
    pub fn set_owners(&mut self, owners: Vec<String>) { self.owners = owners; }
    /// The hub owners (BQ-route-health: whose My queue a route finding waits in).
    pub fn owners(&self) -> &[String] { &self.owners }

    /// Who may see and change what, folded from the record's access grants (A1 d).
    pub fn access(&self) -> access::State { self.access_at(None) }

    /// The same rules with reads judged at `now` (ms): 114b a support access is open only inside its 24 hours.
    pub fn access_at(&self, now: Option<i64>) -> access::State {
        let key = self.store.order.len();
        if let Some((n, owners, st)) = self.access_cache.borrow().as_ref() {
            if *n == key && *owners == self.owners {
                let st = st.clone();
                return match now { Some(t) => st.with_now(t), None => st };
            }
        }
        let st = self.fold_access();
        *self.access_cache.borrow_mut() = Some((key, self.owners.clone(), st.clone()));
        match now { Some(t) => st.with_now(t), None => st }
    }

    /// The fold behind access_at, over every Studio event (no clock applied).
    fn fold_access(&self) -> access::State {
        let (docs, _, _, _) = self.studio_events(0, usize::MAX);
        let evs: Vec<Value> = docs.iter().filter_map(|d| d.get("event").cloned()).collect();
        // BQ-1 step 2: teamspace roles and node shares, folded over the same events with the accounts from `profiles`
        let pairs: Vec<(&str, &Value)> = docs.iter().filter_map(|d| Some((d.get("doc_id")?.as_str()?, d.get("event")?))).collect();
        let teams = teamspaces::State::fold(self.profiles(), &self.owners, pairs);
        access::State::fold(&self.owners, &evs).with_teams(teams)
    }

    /// Teamspace roles and shares alone (for /studio/api/teamspaces).
    pub fn teamspaces(&self) -> teamspaces::State {
        self.access().teams().cloned().unwrap_or_default()
    }

    /// BQ-ai-model-port: the AI port's routing (SET-ai-routing) and each teamspace's tightening, folded from the record.
    pub fn model_routing(&self) -> model_port::Routing {
        let (docs, _, _, _) = self.studio_events(0, usize::MAX);
        model_port::Routing::fold(&self.owners, docs.iter().filter_map(|d| d.get("event")))
    }

    /// Teamspace roles and shares with support access judged at `now` (ms).
    pub fn teamspaces_at(&self, now: i64) -> teamspaces::State {
        self.access_at(Some(now)).teams().cloned().unwrap_or_default()
    }

    /// BQ-1 step 3: this month's usage meters (per profile and teamspace) and the free limits, folded from the record.
    /// `private_bytes` is each login's Private tier size, which only the hub's own store knows.
    pub fn usage(&self, month: &str, private_bytes: &std::collections::BTreeMap<String, u64>) -> usage::State {
        let (docs, _, _, _) = self.studio_events(0, usize::MAX);
        let pairs: Vec<(&str, &Value)> = docs.iter().filter_map(|d| Some((d.get("doc_id")?.as_str()?, d.get("event")?))).collect();
        let prof = self.profiles();
        let teams = teamspaces::State::fold(prof.clone(), &self.owners, pairs.clone());
        usage::State::fold(prof, teams, &self.owners, pairs, month, private_bytes)
    }

    /// BQ-1 step 4: every teamspace's ledger and the fee rules, folded from the record. Payments, fees, refunds and
    /// checkout links count only when the hub signed them itself (`studio.write` by the runner), never from an import.
    pub fn money(&self) -> money::State {
        let page = self.pull(0, usize::MAX);
        let docs: Vec<(String, Value, bool)> = page.events.iter().filter_map(|e| match e.u.kind.as_str() {
            k if k == IMPORT_KIND => Some((e.u.body.get("doc_id")?.as_str()?.to_string(), e.u.body.get("event")?.clone(), false)),
            k if k == WRITE_KIND => Some((studio_doc_id(&e.id), e.u.body.clone(), true)),
            _ => None,
        }).collect();
        let pairs: Vec<(&str, &Value)> = docs.iter().map(|(d, e, _)| (d.as_str(), e)).collect();
        let teams = teamspaces::State::fold(self.profiles(), &self.owners, pairs);
        money::State::fold(teams, &self.owners, docs.iter().map(|(d, e, h)| (d.as_str(), e, *h)))
    }

    /// One page of the shared record as `login` may see it: same cursor and total, members get only what's theirs.
    /// 114b a: the hub owner too is filtered inside teamspaces (membership, shares, or a support access open at `now`).
    /// BQ-first-visit-speed: the events are built once and each login's verdicts kept (see Built and Seen), with the
    /// clock still judged on every call.
    pub fn studio_events_for(&self, login: &str, after: usize, limit: usize, now: i64) -> (Vec<Value>, usize, usize, usize) {
        let (idx, next, total, skipped) = self.visible_page(login, after, limit, now);
        let b = self.built.borrow();
        (idx.into_iter().map(|i| b.docs[i].clone()).collect(), next, total, skipped)
    }

    /// The resume digest for `login`: active rules, open questions, latest replies (see digest.rs).
    pub fn digest_for(&self, login: &str, now: i64) -> serde_json::Value {
        let (docs, _, _, _) = self.studio_events_for(login, 0, usize::MAX, now);
        let mut d = digest::fold(docs.iter().filter_map(|d| d.get("event")));
        // BQ-term-dating rule 6: every reader learns which words changed meaning, and when
        let changed = terms::Terms::fold(docs.iter().filter_map(|d| d.get("event"))).changed();
        if !changed.is_empty() {
            d["words_changed"] = serde_json::json!(changed);
            d["words_changed_note"] = serde_json::json!("Old records keep their words. Before 'until', 'word' meant 'meant_before' (now at 'old_meaning_now_at'); read_item and read_events add the same note to each old record that uses it.");
        }
        d
    }

    /// Session claims and Studio branches (multi-chat guard), folded from every Studio-shaped event in order.
    pub fn guard(&self) -> guard::State {
        let (docs, _, _, _) = self.studio_events(0, usize::MAX);
        guard::State::fold(docs.iter().filter_map(|d| d.get("event")))
    }

    /// Kinds on the record (BQ-kinds-on-record): kind definitions with their versions and the nodes of each kind.
    pub fn kinds(&self) -> kinds::State {
        let (docs, _, _, _) = self.studio_events(0, usize::MAX);
        kinds::State::fold(docs.iter().filter_map(|d| d.get("event")))
    }

    /// Briefs (BQ-in-flight-briefs), folded over the same Studio events.
    pub fn briefs(&self) -> briefs::State {
        let (docs, _, _, _) = self.studio_events(0, usize::MAX);
        briefs::State::fold(docs.iter().filter_map(|d| d.get("event")))
    }

    /// The usage ledger (BQ-resource-ledger), folded over the same Studio events.
    pub fn ledger(&self) -> ledger::State {
        let (docs, _, _, _) = self.studio_events(0, usize::MAX);
        ledger::State::fold(docs.iter().filter_map(|d| d.get("event")))
    }

    /// Approvals with two-device confirm (BQ-two-device-confirm), folded over the same Studio events. `key` checks
    /// the hub's signature on each confirm (approvals::confirm_key), so a confirm written any other way never counts.
    pub fn approvals(&self, key: &[u8; 32]) -> approvals::State {
        let n = self.store.order.len();
        if let Some((m, k, st)) = self.approvals_cache.borrow().as_ref() {
            if *m == n && k == key { return st.clone(); }
        }
        let (docs, _, _, _) = self.studio_events(0, usize::MAX);
        let st = approvals::State::fold(key, docs.iter().filter_map(|d| d.get("event")));
        *self.approvals_cache.borrow_mut() = Some((n, *key, st.clone()));
        st
    }

    pub fn has_imported(&self, doc_id: &str) -> bool {
        self.imported.contains(doc_id)
    }

    pub fn status(&self) -> Status {
        let (verified, detail) = match self.store.verify() {
            Ok(n) => (true, format!("{n} events verified")),
            Err(e) => (false, e),
        };
        Status { events: self.store.order.len(), imported_studio_events: self.imported.len(), verified, detail }
    }

    /// Give the importer key its identity (first fact of that key). Idempotent.
    pub fn ensure_importer(&mut self, k: &KeyPair, label: &str, ts: i64) -> Result<Option<Event>, Reject> {
        if self.store.auth.roots.contains_key(&k.public) {
            return Ok(None);
        }
        self.store.fact(k, "identity.genesis", json!({ "label": label }), Realm::Real, None, ts, &[]).map(Some)
    }

    /// Wrap Studio Web events (doc id → event JSON) as signed facts. Already-imported doc ids are skipped,
    /// so running the export twice is harmless. Returns the new facts in order (persist them).
    pub fn import(&mut self, k: &KeyPair, docs: Vec<(String, Value)>, ts: i64) -> Result<Vec<Event>, Reject> {
        let mut out = vec![];
        if let Some(g) = self.ensure_importer(k, "studio-web importer", ts)? {
            out.push(g);
        }
        let mut docs = docs;
        // Studio's own timestamps first, then doc id: a stable order whoever runs the import.
        docs.sort_by(|a, b| {
            let ta = a.1.get("ts").and_then(Value::as_str).unwrap_or("");
            let tb = b.1.get("ts").and_then(Value::as_str).unwrap_or("");
            ta.cmp(tb).then(a.0.cmp(&b.0))
        });
        for (doc_id, ev) in docs {
            // already here, or it is one of our own writes coming back from Studio Web
            if self.imported.contains(&doc_id) || self.exported.contains(&doc_id) {
                continue;
            }
            let e = self.store.fact(k, IMPORT_KIND, json!({ "doc_id": doc_id, "event": ev }), Realm::Real, None, ts, &[])?;
            self.index(&e.id);
            out.push(e);
        }
        Ok(out)
    }

    /// A Studio-shaped write made through this node (e.g. the Claude connector): signed by `k` as a
    /// `studio.write` fact, so it flows to Studio Web via /studio-export and never echoes back (D-101).
    /// Returns the new facts in order (persist them); the last one is the write itself.
    pub fn write(&mut self, k: &KeyPair, label: &str, studio_event: Value, ts: i64) -> Result<Vec<Event>, Reject> {
        let mut out = vec![];
        if let Some(g) = self.ensure_importer(k, label, ts)? {
            out.push(g);
        }
        let e = self.store.fact(k, WRITE_KIND, studio_event, Realm::Real, None, ts, &[])?;
        self.index(&e.id);
        out.push(e);
        Ok(out)
    }
}
