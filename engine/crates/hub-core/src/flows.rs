//! Runnable flows (D-174 C2, Q30 A): steps wired on the Studio canvas, run by the hub itself.
//!
//! The canvas records a flow as Studio events (item null, so item histories stay clean):
//!   flow.node {board, id, step, title, config, x, y, deleted?}   latest event per id wins
//!   flow.wire {board, id, from, to, deleted?}                    latest event per id wins
//! The hub reads those from its own record (never from the browser), plans the steps reachable
//! from the one you pressed Run on, and runs them in order. Each step gets the items its inputs
//! produced. Everything here is pure (no network, clock or secrets) so every rule is tested;
//! the node (hub/src/lib.rs) does the fetching, the AI calls and the writes.
//!
//! Steps: fetch (GET a URL, take a list), filter (keep items meeting every condition), calc (set a
//! field from two values), ai (ask a model per item, store its answer), post (comment each item on
//! a Studio item, e.g. the Income lobby). No step can run code it was sent: conditions and sums are
//! data, not scripts, so a shared flow cannot do anything its steps don't name.

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

pub const STEPS: [&str; 7] = ["fetch", "filter", "calc", "ai", "post", "person", "approval"];
/// BQ-connector-flows slice 2 (446c a): steps a person does. The run pauses there until they answer.
pub const HOLD_STEPS: [&str; 2] = ["person", "approval"];
/// The most items an ask holds for the steps after it.
pub const HOLD_ITEMS: usize = 50;

/// BQ-connector-flows (442a a): the shape of a flow.node or flow.wire event an agent writes through the connector, so a
/// map an agent draws is one the hub can run. Err says what's wrong. Studio's canvas writes the same shapes.
pub fn check_event(kind: &str, body: &Value) -> Result<(), String> {
    let ok_id = |v: &str| !v.is_empty() && v.len() <= 60 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    let field = |k: &str| body.get(k).and_then(Value::as_str).unwrap_or("");
    let board = body.get("board").and_then(Value::as_str).unwrap_or("main");
    if !ok_id(board) { return Err("board is letters, digits, '-' and '_' (60 at most)".into()); }
    if !ok_id(field("id")) { return Err(format!("{kind} needs an id of letters, digits, '-' and '_' (60 at most)")); }
    if body.get("deleted").and_then(Value::as_bool) == Some(true) { return Ok(()); }
    match kind {
        "flow.node" => {
            if !STEPS.contains(&field("step")) { return Err(format!("step must be one of {STEPS:?}")); }
            if field("title").chars().count() > 120 { return Err("a step's title is 120 characters at most".into()); }
            match body.get("config") {
                None => {}
                Some(c) if c.is_object() && c.to_string().len() <= 8_000 => {}
                Some(_) => return Err("config is an object of at most 8,000 bytes".into()),
            }
            for k in ["x", "y"] { if body.get(k).is_some_and(|v| !v.is_number()) { return Err(format!("{k} is a number")); } }
            // the one step model (447a a): optional overrides, each from its fixed list
            let c = body.get("config").cloned().unwrap_or(Value::Null);
            for (k, allowed) in [("acts", &ACTS[..]), ("where", &WHERE[..]), ("type", &STEP_TYPES[..])] {
                if let Some(v) = c.get(k) {
                    if !v.as_str().is_some_and(|v| allowed.contains(&v)) { return Err(format!("config.{k} must be one of {allowed:?}")); }
                }
            }
            if let Some(v) = c.get("carry_on") {
                if !v.as_str().is_some_and(|v| v == "auto" || v == "manual") { return Err("config.carry_on is auto or manual".into()); }
            }
            Ok(())
        }
        "flow.wire" => {
            let (from, to) = (field("from"), field("to"));
            if !ok_id(from) || !ok_id(to) { return Err("a wire needs from and to: the ids of two steps".into()); }
            if from == to { return Err("a wire can't join a step to itself".into()); }
            Ok(())
        }
        _ => Err(format!("{kind} isn't a flow event")),
    }
}
pub const MAX_STEPS: usize = 20;
pub const MAX_ITEMS: usize = 500;

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: String,
    pub step: String,
    pub title: String,
    pub config: Value,
}

#[derive(Default, Debug)]
pub struct Flow {
    pub nodes: BTreeMap<String, Node>,
    /// (from, to), in the order the wires were drawn
    pub wires: Vec<(String, String)>,
}

