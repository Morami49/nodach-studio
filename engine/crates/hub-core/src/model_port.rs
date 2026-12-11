//! AI model port, slice 1 (BQ-ai-model-port; D-ai-infra part 2; 397b a, 400c a, 10 Dec 2026).
//!
//! One way to ask for a model: `ask(task_kind, data_class, prompt)`. Callers never call a model directly.
//!
//!   routing   the setting node SET-ai-routing (meta.routing) says which services take judgment work and which take
//!             routine work, in order, and which adapters are switched on. Only a hub owner changes it. Without the
//!             node: judgment to Claude; routine to Gemini, then Claude; Gemini on, Claude off.
//!   privacy   397b a, applied with no question to anyone, from the facts about each service in `SERVICES` (code, so a
//!             setting can't loosen them): public data to any service; Nodach's own work to services that don't learn
//!             from it; business and personal to services that neither learn from nor keep it (UK or EU first where
//!             offered); special categories to our own server or no AI. A teamspace's node SET-ai-privacy-<TS> can
//!             only tighten this (treat a class as a stricter one, or deny services). A call the rule forbids is
//!             refused, with the reason.
//!   adapters  Claude and Gemini are built. Groq, OpenRouter, Cloudflare Workers AI and our own server are named, so
//!             routing and the privacy rule already know them, but they can't be switched on until they are built.
//!   ledger    every answered call writes measured usage to its Brief's ledger (BQ-resource-ledger) as a usage entry,
//!             and every call, answered or refused, writes one line to LOG-ai-port saying which service saw which
//!             items: numbers and ids only, never the prompt or the answer.
//!
//! Rollback: revert the PR. The flow AI step then calls Gemini directly again; the log and setting nodes stay on the
//! record and mean nothing.

use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const ROUTING_ID: &str = "SET-ai-routing";
pub const TEAM_PREFIX: &str = "SET-ai-privacy-";
pub const LOG_ID: &str = "LOG-ai-port";
pub const MAX_PROMPT: usize = 200_000;
pub const MAX_ITEMS: usize = 50;
const MAX_OUT_TOKENS: u64 = 2_048;

/// How sensitive the data in a prompt is: the data classes a kind's fields carry (397b a), loosest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DataClass { Public, NodachWork, Business, Personal, Special }

impl DataClass {
    pub const ALL: [DataClass; 5] = [Self::Public, Self::NodachWork, Self::Business, Self::Personal, Self::Special];
    pub fn parse(s: &str) -> Result<Self, String> {
        Ok(match s.trim() {
            "public" => Self::Public,
            "nodach_work" => Self::NodachWork,
            "business" => Self::Business,
            "personal" => Self::Personal,
            "special" => Self::Special,
            x => return Err(format!("data class {x:?} isn't one of public, nodach_work, business, personal, special")),
        })
    }
    pub fn name(self) -> &'static str {
        match self { Self::Public => "public", Self::NodachWork => "nodach_work", Self::Business => "business", Self::Personal => "personal", Self::Special => "special" }
    }
}

/// Judgment work (deciding, reviewing, writing for people) or routine work (sorting, extracting, summing up).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskKind { Judgment, Routine }

impl TaskKind {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim() { "judgment" => Ok(Self::Judgment), "routine" => Ok(Self::Routine), x => Err(format!("task kind {x:?} isn't judgment or routine")) }
    }
    pub fn name(self) -> &'static str { match self { Self::Judgment => "judgment", Self::Routine => "routine" } }
}

/// What we know about a service, as its terms said on 10 Dec 2026. Anything not confirmed is assumed the stricter way.
#[derive(Clone, Copy, Debug)]
pub struct Service {
    pub id: &'static str,
    pub label: &'static str,
    /// Uses what it is sent to train or improve its models.
    pub learns: bool,
    /// Keeps what it is sent after answering (for any period, e.g. abuse monitoring).
    pub keeps: bool,
    /// UK or EU processing is offered and used.
    pub uk_eu: bool,
    /// Runs on a server we control.
    pub own: bool,
    /// The adapter is built; a named-only service can't be switched on.
    pub built: bool,
    /// The hub secret holding its key (NODE_SECRET_<name>).
    pub secret: &'static str,
    pub default_model: &'static str,
    pub source: &'static str,
}

