//! Usage ledger, slice 1 (BQ-resource-ledger; 398a a; D-ai-infra part 1, 10 Dec 2026).
//!
//! Every Brief's use is counted against its budget, from the record alone (D-nodach-trail):
//!
//!   time    measured by the hub: each session that names the Brief in `begin_answer` counts from its claim to its
//!           release (or to its claim's end, or now, whichever comes first);
//!   models  reported by the session: `comment {usage: {tokens, model, source, minutes?}}` on the Brief.
//!           `source` is `measured` (the tool reported the count) or `estimated` (the session worked it out), so the
//!           ledger shows which. `minutes` is only for work outside a hub session (a person, a job).
//!
//! A usage comment holds amounts only (done-means 4): no text, no other fields, a model name of at most 60 plain
//! characters. Anything else is refused before it lands.
//!
//! The allowance: what the budget text says, each measure overridden by `meta.allowance {minutes?, tokens?}`
//! ("2 h", "90 min", "200k tokens"); a budget with no number ("one session") sets no allowance, and the gauge shows use only.
//! At 80% of either measure the session's write results carry a warning; at 100% the session is stopped like a paused
//! Brief (only a report or a usage entry on the Brief itself goes through) until the Brief's owner raises the
//! allowance. The holder can't raise its own: a session working for a Brief may not edit that Brief's allowance or
//! budget. In flight shows each Brief's use and the week's total (Monday 00:00 UTC on).
//!
//! Rollback: revert the PR. Usage comments stay on the record (append-only) and mean nothing.

use crate::guard;
use crate::teamspaces::iso_ms;
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub const WARN_PCT: u64 = 80;
pub const STOP_PCT: u64 = 100;
pub const SOURCES: [&str; 2] = ["measured", "estimated"];
pub const USAGE_KEYS: [&str; 4] = ["tokens", "model", "source", "minutes"];
pub const MAX_MODEL: usize = 60;
/// One entry can't claim more than this (a typo guard, not a limit on work).
pub const MAX_TOKENS: u64 = 100_000_000;
pub const MAX_MINUTES: u64 = 24 * 60;
const WEEK_MS: i64 = 7 * 86_400_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Use {
    pub session_minutes: u64,
    pub reported_minutes: u64,
    pub tokens_measured: u64,
    pub tokens_estimated: u64,
    pub sessions: usize,
    pub models: BTreeMap<String, u64>,
}