/// Fold the canvas's flow events (Studio event objects, oldest first) into the current flow on `board`.
pub fn fold<'a>(events: impl IntoIterator<Item = &'a Value>, board: &str) -> Flow {
    let mut nodes: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    let mut wires: BTreeMap<String, (usize, Map<String, Value>)> = BTreeMap::new();
    let mut n = 0;
    for e in events {
        let kind = e.get("kind").and_then(Value::as_str).unwrap_or("");
        if e.get("branch").and_then(Value::as_str).is_some_and(|b| b != "main") {
            continue;
        }
        let Some(b) = e.get("body").and_then(Value::as_object) else { continue };
        if b.get("board").and_then(Value::as_str).unwrap_or("main") != board {
            continue;
        }
        let Some(id) = b.get("id").and_then(Value::as_str) else { continue };
        let target = match kind {
            "flow.node" => nodes.entry(id.to_string()).or_default(),
            "flow.wire" => { n += 1; &mut wires.entry(id.to_string()).or_insert((n, Map::new())).1 }
            _ => continue,
        };
        for (k, v) in b {
            target.insert(k.clone(), v.clone());
        }
    }
    let alive = |m: &Map<String, Value>| !m.get("deleted").and_then(Value::as_bool).unwrap_or(false);
    let mut f = Flow::default();
    for (id, m) in nodes.into_iter().filter(|(_, m)| alive(m)) {
        let step = m.get("step").and_then(Value::as_str).unwrap_or("").to_string();
        if !STEPS.contains(&step.as_str()) {
            continue;
        }
        f.nodes.insert(id.clone(), Node { id, step, title: m.get("title").and_then(Value::as_str).unwrap_or("").to_string(),
            config: m.get("config").cloned().unwrap_or(json!({})) });
    }
    let mut ws: Vec<_> = wires.into_values().filter(|(_, m)| alive(m)).collect();
    ws.sort_by_key(|(i, _)| *i);
    for (_, m) in ws {
        if let (Some(a), Some(b)) = (m.get("from").and_then(Value::as_str), m.get("to").and_then(Value::as_str)) {
            if a != b && f.nodes.contains_key(a) && f.nodes.contains_key(b) && !f.wires.iter().any(|(x, y)| x == a && y == b) {
                f.wires.push((a.to_string(), b.to_string()));
            }
        }
    }
    f
}

/// The steps reachable from `start`, each after all of its reachable inputs. Refuses loops and huge flows.
pub fn plan(f: &Flow, start: &str) -> Result<Vec<String>, String> {
    if !f.nodes.contains_key(start) {
        return Err(format!("{start} isn't a step on this board"));
    }
    let mut reach = HashSet::from([start.to_string()]);
    let mut q = VecDeque::from([start.to_string()]);
    while let Some(x) = q.pop_front() {
        for (a, b) in &f.wires {
            if a == &x && reach.insert(b.clone()) {
                q.push_back(b.clone());
            }
        }
    }
    if reach.len() > MAX_STEPS {
        return Err(format!("{} steps is more than the {MAX_STEPS} one run may take", reach.len()));
    }
    let mut indeg: HashMap<&str, usize> = reach.iter().map(|x| (x.as_str(), 0)).collect();
    for (a, b) in &f.wires {
        if reach.contains(a) && reach.contains(b) {
            *indeg.get_mut(b.as_str()).unwrap() += 1;
        }
    }
    let mut ready: Vec<&str> = vec![start];
    if indeg[start] != 0 {
        return Err("the flow loops back to its first step".into());
    }
    let mut out = vec![];
    while let Some(x) = ready.pop() {
        out.push(x.to_string());
        for (a, b) in &f.wires {
            if a == x && reach.contains(b) {
                let d = indeg.get_mut(b.as_str()).unwrap();
                *d -= 1;
                if *d == 0 {
                    ready.push(b);
                }
            }
        }
    }
    if out.len() != reach.len() {
        return Err("the flow has a loop; a step can't wait for itself".into());
    }
    Ok(out)
}

/// Steps wired into `id`, in drawing order.
pub fn inputs_of(f: &Flow, id: &str) -> Vec<String> {
    f.wires.iter().filter(|(_, b)| b == id).map(|(a, _)| a.clone()).collect()
}

/// `a.b.0.c` into a JSON value; Null when missing. An empty path is the value itself.
pub fn get_path(v: &Value, path: &str) -> Value {
    let mut cur = v;
    for part in path.split('.').filter(|p| !p.is_empty()) {
        cur = match cur {
            Value::Object(m) => match m.get(part) { Some(x) => x, None => return Value::Null },
            Value::Array(a) => match part.parse::<usize>().ok().and_then(|i| a.get(i)) { Some(x) => x, None => return Value::Null },
            _ => return Value::Null,
        };
    }
    cur.clone()
}

/// A fetched body (or anything) as a list of items, capped at MAX_ITEMS.
pub fn as_items(v: Value, list_path: &str) -> Vec<Value> {
    match get_path(&v, list_path) {
        Value::Array(a) => a.into_iter().take(MAX_ITEMS).collect(),
        Value::Null => vec![],
        x => vec![x],
    }
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().trim_start_matches('£').replace(',', "").parse().ok(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        x => x.to_string(),
    }
}

/// One condition `{field, op, value}`. ops: exists, missing, =, !=, >, >=, <, <=, contains, not_contains (case-insensitive).
pub fn holds(item: &Value, cond: &Value) -> Result<bool, String> {
    let field = cond.get("field").and_then(Value::as_str).ok_or("a condition needs a field")?;
    let op = cond.get("op").and_then(Value::as_str).unwrap_or("exists");
    let have = get_path(item, field);
    let want = cond.get("value").cloned().unwrap_or(Value::Null);
    let present = !matches!(have, Value::Null) && !(have.is_string() && have.as_str() == Some(""));
    Ok(match op {
        "exists" => present,
        "missing" => !present,
        "=" | "!=" => {
            let eq = match (num(&have), num(&want)) {
                (Some(a), Some(b)) if !have.is_string() || !want.is_string() => (a - b).abs() < 1e-9,
                _ => text(&have).eq_ignore_ascii_case(&text(&want)),
            };
            if op == "=" { eq } else { !eq }
        }
        ">" | ">=" | "<" | "<=" => match (num(&have), num(&want)) {
            (Some(a), Some(b)) => match op { ">" => a > b, ">=" => a >= b, "<" => a < b, _ => a <= b },
            _ => false,
        },
        "contains" | "not_contains" => {
            let c = text(&have).to_lowercase().contains(&text(&want).to_lowercase());
            if op == "contains" { c } else { !c }
        }
        other => return Err(format!("unknown condition {other:?}")),
    })
}