pub const SERVICES: [Service; 6] = [
    Service { id: "claude", label: "Claude (Anthropic API)", learns: false, keeps: true, uk_eu: false, own: false, built: true,
              secret: "ANTHROPIC", default_model: "claude-sonnet-5-5",
              source: "API inputs aren't used for training; kept up to 30 days unless a zero-retention agreement is signed" },
    Service { id: "gemini", label: "Gemini (Google AI, free tier)", learns: true, keeps: true, uk_eu: false, own: false, built: true,
              secret: "GEMINI", default_model: "gemini-flash-latest",
              source: "the free tier's inputs may be used to improve Google's products" },
    Service { id: "groq", label: "Groq", learns: false, keeps: true, uk_eu: false, own: false, built: false,
              secret: "GROQ", default_model: "",
              source: "named only; retention not yet checked, so assumed kept" },
    Service { id: "openrouter", label: "OpenRouter", learns: true, keeps: true, uk_eu: false, own: false, built: false,
              secret: "OPENROUTER", default_model: "",
              source: "named only; depends on the model provider behind it, so assumed the stricter way" },
    Service { id: "workers-ai", label: "Cloudflare Workers AI", learns: false, keeps: true, uk_eu: false, own: false, built: false,
              secret: "WORKERS_AI", default_model: "",
              source: "named only; retention not yet checked, so assumed kept" },
    Service { id: "own", label: "Our own server", learns: false, keeps: false, uk_eu: true, own: true, built: false,
              secret: "OWN_AI", default_model: "",
              source: "not built yet (BQ-runner-port)" },
];

pub fn service(id: &str) -> Option<&'static Service> { SERVICES.iter().find(|s| s.id == id) }

/// 397b a: may data of this class go to this service? Err says why not.
pub fn allowed(class: DataClass, s: &Service) -> Result<(), String> {
    let why = match class {
        DataClass::Public => return Ok(()),
        DataClass::NodachWork if !s.learns => return Ok(()),
        DataClass::NodachWork => "Nodach's own work goes only to services that don't learn from it",
        DataClass::Business | DataClass::Personal if !s.learns && !s.keeps => return Ok(()),
        DataClass::Business | DataClass::Personal => "business and personal data go only to services that neither learn from nor keep it",
        DataClass::Special if s.own => return Ok(()),
        DataClass::Special => "special-category data goes only to our own server, or to no AI",
    };
    Err(format!("{} can't take {} data: {why} ({})", s.label, class.name(), s.source))
}

