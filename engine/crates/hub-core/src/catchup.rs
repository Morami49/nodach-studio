//! Process fixes (BQ-process-fixes; AUD-process-261127 B, H, J, L, N).
//!
//! Three things every chat session needs and used to dig for in the whole record:
//! - `item_view`: one item as it stands now (title, body, status, meta) with its history of answers, comments and
//!   status changes. Replaces reading hundreds of thousands of characters of events to find one body.
//! - `next_reply_number`: the next free `R-YYMMDD-NNN`, so lanes and forks stop reusing numbers.
//! - `since`: what everyone else wrote after the last reply a chat knows (replies, answers, decisions, statuses).
//!   Editing a message in the Claude app forks the chat; both forks write to the hub but each remembers only its
//!   own branch. A fork that passes its last known reply sees the other fork's work before answering.
//!
//! Pure logic over Studio-shaped events (already filtered to what the reader may see). Main branch only.

use serde_json::{json, Value};

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
fn on_main(e: &Value) -> bool { matches!(s(e, "branch"), "" | "main") }
fn who(e: &Value) -> String {
    let a = e.pointer("/author/id").and_then(Value::as_str).unwrap_or("");
    a.strip_prefix("github:").unwrap_or(a).to_string()
}
fn clip(t: &str, n: usize) -> String {
    if t.chars().count() <= n { t.to_string() } else { format!("{}…", t.chars().take(n).collect::<String>()) }
}

/// How many history entries `item_view` returns at most (newest kept); the total is always given.
pub const MAX_HISTORY: usize = 60;

/// One item as it stands now, with its history. None if the reader can't see it or it doesn't exist.
pub fn item_view<'a>(events: impl IntoIterator<Item = &'a Value>, id: &str) -> Option<Value> {
    let mut item: Option<Value> = None;
    let mut hist: Vec<Value> = vec![];
    let mut refs: Vec<Value> = vec![];
    for e in events.into_iter().filter(|e| on_main(e)) {
        let b = e.get("body").cloned().unwrap_or(Value::Null);
        let kind = s(e, "kind");
        if kind == "item.create" && s(&b, "id") == id {
            if item.is_none() {
                let mut v = b.clone();
                v["created"] = json!(s(e, "ts"));
                v["by"] = json!(who(e));
                if v.get("status").is_none() { v["status"] = json!("open"); }
                item = Some(v);
            }
            continue;
        }
        if s(e, "item") != id { continue; }
        let Some(it) = item.as_mut() else { continue };
        let mut h = json!({"ts": s(e, "ts"), "kind": kind, "by": who(e)});
        match kind {
            "status" => { it["status"] = json!(s(&b, "status")); h["status"] = json!(s(&b, "status")); if !s(&b, "text").is_empty() { h["text"] = json!(s(&b, "text")); } }
            "item.edit" => {
                for k in ["title", "body", "value"] { if let Some(x) = b.get(k) { it[k] = x.clone(); } }
                if let Some(m) = b.get("meta").and_then(Value::as_object) {
                    let mut cur = it.get("meta").and_then(Value::as_object).cloned().unwrap_or_default();
                    for (k, v) in m { cur.insert(k.clone(), v.clone()); }
                    it["meta"] = Value::Object(cur);
                }
                h["fields"] = json!(b.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default());
            }
            "answer" => { h["code"] = json!(s(&b, "code")); h["text"] = json!(s(&b, "text")); }
            "comment" => { h["text"] = json!(s(&b, "text")); for k in ["redirect", "report"] { if let Some(x) = b.get(k) { h[k] = x.clone(); } } }
            "link" => { if let Some(r) = b.get("refs").and_then(Value::as_array) { refs.extend(r.iter().cloned()); } h["refs"] = b.get("refs").cloned().unwrap_or(Value::Null); }
            _ => {}
        }
        hist.push(h);
    }
    let mut it = item?;
    if !refs.is_empty() {
        let mut all = it.get("refs").and_then(Value::as_array).cloned().unwrap_or_default();
        for r in refs { if !all.contains(&r) { all.push(r); } }
        it["refs"] = Value::Array(all);
    }
    let total = hist.len();
    let shown: Vec<Value> = hist.into_iter().skip(total.saturating_sub(MAX_HISTORY)).collect();
    it["history"] = Value::Array(shown);
    it["history_total"] = json!(total);
    Some(it)
}

/// Parse `R-YYMMDD-NNN` (NNN may be any length of digits).
fn reply_no(id: &str) -> Option<u32> {
    let rest = id.strip_prefix("R-")?;
    let (date, n) = rest.split_once('-')?;
    (date.len() == 6 && date.bytes().all(|c| c.is_ascii_digit())).then_some(())?;
    n.parse().ok()
}