/// Keep the items meeting every condition in `config.all` (and none in `config.none`).
pub fn filter(items: Vec<Value>, config: &Value) -> Result<Vec<Value>, String> {
    let all: Vec<Value> = config.get("all").and_then(Value::as_array).cloned().unwrap_or_default();
    let none: Vec<Value> = config.get("none").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut out = vec![];
    for it in items {
        let mut keep = true;
        for c in &all { if !holds(&it, c)? { keep = false; break; } }
        if keep { for c in &none { if holds(&it, c)? { keep = false; break; } } }
        if keep { out.push(it); }
    }
    Ok(out)
}

/// `config.sets`: [{set, a, op, b, round?}]. a and b are field paths or numbers; op is + - * / max min.
/// A sum that can't be made (missing field, divide by zero) sets null rather than guessing.
pub fn calc(items: Vec<Value>, config: &Value) -> Result<Vec<Value>, String> {
    let sets: Vec<Value> = config.get("sets").and_then(Value::as_array).cloned().unwrap_or_default();
    let operand = |it: &Value, x: &Value| -> Option<f64> {
        match x { Value::String(s) => num(&get_path(it, s)).or_else(|| s.parse().ok()), v => num(v) }
    };
    items.into_iter().map(|mut it| {
        for s in &sets {
            let set = s.get("set").and_then(Value::as_str).ok_or("a sum needs a field to set")?;
            let a = operand(&it, s.get("a").unwrap_or(&Value::Null));
            let b = operand(&it, s.get("b").unwrap_or(&json!(0)));
            let op = s.get("op").and_then(Value::as_str).unwrap_or("+");
            let r = match (a, b) {
                (Some(a), Some(b)) => match op {
                    "+" => Some(a + b), "-" => Some(a - b), "*" => Some(a * b),
                    "/" => (b != 0.0).then(|| a / b), "max" => Some(a.max(b)), "min" => Some(a.min(b)),
                    o => return Err(format!("unknown sum {o:?}")),
                },
                _ => None,
            };
            let places = s.get("round").and_then(Value::as_u64).unwrap_or(2).min(6) as i32;
            let r = r.map(|x| { let p = 10f64.powi(places); (x * p).round() / p });
            if let Value::Object(m) = &mut it {
                m.insert(set.to_string(), r.map(|x| json!(x)).unwrap_or(Value::Null));
            }
        }
        Ok(it)
    }).collect()
}

/// `{{field}}` / `{{a.b}}` from the item; missing fields render empty.
pub fn render(template: &str, item: &Value) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(i) = rest.find("{{") {
        out.push_str(&rest[..i]);
        match rest[i + 2..].find("}}") {
            Some(j) => { out.push_str(&text(&get_path(item, rest[i + 2..i + 2 + j].trim()))); rest = &rest[i + 4 + j..]; }
            None => { out.push_str(&rest[i..]); rest = ""; }
        }
    }
    out.push_str(rest);
    out
}

/// An Ask AI step may name private values to use in its prompt (18 Nov): `vars: {"home": "HOME_AREA"}` reads
/// HOME_AREA from the run owner's vault (V1 d) and renders it as `{{vars.home}}`. The value is used for the prompt only and
/// never written into the items, the run record or the template, so a personal detail stays out of shared data.
pub fn with_vars(item: &Value, vars: &serde_json::Map<String, Value>) -> Value {
    let mut view = item.clone();
    if let Some(m) = view.as_object_mut() { m.insert("vars".into(), Value::Object(vars.clone())); }
    view
}

/// Secrets a step may name: letters, digits and _, read from the hub's `NODE_SECRET_<NAME>` secrets.
/// Anything else is refused, so a flow can never read the hub's own secrets.
pub fn secret_var(name: &str) -> Option<String> {
    let n = name.trim().to_ascii_uppercase();
    (!n.is_empty() && n.len() <= 40 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')).then(|| format!("NODE_SECRET_{n}"))
}

/// Only https, and never the hub's own hosts (a flow can't call its own API with someone else's rights).
/// The hub answers on its workers.dev addresses and on nodach.com and every subdomain (studio., staging., …).
/// Whether an AI step should wait and try again (then the lighter model) after this answer status.
/// Busy or briefly unreachable models: 429, 500 and 502-504, Cloudflare's 520-524 (524 = the origin took too long, seen on the
/// 21 Nov 18:00 job flow), Google's 529 overload, 408, and 0 for a network error before any status. Anything else
/// (400 bad request, 401/403 key, 404 model) is a real fault and stops the flow at once.
pub fn ai_retryable(status: u16) -> bool {
    matches!(status, 0 | 408 | 429 | 500 | 502..=504 | 520..=524 | 529)
}

pub fn url_allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
    let host = host.split(':').next().unwrap_or("").trim_end_matches('.');
    let own = host.ends_with(".workers.dev") || host == "nodach.com" || host.ends_with(".nodach.com");
    !host.is_empty() && !rest.split(['/', '?', '#']).next().unwrap_or("").contains('@') && !own && host != "localhost" && !host.starts_with("127.")
}

pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        o.push(T[(n >> 18) as usize & 63] as char);
        o.push(T[(n >> 12) as usize & 63] as char);
        o.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        o.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    o
}

/// The flow runner's signing seed, derived from a hub secret with its own label.
pub fn runner_seed(secret: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"nodach-flow-runner-v1\0");
    h.update(secret.trim().as_bytes());
    h.finalize().into()
}

/// A short look at a step's output for the run record: the first few items, long text trimmed.
pub fn sample(items: &[Value], n: usize) -> Value {
    fn trim(v: &Value) -> Value {
        match v {
            Value::String(s) if s.chars().count() > 160 => json!(format!("{}…", s.chars().take(160).collect::<String>())),
            Value::Object(m) => Value::Object(m.iter().take(24).map(|(k, v)| (k.clone(), trim(v))).collect()),
            Value::Array(a) => Value::Array(a.iter().take(5).map(trim).collect()),
            x => x.clone(),
        }
    }
    Value::Array(items.iter().take(n).map(trim).collect())
}

// ------------------------------------------------------------------ schedules (S3, Q32: executive call)
// A start step (one with nothing wired into it) may carry `schedule`: UK hours, e.g. [7, 18] or "7, 18".
// The hub wakes hourly; each due start runs once per slot (UK date + hour). The slot is written into the run
// record, so "already ran this hour" is read from history, never from hidden state.

/// Days since 1970-01-01 → (year, month, day). (Howard Hinnant's civil_from_days.)
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}
/// (year, month, day) → days since 1970-01-01.
fn days_from(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}
/// Last Sunday of a 31-day month, as days since 1970-01-01 (1970-01-01 was a Thursday).
fn last_sunday(y: i64, m: u32) -> i64 {
    let d = days_from(y, m, 31);
    d - (d + 4).rem_euclid(7)
}
/// UK hour and slot ("YYYY-MM-DDTHH", UK time) for a UTC instant in ms. British Summer Time runs from
/// 01:00 UTC on the last Sunday of March to 01:00 UTC on the last Sunday of October.
pub fn uk_slot(ms: i64) -> (u32, String) {
    let hour_ms = 3_600_000;
    let (y, _, _) = civil(ms.div_euclid(86_400_000));
    let start = last_sunday(y, 3) * 86_400_000 + hour_ms;
    let end = last_sunday(y, 10) * 86_400_000 + hour_ms;
    let local = if (start..end).contains(&ms) { ms + hour_ms } else { ms };
    let days = local.div_euclid(86_400_000);
    let h = (local.rem_euclid(86_400_000) / hour_ms) as u32;
    let (y, m, d) = civil(days);
    (h, format!("{y:04}-{m:02}-{d:02}T{h:02}"))
}

/// The UK hours in a step's `schedule` (numbers or "7, 18"); out-of-range values are dropped.
pub fn schedule_hours(config: &Value) -> Vec<u32> {
    let raw: Vec<Value> = match config.get("schedule") {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::String(s)) => s.split([',', ' ']).filter(|t| !t.is_empty()).map(|t| json!(t)).collect(),
        Some(Value::Number(n)) => vec![Value::Number(n.clone())],
        _ => vec![],
    };
    let mut hs: Vec<u32> = raw.iter().filter_map(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())))
        .filter(|h| *h < 24).map(|h| h as u32).collect();
    hs.sort_unstable();
    hs.dedup();
    hs
}

/// Boards that have flow steps, in first-seen order.
pub fn boards<'a>(events: impl IntoIterator<Item = &'a Value>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for e in events {
        if e.get("kind").and_then(Value::as_str) != Some("flow.node") { continue; }
        let b = e.pointer("/body/board").and_then(Value::as_str).unwrap_or("main").to_string();
        if !out.contains(&b) { out.push(b); }
    }
    out
}

/// (board, start step, slot) for every scheduled start that is due at `now_ms` and hasn't run in this slot.
pub fn due(events: &[Value], now_ms: i64) -> Vec<(String, String, String)> {
    let (hour, slot) = uk_slot(now_ms);
    let ran = |board: &str, start: &str| events.iter().any(|e| e.get("kind").and_then(Value::as_str) == Some("flow.run")
        && e.pointer("/body/slot").and_then(Value::as_str) == Some(slot.as_str())
        && e.pointer("/body/start").and_then(Value::as_str) == Some(start)
        && e.pointer("/body/board").and_then(Value::as_str).unwrap_or("main") == board);
    let mut out = vec![];
    for board in boards(events) {
        let f = fold(events, &board);
        for (id, n) in &f.nodes {
            if inputs_of(&f, id).is_empty() && schedule_hours(&n.config).contains(&hour) && !ran(&board, id) {
                out.push((board.clone(), id.clone(), slot.clone()));
            }
        }
    }
    out
}

/// Keys already posted to `item` by a post step with "only new" on (comments carry `key`).
pub fn posted_keys<'a>(events: impl IntoIterator<Item = &'a Value>, item: &str) -> std::collections::HashSet<String> {
    events.into_iter()
        .filter(|e| e.get("kind").and_then(Value::as_str) == Some("comment") && e.get("item").and_then(Value::as_str) == Some(item))
        .filter_map(|e| e.pointer("/body/key").and_then(Value::as_str).map(str::to_string))
        .collect()
}

