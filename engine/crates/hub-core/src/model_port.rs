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
//!   adapters  Claude, Gemini, Groq and Cloudflare Workers AI are built (Groq and Workers AI by BQ-ai-free-routes, free
//!             tiers only, both off until SET-ai-routing switches them on). OpenRouter and our own server are named, so
//!             routing and the privacy rule already know them, but they can't be switched on until they are built.
//!   caps      a free service has a monthly call cap (`Service::monthly_cap`; SET-ai-routing `caps` may change it, never
//!             above `cap_ceiling`). The port counts this month's answered calls from LOG-ai-port and skips a service
//!             at its cap, so a free tier is never run past what it gives for nothing.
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

/// What we know about a service, from its terms (Claude and Gemini 10 Dec 2026; Groq and Workers AI 12 Dec 2026, read by
/// BQ-ai-free-routes). Anything not confirmed is assumed the stricter way.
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
    /// A second hub secret the adapter needs (Workers AI's account id), or "".
    pub account: &'static str,
    pub default_model: &'static str,
    /// Answered calls allowed per calendar month (UTC); 0 means no cap.
    pub monthly_cap: u32,
    /// The most SET-ai-routing may raise the cap to: what the free tier gives, with room to spare.
    pub cap_ceiling: u32,
    pub source: &'static str,
}