/// The routing setting, as SET-ai-routing says (or the defaults), plus each teamspace's tightening.
#[derive(Clone, Debug, PartialEq)]
pub struct Routing {
    pub judgment: Vec<String>,
    pub routine: Vec<String>,
    pub on: BTreeSet<String>,
    pub models: BTreeMap<String, String>,
    pub version: u32,
    pub teams: BTreeMap<String, Tighten>,
    pub findings: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tighten { pub treat_as: BTreeMap<DataClass, DataClass>, pub deny: BTreeSet<String> }

impl Default for Routing {
    fn default() -> Self {
        Routing { judgment: vec!["claude".into()], routine: vec!["gemini".into(), "claude".into()],
                  on: ["gemini".to_string()].into(), models: BTreeMap::new(), version: 0, teams: BTreeMap::new(), findings: vec![] }
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
fn login(ev: &Value) -> Option<String> {
    ev.pointer("/author/id").and_then(Value::as_str).and_then(|a| a.strip_prefix("github:")).map(|l| l.trim().to_ascii_lowercase())
}
fn ids(v: Option<&Value>) -> Result<Vec<String>, String> {
    let Some(v) = v else { return Ok(vec![]) };
    let a = v.as_array().ok_or("a list of service ids")?;
    a.iter().map(|x| {
        let id = x.as_str().unwrap_or("");
        service(id).map(|s| s.id.to_string()).ok_or_else(|| format!("{id:?} isn't a service the port knows"))
    }).collect()
}

impl Routing {
    /// Fold SET-ai-routing (hub owners only; `owners` empty means everyone is one) and every SET-ai-privacy-<TS>.
    pub fn fold<'a>(owners: &[String], docs: impl IntoIterator<Item = &'a Value>) -> Self {
        let owners: Vec<String> = owners.iter().map(|o| o.trim().to_ascii_lowercase()).filter(|o| !o.is_empty()).collect();
        let mut r = Routing::default();
        for ev in docs {
            let kind = s(ev, "kind");
            if !matches!(kind, "item.create" | "item.edit") { continue; }
            if ev.get("branch").and_then(Value::as_str).is_some_and(|b| b != "main") { continue; }
            let b = ev.get("body").cloned().unwrap_or(Value::Null);
            let id = if kind == "item.create" { s(&b, "id") } else { s(ev, "item") }.to_string();
            let owner = login(ev).is_some_and(|l| owners.is_empty() || owners.contains(&l));
            if id == ROUTING_ID {
                let Some(m) = b.pointer("/meta/routing") else { continue };
                if !owner { r.findings.push(format!("{ROUTING_ID}: only a hub owner changes the routing")); continue; }
                if let Err(e) = r.apply(m) { r.findings.push(format!("{ROUTING_ID}: {e}")); }
            } else if let Some(ts) = id.strip_prefix(TEAM_PREFIX) {
                let Some(m) = b.pointer("/meta/tighten") else { continue };
                if !owner { r.findings.push(format!("{id}: only a hub owner sets a teamspace's AI privacy")); continue; }
                match tighten(m) { Ok(t) => { r.teams.insert(ts.to_string(), t); }, Err(e) => r.findings.push(format!("{id}: {e}")) }
            }
        }
        r
    }

    fn apply(&mut self, m: &Value) -> Result<(), String> {
        let mut n = self.clone();
        if m.get("judgment").is_some() { n.judgment = ids(m.get("judgment")).map_err(|e| format!("judgment: {e}"))?; }
        if m.get("routine").is_some() { n.routine = ids(m.get("routine")).map_err(|e| format!("routine: {e}"))?; }
        if let Some(sw) = m.get("switches") {
            let o = sw.as_object().ok_or("switches: {service: true|false}")?;
            for (k, v) in o {
                let sv = service(k).ok_or_else(|| format!("switches: {k:?} isn't a service the port knows"))?;
                match v.as_bool() {
                    Some(true) if !sv.built => return Err(format!("{} can't be switched on: its adapter isn't built yet", sv.label)),
                    Some(true) => { n.on.insert(k.clone()); }
                    Some(false) => { n.on.remove(k); }
                    None => return Err(format!("switches.{k} must be true or false")),
                }
            }
        }
        if let Some(ms) = m.get("models") {
            for (k, v) in ms.as_object().ok_or("models: {service: model}")? {
                service(k).ok_or_else(|| format!("models: {k:?} isn't a service the port knows"))?;
                let name = v.as_str().unwrap_or("");
                if !model_ok(name) { return Err(format!("models.{k}: model names are letters, digits, '-', '.' and ':'")); }
                n.models.insert(k.clone(), name.to_string());
            }
        }
        n.version += 1;
        *self = n;
        Ok(())
    }

    /// The services, in order, that may take this call; Err with every reason when none may.
    pub fn route(&self, task: TaskKind, class: DataClass, teamspace: Option<&str>) -> Result<Vec<(&'static Service, String)>, String> {
        let t = teamspace.and_then(|ts| self.teams.get(ts));
        let class = t.and_then(|t| t.treat_as.get(&class)).copied().filter(|c| *c > class).unwrap_or(class);
        let order = match task { TaskKind::Judgment => &self.judgment, TaskKind::Routine => &self.routine };
        let (mut out, mut why) = (vec![], vec![]);
        for id in order {
            let Some(sv) = service(id) else { continue };
            if !sv.built { why.push(format!("{} isn't built yet", sv.label)); continue; }
            if !self.on.contains(id) { why.push(format!("{} is switched off in {ROUTING_ID}", sv.label)); continue; }
            if t.is_some_and(|t| t.deny.contains(id)) { why.push(format!("{} is denied by {TEAM_PREFIX}{}", sv.label, teamspace.unwrap_or(""))); continue; }
            if let Err(e) = allowed(class, sv) { why.push(e); continue; }
            let model = self.models.get(id).cloned().unwrap_or_else(|| sv.default_model.to_string());
            out.push((sv, model));
        }
        if out.is_empty() {
            if why.is_empty() { why.push(format!("no service takes {} work in {ROUTING_ID}", task.name())); }
            return Err(format!("refused: no service may take this {} call with {} data. {}", task.name(), class.name(), why.join("; ")));
        }
        Ok(out)
    }
}

fn tighten(m: &Value) -> Result<Tighten, String> {
    let mut t = Tighten::default();
    if let Some(o) = m.get("treat_as") {
        for (k, v) in o.as_object().ok_or("treat_as: {class: stricter class}")? {
            let (from, to) = (DataClass::parse(k)?, DataClass::parse(v.as_str().unwrap_or(""))?);
            if to < from { return Err(format!("a teamspace can only tighten: {} is looser than {}", to.name(), from.name())); }
            t.treat_as.insert(from, to);
        }
    }
    t.deny = ids(m.get("deny")).map_err(|e| format!("deny: {e}"))?.into_iter().collect();
    Ok(t)
}

fn model_ok(m: &str) -> bool { !m.is_empty() && m.len() <= 60 && m.bytes().all(|b| b.is_ascii_alphanumeric() || b"-.:".contains(&b)) }
fn id_ok(i: &str) -> bool { !i.is_empty() && i.len() <= 80 && i.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') }

/// One call to the port.
#[derive(Clone, Debug)]
pub struct Ask {
    pub task: TaskKind,
    pub class: DataClass,
    pub prompt: String,
    /// The record items whose data is in the prompt (for the log of which service saw what).
    pub items: Vec<String>,
    /// The Brief the call works for: its ledger gets the usage.
    pub brief: Option<String>,
    pub teamspace: Option<String>,
    /// A model the caller prefers, used when the chosen service offers it (e.g. a flow step's model).
    pub prefer_model: Option<String>,
}

/// `ask(task_kind, data_class, prompt)`: the port's one entry point; add items, Brief and teamspace with the fields.
pub fn ask(task_kind: &str, data_class: &str, prompt: &str) -> Result<Ask, String> {
    if prompt.len() > MAX_PROMPT { return Err(format!("prompts are at most {MAX_PROMPT} bytes")); }
    Ok(Ask { task: TaskKind::parse(task_kind)?, class: DataClass::parse(data_class)?, prompt: prompt.to_string(),
             items: vec![], brief: None, teamspace: None, prefer_model: None })
}

/// What the port did. `writes` are the events the caller must put on the record (kind, item, body), answered or not.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub answer: Result<Answered, String>,
    pub writes: Vec<(String, Option<String>, Value)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Answered { pub text: String, pub service: String, pub model: String, pub tokens_in: u64, pub tokens_out: u64 }

/// What the port needs from where it runs: secrets, one HTTPS POST and a pause. The hub Worker implements it.
#[allow(async_fn_in_trait)]
pub trait Transport {
    fn secret(&self, name: &str) -> Option<String>;
    async fn post(&self, url: &str, headers: &[(&str, String)], body: String) -> Result<(u16, Value), String>;
    async fn pause(&self, ms: u64);
}

/// The HTTP request an adapter sends: url, headers, body.
pub fn request(sv: &Service, model: &str, key: &str, prompt: &str) -> (String, Vec<(&'static str, String)>, String) {
    match sv.id {
        "claude" => ("https://api.anthropic.com/v1/messages".into(),
                     vec![("content-type", "application/json".into()), ("x-api-key", key.into()), ("anthropic-version", "2023-06-01".into())],
                     json!({"model": model, "max_tokens": MAX_OUT_TOKENS, "messages": [{"role": "user", "content": prompt}]}).to_string()),
        _ => (format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"),
              vec![("content-type", "application/json".into()), ("x-goog-api-key", key.into())],
              json!({"contents": [{"parts": [{"text": prompt}]}]}).to_string()),
    }
}

/// Read an adapter's answer: (text, tokens in, tokens out), or (status, message) for a failed call.
pub fn parse(sv: &Service, status: u16, v: &Value) -> Result<(String, u64, u64), (u16, String)> {
    if !(200..300).contains(&status) {
        let msg = v.pointer("/error/message").and_then(Value::as_str).unwrap_or("").chars().take(160).collect();
        return Err((status, msg));
    }
    let n = |p: &str| v.pointer(p).and_then(Value::as_u64).unwrap_or(0);
    Ok(match sv.id {
        "claude" => {
            let text = v.get("content").and_then(Value::as_array).into_iter().flatten()
                .filter_map(|c| c.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("");
            (text.trim().to_string(), n("/usage/input_tokens"), n("/usage/output_tokens"))
        }
        _ => (v.pointer("/candidates/0/content/parts/0/text").and_then(Value::as_str).unwrap_or("").trim().to_string(),
              n("/usageMetadata/promptTokenCount"), n("/usageMetadata/candidatesTokenCount")),
    })
}

/// Gemini's free tier is often busy: after its own model, the port tries the lighter one (F-75).
fn models_for(sv: &Service, model: &str) -> Vec<String> {
    let mut m = vec![model.to_string()];
    if sv.id == "gemini" && model != "gemini-flash-lite-latest" { m.push("gemini-flash-lite-latest".into()); }
    m
}

/// Busy or briefly unreachable: wait and try again, then the next model or service.
pub fn retryable(status: u16) -> bool { matches!(status, 0 | 408 | 429 | 500 | 502..=504 | 520..=524 | 529) }

fn log_line(a: &Ask, service: Option<&str>, model: Option<&str>, tokens: (u64, u64), outcome: &str) -> Value {
    json!({"ai_call": {"task_kind": a.task.name(), "data_class": a.class.name(), "service": service, "model": model,
                       "items": a.items, "brief": a.brief, "teamspace": a.teamspace,
                       "tokens_in": tokens.0, "tokens_out": tokens.1, "outcome": outcome}})
}

/// Run one call: route it by task and data class, call the first service that answers, and say what to write.
pub async fn run<T: Transport>(t: &T, routing: &Routing, a: Ask) -> Outcome {
    let mut writes = vec![];
    let mut a = a;
    a.items.retain(|i| id_ok(i));
    a.items.truncate(MAX_ITEMS);
    a.brief = a.brief.filter(|b| id_ok(b));
    let routes = match routing.route(a.task, a.class, a.teamspace.as_deref()) {
        Ok(r) => r,
        Err(why) => {
            writes.push(("comment".into(), Some(LOG_ID.into()), log_line(&a, None, None, (0, 0), "refused")));
            return Outcome { answer: Err(why), writes };
        }
    };
    let mut last = String::new();
    for (sv, model) in routes {
        let Some(key) = t.secret(sv.secret) else { last = format!("the hub has no secret NODE_SECRET_{} for {}", sv.secret, sv.label); continue };
        let first = a.prefer_model.clone().filter(|m| model_ok(m) && m.starts_with(sv.id)).unwrap_or(model);
        for m in models_for(sv, &first) {
            for attempt in 0..2 {
                if attempt > 0 { t.pause(1_500).await; }
                let (url, headers, body) = request(sv, &m, &key, &a.prompt);
                let got = match t.post(&url, &headers, body).await { Ok((st, v)) => parse(sv, st, &v), Err(e) => Err((0, e)) };
                match got {
                    Ok((text, tin, tout)) => {
                        writes.push(("comment".into(), Some(LOG_ID.into()), log_line(&a, Some(sv.id), Some(&m), (tin, tout), "answered")));
                        if let Some(b) = &a.brief {
                            writes.push(("comment".into(), Some(b.clone()), json!({"usage": {"tokens": tin + tout, "model": m, "source": "measured"}})));
                        }
                        return Outcome { answer: Ok(Answered { text, service: sv.id.into(), model: m, tokens_in: tin, tokens_out: tout }), writes };
                    }
                    Err((status, msg)) => {
                        last = format!("{} ({m}) answered {status}: {msg}", sv.label);
                        if !retryable(status) { break; }
                    }
                }
            }
        }
    }
    writes.push(("comment".into(), Some(LOG_ID.into()), log_line(&a, None, None, (0, 0), "failed")));
    Outcome { answer: Err(format!("{last} (tried again, and every allowed service; try later)")), writes }
}

/// The log node, made once before the first line.
pub fn log_item() -> Value {
    json!({"id": LOG_ID, "type": "log", "title": "AI port: which service saw which items",
           "body": "One line per AI call (BQ-ai-model-port): task kind, data class, service, model, item ids, tokens. Never the prompt or the answer.",
           "status": "open", "refs": ["BQ-ai-model-port", "D-ai-infra"]})
}

/// The routing and privacy table as the port applies it now, for people to read (MCP, Studio).
pub fn table(r: &Routing) -> Value {
    let svc: Vec<Value> = SERVICES.iter().map(|sv| json!({"id": sv.id, "label": sv.label, "built": sv.built, "on": r.on.contains(sv.id),
        "learns": sv.learns, "keeps": sv.keeps, "uk_eu": sv.uk_eu, "own": sv.own, "source": sv.source,
        "takes": DataClass::ALL.iter().filter(|c| allowed(**c, sv).is_ok()).map(|c| c.name()).collect::<Vec<_>>()})).collect();
    json!({"routing_node": ROUTING_ID, "version": r.version, "judgment": r.judgment, "routine": r.routine, "models": r.models,
           "services": svc, "findings": r.findings, "log": LOG_ID})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::future::Future;
    use std::task::{Context, Poll, Waker};

    fn block<F: Future>(f: F) -> F::Output {
        let mut f = std::pin::pin!(f);
        let mut cx = Context::from_waker(Waker::noop());
        loop { if let Poll::Ready(v) = f.as_mut().poll(&mut cx) { return v; } }
    }

    struct Mock { answers: RefCell<Vec<(u16, Value)>>, sent: RefCell<Vec<String>>, secrets: Vec<&'static str> }
    impl Mock {
        fn new(answers: Vec<(u16, Value)>) -> Self { Mock { answers: RefCell::new(answers), sent: RefCell::new(vec![]), secrets: vec!["ANTHROPIC", "GEMINI"] } }
    }
    impl Transport for Mock {
        fn secret(&self, name: &str) -> Option<String> { self.secrets.contains(&name).then(|| "k".into()) }
        async fn post(&self, url: &str, _h: &[(&str, String)], _b: String) -> Result<(u16, Value), String> {
            self.sent.borrow_mut().push(url.to_string());
            Ok(self.answers.borrow_mut().remove(0))
        }
        async fn pause(&self, _ms: u64) {}
    }
    fn claude_ok() -> (u16, Value) { (200, json!({"content": [{"type": "text", "text": " yes "}], "usage": {"input_tokens": 120, "output_tokens": 8}})) }
    fn gemini_ok() -> (u16, Value) { (200, json!({"candidates": [{"content": {"parts": [{"text": "ok"}]}}], "usageMetadata": {"promptTokenCount": 40, "candidatesTokenCount": 2}})) }
    fn ev(who: &str, kind: &str, item: Option<&str>, body: Value) -> Value {
        json!({"ts": "2026-12-10T22:00:00.000Z", "kind": kind, "item": item, "body": body, "branch": "main", "author": {"id": format!("github:{who}")}})
    }
    fn routing_on(both: bool) -> Routing {
        let sw = if both { json!({"claude": true, "gemini": true}) } else { json!({"gemini": true}) };
        Routing::fold(&["Morami49".into()], [ev("Morami49", "item.create", None,
            json!({"id": ROUTING_ID, "type": "setting", "meta": {"routing": {"switches": sw}}}))].iter())
    }

    #[test]
    fn ai_model_port_privacy_rule_matches_397b() {
        let [claude, gemini, groq, _, workers, own] = &SERVICES;
        for sv in &SERVICES { assert!(allowed(DataClass::Public, sv).is_ok(), "public goes anywhere"); }
        assert!(allowed(DataClass::NodachWork, claude).is_ok());
        assert!(allowed(DataClass::NodachWork, workers).is_ok());
        assert!(allowed(DataClass::NodachWork, groq).is_ok());
        assert!(allowed(DataClass::NodachWork, gemini).unwrap_err().contains("don't learn"), "the free tier learns");
        for c in [DataClass::Business, DataClass::Personal] {
            assert!(allowed(c, claude).unwrap_err().contains("neither learn from nor keep"), "Claude keeps API data 30 days");
            assert!(allowed(c, gemini).is_err());
            assert!(allowed(c, own).is_ok());
        }
        assert!(allowed(DataClass::Special, own).is_ok());
        // the port reads the same classes a kind's fields declare (BQ-kinds-on-record)
        assert_eq!(DataClass::ALL.map(DataClass::name), crate::kinds::DATA_CLASSES);
        for sv in SERVICES.iter().filter(|s| !s.own) { assert!(allowed(DataClass::Special, sv).unwrap_err().contains("our own server, or to no AI")); }
    }

    #[test]
    fn ai_model_port_routes_judgment_to_claude_and_routine_to_free_models() {
        let r = routing_on(true);
        let j = r.route(TaskKind::Judgment, DataClass::NodachWork, None).unwrap();
        assert_eq!(j.iter().map(|(s, _)| s.id).collect::<Vec<_>>(), ["claude"]);
        let p = r.route(TaskKind::Routine, DataClass::Public, None).unwrap();
        assert_eq!(p.iter().map(|(s, _)| s.id).collect::<Vec<_>>(), ["gemini", "claude"], "free model first");
        // Nodach's own routine work skips the free tier, which learns
        let w = r.route(TaskKind::Routine, DataClass::NodachWork, None).unwrap();
        assert_eq!(w.iter().map(|(s, _)| s.id).collect::<Vec<_>>(), ["claude"]);
        // business, personal and special: refused with every reason
        for c in [DataClass::Business, DataClass::Personal, DataClass::Special] {
            let e = r.route(TaskKind::Judgment, c, None).unwrap_err();
            assert!(e.starts_with("refused: ") && e.contains(c.name()), "{e}");
        }
        // defaults: Claude is off until the node turns it on
        let e = Routing::default().route(TaskKind::Judgment, DataClass::Public, None).unwrap_err();
        assert!(e.contains("switched off"), "{e}");
    }

    #[test]
    fn ai_model_port_setting_node_is_owner_only_and_cant_switch_on_unbuilt() {
        let evs = [ev("mallory", "item.create", None, json!({"id": ROUTING_ID, "type": "setting", "meta": {"routing": {"switches": {"claude": true}}}}))];
        let r = Routing::fold(&["Morami49".into()], evs.iter());
        assert!(!r.on.contains("claude") && r.findings[0].contains("only a hub owner"));
        let evs = [ev("Morami49", "item.create", None, json!({"id": ROUTING_ID, "type": "setting", "meta": {"routing": {"switches": {"claude": true, "groq": true}}}}))];
        let r = Routing::fold(&["Morami49".into()], evs.iter());
        assert!(!r.on.contains("claude"), "a refused version changes nothing");
        assert!(r.findings[0].contains("Groq can't be switched on"), "{:?}", r.findings);
        let evs = [ev("Morami49", "item.create", None, json!({"id": ROUTING_ID, "type": "setting", "meta": {"routing": {"routine": ["groq", "gemini"], "models": {"claude": "claude-haiku-5-5"}}}}))];
        let r = Routing::fold(&["Morami49".into()], evs.iter());
        assert_eq!((r.version, r.models["claude"].as_str()), (1, "claude-haiku-5-5"));
        assert_eq!(r.route(TaskKind::Routine, DataClass::Public, None).unwrap()[0].0.id, "gemini", "named-only Groq is skipped");
    }

    #[test]
    fn ai_model_port_teamspace_can_only_tighten() {
        let mut evs = vec![ev("Morami49", "item.create", None, json!({"id": ROUTING_ID, "type": "setting", "meta": {"routing": {"switches": {"claude": true}}}}))];
        evs.push(ev("Morami49", "item.create", None, json!({"id": "SET-ai-privacy-TS-a", "type": "setting", "meta": {"tighten": {"treat_as": {"public": "business"}}}})));
        evs.push(ev("Morami49", "item.create", None, json!({"id": "SET-ai-privacy-TS-b", "type": "setting", "meta": {"tighten": {"deny": ["gemini"]}}})));
        evs.push(ev("Morami49", "item.create", None, json!({"id": "SET-ai-privacy-TS-c", "type": "setting", "meta": {"tighten": {"treat_as": {"personal": "public"}}}})));
        let r = Routing::fold(&["Morami49".into()], evs.iter());
        assert!(r.route(TaskKind::Routine, DataClass::Public, Some("TS-a")).unwrap_err().contains("business"), "public read as business there");
        assert_eq!(r.route(TaskKind::Routine, DataClass::Public, Some("TS-b")).unwrap().iter().map(|(s, _)| s.id).collect::<Vec<_>>(), ["claude"]);
        assert!(!r.teams.contains_key("TS-c") && r.findings.iter().any(|f| f.contains("only tighten")), "loosening is refused");
        assert!(r.route(TaskKind::Routine, DataClass::Personal, Some("TS-c")).is_err());
    }

    #[test]
    fn ai_model_port_answered_call_writes_measured_usage_and_ids_only_log() {
        let r = routing_on(true);
        let m = Mock::new(vec![claude_ok()]);
        let mut a = ask("judgment", "nodach_work", "Review BQ-x: secret words").unwrap();
        a.items = vec!["BQ-x".into(), "bad id with spaces".into()];
        a.brief = Some("BRIEF-261210-model-port".into());
        let o = block(run(&m, &r, a));
        let ans = o.answer.unwrap();
        assert_eq!((ans.text.as_str(), ans.service.as_str(), ans.tokens_in, ans.tokens_out), ("yes", "claude", 120, 8));
        assert_eq!(m.sent.borrow()[0], "https://api.anthropic.com/v1/messages");
        let (k, item, log) = &o.writes[0];
        assert_eq!((k.as_str(), item.as_deref()), ("comment", Some(LOG_ID)));
        assert_eq!(log["ai_call"]["items"], json!(["BQ-x"]));
        assert!(!log.to_string().contains("secret words"), "the log never holds the prompt");
        let (_, item, usage) = &o.writes[1];
        assert_eq!(item.as_deref(), Some("BRIEF-261210-model-port"));
        assert_eq!(usage, &json!({"usage": {"tokens": 128, "model": "claude-sonnet-5-5", "source": "measured"}}));
        assert!(crate::ledger::check_entry("comment", usage).is_ok(), "the ledger accepts it");
    }

    #[test]
    fn ai_model_port_refused_call_reaches_no_service() {
        let r = routing_on(true);
        let m = Mock::new(vec![]);
        let o = block(run(&m, &r, ask("routine", "personal", "home address").unwrap()));
        assert!(o.answer.unwrap_err().contains("refused"));
        assert!(m.sent.borrow().is_empty(), "nothing was sent");
        assert_eq!(o.writes.len(), 1);
        assert_eq!(o.writes[0].2["ai_call"]["outcome"], "refused");
        assert!(ask("routine", "secret", "x").is_err() && ask("thinking", "public", "x").is_err());
    }

    #[test]
    fn ai_model_port_busy_gemini_falls_back_to_lighter_model_then_next_service() {
        let r = routing_on(true);
        let m = Mock::new(vec![(429, json!({"error": {"message": "busy"}})), (503, json!({})), gemini_ok()]);
        let o = block(run(&m, &r, ask("routine", "public", "x").unwrap()));
        let a = o.answer.unwrap();
        assert_eq!((a.model.as_str(), a.tokens_in + a.tokens_out), ("gemini-flash-lite-latest", 42));
        // a hard error moves on to the next allowed service
        let m = Mock::new(vec![(400, json!({"error": {"message": "bad"}})), (400, json!({})), claude_ok()]);
        let o = block(run(&m, &r, ask("routine", "public", "x").unwrap()));
        assert_eq!(o.answer.unwrap().service, "claude");
        // no usage entry without a Brief; the log line still lands
        assert_eq!(o.writes.len(), 1);
    }
}