// ------------------------------------------------------------------ person and approval steps (BQ-connector-flows, 446c a)
// A run that reaches a person or approval step opens an ask item for that person (ASK-<board>-<step>-<n>) holding the
// items that reached it, and pauses. Marking the ask agreed or done lets the next run from that step go on with the
// stored items. An approval needs an owner (or the named person); a person step needs the named person (or an owner).
// Challenging the ask stops the flow there. Once an ask has let a run through, the runner closes it, so the next run
// that reaches the step asks again.

/// What a person or approval step does in this run.
#[derive(Debug, PartialEq)]
pub enum Hold {
    /// Open this ask (item.create body) and pause.
    Ask { id: String, body: Value },
    /// The ask is still open: pause, don't ask again.
    Wait { id: String, who: String },
    /// Answered yes: go on with these items, then close the ask.
    Pass { id: String, items: Vec<Value>, by: String },
    /// Answered no: the step fails with this reason.
    No { id: String, why: String },
}

fn ask_prefix(board: &str, step: &str) -> String { format!("ASK-{board}-{step}-") }

/// Which asks a hold reads and writes (BQ-rehearsal-mode slice 2). Each kind has its own ask ids, so a pretend ask
/// never lets a real run through, and a real ask never answers a rehearsal.
#[derive(Clone, Debug, PartialEq)]
pub enum AskKind {
    /// A real run's person or approval step: ASK-<board>-<step>-<n>.
    Real,
    /// A rehearsal step the person plays themselves: ASK-<board>-<step>-r<n>, marked pretend. `player` is the login
    /// that started the rehearsal (the hourly carry-on goes on as them).
    Rehearsal { player: String },
    /// "Go for real, step by step": before a step acts outside Nodach, an owner agrees: ASK-<board>-<step>-go<n>.
    /// `would` is what the last rehearsal said this step would do.
    Go { would: String },
}

impl AskKind {
    pub fn tag(&self) -> &'static str { match self { Self::Real => "", Self::Rehearsal { .. } => "r", Self::Go { .. } => "go" } }
}

/// Decide a person or approval step from the record. `is_owner` says whether a login is a hub owner.
pub fn hold<'a>(events: impl IntoIterator<Item = &'a Value>, is_owner: &dyn Fn(&str) -> bool, board: &str, node: &Node, input: &[Value]) -> Hold {
    hold_as(events, is_owner, board, node, input, &AskKind::Real)
}

/// `hold`, for any kind of ask (BQ-rehearsal-mode slice 2).
pub fn hold_as<'a>(events: impl IntoIterator<Item = &'a Value>, is_owner: &dyn Fn(&str) -> bool, board: &str, node: &Node, input: &[Value], kind: &AskKind) -> Hold {
    let prefix = format!("{}{}", ask_prefix(board, &node.id), kind.tag());
    let who = node.config.get("who").and_then(Value::as_str).unwrap_or("").trim().to_string();
    // latest ask for this step: (n, items, status, status author)
    let mut asks: BTreeMap<u32, (Vec<Value>, String, String)> = BTreeMap::new();
    for e in events {
        if e.get("branch").and_then(Value::as_str).is_some_and(|b| b != "main") { continue; }
        let kind = e.get("kind").and_then(Value::as_str).unwrap_or("");
        let b = e.get("body").cloned().unwrap_or(Value::Null);
        let id = if kind == "item.create" { b.get("id").and_then(Value::as_str).unwrap_or("") } else { e.get("item").and_then(Value::as_str).unwrap_or("") };
        let Some(n) = id.strip_prefix(&prefix).and_then(|n| n.parse::<u32>().ok()) else { continue };
        match kind {
            "item.create" => {
                if asks.contains_key(&n) { continue; }  // the first create wins (F-19)
                let items = b.pointer("/meta/ask/items").and_then(Value::as_array).cloned().unwrap_or_default();
                asks.insert(n, (items, "open".into(), String::new()));
            }
            "status" => if let Some(a) = asks.get_mut(&n) {
                let author = e.pointer("/author/id").and_then(Value::as_str).unwrap_or("");
                a.1 = b.get("status").and_then(Value::as_str).unwrap_or("").to_string();
                a.2 = author.strip_prefix("github:").map(str::to_string).unwrap_or_else(|| author.to_string());
            },
            _ => {}
        }
    }
    let next = asks.keys().next_back().map_or(1, |n| n + 1);
    let new_ask = |n: u32| {
        let id = format!("{prefix}{n}");
        let items: Vec<Value> = input.iter().take(HOLD_ITEMS).cloned().collect();
        let whom = if who.is_empty() { if node.step == "approval" { "a hub owner".to_string() } else { "anyone who can write here".to_string() } } else { who.clone() };
        let ask = node.config.get("ask").and_then(Value::as_str).unwrap_or("").trim();
        let title = if ask.is_empty() { format!("{}: {}", if node.step == "approval" { "Approve" } else { "Your step" }, node.title) } else { ask.chars().take(120).collect() };
        let mut model = step_model(node);
        model["handoff"] = json!(format!("the {} item(s) it holds go on to the next step", items.len()));
        let mut body = json!({"id": id, "type": "question", "status": "open", "title": title,
            "body": format!("Flow {board}, step {} ({}), waits for {whom}. Mark this agreed (or done) to let the flow go on with the {} item(s) it holds; challenge it to stop the flow here. Then run the flow from step {} again.",
                            node.id, node.step, items.len(), node.id),
            "meta": {"ask": {"board": board, "step": node.id, "kind": node.step, "who": who, "items": items},
                     // D-studio-interaction-model point 9 (447a a): the one step model every chain shares
                     "step": model}});
        match kind {
            AskKind::Real => {}
            AskKind::Rehearsal { player } => {
                body["title"] = json!(format!("Rehearsal: {}", body["title"].as_str().unwrap_or("")));
                body["body"] = json!(format!("Pretend (rehearsal of flow {board}): step {} is yours to play. Nothing real happens. Mark this agreed (or done) and the rehearsal goes on with the {} item(s) it holds (by itself within the hour, or press Rehearse from here on step {}); challenge it to stop the rehearsal here.",
                                             node.id, items.len(), node.id));
                body["meta"]["ask"]["rehearsal"] = json!(true);
                body["meta"]["ask"]["player"] = json!(player);
                body["meta"]["pretend"] = json!(true);
            }
            AskKind::Go { would } => {
                body["title"] = json!(format!("Go for real? {}", node.title.chars().take(100).collect::<String>()));
                body["body"] = json!(format!("Flow {board}, step {} ({}), run for real step by step. The last rehearsal said this step would {}. Mark this agreed and the step runs for real with the {} item(s) it holds (by itself within the hour, or press Go for real from step {}); challenge it to stop here. Only a hub owner can agree.",
                                             node.id, node.step, if would.is_empty() { "act outside Nodach (no rehearsal yet)" } else { would.as_str() }, items.len(), node.id));
                body["meta"]["ask"]["go"] = json!(true);
                body["meta"]["ask"]["would"] = json!(would);
                body["meta"]["urgent"] = json!(true);
            }
        }
        Hold::Ask { id, body }
    };
    let Some((&n, (items, status, by))) = asks.iter().next_back() else { return new_ask(next) };
    let allowed = |login: &str| {
        let named = !who.is_empty() && login.eq_ignore_ascii_case(&who);
        if matches!(kind, AskKind::Go { .. }) { return is_owner(login); }   // acting outside for real: owners only
        match node.step.as_str() {
            "approval" => is_owner(login) || named,
            _ => is_owner(login) || named || who.is_empty(),
        }
    };
    let id = format!("{prefix}{n}");
    match status.as_str() {
        "closed" => new_ask(next),
        "agreed" | "done" | "approved" if allowed(by) => Hold::Pass { id, items: items.clone(), by: by.clone() },
        "challenged" | "rejected" if allowed(by) => Hold::No { why: format!("{by} said no on {id}"), id },
        _ => Hold::Wait { id, who: if who.is_empty() { "an owner".into() } else { who.clone() } },
    }
}

