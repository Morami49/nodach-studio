//! BQ-route-health (504b a, F-wh-261213-provider-drift): a daily check of each AI route.
//!
//! Once a day (UTC) the hub sends every route that is built, switched on in SET-ai-routing and under its monthly cap one
//! tiny public test call. The call is a line on LOG-ai-port like any other (`check: true`), so an answer counts against
//! the route's monthly cap, and no prompt or answer is kept: only the service, model, status, short reason and tokens.
//! A route that fails two checks in a row gets a finding (`F-route-<service>-<YYMMDD>`) that waits in its owners' My
//! queue ("needs you") with what to do. When the route answers a check again, the finding closes by itself.
//! Everything here is folded from the record, so a missed day or a redeploy never loses track.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::model_port::{self as mp, Routing, Service, Transport, LOG_ID, ROUTING_ID};

/// The whole test call. Public, a few tokens each way.
pub const CHECK_PROMPT: &str = "Reply with the single word: ok";
pub const FINDING_PREFIX: &str = "F-route-";
/// Statuses that close a route's finding (by the hub, or by a person who fixed it).
const CLOSED: [&str; 5] = ["fixed", "closed", "resolved", "withdrawn", "done"];

/// One daily check as the log holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct Check { pub day: String, pub ok: bool, pub model: String, pub status: u16, pub why: String }

/// Every route's checks, oldest first, and the open finding per route.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State { pub checks: BTreeMap<String, Vec<Check>>, pub open: BTreeMap<String, String> }

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }

impl State {
    pub fn fold<'a>(docs: impl IntoIterator<Item = &'a Value>) -> Self {
        let mut st = State::default();
        let mut owner_of: BTreeMap<String, String> = BTreeMap::new();   // finding id -> service
        for ev in docs {
            if ev.get("branch").and_then(Value::as_str).is_some_and(|b| b != "main") { continue; }
            let kind = s(ev, "kind");
            if kind == "comment" && s(ev, "item") == LOG_ID {
                let c = ev.pointer("/body/ai_call").cloned().unwrap_or(Value::Null);
                let Some(svc) = c.get("check").and_then(Value::as_str) else { continue };
                let last = c.get("tried").and_then(Value::as_array).and_then(|t| t.last()).cloned().unwrap_or(Value::Null);
                st.checks.entry(svc.to_string()).or_default().push(Check {
                    day: s(ev, "ts").get(..10).unwrap_or("").to_string(), ok: s(&c, "outcome") == "answered",
                    model: s(&c, "model").to_string(), status: last.get("status").and_then(Value::as_u64).unwrap_or(0) as u16,
                    why: s(&last, "why").to_string() });
            } else if kind == "item.create" {
                let b = ev.get("body").cloned().unwrap_or(Value::Null);
                let (id, svc) = (s(&b, "id"), b.pointer("/meta/route_health/service").and_then(Value::as_str).unwrap_or(""));
                if id.starts_with(FINDING_PREFIX) && !svc.is_empty() && !st.open.contains_key(svc) {
                    st.open.insert(svc.to_string(), id.to_string());
                    owner_of.insert(id.to_string(), svc.to_string());
                }
            } else if kind == "status" && CLOSED.contains(&ev.pointer("/body/status").and_then(Value::as_str).unwrap_or("")) {
                if let Some(svc) = owner_of.get(s(ev, "item")) {
                    if st.open.get(svc).map(String::as_str) == Some(s(ev, "item")) { st.open.remove(svc); }
                }
            }
        }
        st
    }

    /// The routes to check today: built, switched on, under their monthly cap, and not checked yet today (UTC).
    pub fn due(&self, routing: &Routing, today: &str) -> Vec<&'static Service> {
        mp::SERVICES.iter().filter(|sv| sv.built && routing.on.contains(sv.id))
            .filter(|sv| { let cap = routing.cap(sv); cap == 0 || routing.used_now(sv.id) < cap })
            .filter(|sv| !self.checks.get(sv.id).is_some_and(|c| c.iter().any(|k| k.day == today)))
            .collect()
    }
}

/// What a person should do about a route that stopped answering, from its last status and reason.
pub fn what_to_do(sv: &Service, model: &str, status: u16, why: &str) -> String {
    let w = why.to_ascii_lowercase();
    if w.starts_with("no secret") {
        let var = why.trim_start_matches("no secret ").trim();
        format!("The hub has no key for {}: add {var} in GitHub (Settings, Secrets), then deploy. Or switch the route off in {ROUTING_ID}.", sv.label)
    } else if status == 410 || w.contains("deprecat") || (status == 404 && w.contains("model")) {
        format!("{}'s model {model} was deprecated or removed: pick another model for it in {ROUTING_ID} (models).", sv.label)
    } else if matches!(status, 401 | 403) {
        format!("{} refused the hub's key: make a new key on its site, replace NODE_SECRET_{} in GitHub, then deploy.", sv.label, sv.secret)
    } else if status == 429 {
        format!("{} says it's busy or its free allowance is used up: wait a day, or lower its cap in {ROUTING_ID}.", sv.label)
    } else if status == 0 {
        format!("{} couldn't be reached: check its status page; if it stays down, switch it off in {ROUTING_ID}.", sv.label)
    } else {
        format!("{} answered {status}: check its status page and {LOG_ID}; if it stays down, switch it off in {ROUTING_ID}.", sv.label)
    }
}

