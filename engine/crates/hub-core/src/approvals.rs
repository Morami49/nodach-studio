//! Two-device confirm for approvals (BQ-two-device-confirm, slice 1; 380c a, D-one-approval).
//!
//! An approval is an ordinary item (`item.create`, type `approval`) for one held pull request or one core record merge.
//! Its `meta` says what is being approved and what the approver needs to see:
//!
//!   target      {kind: "pr", repo, pr, sha}  or  {kind: "record", item, sha?}   sha = the exact version approved
//!   review_url  the review page (G-review-visible)
//!   checks      [{name, conclusion}]          the PR's check runs, refreshed by the approved-merge job
//!   tests       {summary, url}                what the tests said
//!   window_min  how long the first confirm waits for the second (default 10 minutes, 1 to 60)
//!
//! Confirms. Only the hub writes them (POST /studio/api/approvals/confirm), as a `comment` whose body carries
//! `confirm: {login, device, label, sha, at, mac}`. The device is the browser's signed device cookie (below), never a
//! value the page or an agent sends. `mac` is the hub's HMAC over the rest, so a confirm typed into any other write
//! path (Studio's event import, the connector) counts for nothing in the fold.
//!
//! The rule (fold and route agree, so a refused confirm is never written and a forged one never counts):
//!   1. only an approver (a hub owner) confirms; nobody else, and no agent (they have no device cookie);
//!   2. the first confirm opens a window; a second confirm from a *different* device of the *same* person inside it
//!      approves; the same device twice is refused;
//!   3. a confirm after the window has expired starts again from step 1 (the old one no longer counts);
//!   4. a confirm counts only for the target's current sha: when the PR moves, earlier confirms are void;
//!   5. once approved, nothing more is confirmed; the job marks it merged (`status` merged).
//!
//! BQ-approvals-misfire (18 Dec: ten taps across two devices in two minutes, a list that shifted under them, and
//! keep-fresh voiding the confirms without a word). On top of the five rules:
//!   6. a confirm names the head its card showed (`decide`'s `shown_sha`): one sent without it, or for a head that is
//!      no longer the target's, is refused, so a tap can only confirm the card that was on screen;
//!   7. when the target moves after a confirm, the approval reads `stale` (which head was confirmed, which head it is
//!      now) until a fresh confirm on the new head, instead of silently starting again from `waiting`;
//!   8. `status` withdrawn takes an approval back: its confirms stop counting, nothing more is confirmed and the job
//!      never merges it, until `status` open reopens it (and then it needs two fresh confirms). Withdrawing only ever
//!      takes power away, so any writer may do it; the hub's own route also puts hold back on the PR;
//!   9. the code-host port notes on the approval when it takes hold off (`code_host.hold_off`, cleared by
//!      `code_host.hold_on`); an approval whose hold is off but which isn't approved any more (stale, withdrawn,
//!      restarted) is listed by `needs_hold`, and the port puts hold back.
//!
//! Devices (slice 1, say which: hub sessions, not passkeys). The hub has no passkeys yet. A device is one browser
//! that has been registered once: the hub sets an HttpOnly cookie `login.device-id.label.signature`, signed with a key
//! derived from the hub's session seed. Two browsers on one computer would count as two devices; passkeys (slice 2)
//! close that by binding the device to hardware.
//!
//! Pure logic: the node passes `now`, the keys and whether the caller is an approver.

use crate::session::{hmac_sha256, valid_login};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const TYPE: &str = "approval";
pub const DEVICE_COOKIE: &str = "nodach_device";
pub const DEVICE_TTL_S: i64 = 400 * 24 * 60 * 60;
pub const DEFAULT_WINDOW_MS: i64 = 10 * 60 * 1000;

/// The key confirms are signed with: derived from the hub secret with its own label, so it signs nothing else.
pub fn confirm_key(secret: &str) -> [u8; 32] { derive(secret, b"nodach-approval-confirm-v1\0") }
/// The key device cookies are signed with.
pub fn device_key(secret: &str) -> [u8; 32] { derive(secret, b"nodach-approval-device-v1\0") }