// ------------------------------------------------------------------ the one step model (D-studio-interaction-model 9, 447a a)
// Every step says who acts, where, its step type and what it hands on, so the chain view and flows read the same thing.
pub const ACTS: [&str; 3] = ["person", "agent", "automation"];
pub const WHERE: [&str; 5] = ["claude.ai", "ChatGPT", "Studio", "GitHub", "other"];
pub const STEP_TYPES: [&str; 5] = ["ask", "thought", "action", "approval", "result"];

/// A step's place in the one step model: its own defaults, then any `acts`, `where` or `type` its config names.
pub fn step_model(node: &Node) -> Value {
    let (acts, typ) = match node.step.as_str() {
        "person" => ("person", "action"),
        "approval" => ("person", "approval"),
        "ai" => ("agent", "action"),
        "post" => ("automation", "result"),
        _ => ("automation", "action"),
    };
    let handoff = match node.step.as_str() {
        "fetch" => "the items it found",
        "filter" => "the items that passed",
        "calc" => "the items, with the new fields",
        "ai" => "the items, each with the model's answer",
        "post" => "comments on a node",
        _ => "the items it holds, once answered",
    };
    let pick = |k: &str, d: &str| node.config.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).unwrap_or(d).to_string();
    json!({"acts": pick("acts", acts), "where": pick("where", "Studio"), "type": pick("type", typ), "handoff": handoff})
}

/// BQ-connector-flows (450c a, 450b a): asks answered yes whose step carries on by itself (the default; config.carry_on
/// "manual" opts out), not yet closed. The hourly wake-up runs each from its step. (board, step) pairs, oldest ask first.
pub fn answered_asks<'a>(events: impl IntoIterator<Item = &'a Value>, is_owner: &dyn Fn(&str) -> bool) -> Vec<(String, String)> {
    let evs: Vec<&Value> = events.into_iter().collect();
    answered_real(&evs, is_owner)
}

