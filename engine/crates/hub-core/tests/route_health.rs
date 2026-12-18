//! BQ-route-health (504b a): a daily check of each AI route; one that fails twice in a row waits in "needs you",
//! and closes by itself once it answers again.

use hub_core::model_port::{Routing, Transport, LOG_ID, ROUTING_ID};
use hub_core::route_health::{self, State};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::future::Future;
use std::task::{Context, Poll, Waker};

fn block<F: Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut cx = Context::from_waker(Waker::noop());
    loop { if let Poll::Ready(v) = f.as_mut().poll(&mut cx) { return v; } }
}

struct Mock { answers: RefCell<Vec<(u16, Value)>>, sent: RefCell<Vec<(String, String)>>, secrets: Vec<&'static str> }
impl Mock {
    fn new(answers: Vec<(u16, Value)>) -> Self {
        Mock { answers: RefCell::new(answers), sent: RefCell::new(vec![]), secrets: vec!["GEMINI", "GROQ", "WORKERS_AI", "WORKERS_AI_ACCOUNT"] }
    }
}
impl Transport for Mock {
    fn secret(&self, name: &str) -> Option<String> { self.secrets.contains(&name).then(|| if name.ends_with("ACCOUNT") { "acct123".into() } else { "k".into() }) }
    async fn post(&self, url: &str, _h: &[(&str, String)], body: String) -> Result<(u16, Value), String> {
        self.sent.borrow_mut().push((url.to_string(), body));
        Ok(self.answers.borrow_mut().remove(0))
    }
    async fn pause(&self, _ms: u64) {}
}

const DAY1: i64 = 1_797_552_000_000;   // 18 Dec 2026 00:00 UTC
const DAY: i64 = 86_400_000;

fn ok() -> (u16, Value) { (200, json!({"choices": [{"message": {"content": "ok"}}], "usage": {"prompt_tokens": 12, "completion_tokens": 1}})) }
fn gone() -> (u16, Value) { (410, json!({"errors": [{"message": "AiError: Model has been deprecated"}]})) }
fn ev(ts: i64, kind: &str, item: Option<&str>, body: Value) -> Value {
    json!({"ts": hub_core::mcp::iso(ts), "kind": kind, "item": item, "body": body, "branch": "main", "author": {"id": "github:Morami49"}})
}
/// The record with only Workers AI switched on (the route 13 Dec's drift was on).
fn record() -> Vec<Value> {
    vec![ev(DAY1 - DAY, "item.create", None, json!({"id": ROUTING_ID, "type": "setting",
        "meta": {"routing": {"switches": {"workers-ai": true, "groq": false, "gemini": false, "claude": false}}}}))]
}
fn routing(docs: &[Value], now: i64) -> Routing { Routing::fold(&["Morami49".into()], docs.iter()).at(now) }
/// Run a day's checks and add what they wrote to the record, as the hub does.
fn day(docs: &mut Vec<Value>, now: i64, m: &Mock) -> Vec<(String, Option<String>, Value)> {
    let mut r = routing(docs, now);
    let w = block(route_health::run(m, &mut r, docs, now, &["Morami49".into()]));
    for (k, item, body) in &w { docs.push(ev(now, k, item.as_deref(), body.clone())); }
    w
}

#[test]
fn route_health_one_check_a_day_counted_and_nothing_kept() {
    let mut docs = record();
    let m = Mock::new(vec![ok()]);
    let w = day(&mut docs, DAY1 + 3_600_000, &m);
    assert_eq!(w.len(), 1, "one switched-on route, one log line: {w:?}");
    let line = &w[0].2["ai_call"];
    assert_eq!((w[0].1.as_deref(), line["check"].as_str(), line["outcome"].as_str()), (Some(LOG_ID), Some("workers-ai"), Some("answered")));
    assert_eq!(line["tokens_in"], 12);
    // the prompt went out, but neither it nor the answer is on the record
    assert!(m.sent.borrow()[0].1.contains(route_health::CHECK_PROMPT));
    let all = serde_json::to_string(&w).unwrap();
    assert!(!all.contains(route_health::CHECK_PROMPT) && !all.contains("\"ok\""), "{all}");
    // the answer counts against the monthly cap like any call
    assert_eq!(routing(&docs, DAY1).used_now("workers-ai"), 1);
    // an hour later, the same day: nothing is due
    let m2 = Mock::new(vec![]);
    assert!(day(&mut docs, DAY1 + 2 * 3_600_000, &m2).is_empty());
    assert!(m2.sent.borrow().is_empty());
    // a route at its cap isn't checked (the check never pushes it over)
    let mut capped = record();
    capped.push(ev(DAY1, "item.edit", Some(ROUTING_ID), json!({"meta": {"routing": {"caps": {"workers-ai": 1}}}})));
    capped.push(ev(DAY1, "comment", Some(LOG_ID), json!({"ai_call": {"service": "workers-ai", "outcome": "answered"}})));
    assert!(State::fold(capped.iter()).due(&routing(&capped, DAY1), "2026-12-18").is_empty());
    // a switched-off route isn't checked
    assert_eq!(State::fold(docs.iter()).due(&routing(&docs, DAY1 + DAY), "2026-12-19").iter().map(|s| s.id).collect::<Vec<_>>(), ["workers-ai"]);
}

#[test]
fn route_health_two_failures_need_you_and_an_answer_closes_it() {
    let mut docs = record();
    // day 1: deprecated model, 410. One failure alone raises nothing
    let w = day(&mut docs, DAY1 + 3_600_000, &Mock::new(vec![gone()]));
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].2["ai_call"]["tried"][0]["status"], 410);
    assert_eq!(routing(&docs, DAY1).used_now("workers-ai"), 0, "a failed check isn't counted");
    // day 2: fails again, so a finding waits in the owner's queue, saying what to do
    let w = day(&mut docs, DAY1 + DAY + 3_600_000, &Mock::new(vec![gone()]));
    assert_eq!(w.len(), 2, "{w:?}");
    let f = &w[1].2;
    assert_eq!((w[1].0.as_str(), f["id"].as_str(), f["type"].as_str()), ("item.create", Some("F-route-workers-ai-261219"), Some("finding")));
    assert_eq!(f["meta"]["queue"], json!(["Morami49"]));
    assert_eq!(f["meta"]["urgent"], true);
    let todo = f["meta"]["route_health"]["what_to_do"].as_str().unwrap();
    assert!(todo.contains("deprecated") && todo.contains("SET-ai-routing"), "{todo}");
    assert!(f["body"].as_str().unwrap().contains("2026-12-18") && f["body"].as_str().unwrap().contains("2026-12-19"));
    // day 3: still failing: no second finding
    let w = day(&mut docs, DAY1 + 2 * DAY + 3_600_000, &Mock::new(vec![gone()]));
    assert_eq!(w.len(), 1, "{w:?}");
    // day 4: the model was changed and it answers: the finding closes by itself
    let w = day(&mut docs, DAY1 + 3 * DAY + 3_600_000, &Mock::new(vec![ok()]));
    assert_eq!(w.len(), 2, "{w:?}");
    assert_eq!((w[1].0.as_str(), w[1].1.as_deref(), w[1].2["status"].as_str()), ("status", Some("F-route-workers-ai-261219"), Some("fixed")));
    assert!(State::fold(docs.iter()).open.is_empty());
}