fn derive(secret: &str, label: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(label);
    h.update(secret.trim().as_bytes());
    h.finalize().into()
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A device label as people type it ("Phone", "Work laptop"): letters, digits, spaces and hyphens, 1 to 24 characters.
pub fn clean_label(label: &str) -> Option<String> {
    let l: String = label.trim().chars().filter(|c| c.is_ascii_alphanumeric() || *c == ' ' || *c == '-').take(24).collect();
    let l = l.trim().to_string();
    (!l.is_empty()).then_some(l)
}

/// The device cookie value for `login` (device id from the node's randomness, 16 to 64 hex characters).
pub fn mint_device(key: &[u8; 32], login: &str, device_id: &str, label: &str) -> Option<String> {
    let label = clean_label(label)?.replace(' ', "_");
    if !valid_login(login) || device_id.len() < 16 || device_id.len() > 64 || !device_id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let payload = format!("{login}.{device_id}.{label}");
    Some(format!("{payload}.{}", hex::encode(hmac_sha256(key, format!("device:{payload}").as_bytes()))))
}

/// (device id, label) if the cookie is genuine and was minted for `login`. A device belongs to one person.
pub fn verify_device(key: &[u8; 32], cookie: &str, login: &str) -> Option<(String, String)> {
    let mut parts = cookie.rsplitn(2, '.');
    let sig = parts.next()?;
    let payload = parts.next()?;
    let want = hex::encode(hmac_sha256(key, format!("device:{payload}").as_bytes()));
    if !ct_eq(sig.as_bytes(), want.as_bytes()) { return None; }
    let mut f = payload.splitn(3, '.');
    let (l, id, label) = (f.next()?, f.next()?, f.next()?);
    l.eq_ignore_ascii_case(login).then(|| (id.to_string(), label.replace('_', " ")))
}

/// `Set-Cookie` for the device (or, with `None`, one that forgets this device).
pub fn device_set_cookie(value: Option<&str>) -> String {
    match value {
        Some(v) => format!("{DEVICE_COOKIE}={v}; Path=/studio; HttpOnly; Secure; SameSite=Strict; Max-Age={DEVICE_TTL_S}"),
        None => format!("{DEVICE_COOKIE}=; Path=/studio; HttpOnly; Secure; SameSite=Strict; Max-Age=0"),
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Confirm {
    pub login: String,
    pub device: String,
    pub label: String,
    pub sha: String,
    pub at: i64,
}

impl Confirm {
    fn signed_text(&self, approval: &str) -> String {
        format!("confirm:{approval}|{}|{}|{}|{}", self.login.to_ascii_lowercase(), self.device, self.sha, self.at)
    }
    /// The body of the comment the hub writes for this confirm on `approval`.
    /// `what` names the change for people reading the record ("#98: Two-device confirm"); it isn't signed.
    pub fn body(&self, key: &[u8; 32], approval: &str, step: u8, note: &str, what: &str) -> Value {
        let mac = hex::encode(hmac_sha256(key, self.signed_text(approval).as_bytes()));
        let short: String = self.sha.chars().take(7).collect();
        let what = if what.is_empty() { approval.to_string() } else { what.chars().take(200).collect() };
        let text = match step {
            1 => format!("Confirmed {what} at {short} on {} (1 of 2). Waiting for a second device.{note}", self.label),
            _ => format!("Confirmed {what} at {short} on {} (2 of 2). Approved.", self.label),
        };
        json!({"text": text, "confirm": {"login": self.login, "device": self.device, "label": self.label, "sha": self.sha,
            "at": self.at, "step": step, "mac": mac, "approval": approval}})
    }
    fn from_body(v: &Value) -> Option<(Self, String)> {
        let c = v.get("confirm")?;
        let s = |k: &str| c.get(k).and_then(Value::as_str).map(str::to_string);
        Some((Confirm { login: s("login")?, device: s("device")?, label: s("label").unwrap_or_default(), sha: s("sha").unwrap_or_default(),
            at: c.get("at").and_then(Value::as_i64)? }, s("mac")?))
    }
    fn genuine(&self, key: &[u8; 32], approval: &str, mac: &str) -> bool {
        ct_eq(mac.as_bytes(), hex::encode(hmac_sha256(key, self.signed_text(approval).as_bytes())).as_bytes())
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Approval {
    pub id: String,
    pub title: String,
    pub target: Value,
    pub review_url: String,
    pub checks: Value,
    pub tests: Value,
    pub window_ms: i64,
    /// waiting | confirmed-once | approved | merged | stale | withdrawn
    pub state: String,
    pub first: Option<Confirm>,
    pub approved: Option<Vec<Confirm>>,
    pub merged: Value,
    /// Confirms that didn't count, with why (forged, wrong sha, someone else...), so the record explains itself.
    pub ignored: usize,
    /// BQ-approvals-misfire rule 7: the target moved after a confirm. {sha: the head confirmed, now: the head now,
    /// had: "approved" | "confirmed-once", at}. Cleared by a confirm that counts on the new head.
    pub stale: Option<Value>,
    /// Rule 8: {by, at, why} while withdrawn.
    pub withdrawn: Option<Value>,
    /// Rule 9: the head the code-host port took hold off for, while hold is off.
    pub hold_off: Option<String>,
}

impl Approval {
    pub fn sha(&self) -> &str { self.target.get("sha").and_then(Value::as_str).unwrap_or("") }
    pub fn pr(&self) -> Option<u64> { self.target.get("pr").and_then(Value::as_u64) }
    pub fn expires_at(&self) -> Option<i64> { self.first.as_ref().map(|f| f.at + self.window_ms) }
    /// How people name it: "#98: title" for a PR, else the id.
    pub fn label(&self) -> String {
        match (self.pr(), self.target.get("title").and_then(Value::as_str)) {
            (Some(n), Some(t)) if !t.is_empty() => format!("#{n}: {}", t.chars().take(120).collect::<String>()),
            (Some(n), _) => format!("#{n}"),
            _ => self.id.clone(),
        }
    }
    fn set_state(&mut self) {
        self.state = if !self.merged.is_null() { "merged" } else if self.withdrawn.is_some() { "withdrawn" }
            else if self.approved.is_some() { "approved" } else if self.first.is_some() { "confirmed-once" }
            else if self.stale.is_some() { "stale" } else { "waiting" }.into();
    }
}

#[derive(Default, Clone, Debug)]
pub struct State {
    pub approvals: BTreeMap<String, Approval>,
    order: Vec<String>,
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }

/// What a confirm does now: the first of two (maybe restarting an expired one) or the second, which approves.
#[derive(Debug, PartialEq)]
pub enum Step { First { restarted: Option<String> }, Second }

impl State {
    /// Fold the record. `key` checks each confirm's hub signature; one without a genuine signature never counts.
    pub fn fold<'a>(key: &[u8; 32], docs: impl IntoIterator<Item = &'a Value>) -> Self {
        let mut st = State::default();
        for ev in docs { st.observe(key, ev); }
        st
    }

    fn apply_meta(a: &mut Approval, m: &Value, ts: &Value) {
        if let Some(t) = m.get("target").filter(|t| t.is_object()) {
            let old = a.sha().to_string();
            a.target = t.clone();
            // rule 4: a confirm is for one version; when the target moves, the confirms so far are void, an approval
            // included (so nobody can edit an approved PR's head into something else before the job merges it)
            if a.sha() != old && a.merged.is_null() {
                // rule 7: and the approval says so, rather than quietly reading 'waiting' again
                let had = if a.approved.is_some() { Some("approved") } else if a.first.is_some() { Some("confirmed-once") } else { None };
                let now = a.sha().to_string();
                match (had, a.stale.as_mut()) {
                    (Some(h), _) => a.stale = Some(json!({"sha": old, "now": now, "had": h, "at": ts})),
                    (None, Some(st)) => st["now"] = json!(now),
                    (None, None) => {}
                }
                a.first = None; a.approved = None;
            }
        }
        if let Some(u) = m.get("review_url").and_then(Value::as_str) { a.review_url = u.chars().take(500).collect(); }
        if let Some(c) = m.get("checks") { a.checks = c.clone(); }
        if let Some(t) = m.get("tests") { a.tests = t.clone(); }
        if let Some(w) = m.get("window_min").and_then(Value::as_i64) { a.window_ms = w.clamp(1, 60) * 60 * 1000; }
    }

    pub fn observe(&mut self, key: &[u8; 32], ev: &Value) {
        let body = ev.get("body").cloned().unwrap_or(Value::Null);
        match s(ev, "kind") {
            "item.create" if s(&body, "type") == TYPE => {
                let id = s(&body, "id").to_string();
                if id.is_empty() || self.approvals.contains_key(&id) { return; }
                let mut a = Approval { id: id.clone(), title: s(&body, "title").chars().take(300).collect(), target: Value::Null,
                    review_url: String::new(), checks: json!([]), tests: Value::Null, window_ms: DEFAULT_WINDOW_MS,
                    state: String::new(), first: None, approved: None, merged: Value::Null, ignored: 0,
                    stale: None, withdrawn: None, hold_off: None };
                Self::apply_meta(&mut a, body.get("meta").unwrap_or(&Value::Null), &Value::Null);
                a.set_state();
                self.approvals.insert(id.clone(), a);
                self.order.push(id);
            }
            "item.edit" => if let Some(a) = self.approvals.get_mut(s(ev, "item")) {
                if let Some(t) = body.get("title").and_then(Value::as_str) { a.title = t.chars().take(300).collect(); }
                Self::apply_meta(a, body.get("meta").unwrap_or(&Value::Null), ev.get("ts").unwrap_or(&Value::Null));
                a.set_state();
            },
            "status" => if let Some(a) = self.approvals.get_mut(s(ev, "item")) {
                // only an approved approval can be marked merged; the job writes what it merged
                match s(&body, "status") {
                    "merged" if a.approved.is_some() && a.withdrawn.is_none() => {
                        a.merged = json!({"by": ev.pointer("/author/id"), "at": ev.get("ts"), "merged_sha": body.get("merged_sha"), "run": body.get("run")});
                    }
                    // rule 8: withdrawn takes the confirms back; open reopens it with none
                    "withdrawn" if a.merged.is_null() => {
                        let why: String = body.get("why").or(body.get("text")).and_then(Value::as_str).unwrap_or("").chars().take(300).collect();
                        a.withdrawn = Some(json!({"by": ev.pointer("/author/id"), "at": ev.get("ts"), "why": why}));
                        a.first = None; a.approved = None; a.stale = None;
                    }
                    "open" if a.withdrawn.is_some() => { a.withdrawn = None; }
                    _ => {}
                }
                a.set_state();
            },
            "comment" => {
                let id = s(ev, "item").to_string();
                let Some(a) = self.approvals.get_mut(&id) else { return };
                // rule 9: the port's notes about hold (fail-safe: at worst one makes the port put hold back)
                if let Some(ch) = body.get("code_host") {
                    if let Some(sha) = ch.get("hold_off").and_then(Value::as_str) { a.hold_off = Some(sha.to_string()); }
                    if ch.get("hold_on").is_some() { a.hold_off = None; }
                    return;
                }
                let Some((c, mac)) = Confirm::from_body(&body) else { return };
                if !c.genuine(key, &id, &mac) || c.sha != a.sha() || a.approved.is_some() || !a.merged.is_null() || a.withdrawn.is_some() {
                    a.ignored += 1;
                    return;
                }
                a.stale = None;
                match a.first.clone() {
                    Some(f) if c.at <= f.at + a.window_ms && c.device != f.device && c.login.eq_ignore_ascii_case(&f.login) => {
                        a.approved = Some(vec![f, c]);
                    }
                    Some(f) if c.at <= f.at + a.window_ms => { a.ignored += 1; } // same device, or someone else: no effect
                    _ => a.first = Some(c),
                }
                a.set_state();
            }
            _ => {}
        }
    }

    pub fn get(&self, id: &str) -> Option<&Approval> { self.approvals.get(id) }

    /// May `login` confirm `id` from `device` at `now`? The route asks this before writing anything.
    /// `shown_sha` is the head the confirming card showed (rule 6).
    pub fn decide(&self, id: &str, shown_sha: Option<&str>, login: &str, device: Option<&str>, approver: bool, now: i64) -> Result<Step, String> {
        let a = self.approvals.get(id).ok_or_else(|| format!("{id} isn't an approval on this hub"))?;
        if !approver {
            return Err(format!("only an approver confirms {id}; {login} isn't one (someone else can't approve for Nowed)"));
        }
        let device = device.ok_or("this browser isn't a registered device yet: register it first (Approvals → This device)")?;
        if !a.merged.is_null() { return Err(format!("{id} is already merged")); }
        if a.withdrawn.is_some() { return Err(format!("{id} was withdrawn: reopen it first, then confirm again from two devices")); }
        if a.approved.is_some() { return Err(format!("{id} is already approved")); }
        if a.sha().is_empty() { return Err(format!("{id} doesn't say which version it approves (target.sha)")); }
        let short = |x: &str| x.chars().take(7).collect::<String>();
        match shown_sha.map(str::trim).filter(|x| !x.is_empty()) {
            None => return Err(format!("this confirm doesn't say which version its card showed: reload Approvals and confirm on {}'s card", a.label())),
            Some(x) if x != a.sha() => return Err(format!(
                "your card showed {} at {}, but its head is now {}: reload Approvals, look at the new version, then confirm", a.label(), short(x), short(a.sha()))),
            Some(_) => {}
        }
        match &a.first {
            None => Ok(Step::First { restarted: None }),
            Some(f) if now > f.at + a.window_ms => Ok(Step::First { restarted: Some(format!(
                "The confirm from {} expired at {} ({} minutes): this counts as a new first confirm.", f.label, crate::mcp::iso(f.at + a.window_ms), a.window_ms / 60000)) }),
            Some(f) if f.device == device => Err(format!(
                "same device twice: {} already confirmed {id}. Confirm on your other device before {}.", f.label, crate::mcp::iso(f.at + a.window_ms))),
            Some(f) if !f.login.eq_ignore_ascii_case(login) => Err(format!(
                "the second confirm must come from {}'s own second device, not {login}'s", f.login)),
            Some(_) => Ok(Step::Second),
        }
    }

    /// Every approval, newest first, as the Approvals view shows it.
    pub fn list(&self) -> Vec<&Approval> { self.order.iter().rev().filter_map(|id| self.approvals.get(id)).collect() }

    /// Approved pull requests not merged yet: what the approved-merge job acts on.
    pub fn ready(&self) -> Vec<Value> {
        self.list().into_iter().filter(|a| a.state == "approved" && s(&a.target, "kind") == "pr").map(|a| json!({
            "id": a.id, "repo": a.target.get("repo"), "pr": a.pr(), "sha": a.sha(),
            "approved_at": a.approved.as_ref().and_then(|v| v.last()).map(|c| crate::mcp::iso(c.at)),
            "devices": a.approved.as_ref().map(|v| v.iter().map(|c| c.label.clone()).collect::<Vec<_>>()),
        })).collect()
    }

    /// Rule 9: PRs the port took hold off for that aren't approved any more (stale, withdrawn, a restarted confirm):
    /// the port puts hold back on these. (id, pr)
    pub fn needs_hold(&self) -> Vec<(String, u64)> {
        self.list().into_iter().filter(|a| a.hold_off.is_some() && a.merged.is_null() && a.approved.is_none())
            .filter_map(|a| a.pr().map(|n| (a.id.clone(), n))).collect()
    }

    /// Is this pull request at this head approved on the hub? (the deploy guard's question; no device names)
    pub fn check_pr(&self, pr: u64, sha: &str) -> Value {
        let hit = self.list().into_iter().find(|a| a.pr() == Some(pr) && a.sha() == sha && a.approved.is_some());
        match hit {
            Some(a) => json!({"approved": true, "id": a.id, "devices": 2,
                "at": a.approved.as_ref().and_then(|v| v.last()).map(|c| crate::mcp::iso(c.at))}),
            None => json!({"approved": false}),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60 * 1000;
    const T0: i64 = 1_796_800_000_000;

    fn key() -> [u8; 32] { confirm_key("test-seed") }
    fn ev(kind: &str, item: Option<&str>, body: Value) -> Value {
        json!({"ts": "2026-12-09T15:00:00.000Z", "kind": kind, "item": item, "body": body, "author": {"id": "github:Morami49"}})
    }
    fn create(sha: &str) -> Value {
        ev("item.create", None, json!({"id": "APPROVAL-pr-121", "type": "approval", "title": "Merge #121",
            "meta": {"target": {"kind": "pr", "repo": "Morami49/nodach-studio", "pr": 121, "sha": sha},
                     "review_url": "https://claude.ai/code/artifact/x", "checks": [{"name": "engine", "conclusion": "success"}],
                     "tests": {"summary": "engine 312 passed", "url": "https://github.com/x/actions/runs/1"}}}))
    }
    fn confirm(device: &str, label: &str, sha: &str, at: i64, step: u8) -> Value {
        let c = Confirm { login: "Morami49".into(), device: device.into(), label: label.into(), sha: sha.into(), at };
        ev("comment", Some("APPROVAL-pr-121"), c.body(&key(), "APPROVAL-pr-121", step, "", "#121"))
    }

    #[test]
    fn two_device_confirm_two_devices_inside_the_window_approve() {
        let evs = [create("abc"), confirm("d1", "Laptop", "abc", T0, 1)];
        let mut st = State::fold(&key(), evs.iter());
        assert_eq!(st.get("APPROVAL-pr-121").unwrap().state, "confirmed-once");
        assert_eq!(st.decide("APPROVAL-pr-121", Some("abc"), "Morami49", Some("d2"), true, T0 + 3 * MIN), Ok(Step::Second));
        st.observe(&key(), &confirm("d2", "Phone", "abc", T0 + 3 * MIN, 2));
        let a = st.get("APPROVAL-pr-121").unwrap();
        assert_eq!(a.state, "approved");
        assert_eq!(a.approved.as_ref().unwrap().iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), ["Laptop", "Phone"]);
        assert_eq!(a.review_url, "https://claude.ai/code/artifact/x");
        assert_eq!(a.checks[0]["conclusion"], "success");
        assert_eq!(st.ready()[0]["pr"], 121);
        assert_eq!(st.check_pr(121, "abc")["approved"], true);
        assert_eq!(st.check_pr(121, "other")["approved"], false);
        // approved: nothing more is confirmed; the job marks it merged
        assert!(st.decide("APPROVAL-pr-121", Some("abc"), "Morami49", Some("d3"), true, T0 + 4 * MIN).unwrap_err().contains("already approved"));
        st.observe(&key(), &ev("status", Some("APPROVAL-pr-121"), json!({"status": "merged", "merged_sha": "m1"})));
        assert_eq!(st.get("APPROVAL-pr-121").unwrap().state, "merged");
        assert!(st.ready().is_empty());
    }

    #[test]
    fn two_device_confirm_refuses_one_device_twice() {
        let st = State::fold(&key(), [create("abc"), confirm("d1", "Laptop", "abc", T0, 1)].iter());
        let e = st.decide("APPROVAL-pr-121", Some("abc"), "Morami49", Some("d1"), true, T0 + MIN).unwrap_err();
        assert!(e.starts_with("same device twice") && e.contains("Laptop"), "{e}");
        // and if such a confirm were written anyway, the fold doesn't count it
        let mut st = st;
        st.observe(&key(), &confirm("d1", "Laptop", "abc", T0 + MIN, 2));
        assert_eq!(st.get("APPROVAL-pr-121").unwrap().state, "confirmed-once");
    }

    #[test]
    fn two_device_confirm_an_expired_confirm_starts_again() {
        let mut st = State::fold(&key(), [create("abc"), confirm("d1", "Laptop", "abc", T0, 1)].iter());
        match st.decide("APPROVAL-pr-121", Some("abc"), "Morami49", Some("d2"), true, T0 + 11 * MIN) {
            Ok(Step::First { restarted: Some(why) }) => assert!(why.contains("expired") && why.contains("Laptop"), "{why}"),
            other => panic!("{other:?}"),
        }
        st.observe(&key(), &confirm("d2", "Phone", "abc", T0 + 11 * MIN, 1));
        let a = st.get("APPROVAL-pr-121").unwrap();
        assert_eq!((a.state.as_str(), a.first.as_ref().unwrap().label.as_str()), ("confirmed-once", "Phone"));
        // the laptop may now be the second device, inside the new window
        assert_eq!(st.decide("APPROVAL-pr-121", Some("abc"), "Morami49", Some("d1"), true, T0 + 12 * MIN), Ok(Step::Second));
    }

    #[test]
    fn two_device_confirm_refuses_someone_else() {
        let st = State::fold(&key(), [create("abc")].iter());
        let e = st.decide("APPROVAL-pr-121", Some("abc"), "friend", Some("d9"), false, T0).unwrap_err();
        assert!(e.contains("only an approver") && e.contains("friend"), "{e}");
        let e = st.decide("APPROVAL-pr-121", Some("abc"), "Morami49", None, true, T0).unwrap_err();
        assert!(e.contains("isn't a registered device"), "an agent or a fresh browser has no device: {e}");
        // a second owner can't complete Nowed's approval with their own device
        let st = State::fold(&key(), [create("abc"), confirm("d1", "Laptop", "abc", T0, 1)].iter());
        let e = st.decide("APPROVAL-pr-121", Some("abc"), "other-owner", Some("d7"), true, T0 + MIN).unwrap_err();
        assert!(e.contains("Morami49's own second device"), "{e}");
    }

    #[test]
    fn two_device_confirm_forged_or_stale_confirms_count_for_nothing() {
        // typed into the record by hand (Studio's import or the connector): the signature doesn't match
        let mut forged = confirm("d2", "Phone", "abc", T0 + MIN, 2);
        forged["body"]["confirm"]["mac"] = json!("00".repeat(32));
        let wrong_key = Confirm { login: "Morami49".into(), device: "d3".into(), label: "X".into(), sha: "abc".into(), at: T0 + MIN }
            .body(&confirm_key("another-seed"), "APPROVAL-pr-121", 2, "", "");
        let st = State::fold(&key(), [create("abc"), confirm("d1", "Laptop", "abc", T0, 1), forged,
            ev("comment", Some("APPROVAL-pr-121"), wrong_key)].iter());
        let a = st.get("APPROVAL-pr-121").unwrap();
        assert_eq!((a.state.as_str(), a.ignored), ("confirmed-once", 2));
        // a confirm moved to another approval doesn't count there either (the id is signed)
        let moved = { let mut c = confirm("d2", "Phone", "abc", T0 + MIN, 2); c["item"] = json!("APPROVAL-other"); c };
        let other = ev("item.create", None, json!({"id": "APPROVAL-other", "type": "approval", "meta": {"target": {"kind": "pr", "pr": 9, "sha": "abc"}}}));
        let st = State::fold(&key(), [other, confirm("d1", "Laptop", "abc", T0, 1), moved].iter());
        assert_eq!(st.get("APPROVAL-other").unwrap().state, "waiting");
        // merged can't be written before approval
        let st = State::fold(&key(), [create("abc"), ev("status", Some("APPROVAL-pr-121"), json!({"status": "merged"}))].iter());
        assert_eq!(st.get("APPROVAL-pr-121").unwrap().state, "waiting");
    }

    #[test]
    fn two_device_confirm_a_moved_pr_voids_earlier_confirms() {
        let mut st = State::fold(&key(), [create("abc"), confirm("d1", "Laptop", "abc", T0, 1)].iter());
        st.observe(&key(), &ev("item.edit", Some("APPROVAL-pr-121"), json!({"meta": {"target": {"kind": "pr", "repo": "r", "pr": 121, "sha": "def"}}})));
        let a = st.get("APPROVAL-pr-121").unwrap();
        assert_eq!((a.state.as_str(), a.sha()), ("stale", "def"), "BQ-approvals-misfire: it says so, not 'waiting'");
        // a confirm for the old head no longer counts
        st.observe(&key(), &confirm("d2", "Phone", "abc", T0 + MIN, 2));
        assert_eq!(st.get("APPROVAL-pr-121").unwrap().state, "stale");
        // and an approved head edited afterwards loses its approval: the job never merges a head nobody approved
        let mut st = State::fold(&key(), [create("abc"), confirm("d1", "Laptop", "abc", T0, 1), confirm("d2", "Phone", "abc", T0 + MIN, 2)].iter());
        assert_eq!(st.ready().len(), 1);
        st.observe(&key(), &ev("item.edit", Some("APPROVAL-pr-121"), json!({"meta": {"target": {"kind": "pr", "repo": "r", "pr": 121, "sha": "evil"}}})));
        assert!(st.ready().is_empty() && st.check_pr(121, "evil")["approved"] == false && st.check_pr(121, "abc")["approved"] == false);
    }

    #[test]
    fn two_device_confirm_device_cookies_belong_to_one_person() {
        let k = device_key("test-seed");
        let c = mint_device(&k, "Morami49", "0123456789abcdef", "Work laptop").unwrap();
        assert_eq!(verify_device(&k, &c, "Morami49"), Some(("0123456789abcdef".into(), "Work laptop".into())));
        assert_eq!(verify_device(&k, &c, "friend"), None, "someone else can't use Nowed's device cookie");
        assert_eq!(verify_device(&device_key("other"), &c, "Morami49"), None);
        let tampered = c.replace("Work_laptop", "Phone");
        assert_eq!(verify_device(&k, &tampered, "Morami49"), None);
        assert_eq!(mint_device(&k, "Morami49", "short", "x"), None);
        assert_eq!(clean_label("  <b>Phone</b> "), Some("bPhoneb".into()));
        assert_eq!(clean_label("..."), None);
        assert!(device_set_cookie(Some("v")).contains("HttpOnly") && device_set_cookie(Some("v")).contains("SameSite=Strict"));
    }
    // ---- BQ-approvals-misfire (18 Dec: confirms that landed where they weren't meant, and keep-fresh voiding them silently)

    fn moved(sha: &str) -> Value {
        ev("item.edit", Some("APPROVAL-pr-121"), json!({"meta": {"target": {"kind": "pr", "repo": "r", "pr": 121, "sha": sha, "title": "Two-device confirm"}}}))
    }

    #[test]
    fn approvals_misfire_a_confirm_names_the_head_its_card_showed() {
        let st = State::fold(&key(), [create("abc")].iter());
        let e = st.decide("APPROVAL-pr-121", None, "Morami49", Some("d1"), true, T0).unwrap_err();
        assert!(e.contains("doesn't say which version") && e.contains("#121"), "{e}");
        let e = st.decide("APPROVAL-pr-121", Some("  "), "Morami49", Some("d1"), true, T0).unwrap_err();
        assert!(e.contains("doesn't say which version"), "{e}");
        // a card drawn before the head moved: the tap meant that version, not this one
        let e = st.decide("APPROVAL-pr-121", Some("old1234567"), "Morami49", Some("d1"), true, T0).unwrap_err();
        assert!(e.contains("showed #121 at old1234") && e.contains("head is now abc"), "{e}");
        assert_eq!(st.decide("APPROVAL-pr-121", Some("abc"), "Morami49", Some("d1"), true, T0), Ok(Step::First { restarted: None }));
        // the confirm on the record names the approval, the PR and the head
        let c = Confirm { login: "Morami49".into(), device: "d1".into(), label: "Phone".into(), sha: "abcdef0123".into(), at: T0 };
        let b = c.body(&key(), "APPROVAL-pr-98", 1, "", "#98: Hub wake rows");
        assert!(b["text"].as_str().unwrap().starts_with("Confirmed #98: Hub wake rows at abcdef0 on Phone (1 of 2)"), "{}", b["text"]);
        assert_eq!((b["confirm"]["approval"].as_str(), b["confirm"]["sha"].as_str()), (Some("APPROVAL-pr-98"), Some("abcdef0123")));
    }

    #[test]
    fn approvals_misfire_a_moved_head_reads_stale_until_a_fresh_confirm() {
        // #76 and #77 (18 Dec): approved from two devices, then keep-fresh merged main in and the approvals quietly
        // started again from 'waiting'. Now they read stale: which head was approved, which head it is now.
        let mut st = State::fold(&key(), [create("abc"), confirm("d1", "Laptop", "abc", T0, 1), confirm("d2", "Phone", "abc", T0 + MIN, 2)].iter());
        assert_eq!(st.get("APPROVAL-pr-121").unwrap().state, "approved");
        st.observe(&key(), &moved("def"));
        let a = st.get("APPROVAL-pr-121").unwrap();
        assert_eq!(a.state, "stale");
        let stale = a.stale.as_ref().unwrap();
        assert_eq!((stale["sha"].as_str(), stale["now"].as_str(), stale["had"].as_str()), (Some("abc"), Some("def"), Some("approved")));
        assert!(st.ready().is_empty() && st.check_pr(121, "def")["approved"] == false);
        // it moves again before anyone confirms: still stale, now pointing at the newest head
        st.observe(&key(), &moved("ghi"));
        let stale = st.get("APPROVAL-pr-121").unwrap().stale.clone().unwrap();
        assert_eq!((stale["sha"].as_str(), stale["now"].as_str()), (Some("abc"), Some("ghi")));
        // a fresh confirm on the new head clears it; two make a new approval of exactly that head
        assert_eq!(st.decide("APPROVAL-pr-121", Some("ghi"), "Morami49", Some("d1"), true, T0 + 5 * MIN), Ok(Step::First { restarted: None }));
        st.observe(&key(), &confirm("d1", "Laptop", "ghi", T0 + 5 * MIN, 1));
        let a = st.get("APPROVAL-pr-121").unwrap();
        assert_eq!((a.state.as_str(), a.stale.is_none()), ("confirmed-once", true));
        st.observe(&key(), &confirm("d2", "Phone", "ghi", T0 + 6 * MIN, 2));
        assert_eq!(st.check_pr(121, "ghi")["approved"], true);
        // a move with no confirms at all is not stale: nothing was voided
        let mut st = State::fold(&key(), [create("abc")].iter());
        st.observe(&key(), &moved("def"));
        assert_eq!(st.get("APPROVAL-pr-121").unwrap().state, "waiting");
    }

    #[test]
    fn approvals_misfire_withdrawn_takes_an_approval_back() {
        // until now a 'withdrawn' status did nothing, so on 25-26 Dec #98's and #56's approvals had to be voided by
        // setting their target sha to void-misfire-261218
        let withdraw = ev("status", Some("APPROVAL-pr-121"), json!({"status": "withdrawn", "why": "not meant (18 Dec misfire)"}));
        let mut st = State::fold(&key(), [create("abc"), confirm("d1", "Laptop", "abc", T0, 1), confirm("d2", "Phone", "abc", T0 + MIN, 2), withdraw.clone()].iter());
        let a = st.get("APPROVAL-pr-121").unwrap();
        assert_eq!((a.state.as_str(), a.approved.is_none()), ("withdrawn", true));
        assert_eq!(a.withdrawn.as_ref().unwrap()["why"], "not meant (18 Dec misfire)");
        assert!(st.ready().is_empty(), "the job never merges a withdrawn approval");
        assert_eq!(st.check_pr(121, "abc")["approved"], false, "the deploy guard says no");
        // nothing more is confirmed, and a confirm written anyway counts for nothing
        let e = st.decide("APPROVAL-pr-121", Some("abc"), "Morami49", Some("d1"), true, T0 + 2 * MIN).unwrap_err();
        assert!(e.contains("withdrawn") && e.contains("reopen"), "{e}");
        st.observe(&key(), &confirm("d1", "Laptop", "abc", T0 + 2 * MIN, 1));
        assert_eq!(st.get("APPROVAL-pr-121").unwrap().state, "withdrawn");
        // a merged status can't sneak in either
        st.observe(&key(), &ev("status", Some("APPROVAL-pr-121"), json!({"status": "merged"})));
        assert_eq!(st.get("APPROVAL-pr-121").unwrap().state, "withdrawn");
        // reopened, it starts from nothing: the old confirms don't come back
        st.observe(&key(), &ev("status", Some("APPROVAL-pr-121"), json!({"status": "open"})));
        let a = st.get("APPROVAL-pr-121").unwrap();
        assert_eq!((a.state.as_str(), a.first.is_none()), ("waiting", true));
        assert_eq!(st.decide("APPROVAL-pr-121", Some("abc"), "Morami49", Some("d1"), true, T0 + 3 * MIN), Ok(Step::First { restarted: None }));
        // a merged approval can't be withdrawn after the fact
        let st = State::fold(&key(), [create("abc"), confirm("d1", "Laptop", "abc", T0, 1), confirm("d2", "Phone", "abc", T0 + MIN, 2),
            ev("status", Some("APPROVAL-pr-121"), json!({"status": "merged", "merged_sha": "m"})), withdraw].iter());
        assert_eq!(st.get("APPROVAL-pr-121").unwrap().state, "merged");
    }

    #[test]
    fn approvals_misfire_hold_comes_back_when_the_approval_no_longer_covers_the_pr() {
        let off = ev("comment", Some("APPROVAL-pr-121"), json!({"text": "hold off", "code_host": {"hold_off": "abc"}}));
        let base = [create("abc"), confirm("d1", "Laptop", "abc", T0, 1), confirm("d2", "Phone", "abc", T0 + MIN, 2), off];
        // approved and merging: hold stays off, nothing to put back
        let mut st = State::fold(&key(), base.iter());
        assert!(st.needs_hold().is_empty());
        // the head moved while the merge waited (keep-fresh): hold goes back on
        st.observe(&key(), &moved("def"));
        assert_eq!(st.needs_hold(), vec![("APPROVAL-pr-121".to_string(), 121)]);
        st.observe(&key(), &ev("comment", Some("APPROVAL-pr-121"), json!({"text": "hold back", "code_host": {"hold_on": "def"}})));
        assert!(st.needs_hold().is_empty());
        // withdrawn while hold was off: back on too
        let mut st = State::fold(&key(), base.iter());
        st.observe(&key(), &ev("status", Some("APPROVAL-pr-121"), json!({"status": "withdrawn"})));
        assert_eq!(st.needs_hold().len(), 1);
        // merged: hold is gone for good, nothing to put back
        let mut st = State::fold(&key(), base.iter());
        st.observe(&key(), &ev("status", Some("APPROVAL-pr-121"), json!({"status": "merged"})));
        assert!(st.needs_hold().is_empty());
        // port notes aren't confirms
        assert_eq!(st.get("APPROVAL-pr-121").unwrap().ignored, 0);
    }
}