/// The next free reply id: today's date and one more than the highest number used by any reply on the record.
pub fn next_reply_number<'a>(events: impl IntoIterator<Item = &'a Value>, yymmdd: &str) -> String {
    next_free_reply(events, yymmdd, std::iter::empty())
}

/// BQ-reply-number-reserve: as `next_reply_number`, also skipping every number begin_answer has handed out
/// (`holds`), live or not, so two chats are never given the same R- id. An unused hold leaves a gap.
pub fn next_free_reply<'a, 'h>(events: impl IntoIterator<Item = &'a Value>, yymmdd: &str, holds: impl IntoIterator<Item = &'h str>) -> String {
    let max = events.into_iter()
        .filter(|e| s(e, "kind") == "item.create")
        .filter_map(|e| e.pointer("/body/id").and_then(Value::as_str).and_then(reply_no))
        .chain(holds.into_iter().filter_map(reply_no))
        .max().unwrap_or(0);
    format!("R-{yymmdd}-{}", max + 1)
}

/// BQ-reply-number-reserve (4): a comment that adds to another chat's reply (joint answer: one lead writes the reply).
fn is_addendum(e: &Value) -> bool {
    s(e, "kind") == "comment" && e.pointer("/body/addendum").and_then(Value::as_bool).unwrap_or(false)
}

/// What others wrote after `last_reply` (by its creation time): new replies, answers, decisions and status changes,
/// as one-line entries, oldest first. `unknown` when that reply isn't on the record.
pub fn since<'a>(events: impl IntoIterator<Item = &'a Value> + Clone, last_reply: &str) -> Value {
    let t0 = events.clone().into_iter()
        .find(|e| s(e, "kind") == "item.create" && e.pointer("/body/id").and_then(Value::as_str) == Some(last_reply))
        .map(|e| s(e, "ts").to_string());
    let Some(t0) = t0 else {
        return json!({"last_reply": last_reply, "unknown": true, "note": format!("{last_reply} isn't on the record; read recent events instead")});
    };
    let mut out = vec![];
    for e in events.into_iter().filter(|e| on_main(e) && s(e, "ts") > t0.as_str()) {
        let b = e.get("body").cloned().unwrap_or(Value::Null);
        let line = match s(e, "kind") {
            "item.create" => {
                let ty = s(&b, "type");
                if !matches!(ty, "reply" | "decision" | "build" | "finding" | "brief") && !s(&b, "id").starts_with("R-") { continue; }
                json!({"ts": s(e, "ts"), "kind": ty, "id": s(&b, "id"), "title": clip(s(&b, "title"), 160), "session": s(e, "session")})
            }
            "answer" => json!({"ts": s(e, "ts"), "kind": "answer", "item": s(e, "item"), "code": s(&b, "code"), "text": clip(s(&b, "text"), 200), "session": s(e, "session")}),
            "comment" if is_addendum(e) => json!({"ts": s(e, "ts"), "kind": "addendum", "item": s(e, "item"), "text": clip(s(&b, "text"), 200), "session": s(e, "session")}),
            "status" => json!({"ts": s(e, "ts"), "kind": "status", "item": s(e, "item"), "status": s(&b, "status")}),
            "item.edit" if s(e, "item").starts_with("D-") => json!({"ts": s(e, "ts"), "kind": "decision edited", "item": s(e, "item")}),
            _ => continue,
        };
        out.push(line);
    }
    let n = out.len();
    json!({"last_reply": last_reply, "since": t0, "count": n, "writes": out,
           "note": if n == 0 { "nothing new since your last reply".to_string() } else { "others wrote after your last reply: read these first, build on them, never duplicate (AUD-process-261127 rule 8)".to_string() }})
}

/// Is this id a standing rule (G-, RULE-) or a decision (D-)? Those bind every running session.
fn binding(id: &str) -> bool { id.starts_with("G-") || id.starts_with("RULE-") || id.starts_with("D-") }

/// How many entries `since_you_began` lists at most (newest kept); `count` always gives the total.
pub const MAX_SINCE_BEGAN: usize = 20;