impl Use {
    pub fn minutes(&self) -> u64 { self.session_minutes + self.reported_minutes }
    pub fn tokens(&self) -> u64 { self.tokens_measured + self.tokens_estimated }
    fn json(&self) -> Value {
        json!({"minutes": self.minutes(), "session_minutes": self.session_minutes, "reported_minutes": self.reported_minutes,
               "tokens": self.tokens(), "tokens_measured": self.tokens_measured, "tokens_estimated": self.tokens_estimated,
               "sessions": self.sessions, "models": self.models})
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Allowance { pub minutes: Option<u64>, pub tokens: Option<u64> }

#[derive(Clone, Debug, Default)]
struct Entry { ms: i64, minutes: u64, tokens: u64, measured: bool, model: String }

#[derive(Clone, Debug, Default)]
pub struct State {
    entries: BTreeMap<String, Vec<Entry>>,
    allowance: BTreeMap<String, Allowance>,
    budget: BTreeMap<String, String>,
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }

/// Is this a usage entry (a comment with `usage`)?
pub fn is_usage(kind: &str, body: &Value) -> bool { kind == "comment" && body.get("usage").is_some() }

/// A usage comment holds amounts only. Ok(()) for anything that isn't a usage comment.
pub fn check_entry(kind: &str, body: &Value) -> Result<(), String> {
    if !is_usage(kind, body) { return Ok(()); }
    let Some(o) = body.as_object() else { return Err("body must be an object".into()) };
    if let Some(k) = o.keys().find(|k| k.as_str() != "usage") {
        return Err(format!("a usage entry holds amounts only: drop '{k}' (write a report as its own comment)"));
    }
    let Some(u) = body["usage"].as_object() else { return Err("usage must be an object {tokens, model, source, minutes?}".into()) };
    if let Some(k) = u.keys().find(|k| !USAGE_KEYS.contains(&k.as_str())) {
        return Err(format!("usage takes only {USAGE_KEYS:?}; '{k}' isn't one"));
    }
    for (k, max) in [("tokens", MAX_TOKENS), ("minutes", MAX_MINUTES)] {
        if let Some(v) = u.get(k) {
            match v.as_u64() { Some(n) if n <= max => {}, _ => return Err(format!("usage.{k} must be a whole number from 0 to {max}")) }
        }
    }
    if u.get("tokens").is_none() && u.get("minutes").is_none() { return Err("usage needs tokens or minutes".into()); }
    let src = u.get("source").and_then(Value::as_str).unwrap_or("");
    if !SOURCES.contains(&src) { return Err(format!("usage.source must be one of {SOURCES:?}: say whether the tool measured it")); }
    if let Some(m) = u.get("model") {
        let m = m.as_str().unwrap_or("\u{0}");
        if m.is_empty() || m.len() > MAX_MODEL || !m.chars().all(|c| c.is_ascii_alphanumeric() || "._:/-[]".contains(c)) {
            return Err(format!("usage.model must be a model name (letters, digits, . _ : / - [ ]; at most {MAX_MODEL})"));
        }
    }
    Ok(())
}

/// The allowance a budget text sets: "2 h", "1.5 hours", "90 min", "200k tokens", "1m tokens"; None for no number.
pub fn parse_budget(text: &str) -> Allowance {
    let t = text.to_ascii_lowercase();
    let words: Vec<&str> = t.split(|c: char| c.is_whitespace() || c == ',' || c == ';' || c == '+').filter(|w| !w.is_empty()).collect();
    let mut a = Allowance::default();
    fn num(w: &str) -> Option<(f64, &str)> {
        let i = w.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(w.len());
        w[..i].parse::<f64>().ok().filter(|n| *n >= 0.0).map(|n| (n, &w[i..]))
    }
    let mut i = 0;
    while i < words.len() {
        if let Some((n, rest)) = num(words[i]) {
            let (mut unit, mut mult) = (rest.to_string(), 1.0);
            if let Some(stripped) = unit.strip_prefix('k') { mult = 1e3; unit = stripped.into(); }
            else if unit.starts_with('m') && !unit.starts_with("min") && !unit.starts_with("mo") { mult = 1e6; unit = unit[1..].into(); }
            if unit.is_empty() { if let Some(next) = words.get(i + 1) { unit = next.to_string(); i += 1; } }
            match unit.trim_end_matches('.') {
                "h" | "hr" | "hrs" | "hour" | "hours" => a.minutes = Some((n * 60.0).round() as u64),
                "m" | "min" | "mins" | "minute" | "minutes" if mult == 1.0 => a.minutes = Some(n.round() as u64),
                "tok" | "token" | "tokens" => a.tokens = Some((n * mult).round() as u64),
                _ => {}
            }
        }
        i += 1;
    }
    a
}

fn week_start(now: i64) -> i64 {
    // 1970-01-01 was a Thursday: shift so weeks start on Monday 00:00 UTC
    let off = 3 * 86_400_000;
    (now + off).div_euclid(WEEK_MS) * WEEK_MS - off
}

impl State {
    pub fn fold<'a>(docs: impl IntoIterator<Item = &'a Value>) -> Self {
        let mut st = State::default();
        let mut briefs: std::collections::HashSet<String> = Default::default();
        for ev in docs {
            let body = ev.get("body").cloned().unwrap_or(Value::Null);
            let item = s(ev, "item").to_string();
            match s(ev, "kind") {
                "item.create" if s(&body, "type") == crate::briefs::TYPE => {
                    let id = s(&body, "id").to_string();
                    if id.is_empty() || !briefs.insert(id.clone()) { continue; }
                    st.apply_meta(&id, body.get("meta").unwrap_or(&Value::Null));
                }
                "item.edit" if briefs.contains(&item) => st.apply_meta(&item, body.get("meta").unwrap_or(&Value::Null)),
                "comment" if briefs.contains(&item) && check_entry("comment", &body).is_ok() && is_usage("comment", &body) => {
                    let u = &body["usage"];
                    st.entries.entry(item).or_default().push(Entry {
                        ms: iso_ms(s(ev, "ts")).unwrap_or(0),
                        minutes: u.get("minutes").and_then(Value::as_u64).unwrap_or(0),
                        tokens: u.get("tokens").and_then(Value::as_u64).unwrap_or(0),
                        measured: s(u, "source") == "measured",
                        model: s(u, "model").to_string(),
                    });
                }
                _ => {}
            }
        }
        st
    }

    fn apply_meta(&mut self, id: &str, m: &Value) {
        if let Some(b) = m.get("budget").and_then(Value::as_str) { self.budget.insert(id.into(), b.into()); }
        if let Some(a) = m.get("allowance").filter(|a| a.is_object()) {
            self.allowance.insert(id.into(), Allowance {
                minutes: a.get("minutes").and_then(Value::as_u64), tokens: a.get("tokens").and_then(Value::as_u64) });
        }
    }

    /// The Brief's allowance: what the budget text says, with each measure meta.allowance sets taking its place.
    pub fn allowance(&self, brief: &str) -> Allowance {
        let mut a = parse_budget(self.budget.get(brief).map(String::as_str).unwrap_or(""));
        if let Some(m) = self.allowance.get(brief) {
            if m.minutes.is_some() { a.minutes = m.minutes; }
            if m.tokens.is_some() { a.tokens = m.tokens; }
        }
        a
    }

    /// What `brief` has used, counting only what started at or after `from_ms` (0 for all time).
    pub fn used(&self, brief: &str, g: &guard::State, now: i64, from_ms: i64) -> Use {
        let mut u = Use::default();
        for c in g.claims.values().filter(|c| c.brief.as_deref() == Some(brief)) {
            let Some(start) = iso_ms(&c.since) else { continue };
            if start < from_ms { continue; }
            let end = c.released.as_deref().and_then(iso_ms).unwrap_or(i64::MAX).min(c.until_ms).min(now);
            u.sessions += 1;
            u.session_minutes += (end.saturating_sub(start).max(0) as u64) / 60_000;
        }
        for e in self.entries.get(brief).into_iter().flatten().filter(|e| e.ms >= from_ms) {
            u.reported_minutes += e.minutes;
            if e.measured { u.tokens_measured += e.tokens } else { u.tokens_estimated += e.tokens }
            if !e.model.is_empty() { *u.models.entry(e.model.clone()).or_default() += e.tokens; }
        }
        u
    }

    /// The highest share of an allowance used, in percent; None with no allowance.
    pub fn pct(&self, brief: &str, u: &Use) -> Option<u64> {
        let a = self.allowance(brief);
        let p = |used: u64, of: Option<u64>| of.map(|of| if of == 0 { if used == 0 { 0 } else { STOP_PCT } } else { used.saturating_mul(100) / of });
        [p(u.minutes(), a.minutes), p(u.tokens(), a.tokens)].into_iter().flatten().max()
    }

    /// The ledger line for one Brief: use, allowance, percent and state (ok, warn, stop, no_allowance).
    pub fn line(&self, brief: &str, g: &guard::State, now: i64) -> Value {
        let u = self.used(brief, g, now, 0);
        let a = self.allowance(brief);
        let pct = self.pct(brief, &u);
        let state = match pct { None => "no_allowance", Some(p) if p >= STOP_PCT => "stop", Some(p) if p >= WARN_PCT => "warn", _ => "ok" };
        let mut v = json!({"used": u.json(), "allowance": {"minutes": a.minutes, "tokens": a.tokens}, "pct": pct, "state": state});
        match state {
            "warn" => v["note"] = json!(format!("{}% of {brief}'s budget used: finish the step you're on, report, and ask the owner to extend it if more is needed", pct.unwrap_or(0))),
            "stop" => v["note"] = json!(format!("{brief}'s budget is used up: stop and report. Its owner can raise meta.allowance to extend it")),
            _ => {}
        }
        v
    }

    /// May a session working for `brief` make this write? Over budget: only a report or usage entry on the Brief.
    /// Never: raise its own Brief's allowance or budget.
    pub fn check_session_write(&self, brief: &str, kind: &str, item: Option<&str>, body: &Value, g: &guard::State, now: i64) -> Result<(), String> {
        if kind == "item.edit" && item == Some(brief) {
            let m = body.get("meta");
            if m.and_then(|m| m.get("allowance")).is_some() || m.and_then(|m| m.get("budget")).is_some() {
                return Err(format!("a session working for {brief} can't change its own budget; ask the Brief's owner to extend it"));
            }
        }
        if kind == "comment" && item == Some(brief) { return Ok(()); }
        let u = self.used(brief, g, now, 0);
        match self.pct(brief, &u) {
            Some(p) if p >= STOP_PCT => Err(format!("{brief}'s budget is used up ({p}%: {} min, {} tokens): stop here. Report what you did as a comment on {brief}; its owner can extend it.", u.minutes(), u.tokens())),
            _ => Ok(()),
        }
    }

    /// The week's total across `briefs` (Monday 00:00 UTC to now), for the usage gauge.
    pub fn week(&self, briefs: &[String], g: &guard::State, now: i64) -> Value {
        let from = week_start(now);
        let mut t = Use::default();
        for b in briefs {
            let u = self.used(b, g, now, from);
            t.session_minutes += u.session_minutes; t.reported_minutes += u.reported_minutes;
            t.tokens_measured += u.tokens_measured; t.tokens_estimated += u.tokens_estimated; t.sessions += u.sessions;
            for (m, n) in u.models { *t.models.entry(m).or_default() += n; }
        }
        json!({"from": crate::mcp::iso(from), "used": t.json()})
    }

    /// Add each Brief's ledger line to an `in_flight` result, and the week's total over every Brief.
    pub fn annotate(&self, in_flight: &mut Value, all_briefs: &[String], g: &guard::State, now: i64) {
        if let Some(list) = in_flight.get_mut("in_flight").and_then(Value::as_array_mut) {
            for b in list.iter_mut() {
                let id = s(b, "id").to_string();
                b["ledger"] = self.line(&id, g, now);
            }
        }
        in_flight["week"] = self.week(all_briefs, g, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(ts: &str, kind: &str, item: Option<&str>, body: Value) -> Value {
        json!({"ts": ts, "kind": kind, "item": item, "body": body, "author": {"id": "github:Morami49"}})
    }
    fn brief(meta: Value) -> Value {
        ev("2026-12-10T09:00:00.000Z", "item.create", None, json!({"id": "BRIEF-L", "type": "brief", "title": "L", "meta": meta}))
    }
    fn claim(session: &str, since: &str, until: &str, release: Option<&str>) -> Vec<Value> {
        let mut v = vec![ev(since, "session.claim", None, json!({"session": session, "role": "builder", "items": [], "fingerprint": session,
            "branch": "main", "until_ms": iso_ms(until).unwrap(), "brief": "BRIEF-L"}))];
        if let Some(r) = release { v.push(ev(r, "session.release", None, json!({"session": session}))); }
        v
    }
    fn usage(ts: &str, u: Value) -> Value { ev(ts, "comment", Some("BRIEF-L"), json!({"usage": u})) }
    fn now() -> i64 { iso_ms("2026-12-10T12:00:00.000Z").unwrap() }

    #[test]
    fn resource_ledger_counts_session_time_and_reported_tokens() {
        let mut evs = vec![brief(json!({"budget": "2 h", "allowance": {"tokens": 1_000_000}}))];
        evs.extend(claim("S-1", "2026-12-10T10:00:00.000Z", "2026-12-10T11:00:00.000Z", Some("2026-12-10T10:30:00.000Z")));
        evs.extend(claim("S-2", "2026-12-10T11:00:00.000Z", "2026-12-10T11:20:00.000Z", None));
        evs.push(usage("2026-12-10T10:29:00.000Z", json!({"tokens": 300_000, "model": "claude-opus-5-5", "source": "measured"})));
        evs.push(usage("2026-12-10T11:10:00.000Z", json!({"tokens": 50_000, "model": "gemini-2.5-flash", "source": "estimated", "minutes": 5})));
        let st = State::fold(evs.iter());
        let g = guard::State::fold(evs.iter());
        let u = st.used("BRIEF-L", &g, now(), 0);
        assert_eq!((u.session_minutes, u.reported_minutes, u.sessions), (50, 5, 2), "30 min released + 20 min to the claim's end, plus 5 reported");
        assert_eq!((u.tokens_measured, u.tokens_estimated), (300_000, 50_000));
        assert_eq!(u.models["claude-opus-5-5"], 300_000);
        // minutes from the budget text, tokens from meta.allowance
        assert_eq!(st.allowance("BRIEF-L"), Allowance { minutes: Some(120), tokens: Some(1_000_000) });
        assert_eq!(st.pct("BRIEF-L", &u), Some(45), "55 of 120 min beats 350k of 1M tokens");
        assert_eq!(st.line("BRIEF-L", &g, now())["state"], "ok");
    }

    #[test]
    fn resource_ledger_warns_at_80_and_stops_at_100_until_extended() {
        let mut evs = vec![brief(json!({"budget": "1 h"}))];
        evs.extend(claim("S-1", "2026-12-10T10:00:00.000Z", "2026-12-10T10:50:00.000Z", None));
        let g = guard::State::fold(evs.iter());
        let st = State::fold(evs.iter());
        let line = st.line("BRIEF-L", &g, now());
        assert_eq!((line["pct"].as_u64(), line["state"].as_str()), (Some(83), Some("warn")));
        assert!(line["note"].as_str().unwrap().contains("ask the owner to extend"));
        assert!(st.check_session_write("BRIEF-L", "item.edit", Some("D-1"), &json!({}), &g, now()).is_ok());
        // ten more minutes reported: 60 of 60
        evs.push(usage("2026-12-10T10:55:00.000Z", json!({"minutes": 10, "source": "estimated"})));
        let st = State::fold(evs.iter());
        assert_eq!(st.line("BRIEF-L", &g, now())["state"], "stop");
        let e = st.check_session_write("BRIEF-L", "item.edit", Some("D-1"), &json!({}), &g, now()).unwrap_err();
        assert!(e.contains("budget is used up") && e.contains("owner can extend"), "{e}");
        assert!(st.check_session_write("BRIEF-L", "comment", Some("BRIEF-L"), &json!({"text": "stopped here"}), &g, now()).is_ok(), "a report still goes through");
        // the holder can't extend its own Brief
        assert!(st.check_session_write("BRIEF-L", "item.edit", Some("BRIEF-L"), &json!({"meta": {"allowance": {"minutes": 600}}}), &g, now()).is_err());
        // the owner extends it: an ordinary edit
        evs.push(ev("2026-12-10T11:00:00.000Z", "item.edit", Some("BRIEF-L"), json!({"meta": {"allowance": {"minutes": 120}}})));
        let st = State::fold(evs.iter());
        assert_eq!(st.line("BRIEF-L", &g, now())["state"], "ok");
        assert!(st.check_session_write("BRIEF-L", "item.edit", Some("D-1"), &json!({}), &g, now()).is_ok());
    }

    #[test]
    fn resource_ledger_entries_hold_amounts_only() {
        assert!(check_entry("comment", &json!({"text": "hello"})).is_ok(), "not a usage entry");
        assert!(check_entry("comment", &json!({"usage": {"tokens": 10, "model": "claude-opus-5-5", "source": "measured"}})).is_ok());
        for bad in [json!({"usage": {"tokens": 10, "source": "measured"}, "text": "Nowed's notes"}),
                    json!({"usage": {"tokens": 10, "source": "measured", "prompt": "secret"}}),
                    json!({"usage": {"tokens": 10, "source": "guessed"}}),
                    json!({"usage": {"tokens": -3, "source": "measured"}}),
                    json!({"usage": {"source": "measured"}}),
                    json!({"usage": {"tokens": 1, "source": "measured", "model": "a name with spaces and a person's email@x"}})] {
            assert!(check_entry("comment", &bad).is_err(), "{bad}");
        }
        // a refused entry written some other way is never counted
        let evs = [brief(json!({})), usage("2026-12-10T10:00:00.000Z", json!({"tokens": 5, "source": "guessed"}))];
        assert_eq!(State::fold(evs.iter()).used("BRIEF-L", &guard::State::default(), now(), 0).tokens(), 0);
    }

    #[test]
    fn resource_ledger_reads_budget_text() {
        assert_eq!(parse_budget("2 h"), Allowance { minutes: Some(120), tokens: None });
        assert_eq!(parse_budget("1.5 hours, 200k tokens"), Allowance { minutes: Some(90), tokens: Some(200_000) });
        assert_eq!(parse_budget("90min"), Allowance { minutes: Some(90), tokens: None });
        assert_eq!(parse_budget("1m tokens"), Allowance { minutes: None, tokens: Some(1_000_000) });
        assert_eq!(parse_budget("one session; report under this Brief after each step"), Allowance::default());
        let st = State::fold([brief(json!({"budget": "one session"}))].iter());
        assert_eq!(st.line("BRIEF-L", &guard::State::default(), now())["state"], "no_allowance");
    }

    #[test]
    fn resource_ledger_week_total_starts_monday() {
        // 10 Dec 2026 is a Thursday; the week starts Monday 7 Dec
        assert_eq!(crate::mcp::iso(week_start(now())), "2026-12-07T00:00:00.000Z");
        let mut evs = vec![brief(json!({}))];
        evs.push(usage("2026-12-06T10:00:00.000Z", json!({"tokens": 999, "source": "estimated"})));
        evs.push(usage("2026-12-08T10:00:00.000Z", json!({"tokens": 1_000, "source": "measured"})));
        let st = State::fold(evs.iter());
        let w = st.week(&["BRIEF-L".into()], &guard::State::default(), now());
        assert_eq!(w["used"]["tokens"], 1_000);
        assert_eq!(w["from"], "2026-12-07T00:00:00.000Z");
    }
}