/// BQ-rehearsal-mode slice 2: answered pretend asks (rehearsals to go on, as their player) and answered go-asks
/// (real step-by-step runs to go on). (board, step, kind) for the hourly carry-on; each ask's own carry_on rules apply.
pub fn answered_rehearsal_asks<'a>(events: impl IntoIterator<Item = &'a Value>, is_owner: &dyn Fn(&str) -> bool) -> Vec<(String, String, AskKind)> {
    let evs: Vec<&Value> = events.into_iter().collect();
    let mut seen: Vec<(String, String, AskKind)> = vec![];
    for e in &evs {
        if e.get("kind").and_then(Value::as_str) != Some("item.create") { continue; }
        let Some(a) = e.pointer("/body/meta/ask") else { continue };
        let (board, step) = (a.get("board").and_then(Value::as_str).unwrap_or(""), a.get("step").and_then(Value::as_str).unwrap_or(""));
        let kind = if a.get("rehearsal").and_then(Value::as_bool) == Some(true) {
            AskKind::Rehearsal { player: a.get("player").and_then(Value::as_str).unwrap_or("").to_string() }
        } else if a.get("go").and_then(Value::as_bool) == Some(true) {
            AskKind::Go { would: a.get("would").and_then(Value::as_str).unwrap_or("").to_string() }
        } else { continue };
        if board.is_empty() || step.is_empty() { continue; }
        seen.retain(|(b, s, k)| !(b == board && s == step && k.tag() == kind.tag()));   // the latest ask's player and words
        seen.push((board.to_string(), step.to_string(), kind));
    }
    let mut out = vec![];
    for (board, step, kind) in seen {
        let flow = fold(evs.iter().copied(), &board);
        let Some(node) = flow.nodes.get(&step) else { continue };
        // a rehearsal is pretend, so it always goes on once played; a go-ask keeps the step's own carry_on choice
        if matches!(kind, AskKind::Go { .. }) && node.config.get("carry_on").and_then(Value::as_str) == Some("manual") { continue; }
        if matches!(hold_as(evs.iter().copied(), is_owner, &board, node, &[], &kind), Hold::Pass { .. }) { out.push((board, step, kind)); }
    }
    out
}

fn answered_real(evs: &[&Value], is_owner: &dyn Fn(&str) -> bool) -> Vec<(String, String)> {
    let mut seen: Vec<(String, String)> = vec![];
    for e in evs {
        if e.get("kind").and_then(Value::as_str) != Some("item.create") { continue; }
        let Some(a) = e.pointer("/body/meta/ask") else { continue };
        if a.get("rehearsal").is_some() || a.get("go").is_some() { continue; }   // slice 2 asks go on through answered_rehearsal_asks
        let (board, step) = (a.get("board").and_then(Value::as_str).unwrap_or(""), a.get("step").and_then(Value::as_str).unwrap_or(""));
        if board.is_empty() || step.is_empty() || seen.iter().any(|(b, s)| b == board && s == step) { continue; }
        seen.push((board.to_string(), step.to_string()));
    }
    let mut out = vec![];
    for (board, step) in seen {
        let flow = fold(evs.iter().copied(), &board);
        let Some(node) = flow.nodes.get(&step) else { continue };
        // 450b a: carry-on is the default; a step opts out with carry_on "manual"
        if !HOLD_STEPS.contains(&node.step.as_str()) || node.config.get("carry_on").and_then(Value::as_str) == Some("manual") { continue; }
        if matches!(hold(evs.iter().copied(), is_owner, &board, node, &[]), Hold::Pass { .. }) { out.push((board, step)); }
    }
    out
}

// ------------------------------------------------------------------ agent steps (504a a)
// No new step kind (493, 494b): a person step whose step model says `acts: agent` is answered by the agent running
// the flow, as soon as the run reaches it. A run a person or the schedule started still waits there, as for any ask,
// until an agent answers it. Approvals never do this: high-risk steps wait for a person (493a a).

/// Does the agent running this flow answer this step itself?
pub fn agent_answers(node: &Node, by_agent: bool) -> bool {
    by_agent && node.step == "person" && step_model(node)["acts"] == "agent"
}

/// The ask record an agent's step leaves when the agent answers it on the spot: the same ask, marked done by the agent.
pub fn agent_done(mut body: Value, login: &str) -> Value {
    body["status"] = json!("done");
    body["meta"]["ask"]["answered_by"] = json!({"agent": true, "login": login});
    if let Some(t) = body.get("body").and_then(Value::as_str).map(str::to_string) {
        body["body"] = json!(format!("{t} Answered by the agent running the flow ({login}), as it reached this step."));
    }
    body
}

// ------------------------------------------------------------------ rehearsal (BQ-rehearsal-mode slice 1, 441a a)
// A run can start as a rehearsal: a pretend run on production. Steps inside Nodach that only reshape items (filter,
// calc) run as usual. Every step that would act outside Nodach or ask a person (fetch, ai, post, person, approval)
// is played by a stand-in instead: nothing is fetched, no AI service is called, nothing is posted, no ask is opened.
// The stand-in records what would have happened, who would have acted, where and with which tool. The run record
// carries `rehearsal: true` and `pretend: true`, and Studio shows it apart from real runs.

/// Steps a rehearsal hands to a stand-in.
pub const STAND_IN_STEPS: [&str; 5] = ["fetch", "ai", "post", "person", "approval"];

/// The last items a real (not rehearsed) run saw at each step of `board`: its sample, so a rehearsal's fetch can hand
/// later steps something real-shaped without fetching. Step id -> items.
pub fn last_samples<'a>(events: impl IntoIterator<Item = &'a Value>, board: &str) -> HashMap<String, Vec<Value>> {
    let mut out = HashMap::new();
    for e in events {
        if e.get("kind").and_then(Value::as_str) != Some("flow.run") { continue; }
        let b = e.get("body").cloned().unwrap_or(Value::Null);
        if b.get("board").and_then(Value::as_str).unwrap_or("main") != board || b.get("rehearsal").and_then(Value::as_bool) == Some(true) { continue; }
        for st in b.get("steps").and_then(Value::as_array).into_iter().flatten() {
            if let (Some(id), Some(s)) = (st.get("id").and_then(Value::as_str), st.get("sample").and_then(Value::as_array)) {
                if st.get("ok").and_then(Value::as_bool) == Some(true) { out.insert(id.to_string(), s.clone()); }
            }
        }
    }
    out
}