/// BQ-session-sync C (371a a): what changed under a running session. Every write_event result carries this, so a
/// session that began before a rule or decision landed learns it on its next write instead of acting on stale rules.
/// Lists, written on main after `began` (the session's begin_answer) by anyone but this session:
/// - a new G-/RULE- rule or D- decision, or an edit or status change on one;
/// - an answer on any item the session claimed.
pub fn since_you_began<'a>(events: impl IntoIterator<Item = &'a Value>, session: &str, began: &str, claimed: &[String]) -> Value {
    let mut out = vec![];
    for e in events.into_iter().filter(|e| on_main(e) && s(e, "ts") > began && s(e, "session") != session) {
        let b = e.get("body").cloned().unwrap_or(Value::Null);
        let item = s(e, "item");
        let line = match s(e, "kind") {
            "item.create" if binding(s(&b, "id")) =>
                json!({"ts": s(e, "ts"), "kind": "new", "id": s(&b, "id"), "title": clip(s(&b, "title"), 160), "status": s(&b, "status")}),
            "item.edit" if binding(item) => {
                let fields: Vec<String> = b.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
                json!({"ts": s(e, "ts"), "kind": "edited", "item": item, "fields": fields})
            }
            "status" if binding(item) => json!({"ts": s(e, "ts"), "kind": "status", "item": item, "status": s(&b, "status")}),
            "answer" if claimed.iter().any(|c| c == item) =>
                json!({"ts": s(e, "ts"), "kind": "answer", "item": item, "code": s(&b, "code"), "text": clip(s(&b, "text"), 200)}),
            "comment" if is_addendum(e) && claimed.iter().any(|c| c == item) =>
                json!({"ts": s(e, "ts"), "kind": "addendum", "item": item, "text": clip(s(&b, "text"), 200)}),
            _ => continue,
        };
        out.push(line);
    }
    let n = out.len();
    let shown: Vec<Value> = out.into_iter().skip(n.saturating_sub(MAX_SINCE_BEGAN)).collect();
    let mut r = json!({"since": began, "count": n});
    if n > 0 {
        r["writes"] = Value::Array(shown);
        r["note"] = json!("rules, decisions or answers on your items landed after you began: read them (read_item) and follow them from your next step");
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(ts: &str, kind: &str, item: Option<&str>, body: Value) -> Value {
        json!({"ts": ts, "kind": kind, "item": item, "body": body, "branch": "main", "author": {"id": "github:Morami49"}})
    }

    fn record() -> Vec<Value> {
        vec![
            ev("2026-11-28T10:00:00.000Z", "item.create", None, json!({"id": "R-261128-257", "type": "reply", "title": "paste or screenshot"})),
            ev("2026-11-28T10:01:00.000Z", "item.create", None, json!({"id": "D-grid", "type": "decision", "title": "Grid rules", "body": "v1", "status": "proposed", "meta": {"a": 1}})),
            ev("2026-11-28T12:00:00.000Z", "answer", Some("R-261128-257"), json!({"code": "257a b", "text": "screenshot"})),
            ev("2026-11-28T12:01:00.000Z", "item.create", None, json!({"id": "R-261128-258", "type": "reply", "title": "yes, I can read it"})),
            ev("2026-11-28T12:02:00.000Z", "item.edit", Some("D-grid"), json!({"body": "v2", "meta": {"b": 2}})),
            ev("2026-11-28T12:03:00.000Z", "status", Some("D-grid"), json!({"status": "agreed"})),
            ev("2026-11-28T12:04:00.000Z", "comment", Some("D-grid"), json!({"text": "why"})),
            ev("2026-11-28T12:05:00.000Z", "comment", Some("D-grid"), json!({"text": "on a branch"})),
            ev("2026-11-29T00:53:00.000Z", "item.create", None, json!({"id": "R-261129-283", "type": "reply", "title": "Shopify for PM"})),
        ].into_iter().map(|mut e| { if e["body"]["text"] == "on a branch" { e["branch"] = json!("what-if"); } e }).collect()
    }

    #[test]
    fn read_item_shows_the_item_as_it_stands_with_its_history() {
        let r = record();
        let v = item_view(r.iter(), "D-grid").unwrap();
        assert_eq!((v["body"].as_str(), v["status"].as_str()), (Some("v2"), Some("agreed")));
        assert_eq!(v["meta"], json!({"a": 1, "b": 2}));
        assert_eq!(v["history_total"], 3, "edit, status, one comment on main; the branch comment is left out: {v}");
        assert!(item_view(r.iter(), "D-nope").is_none());
    }

    #[test]
    fn next_reply_number_is_one_past_the_highest_on_the_record() {
        assert_eq!(next_reply_number(record().iter(), "261129"), "R-261129-284");
        assert_eq!(next_reply_number(std::iter::empty(), "261129"), "R-261129-1");
    }

    #[test]
    fn reply_number_reserve_skips_every_number_handed_out() {
        // The 11 Dec case: two chats both wrote R-261211-415. A held number is never handed out again, used or not.
        assert_eq!(next_free_reply(record().iter(), "261129", ["R-261129-290", "R-261129-286"]), "R-261129-291");
        assert_eq!(next_free_reply(record().iter(), "261129", ["R-261129-100", "not-a-reply"]), "R-261129-284", "lower holds don't matter");
    }

    #[test]
    fn reply_number_reserve_addendum_shows_in_catch_up() {
        let mut r = record();
        r.push(ev("2026-11-29T01:00:00.000Z", "comment", Some("R-261129-283"), json!({"text": "and the costs", "addendum": true})));
        r.push(ev("2026-11-29T01:01:00.000Z", "comment", Some("R-261129-283"), json!({"text": "plain comment"})));
        let v = since(r.iter(), "R-261129-283");
        assert_eq!(v["count"], 1, "only the addendum, not a plain comment: {v}");
        assert_eq!((v["writes"][0]["kind"].as_str(), v["writes"][0]["item"].as_str()), (Some("addendum"), Some("R-261129-283")));
        let b = since_you_began(r.iter(), "S-lead", "2026-11-29T00:54:00.000Z", &["R-261129-283".into()]);
        assert_eq!(b["writes"][0]["kind"], "addendum", "the lead chat hears of an addendum to its reply: {b}");
    }

    #[test]
    fn a_fork_sees_what_the_other_fork_wrote_after_its_last_reply() {
        // The 28 Nov case: one fork stopped at R-257; the other answered it and went on to R-283.
        let r = record();
        let v = since(r.iter(), "R-261128-257");
        let kinds: Vec<&str> = v["writes"].as_array().unwrap().iter().map(|w| w["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["decision", "answer", "reply", "decision edited", "status", "reply"]);
        assert_eq!(v["writes"][2]["id"], "R-261128-258");
        assert_eq!(since(r.iter(), "R-261129-283")["count"], 0);
        assert_eq!(since(r.iter(), "R-999")["unknown"], true);
    }
    #[test]
    fn a_running_session_hears_of_rules_decisions_and_answers_written_after_it_began() {
        // The 8 Dec case: D-one-approval was settled after the K1 session began, so K1 still asked for a staging test.
        let began = "2026-12-08T20:35:00.000Z";
        let mut r = vec![
            ev("2026-12-08T20:00:00.000Z", "item.create", None, json!({"id": "G-old", "type": "rule", "title": "before it began"})),
            ev("2026-12-08T21:00:00.000Z", "item.create", None, json!({"id": "D-one-approval", "type": "decision", "title": "One approval per change", "status": "agreed"})),
            ev("2026-12-08T21:01:00.000Z", "item.create", None, json!({"id": "N-idea", "type": "idea", "title": "not binding"})),
            ev("2026-12-08T21:02:00.000Z", "answer", Some("BQ-k1"), json!({"code": "370b a", "text": "agent runs the trial"})),
            ev("2026-12-08T21:03:00.000Z", "answer", Some("BQ-other"), json!({"code": "x", "text": "someone else's item"})),
            ev("2026-12-08T21:04:00.000Z", "status", Some("G-test-names"), json!({"status": "active"})),
            ev("2026-12-08T21:05:00.000Z", "item.edit", Some("RULE-x"), json!({"body": "v2"})),
            ev("2026-12-08T21:06:00.000Z", "item.create", None, json!({"id": "D-mine", "type": "decision", "title": "my own"})),
        ];
        r[7]["session"] = json!("S-k1");
        r.push(ev("2026-12-08T21:07:00.000Z", "item.create", None, json!({"id": "G-branch", "type": "rule", "title": "on a branch"})));
        r[8]["branch"] = json!("what-if");
        let v = since_you_began(r.iter(), "S-k1", began, &["BQ-k1".to_string()]);
        let got: Vec<(&str, &str)> = v["writes"].as_array().unwrap().iter()
            .map(|w| (w["kind"].as_str().unwrap(), w["id"].as_str().or(w["item"].as_str()).unwrap())).collect();
        assert_eq!(got, [("new", "D-one-approval"), ("answer", "BQ-k1"), ("status", "G-test-names"), ("edited", "RULE-x")], "{v}");
        assert_eq!(v["count"], 4);
        let quiet = since_you_began(r.iter(), "S-k1", "2026-12-08T22:00:00.000Z", &[]);
        assert_eq!(quiet, json!({"since": "2026-12-08T22:00:00.000Z", "count": 0}), "nothing new keeps the result small");
    }
}