fn yymmdd(day: &str) -> String { day.replace('-', "").get(2..8).unwrap_or("").to_string() }

/// Run today's checks. Returns the events to write (kind, item, body), in order: each check's log line, then any
/// finding it opens or closes. `owners` are the hub owners whose My queue a finding waits in.
pub async fn run<T: Transport>(t: &T, routing: &mut Routing, docs: &[Value], now_ms: i64, owners: &[String]) -> Vec<(String, Option<String>, Value)> {
    let st = State::fold(docs.iter());
    let today = crate::mcp::iso(now_ms).get(..10).unwrap_or("").to_string();
    let mut writes = vec![];
    for sv in st.due(routing, &today) {
        let model = routing.models.get(sv.id).cloned().unwrap_or_else(|| sv.default_model.to_string());
        let got = check(t, sv, &model).await;
        let (ok, status, why, tokens) = match &got { Ok(tk) => (true, 0, String::new(), *tk), Err((st, w)) => (false, *st, w.clone(), (0, 0)) };
        if ok { routing.count(sv.id); }
        let mut line = json!({"ai_call": {"task_kind": "routine", "data_class": "public", "service": sv.id, "model": model, "items": [],
            "brief": null, "teamspace": null, "tokens_in": tokens.0, "tokens_out": tokens.1,
            "outcome": if ok { "answered" } else { "failed" }, "check": sv.id}});
        if !ok { line["ai_call"]["tried"] = json!([{"service": sv.id, "model": model, "status": status, "why": why.chars().take(120).collect::<String>()}]); }
        writes.push(("comment".to_string(), Some(LOG_ID.to_string()), line));
        let prev = st.checks.get(sv.id).and_then(|c| c.last());
        match (ok, st.open.get(sv.id)) {
            (true, Some(fid)) => writes.push(("status".into(), Some(fid.clone()), json!({"status": "fixed",
                "text": format!("{} answered the daily check again on {today} ({model}). Closed by the route check.", sv.label)}))),
            (false, None) if prev.is_some_and(|p| !p.ok) => {
                let p = prev.unwrap();
                let todo = what_to_do(sv, &model, status, &why);
                let id = format!("{FINDING_PREFIX}{}-{}", sv.id, yymmdd(&today));
                writes.push(("item.create".into(), None, json!({"id": id, "type": "finding", "status": "open",
                    "title": format!("{} stopped answering: two daily checks failed", sv.label),
                    "body": format!("{} failed its daily check on {} ({} {}) and again on {today} ({status}: {}). {todo} It closes by itself once a check answers again (BQ-route-health).",
                        sv.label, p.day, p.status, if p.why.is_empty() { "no reason given".to_string() } else { p.why.clone() }, if why.is_empty() { "no reason given" } else { &why }),
                    "refs": ["BQ-route-health", ROUTING_ID, LOG_ID],
                    "meta": {"kind": "route-health", "queue": owners, "urgent": true, "lane": "owner",
                             "route_health": {"service": sv.id, "model": model, "status": status, "why": why, "since": p.day, "what_to_do": todo}}})));
            }
            _ => {}
        }
    }
    writes
}

/// One test call straight to this route (no fallback to another): Ok(tokens) or Err((status, short reason)).
/// A busy answer is tried once more; a missing key is a failure without any call.
async fn check<T: Transport>(t: &T, sv: &Service, model: &str) -> Result<(u64, u64), (u16, String)> {
    let key = t.secret(sv.secret).ok_or_else(|| (0, format!("no secret NODE_SECRET_{}", sv.secret)))?;
    let account = if sv.account.is_empty() { String::new() } else {
        t.secret(sv.account).ok_or_else(|| (0, format!("no secret NODE_SECRET_{}", sv.account)))?
    };
    let mut last = (0, String::new());
    for attempt in 0..2 {
        if attempt > 0 { t.pause(1_500).await; }
        let (url, headers, body) = mp::request(sv, model, &key, &account, CHECK_PROMPT);
        let got = match t.post(&url, &headers, body).await { Ok((st, v)) => mp::parse(sv, st, &v), Err(e) => Err((0, e)) };
        match got {
            Ok((_text, tin, tout)) => return Ok((tin, tout)),   // the answer itself is never kept
            Err(e) => { let retry = mp::retryable(e.0); last = e; if !retry { break; } }
        }
    }
    Err(last)
}