pub const SERVICES: [Service; 6] = [
    Service { id: "claude", label: "Claude (Anthropic API)", learns: false, keeps: true, uk_eu: false, own: false, built: true,
              secret: "ANTHROPIC", account: "", default_model: "claude-sonnet-5-5", monthly_cap: 0, cap_ceiling: 0,
              source: "API inputs aren't used for training; kept up to 30 days unless a zero-retention agreement is signed" },
    Service { id: "gemini", label: "Gemini (Google AI, free tier)", learns: true, keeps: true, uk_eu: false, own: false, built: true,
              secret: "GEMINI", account: "", default_model: "gemini-flash-latest", monthly_cap: 0, cap_ceiling: 0,
              source: "the free tier's inputs may be used to improve Google's products" },
    // console.groq.com/docs/your-data and /docs/legal/services-agreement, read 12 Dec 2026: Groq may not train on inputs
    // or outputs; inference isn't kept by default but may be logged up to 30 days for reliability and abuse checks unless
    // Zero Data Retention is switched on in the console. 435c b (12 Dec 2026): Nowed switched ZDR on for Nodach's Groq
    // account and chose to trust it, so Groq counts as not keeping. The port can't see that switch: if ZDR is ever
    // turned off, set keeps back to true here. GCP, US only.
    // Free plan: about 1,000 requests a day on openai/gpt-oss-20b (docs/rate-limits).
    Service { id: "groq", label: "Groq (free plan)", learns: false, keeps: false, uk_eu: false, own: false, built: true,
              secret: "GROQ", account: "", default_model: "openai/gpt-oss-20b", monthly_cap: 3_000, cap_ceiling: 20_000,
              source: "Groq's terms (12 Dec 2026): no training on inputs or outputs; Zero Data Retention is on for Nodach's account (435c b), so nothing is kept; US only" },
    Service { id: "openrouter", label: "OpenRouter", learns: true, keeps: true, uk_eu: false, own: false, built: false,
              secret: "OPENROUTER", account: "", default_model: "", monthly_cap: 0, cap_ceiling: 0,
              source: "named only; depends on the model provider behind it, so assumed the stricter way" },
    // developers.cloudflare.com/workers-ai/platform/privacy (updated 16 Oct 2026), read 12 Dec 2026: no training on
    // Customer Content; zero data retention for standard inference (only operational metadata kept); no UK or EU
    // promise. Free allocation: 10,000 Neurons a day (platform/pricing). Default model: @cf/meta/llama-3.1-8b-instruct-fp8
    // was deprecated on 20 Nov 2026 (the hub got 410 on 13 Dec), so it's @cf/openai/gpt-oss-20b; SET-ai-routing models can change it.
    Service { id: "workers-ai", label: "Cloudflare Workers AI (free allocation)", learns: false, keeps: false, uk_eu: false, own: false, built: true,
              secret: "WORKERS_AI", account: "WORKERS_AI_ACCOUNT", default_model: "@cf/openai/gpt-oss-20b", monthly_cap: 3_000, cap_ceiling: 15_000,
              source: "Cloudflare's Workers AI terms (12 Dec 2026): no training on inputs; zero data retention for standard inference; no UK or EU promise" },
    Service { id: "own", label: "Our own server", learns: false, keeps: false, uk_eu: true, own: true, built: false,
              secret: "OWN_AI", account: "", default_model: "", monthly_cap: 0, cap_ceiling: 0,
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
    /// Monthly caps SET-ai-routing set (else each service's own `monthly_cap`).
    pub caps: BTreeMap<String, u32>,
    /// Answered calls per (service, `YYYY-MM`), counted from LOG-ai-port.
    pub used: BTreeMap<(String, String), u32>,
    /// The month caps are judged in: set by `at(now)`, else the latest month on the log.
    pub month: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tighten { pub treat_as: BTreeMap<DataClass, DataClass>, pub deny: BTreeSet<String> }

impl Default for Routing {
    fn default() -> Self {
        // BQ-ai-free-routes (3): routine work tries the free services that don't learn first, then Gemini, then Claude
        Routing { judgment: vec!["claude".into()], routine: ["workers-ai", "groq", "gemini", "claude"].map(String::from).to_vec(),
                  on: ["gemini".to_string()].into(), models: BTreeMap::new(), version: 0, teams: BTreeMap::new(), findings: vec![],
                  caps: BTreeMap::new(), used: BTreeMap::new(), month: String::new() }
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
            if ev.get("branch").and_then(Value::as_str).is_some_and(|b| b != "main") { continue; }
            // caps: every answered call on the log counts against its service's month (a forged line only tightens)
            if kind == "comment" && s(ev, "item") == LOG_ID {
                let c = ev.pointer("/body/ai_call").cloned().unwrap_or(Value::Null);
                let month = crate::usage::month_of(s(ev, "ts")).to_string();
                if s(&c, "outcome") == "answered" && !month.is_empty() {
                    if month > r.month { r.month = month.clone(); }
                    *r.used.entry((s(&c, "service").to_string(), month)).or_default() += 1;
                }
                continue;
            }
            if !matches!(kind, "item.create" | "item.edit") { continue; }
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

    /// Judge caps in the month of `now_ms` (UTC).
    pub fn at(mut self, now_ms: i64) -> Self { self.month = crate::usage::month_ms(now_ms); self }

    /// This service's monthly cap (0: none).
    pub fn cap(&self, sv: &Service) -> u32 { self.caps.get(sv.id).copied().unwrap_or(sv.monthly_cap) }

    /// Answered calls this service has made in the month caps are judged in.
    pub fn used_now(&self, id: &str) -> u32 { self.used.get(&(id.to_string(), self.month.clone())).copied().unwrap_or(0) }

    /// Count an answered call (the port does, so a flow step's next items see it at once).
    pub fn count(&mut self, id: &str) { *self.used.entry((id.to_string(), self.month.clone())).or_default() += 1; }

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
        if let Some(cs) = m.get("caps") {
            for (k, v) in cs.as_object().ok_or("caps: {service: calls a month}")? {
                let sv = service(k).ok_or_else(|| format!("caps: {k:?} isn't a service the port knows"))?;
                let c = v.as_u64().ok_or_else(|| format!("caps.{k} must be a whole number of calls a month"))?;
                if sv.cap_ceiling == 0 { return Err(format!("caps: {} has no free-tier cap to set", sv.label)); }
                if c > sv.cap_ceiling as u64 { return Err(format!("caps.{k}: at most {} calls a month, what its free tier gives", sv.cap_ceiling)); }
                n.caps.insert(k.clone(), c as u32);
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
            let cap = self.cap(sv);
            if cap > 0 && self.used_now(id) >= cap { why.push(format!("{} has used its {cap} free calls this month (cap in {ROUTING_ID})", sv.label)); continue; }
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

// Groq and Workers AI name models like openai/gpt-oss-20b and @cf/openai/gpt-oss-20b; they go in the body.
fn model_ok(m: &str) -> bool {
    !m.is_empty() && m.len() <= 80 && !m.contains("..") && m.bytes().all(|b| b.is_ascii_alphanumeric() || b"-.:/@_".contains(&b))
}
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

/// The HTTP request an adapter sends: url, headers, body. `account` is Workers AI's account id ("" otherwise).
pub fn request(sv: &Service, model: &str, key: &str, account: &str, prompt: &str) -> (String, Vec<(&'static str, String)>, String) {
    let chat = || json!({"model": model, "max_tokens": MAX_OUT_TOKENS, "messages": [{"role": "user", "content": prompt}]}).to_string();
    let bearer = || vec![("content-type", "application/json".into()), ("authorization", format!("Bearer {key}"))];
    match sv.id {
        // both speak the OpenAI chat-completions shape; the model goes in the body, never the URL
        "groq" => ("https://api.groq.com/openai/v1/chat/completions".into(), bearer(), chat()),
        "workers-ai" => (format!("https://api.cloudflare.com/client/v4/accounts/{account}/ai/v1/chat/completions"), bearer(), chat()),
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
        let msg = ["/error/message", "/errors/0/message"].iter().find_map(|p| v.pointer(p).and_then(Value::as_str))
            .unwrap_or("").chars().take(160).collect();
        return Err((status, msg));
    }
    let n = |p: &str| v.pointer(p).and_then(Value::as_u64).unwrap_or(0);
    Ok(match sv.id {
        "claude" => {
            let text = v.get("content").and_then(Value::as_array).into_iter().flatten()
                .filter_map(|c| c.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("");
            (text.trim().to_string(), n("/usage/input_tokens"), n("/usage/output_tokens"))
        }
        "groq" | "workers-ai" => (v.pointer("/choices/0/message/content").and_then(Value::as_str).unwrap_or("").trim().to_string(),
                                  n("/usage/prompt_tokens"), n("/usage/completion_tokens")),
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

fn log_line(a: &Ask, service: Option<&str>, model: Option<&str>, tokens: (u64, u64), outcome: &str, tried: &[Value]) -> Value {
    let mut v = json!({"ai_call": {"task_kind": a.task.name(), "data_class": a.class.name(), "service": service, "model": model,
                       "items": a.items, "brief": a.brief, "teamspace": a.teamspace,
                       "tokens_in": tokens.0, "tokens_out": tokens.1, "outcome": outcome}});
    // F-wh-261213-provider-drift (478b c): every route the port tried and why it moved on, so a route that stops
    // answering shows on the log instead of failing silently. Status codes and the provider's short reason only.
    if !tried.is_empty() { v["ai_call"]["tried"] = json!(tried); }
    v
}

/// One failed attempt for the log: which service and model, the status (0: unreachable) and why, kept short.
fn tried_entry(sv: &Service, model: &str, status: u16, why: &str) -> Value {
    json!({"service": sv.id, "model": model, "status": status, "why": why.chars().take(120).collect::<String>()})
}

/// Run one call: route it by task and data class, call the first service that answers, and say what to write.
/// An answered call counts against its service's monthly cap in `routing` straight away.
pub async fn run<T: Transport>(t: &T, routing: &mut Routing, a: Ask) -> Outcome {
    let mut writes = vec![];
    let mut a = a;
    a.items.retain(|i| id_ok(i));
    a.items.truncate(MAX_ITEMS);
    a.brief = a.brief.filter(|b| id_ok(b));
    let routes = match routing.route(a.task, a.class, a.teamspace.as_deref()) {
        Ok(r) => r,
        Err(why) => {
            writes.push(("comment".into(), Some(LOG_ID.into()), log_line(&a, None, None, (0, 0), "refused", &[])));
            return Outcome { answer: Err(why), writes };
        }
    };
    let mut last = String::new();
    let mut tried: Vec<Value> = vec![];
    for (sv, model) in routes {
        let Some(key) = t.secret(sv.secret) else {
            last = format!("the hub has no secret NODE_SECRET_{} for {}", sv.secret, sv.label);
            tried.push(tried_entry(sv, &model, 0, &format!("no secret NODE_SECRET_{}", sv.secret)));
            continue
        };
        let account = if sv.account.is_empty() { String::new() } else {
            match t.secret(sv.account).filter(|a| id_ok(a)) {
                Some(a) => a,
                None => {
                    last = format!("the hub has no secret NODE_SECRET_{} for {}", sv.account, sv.label);
                    tried.push(tried_entry(sv, &model, 0, &format!("no secret NODE_SECRET_{}", sv.account)));
                    continue
                }
            }
        };
        let first = a.prefer_model.clone().filter(|m| model_ok(m) && m.starts_with(sv.id)).unwrap_or(model);
        for m in models_for(sv, &first) {
            for attempt in 0..2 {
                if attempt > 0 { t.pause(1_500).await; }
                let (url, headers, body) = request(sv, &m, &key, &account, &a.prompt);
                let got = match t.post(&url, &headers, body).await { Ok((st, v)) => parse(sv, st, &v), Err(e) => Err((0, e)) };
                match got {
                    Ok((text, tin, tout)) => {
                        routing.count(sv.id);
                        writes.push(("comment".into(), Some(LOG_ID.into()), log_line(&a, Some(sv.id), Some(&m), (tin, tout), "answered", &tried)));
                        if let Some(b) = &a.brief {
                            writes.push(("comment".into(), Some(b.clone()), json!({"usage": {"tokens": tin + tout, "model": m, "source": "measured"}})));
                        }
                        return Outcome { answer: Ok(Answered { text, service: sv.id.into(), model: m, tokens_in: tin, tokens_out: tout }), writes };
                    }
                    Err((status, msg)) => {
                        last = format!("{} ({m}) answered {status}: {msg}", sv.label);
                        // one entry per service and model: a retry replaces the first attempt's entry
                        tried.retain(|t| !(t["service"] == sv.id && t["model"] == m.as_str()));
                        tried.push(tried_entry(sv, &m, status, &msg));
                        if !retryable(status) { break; }
                    }
                }
            }
        }
    }
    writes.push(("comment".into(), Some(LOG_ID.into()), log_line(&a, None, None, (0, 0), "failed", &tried)));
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
        "monthly_cap": r.cap(sv), "used_this_month": r.used_now(sv.id),
        "takes": DataClass::ALL.iter().filter(|c| allowed(**c, sv).is_ok()).map(|c| c.name()).collect::<Vec<_>>()})).collect();
    json!({"routing_node": ROUTING_ID, "version": r.version, "judgment": r.judgment, "routine": r.routine, "models": r.models,
           "services": svc, "findings": r.findings, "log": LOG_ID, "month": r.month})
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
        fn new(answers: Vec<(u16, Value)>) -> Self { Mock { answers: RefCell::new(answers), sent: RefCell::new(vec![]), secrets: vec!["ANTHROPIC", "GEMINI", "GROQ", "WORKERS_AI", "WORKERS_AI_ACCOUNT"] } }
    }
    impl Transport for Mock {
        fn secret(&self, name: &str) -> Option<String> { self.secrets.contains(&name).then(|| if name.ends_with("ACCOUNT") { "acct123".into() } else { "k".into() }) }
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
        let evs = [ev("Morami49", "item.create", None, json!({"id": ROUTING_ID, "type": "setting", "meta": {"routing": {"switches": {"claude": true, "openrouter": true}}}}))];
        let r = Routing::fold(&["Morami49".into()], evs.iter());
        assert!(!r.on.contains("claude"), "a refused version changes nothing");
        assert!(r.findings[0].contains("OpenRouter can't be switched on"), "{:?}", r.findings);
        let evs = [ev("Morami49", "item.create", None, json!({"id": ROUTING_ID, "type": "setting", "meta": {"routing": {"routine": ["openrouter", "groq", "gemini"], "models": {"claude": "claude-haiku-5-5"}}}}))];
        let r = Routing::fold(&["Morami49".into()], evs.iter());
        assert_eq!((r.version, r.models["claude"].as_str()), (1, "claude-haiku-5-5"));
        assert_eq!(r.route(TaskKind::Routine, DataClass::Public, None).unwrap()[0].0.id, "gemini", "named-only OpenRouter and switched-off Groq are skipped");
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
        let o = block(run(&m, &mut r.clone(), a));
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
        let o = block(run(&m, &mut r.clone(), ask("routine", "personal", "home address").unwrap()));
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
        let o = block(run(&m, &mut r.clone(), ask("routine", "public", "x").unwrap()));
        let a = o.answer.unwrap();
        assert_eq!((a.model.as_str(), a.tokens_in + a.tokens_out), ("gemini-flash-lite-latest", 42));
        // a hard error moves on to the next allowed service
        let m = Mock::new(vec![(400, json!({"error": {"message": "bad"}})), (400, json!({})), claude_ok()]);
        let o = block(run(&m, &mut r.clone(), ask("routine", "public", "x").unwrap()));
        assert_eq!(o.answer.unwrap().service, "claude");
        // no usage entry without a Brief; the log line still lands
        assert_eq!(o.writes.len(), 1);
    }

    // ------------------------------------------------------------ BQ-ai-free-routes
    fn chat_ok(n: u64) -> (u16, Value) {
        (200, json!({"choices": [{"message": {"role": "assistant", "content": " sorted "}}], "usage": {"prompt_tokens": n, "completion_tokens": 3}}))
    }
    fn free_on(extra: Value) -> Routing {
        let mut m = json!({"switches": {"gemini": true, "groq": true, "workers-ai": true, "claude": true}});
        if let (Some(o), Some(x)) = (m.as_object_mut(), extra.as_object()) { for (k, v) in x { o.insert(k.clone(), v.clone()); } }
        Routing::fold(&["Morami49".into()], [ev("Morami49", "item.create", None, json!({"id": ROUTING_ID, "type": "setting", "meta": {"routing": m}}))].iter())
    }
    fn answered_line(service: &str, ts: &str) -> Value {
        let mut e = ev("Morami49", "comment", Some(LOG_ID), json!({"ai_call": {"service": service, "outcome": "answered"}}));
        e["ts"] = json!(ts);
        e
    }
    const DEC_2026: i64 = 1_796_200_000_000; // 2026-12-02
    const JAN_2027: i64 = 1_799_000_000_000; // 2027-01-03

    #[test]
    fn ai_free_routes_service_facts_follow_the_terms_read_12_dec() {
        let (groq, workers) = (service("groq").unwrap(), service("workers-ai").unwrap());
        assert!(groq.built && workers.built);
        // Groq: no training; ZDR switched on and trusted (435c b), so not kept; US only
        assert!(!groq.learns && !groq.keeps && !groq.uk_eu, "{}", groq.source);
        // Workers AI: no training, zero data retention for standard inference; no UK/EU promise
        assert!(!workers.learns && !workers.keeps && !workers.uk_eu, "{}", workers.source);
        for c in [DataClass::NodachWork, DataClass::Business, DataClass::Personal] { assert!(allowed(c, groq).is_ok(), "{c:?}"); }
        for c in [DataClass::Public, DataClass::NodachWork, DataClass::Business, DataClass::Personal] { assert!(allowed(c, workers).is_ok(), "{c:?}"); }
        assert!(allowed(DataClass::Special, workers).is_err() && allowed(DataClass::Special, groq).is_err(), "special stays with our own server");
        assert!(groq.monthly_cap > 0 && workers.monthly_cap > 0, "free services are capped by default");
    }

    #[test]
    fn ai_free_routes_are_off_until_switched_on_then_routine_goes_to_them_before_gemini() {
        // defaults: nothing changes for anyone until the owner switches them on
        let d = Routing::default();
        assert!(!d.on.contains("groq") && !d.on.contains("workers-ai"));
        assert_eq!(d.route(TaskKind::Routine, DataClass::Public, None).unwrap().iter().map(|(s, _)| s.id).collect::<Vec<_>>(), ["gemini"]);
        let r = free_on(json!({}));
        let ids = |c| r.route(TaskKind::Routine, c, None).unwrap().iter().map(|(s, _)| s.id).collect::<Vec<_>>();
        assert_eq!(ids(DataClass::Public), ["workers-ai", "groq", "gemini", "claude"], "free routes first");
        assert_eq!(ids(DataClass::NodachWork), ["workers-ai", "groq", "claude"], "Gemini learns, so it's skipped");
        assert_eq!(ids(DataClass::Personal), ["workers-ai", "groq"], "only services that neither learn nor keep");
        assert!(r.route(TaskKind::Routine, DataClass::Special, None).is_err());
        assert_eq!(r.route(TaskKind::Judgment, DataClass::NodachWork, None).unwrap()[0].0.id, "claude", "judgment work is unchanged");
    }

    #[test]
    fn ai_free_routes_adapters_send_openai_chat_and_read_tokens() {
        let (groq, workers) = (service("groq").unwrap(), service("workers-ai").unwrap());
        let (url, h, body) = request(groq, "openai/gpt-oss-20b", "gsk", "", "hi");
        assert_eq!(url, "https://api.groq.com/openai/v1/chat/completions");
        assert!(h.contains(&("authorization", "Bearer gsk".to_string())));
        let b: Value = serde_json::from_str(&body).unwrap();
        assert_eq!((b["model"].as_str(), b["messages"][0]["content"].as_str()), (Some("openai/gpt-oss-20b"), Some("hi")));
        let (url, _, body) = request(workers, "@cf/openai/gpt-oss-20b", "cf", "acct123", "hi");
        assert_eq!(url, "https://api.cloudflare.com/client/v4/accounts/acct123/ai/v1/chat/completions");
        assert!(body.contains("@cf/openai/gpt-oss-20b"), "the model goes in the body, never the URL");
        assert_eq!(parse(groq, 200, &chat_ok(50).1).unwrap(), ("sorted".to_string(), 50, 3));
        assert_eq!(parse(workers, 429, &json!({"errors": [{"message": "daily free allocation used"}]})).unwrap_err(), (429, "daily free allocation used".to_string()));
        // model names with paths are allowed; climbing out of one isn't
        assert!(model_ok("@cf/openai/gpt-oss-20b") && model_ok("openai/gpt-oss-20b") && !model_ok("../../x") && !model_ok("a b"));
    }

    #[test]
    fn ai_free_routes_answered_call_logs_and_lands_usage_like_slice_1() {
        let mut r = free_on(json!({}));
        let m = Mock::new(vec![chat_ok(60)]);
        let mut a = ask("routine", "personal", "Sort PS-1: Flat 2, 1 High St").unwrap();
        a.items = vec!["PS-1".into()];
        a.brief = Some("BRIEF-261211-free-routes".into());
        let o = block(run(&m, &mut r, a));
        let ans = o.answer.unwrap();
        assert_eq!((ans.service.as_str(), ans.model.as_str()), ("workers-ai", "@cf/openai/gpt-oss-20b"));
        assert_eq!(m.sent.borrow()[0], "https://api.cloudflare.com/client/v4/accounts/acct123/ai/v1/chat/completions");
        assert_eq!(o.writes[0].2["ai_call"]["service"], "workers-ai");
        assert!(!o.writes[0].2.to_string().contains("High St"), "never the prompt");
        assert_eq!(o.writes[1].2, json!({"usage": {"tokens": 63, "model": "@cf/openai/gpt-oss-20b", "source": "measured"}}));
        assert_eq!(r.used_now("workers-ai"), 1, "the call counts against the cap at once");
    }

    #[test]
    fn ai_free_routes_monthly_cap_is_enforced_from_the_log() {
        // three answered Workers AI calls this month, one last month; caps: Workers AI 3, Groq 1
        let mut evs = vec![ev("Morami49", "item.create", None, json!({"id": ROUTING_ID, "type": "setting",
            "meta": {"routing": {"switches": {"gemini": true, "groq": true, "workers-ai": true}, "caps": {"workers-ai": 3, "groq": 1}}}}))];
        for ts in ["2026-11-30T23:00:00.000Z", "2026-12-01T09:00:00.000Z", "2026-12-05T09:00:00.000Z", "2026-12-11T09:00:00.000Z"] {
            evs.push(answered_line("workers-ai", ts));
        }
        let r = Routing::fold(&["Morami49".into()], evs.iter()).at(DEC_2026);
        assert_eq!((r.month.as_str(), r.used_now("workers-ai"), r.cap(service("workers-ai").unwrap())), ("2026-12", 3, 3));
        assert_eq!(r.route(TaskKind::Routine, DataClass::Public, None).unwrap()[0].0.id, "groq", "Workers AI at its cap is skipped");
        assert_eq!(r.route(TaskKind::Routine, DataClass::Personal, None).unwrap()[0].0.id, "groq", "personal data moves on to Groq");
        // with Groq denied too, the refusal names the spent cap
        let mut only_workers = r.clone();
        only_workers.on.remove("groq");
        let e = only_workers.route(TaskKind::Routine, DataClass::Personal, None).unwrap_err();
        assert!(e.contains("used its 3 free calls this month"), "{e}");
        // a new month starts from nothing
        assert_eq!(r.clone().at(JAN_2027).used_now("workers-ai"), 0);
        // within one run: Groq's cap of 1 is spent by the first call, so the next goes on to Gemini
        let mut r = r;
        let m = Mock::new(vec![chat_ok(10), gemini_ok()]);
        assert_eq!(block(run(&m, &mut r, ask("routine", "public", "x").unwrap())).answer.unwrap().service, "groq");
        assert_eq!(block(run(&m, &mut r, ask("routine", "public", "y").unwrap())).answer.unwrap().service, "gemini");
    }

    #[test]
    fn ai_free_routes_caps_cant_pass_the_free_tier_and_missing_keys_are_skipped() {
        let r = free_on(json!({"caps": {"groq": 999_999}}));
        assert!(r.findings[0].contains("at most 20000"), "{:?}", r.findings);
        assert!(!r.on.contains("groq"), "a refused version changes nothing");
        let r = free_on(json!({"caps": {"claude": 10}}));
        assert!(r.findings[0].contains("no free-tier cap"), "{:?}", r.findings);
        // no account id: Workers AI is skipped with the reason and the call goes on to Groq
        let mut r = free_on(json!({}));
        let mut m = Mock::new(vec![chat_ok(5)]);
        m.secrets = vec!["WORKERS_AI", "GROQ"];
        let o = block(run(&m, &mut r, ask("routine", "public", "x").unwrap()));
        assert_eq!(o.answer.unwrap().service, "groq");
        assert_eq!(m.sent.borrow().len(), 1, "nothing was sent to Workers AI");
        // no keys at all: personal data has nowhere left to go, and says why
        let mut m = Mock::new(vec![]);
        m.secrets = vec![];
        let e = block(run(&m, &mut r, ask("routine", "personal", "x").unwrap())).answer.unwrap_err();
        assert!(e.contains("the hub has no secret NODE_SECRET_"), "{e}");
    }

    // ------------------------------------------------------------ F-wh-261213-provider-drift (478b c)
    #[test]
    fn ai_model_port_logs_tried_routes() {
        // 13 Dec: Workers AI answered 410 (deprecated model), the call went on to Groq, and nothing on the log said so
        let mut r = free_on(json!({}));
        let gone = (410, json!({"errors": [{"message": "AiError: Model has been deprecated: @cf/meta/llama-3.1-8b-instruct-fp8"}]}));
        let m = Mock::new(vec![gone, chat_ok(93)]);
        let o = block(run(&m, &mut r, ask("routine", "public", "secret prompt words").unwrap()));
        assert_eq!(o.answer.unwrap().service, "groq");
        let line = &o.writes[0].2["ai_call"];
        assert_eq!((line["service"].as_str(), line["outcome"].as_str()), (Some("groq"), Some("answered")));
        let t = line["tried"].as_array().unwrap();
        assert_eq!(t.len(), 1, "a 410 isn't retried, so one entry");
        assert_eq!((t[0]["service"].as_str(), t[0]["status"].as_u64()), (Some("workers-ai"), Some(410)));
        assert!(t[0]["why"].as_str().unwrap().contains("deprecated"));
        assert!(!o.writes[0].2.to_string().contains("secret prompt words"), "never the prompt");
        // a missing key shows too, and a clean first answer adds no 'tried' at all
        let mut m = Mock::new(vec![chat_ok(5)]);
        m.secrets = vec!["GROQ", "WORKERS_AI"];
        let o = block(run(&m, &mut free_on(json!({})), ask("routine", "public", "x").unwrap()));
        assert_eq!(o.writes[0].2["ai_call"]["tried"][0]["why"], "no secret NODE_SECRET_WORKERS_AI_ACCOUNT");
        let m = Mock::new(vec![chat_ok(5)]);
        let o = block(run(&m, &mut free_on(json!({})), ask("routine", "public", "x").unwrap()));
        assert!(o.writes[0].2["ai_call"].get("tried").is_none());
        // a busy service retried once leaves one entry with its last status, and a failed call lists everything
        let mut m = Mock::new(vec![(429, json!({"error": {"message": "busy"}})), (503, json!({})), (400, json!({"error": {"message": "bad"}}))]);
        m.secrets = vec!["WORKERS_AI", "WORKERS_AI_ACCOUNT", "GROQ"];
        let mut only = free_on(json!({"switches": {"workers-ai": true, "groq": true, "gemini": false, "claude": false}}));
        let o = block(run(&m, &mut only, ask("routine", "public", "x").unwrap()));
        let t = o.writes[0].2["ai_call"]["tried"].as_array().unwrap().clone();
        assert_eq!(o.writes[0].2["ai_call"]["outcome"], "failed");
        assert_eq!(t.iter().map(|x| (x["service"].as_str().unwrap(), x["status"].as_u64().unwrap())).collect::<Vec<_>>(), [("workers-ai", 503), ("groq", 400)]);
    }
}