fn host_of(url: &str) -> String {
    url.trim().strip_prefix("https://").or_else(|| url.trim().strip_prefix("http://")).unwrap_or(url)
        .split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("").to_string()
}

/// Play one step as a stand-in. `route` is what the AI port would choose for an ai step (service id and model), or
/// why it would refuse; `last` is the last real run's sample for this step. Returns the items handed on and the
/// stand-in record: {acts, who, where, tool, would}.
pub fn stand_in(node: &Node, input: Vec<Value>, last: Option<Vec<Value>>, route: Result<(String, String), String>) -> (Vec<Value>, Value) {
    let c = &node.config;
    let m = step_model(node);
    let cs = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
    let who_cfg = cs("who");
    let (who, tool, would, items) = match node.step.as_str() {
        "fetch" => {
            let host = host_of(&cs("url"));
            let n = last.as_ref().map(Vec::len).unwrap_or(0);
            let using = if n > 0 { format!("; hands on the last real run's {n} sample item(s)") } else { "; no real run yet, so it hands on nothing".into() };
            ("the hub (automation)".to_string(), host.clone(), format!("fetch a list from {host}{using}"), last.unwrap_or_default())
        }
        "ai" => {
            let max = c.get("max_items").and_then(Value::as_u64).unwrap_or(10) as usize;
            let set = { let s = cs("set"); if s.is_empty() { "ai".to_string() } else { s } };
            let calls = input.len().min(max);
            let (tool, would) = match &route {
                Ok((svc, model)) => (format!("{svc} ({model})"), format!("ask {svc} ({model}) {calls} time(s), one per item, and save each answer as '{set}'")),
                Err(why) => ("no AI service".to_string(), format!("be refused by the AI port: {}", why.chars().take(200).collect::<String>())),
            };
            let items = input.into_iter().enumerate().map(|(i, mut it)| {
                if i < max { if let Some(o) = it.as_object_mut() { o.insert(set.clone(), json!("(rehearsal: no AI call)")); } }
                it
            }).collect();
            ("the AI port (agent)".to_string(), tool, would, items)
        }
        "post" => {
            let item = { let s = cs("item"); if s.is_empty() { "LOBBY-income".to_string() } else { s } };
            let max = c.get("max_items").and_then(Value::as_u64).unwrap_or(30) as usize;
            let first = input.first().map(|it| render(&cs("text"), it)).unwrap_or_default();
            let lines = input.len().min(max);
            let eg = if first.is_empty() { String::new() } else { format!(", the first saying \u{201c}{}\u{201d}", first.chars().take(120).collect::<String>()) };
            ("the hub (automation)".to_string(), "Studio".to_string(), format!("post {lines} line(s) to {item}{eg}"), input)
        }
        _ => {   // person, approval
            let who = if !who_cfg.is_empty() { who_cfg.clone() } else if node.step == "approval" { "any hub owner".into() } else { "anyone who can write here".into() };
            let ask = { let s = cs("ask"); if s.is_empty() { node.title.clone() } else { s } };
            let verb = if node.step == "approval" { "approve" } else if m["acts"] == "agent" { "do (an agent)" } else { "do" };
            (who.clone(), m["where"].as_str().unwrap_or("Studio").to_string(), format!("ask {who} to {verb}: \u{201c}{ask}\u{201d}; a stand-in answered yes"), input)
        }
    };
    (items, json!({"acts": m["acts"], "who": who, "where": m["where"], "tool": tool, "would": would}))
}

/// Does `login` play this step themselves in a rehearsal with "play my steps" on? Person and approval steps meant for
/// them (named, or naming nobody); an agent's step never.
pub fn plays_self(node: &Node, login: &str) -> bool {
    if !HOLD_STEPS.contains(&node.step.as_str()) || step_model(node)["acts"] == "agent" { return false; }
    let who = node.config.get("who").and_then(Value::as_str).unwrap_or("").trim();
    who.is_empty() || who.eq_ignore_ascii_case(login)
}

/// What the latest rehearsal of `board` said each step would do (step id -> words), for the go-asks of a real run.
pub fn last_would<'a>(events: impl IntoIterator<Item = &'a Value>, board: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for e in events {
        if e.get("kind").and_then(Value::as_str) != Some("flow.run") { continue; }
        let b = e.get("body").cloned().unwrap_or(Value::Null);
        if b.get("board").and_then(Value::as_str).unwrap_or("main") != board || b.get("rehearsal").and_then(Value::as_bool) != Some(true) { continue; }
        for st in b.get("steps").and_then(Value::as_array).into_iter().flatten() {
            if let (Some(id), Some(w)) = (st.get("id").and_then(Value::as_str), st.pointer("/stand_in/would").and_then(Value::as_str)) { out.insert(id.to_string(), w.to_string()); }
        }
    }
    out
}

/// Steps a real step-by-step run stops before, for an owner's go (they act outside Nodach).
pub const GO_STEPS: [&str; 3] = ["fetch", "ai", "post"];