#[test]
fn route_health_says_what_to_do() {
    let sv = hub_core::model_port::service("groq").unwrap();
    let t = |st, why| route_health::what_to_do(sv, "openai/gpt-oss-20b", st, why);
    assert!(t(401, "Invalid API Key").contains("replace NODE_SECRET_GROQ"));
    assert!(t(429, "rate limited").contains("lower its cap"));
    assert!(t(0, "no secret NODE_SECRET_GROQ").contains("add NODE_SECRET_GROQ in GitHub"));
    assert!(t(0, "connection reset").contains("couldn't be reached"));
    assert!(t(500, "oops").contains("answered 500"));
    // a missing key fails without any call, and a busy answer is tried once more before it counts as failed
    let mut docs = vec![ev(DAY1 - DAY, "item.create", None, json!({"id": ROUTING_ID, "type": "setting",
        "meta": {"routing": {"switches": {"workers-ai": true, "groq": true, "gemini": false, "claude": false}}}}))];
    let mut m = Mock::new(vec![(429, json!({"error": {"message": "busy"}})), ok()]);
    m.secrets = vec!["GROQ", "WORKERS_AI"];
    let w = day(&mut docs, DAY1 + 3_600_000, &m);
    let by: Vec<(String, String)> = w.iter().map(|x| (x.2["ai_call"]["check"].as_str().unwrap().into(), x.2["ai_call"]["outcome"].as_str().unwrap().into())).collect();
    assert_eq!(by, [("groq".to_string(), "answered".to_string()), ("workers-ai".to_string(), "failed".to_string())]);
    assert_eq!(w[1].2["ai_call"]["tried"][0]["why"], "no secret NODE_SECRET_WORKERS_AI_ACCOUNT");
    assert_eq!(m.sent.borrow().len(), 2, "groq twice (busy, then ok); workers-ai never");
}
