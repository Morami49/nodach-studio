//! Kinds on the record (BQ-kinds-on-record; R-261208-361, 361b a, 397b a, D-ai-infra).
//!
//! A kind is a node `KIND-<name>` (type "kind") whose `meta.kind` says what nodes of that kind hold and may do:
//!   {name, label?, fields: [{key, label?, type, data_class, required?, options?, to?}], statuses?: [..],
//!    actions?: [{id, label?, needs, risk, does: {op, field?, value?, status?, rel?, kind?}}]}
//! A node of the kind is an ordinary node whose `type` is the kind's name, with its values in `meta.fields`.
//!
//! The sealed box (359b a): a kind combines powers the hub already has, never invents new ones.
//!   - field types come from a fixed list (FIELD_TYPES); timing uses the five timing kinds (TIMINGS, RES-stage-cases);
//!   - every field declares its data class (DATA_CLASSES, 397b a): the hub refuses a field without one, and the AI
//!     model port (D-ai-infra) reads it through `data_classes`;
//!   - actions do one thing from a fixed list (OPS) and name the switch they need (roles::SWITCHES) and their risk.
//!     Money verbs join OPS only after #77 and the relays, as hub code.
//!
//! Who may define (361b a): a Nodach-wide kind (no teamspace, or Foundry's) by Foundry owners (the hub's owners or an
//! Owner of FOUNDRY); a teamspace's own kind by holders of its 'change rules' switch there; an agent (the connector, or
//! an agent: login) only while working for an open Brief.
//!
//! Versions: each accepted definition or edit of a kind is a new version. A node keeps the version that stood when it
//! was made, and its later edits are checked against that version (like dated meanings).
//!
//! Switches (D-switches): a kind defined on a record branch applies only to events on that branch; main's apply
//! everywhere. So a kind made under a switch reaches others only when its owner merges the branch.
//!
//! Rollback: revert the PR. Nothing is stored by this module; it only folds and refuses.
use crate::roles::{Perms, SWITCHES};
use crate::teamspaces::Role;
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

pub const TYPE: &str = "kind";
pub const PREFIX: &str = "KIND-";
/// Nodach Foundry, where Nodach-wide things are owned (361b a).
pub const FOUNDRY: &str = "TS-nodach-foundry";
pub const FIELD_TYPES: [&str; 8] = ["text", "number", "money", "percent", "date", "choice", "link", "timing"];
/// 397b a, least to most protected.
pub const DATA_CLASSES: [&str; 5] = ["public", "nodach_work", "business", "personal", "special"];
/// The five timing kinds (RES-stage-cases): a date, relative to an event, after the previous stage, recurring, open.
pub const TIMINGS: [&str; 5] = ["dated", "relative", "after_previous", "recurring", "open"];
pub const OPS: [&str; 4] = ["set_field", "set_status", "link", "add_child"];
pub const RISKS: [&str; 2] = ["low", "high"];
/// Node types Studio and the hub already give a meaning to; a kind can't take one of these names.
pub const RESERVED: [&str; 24] = ["kind", "code", "brief", "reply", "decision", "question", "term", "idea", "finding", "lead",
    "story", "build", "rule", "setting", "approval", "asset", "change", "handoff", "plan", "research", "audit", "answer",
    "comment", "invoice"];
const DEFAULT_STATUSES: [&str; 3] = ["open", "done", "closed"];

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Field {
    pub key: String,
    pub label: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub data_class: String,
    pub required: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Action {
    pub id: String,
    pub label: String,
    pub needs: String,
    pub risk: String,
    pub does: Value,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Def {
    pub name: String,
    pub label: String,
    pub fields: Vec<Field>,
    pub statuses: Vec<String>,
    pub actions: Vec<Action>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Kind {
    pub id: String,
    pub name: String,
    /// None: Nodach-wide
    pub teamspace: Option<String>,
    /// the record branch it was defined on ("main" unless made under a switch)
    pub branch: String,
    /// every accepted version, oldest first (version n is versions[n-1])
    pub versions: Vec<Def>,
}

impl Kind {
    pub fn current(&self) -> &Def { self.versions.last().expect("a kind has at least one version") }
    pub fn version(&self, n: usize) -> &Def { self.versions.get(n.saturating_sub(1)).unwrap_or_else(|| self.current()) }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Node {
    pub id: String,
    pub kind: String,
    pub version: usize,
    pub teamspace: Option<String>,
    pub branch: String,
    pub status: String,
    pub fields: Map<String, Value>,
    pub meta: Map<String, Value>,
}

/// Who is writing: a person (Studio), or an agent (the connector, or an agent: login) and the Brief it works for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Writer<'a> { Person, Agent { brief_open: bool, brief: Option<&'a str> } }

#[derive(Default, Clone, Debug)]
pub struct State {
    /// kind id → kind (one per branch it was defined on: "KIND-x" on main, "KIND-x@branch" otherwise)
    pub kinds: BTreeMap<String, Kind>,
    pub nodes: BTreeMap<String, Node>,
    /// every node id → its type (for link targets)
    types: BTreeMap<String, String>,
    pub findings: Vec<(String, String)>,
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).map(str::trim).unwrap_or("") }
fn branch_of(ev: &Value) -> String { match s(ev, "branch") { "" => "main".into(), b => b.to_string() } }
fn login_of(ev: &Value) -> String {
    ev.pointer("/author/id").and_then(Value::as_str).map(|a| a.strip_prefix("github:").unwrap_or(a).trim().to_ascii_lowercase()).unwrap_or_default()
}
fn key_of(id: &str, branch: &str) -> String { if branch == "main" { id.to_string() } else { format!("{id}@{branch}") } }
fn valid_name(n: &str) -> bool {
    (2..=40).contains(&n.len()) && n.as_bytes()[0].is_ascii_lowercase() && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}
fn valid_id(id: &str) -> bool { !id.is_empty() && id.len() <= 100 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)) }
fn str_list(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()).unwrap_or_default()
}

/// Parse and check a kind definition (`meta.kind`). Every refusal says what to change.
pub fn parse_def(id: &str, v: &Value) -> Result<Def, String> {
    let name = s(v, "name").to_string();
    if !valid_name(&name) { return Err("a kind's name is 2-40 lowercase letters, digits or _, starting with a letter (e.g. payment_stage)".into()); }
    if id != format!("{PREFIX}{name}") { return Err(format!("a kind named {name} lives at {PREFIX}{name}, not {id}")); }
    if RESERVED.contains(&name.as_str()) { return Err(format!("{name} is already a node type Nodach gives a meaning to; pick another name")); }
    let label = match s(v, "label") { "" => name.replace('_', " "), l => l.chars().take(80).collect() };
    let raw = v.get("fields").and_then(Value::as_array).ok_or("a kind needs fields: a list of {key, type, data_class}")?;
    if raw.is_empty() || raw.len() > 40 { return Err("a kind has 1 to 40 fields".into()); }
    let mut fields: Vec<Field> = Vec::new();
    for f in raw {
        let key = s(f, "key").to_string();
        if !valid_name(&key) { return Err(format!("field key {key:?}: 2-40 lowercase letters, digits or _")); }
        if fields.iter().any(|x| x.key == key) { return Err(format!("field {key} is listed twice")); }
        let ty = s(f, "type").to_string();
        if !FIELD_TYPES.contains(&ty.as_str()) { return Err(format!("field {key}: type {ty:?} isn't one Nodach knows; types are {}", FIELD_TYPES.join(", "))); }
        let dc = s(f, "data_class").to_string();
        if dc.is_empty() { return Err(format!("field {key} has no data_class: every field says what class of data it holds ({}), 397b a", DATA_CLASSES.join(", "))); }
        if !DATA_CLASSES.contains(&dc.as_str()) { return Err(format!("field {key}: data_class {dc:?} isn't one of {}", DATA_CLASSES.join(", "))); }
        let options = str_list(f.get("options"));
        if ty == "choice" && options.is_empty() { return Err(format!("field {key} is a choice: give its options")); }
        let to = Some(s(f, "to").to_string()).filter(|t| !t.is_empty());
        fields.push(Field { label: match s(f, "label") { "" => key.replace('_', " "), l => l.chars().take(80).collect() },
            key, ty, data_class: dc, required: f.get("required").and_then(Value::as_bool).unwrap_or(false), options, to });
    }
    let statuses = match str_list(v.get("statuses")) { l if l.is_empty() => DEFAULT_STATUSES.iter().map(|x| x.to_string()).collect(), l => l };
    let mut actions: Vec<Action> = Vec::new();
    for a in v.get("actions").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
        let aid = s(a, "id").to_string();
        if !valid_name(&aid) { return Err(format!("action id {aid:?}: 2-40 lowercase letters, digits or _")); }
        if actions.iter().any(|x| x.id == aid) { return Err(format!("action {aid} is listed twice")); }
        let needs = s(a, "needs").to_string();
        if !SWITCHES.contains(&needs.as_str()) { return Err(format!("action {aid}: needs {needs:?} isn't a switch; switches are {}", SWITCHES.join(", "))); }
        let risk = match s(a, "risk") { "" => "low", r => r }.to_string();
        if !RISKS.contains(&risk.as_str()) { return Err(format!("action {aid}: risk is low or high")); }
        let does = a.get("does").cloned().unwrap_or(Value::Null);
        let op = s(&does, "op");
        if !OPS.contains(&op) { return Err(format!("action {aid}: does.op {op:?} isn't one the hub knows; a kind combines {} (money verbs come later, as hub code)", OPS.join(", "))); }
        match op {
            "set_field" => { let f = s(&does, "field"); if !fields.iter().any(|x| x.key == f) { return Err(format!("action {aid} sets field {f:?}, which this kind doesn't have")); } }
            "set_status" => { let st = s(&does, "status"); if !statuses.iter().any(|x| x == st) { return Err(format!("action {aid} sets status {st:?}, which isn't one of {}", statuses.join(", "))); } }
            "link" => { if s(&does, "rel").is_empty() { return Err(format!("action {aid} links: say the link's rel")); } }
            _ => { let k = s(&does, "kind"); if !valid_name(k) { return Err(format!("action {aid} adds a child: say its kind")); } }
        }
        actions.push(Action { label: match s(a, "label") { "" => aid.replace('_', " "), l => l.chars().take(80).collect() }, id: aid, needs, risk, does });
    }
    if actions.len() > 20 { return Err("a kind has at most 20 actions".into()); }
    Ok(Def { name, label, fields, statuses, actions })
}

fn is_date(x: &str) -> bool {
    let b = x.as_bytes();
    b.len() >= 10 && b[..10].iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() })
}

/// Check one field value against its field.
pub fn check_value(f: &Field, v: &Value, type_of: impl Fn(&str) -> Option<String>) -> Result<(), String> {
    let bad = |what: &str| Err(format!("field {} is {}: {what}", f.key, f.ty));
    match f.ty.as_str() {
        "text" => match v.as_str() { Some(t) if t.chars().count() <= 4000 => Ok(()), _ => bad("give text, at most 4000 characters") },
        "number" => if v.is_number() { Ok(()) } else { bad("give a number") },
        "percent" => match v.as_f64() { Some(p) if (0.0..=100.0).contains(&p) => Ok(()), _ => bad("give a number from 0 to 100") },
        "date" => match v.as_str() { Some(d) if is_date(d) => Ok(()), _ => bad("give a date as YYYY-MM-DD") },
        "money" => {
            let amt = v.get("amount").and_then(Value::as_i64);
            let cur = s(v, "currency");
            if amt.is_some() && cur.len() == 3 && cur.bytes().all(|b| b.is_ascii_uppercase()) { Ok(()) }
            else { bad("give {amount, currency}: amount in minor units (pence) and a currency like GBP") }
        }
        "choice" => match v.as_str() { Some(c) if f.options.iter().any(|o| o == c) => Ok(()), _ => bad(&format!("pick one of {}", f.options.join(", "))) },
        "link" => match v.as_str() {
            Some(id) if valid_id(id) => match (&f.to, type_of(id)) {
                (Some(want), Some(got)) if *want != got => bad(&format!("{id} is a {got}, not a {want}")),
                _ => Ok(()),
            },
            _ => bad("give a node id"),
        },
        _ => { // timing
            let k = s(v, "kind");
            if !TIMINGS.contains(&k) { return bad(&format!("give {{kind, ...}} with kind one of {}", TIMINGS.join(", "))); }
            match k {
                "dated" if !is_date(s(v, "date")) => bad("a dated timing needs date YYYY-MM-DD"),
                "relative" if s(v, "event").is_empty() || v.get("days").and_then(Value::as_i64).is_none() => bad("a relative timing needs event and days"),
                "recurring" if s(v, "every").is_empty() => bad("a recurring timing needs every (e.g. month)"),
                _ => Ok(()),
            }
        }
    }
}

/// Check a node's field values (`meta.fields`) against a version of its kind: no unknown keys, required ones present,
/// each value of its field's type.
pub fn check_fields(def: &Def, fields: &Value, type_of: impl Fn(&str) -> Option<String>) -> Result<(), String> {
    let empty = Map::new();
    let obj = match fields { Value::Null => &empty, Value::Object(o) => o, _ => return Err("meta.fields is an object of field values".into()) };
    for k in obj.keys() {
        if !def.fields.iter().any(|f| f.key == *k) {
            return Err(format!("{} has no field {k}; its fields are {}", def.label, def.fields.iter().map(|f| f.key.as_str()).collect::<Vec<_>>().join(", ")));
        }
    }
    for f in &def.fields {
        match obj.get(&f.key) {
            None | Some(Value::Null) if f.required => return Err(format!("{} needs {} ({})", def.label, f.key, f.label)),
            None | Some(Value::Null) => {}
            Some(v) => check_value(f, v, &type_of)?,
        }
    }
    Ok(())
}

impl State {
    pub fn fold<'a>(events: impl IntoIterator<Item = &'a Value>) -> Self {
        let mut st = State::default();
        for ev in events { st.observe(ev); }
        st
    }

    /// The kind that governs nodes of `ty` on `branch`: the branch's own definition first, then main's.
    pub fn kind_for(&self, ty: &str, branch: &str) -> Option<&Kind> {
        let id = format!("{PREFIX}{ty}");
        self.kinds.get(&key_of(&id, branch)).or_else(|| self.kinds.get(&id))
    }

    pub fn kind(&self, id: &str, branch: &str) -> Option<&Kind> { self.kinds.get(&key_of(id, branch)).or_else(|| self.kinds.get(id)) }

    pub fn node(&self, id: &str) -> Option<&Node> { self.nodes.get(id) }

    fn type_of(&self, id: &str) -> Option<String> { self.types.get(id).cloned() }

    /// Apply one Studio-shaped event (already on the record, so accepted by the write paths). Invalid kind definitions
    /// that reached the record another way are kept out and noted in `findings`.
    pub fn observe(&mut self, ev: &Value) {
        let kind = s(ev, "kind");
        let b = ev.get("body").cloned().unwrap_or(Value::Null);
        let branch = branch_of(ev);
        match kind {
            "item.create" => {
                let id = s(&b, "id").to_string();
                let ty = s(&b, "type").to_string();
                if id.is_empty() || self.types.contains_key(&id) { return; }
                self.types.insert(id.clone(), ty.clone());
                let ts = Some(s(&b, "teamspace").to_string()).filter(|t| !t.is_empty());
                if ty == TYPE {
                    match b.pointer("/meta/kind").ok_or_else(|| "a kind node needs meta.kind".to_string()).and_then(|v| parse_def(&id, v)) {
                        Ok(def) => { self.kinds.insert(key_of(&id, &branch), Kind { id: id.clone(), name: def.name.clone(), teamspace: ts, branch, versions: vec![def] }); }
                        Err(e) => self.findings.push((id, e)),
                    }
                } else if let Some(k) = self.kind_for(&ty, &branch) {
                    let meta = b.get("meta").and_then(Value::as_object).cloned().unwrap_or_default();
                    let fields = meta.get("fields").and_then(Value::as_object).cloned().unwrap_or_default();
                    let n = Node { id: id.clone(), kind: k.id.clone(), version: k.versions.len(), teamspace: ts, branch,
                        status: match s(&b, "status") { "" => k.current().statuses[0].clone(), x => x.to_string() }, fields, meta };
                    self.nodes.insert(id, n);
                }
            }
            "item.edit" => {
                let item = s(ev, "item").to_string();
                if item.starts_with(PREFIX) {
                    if let Some(v) = b.pointer("/meta/kind") {
                        let key = key_of(&item, &branch);
                        let key = if self.kinds.contains_key(&key) { key } else { item.clone() };
                        match parse_def(&item, v) {
                            Ok(def) => if let Some(k) = self.kinds.get_mut(&key) { k.versions.push(def); },
                            Err(e) => self.findings.push((item.clone(), e)),
                        }
                    }
                } else if let Some(n) = self.nodes.get_mut(&item) {
                    if let Some(meta) = b.get("meta").and_then(Value::as_object) {
                        // Studio merges meta key by key on an edit; so does this fold
                        if let Some(f) = meta.get("fields").and_then(Value::as_object) { n.fields = f.clone(); }
                        for (k, v) in meta { n.meta.insert(k.clone(), v.clone()); }
                    }
                }
            }
            "status" => {
                if let Some(n) = self.nodes.get_mut(s(ev, "item")) { let st = s(&b, "status"); if !st.is_empty() { n.status = st.to_string(); } }
            }
            _ => {}
        }
    }

    /// May `login` define or change kinds in this place? (361b a) `teamspace` None is Nodach-wide.
    pub fn may_define(acc: &crate::access::State, login: &str, teamspace: Option<&str>, writer: Writer) -> Result<(), String> {
        if let Writer::Agent { brief_open, brief } = writer {
            if !brief_open {
                return Err(format!("agents define kinds only while working for an open Brief whose limits name kinds (361b a, 407c a){}",
                    brief.map(|b| format!("; {b} isn't open or its limits.touch doesn't list \"kinds\"")).unwrap_or_else(|| ": pass brief to begin_answer".into())));
            }
        }
        let teams = acc.teams();
        match teamspace.filter(|t| *t != FOUNDRY) {
            None => {
                let foundry_owner = teams.is_some_and(|t| t.role_of(login, FOUNDRY) == Some(Role::Owner));
                let hub_owner = acc.is_owner(login) && !crate::access::is_service(login);
                if foundry_owner || hub_owner { Ok(()) } else {
                    Err("Nodach-wide kinds are defined by Nodach Foundry's owners (361b a); define one inside your teamspace instead".into())
                }
            }
            Some(ts) => {
                let ok = teams.is_some_and(|t| t.switches_at(login, ts, Some(TYPE), None).has("change_rules"));
                if ok { Ok(()) } else { Err(format!("defining kinds in {ts} needs its 'change rules' switch (361b a). Nothing was saved.")) }
            }
        }
    }

    /// Why this event may not go on the record as far as kinds are concerned, or None. Checks kind definitions (who
    /// may define, the sealed box, data classes) and nodes of defined kinds (fields, statuses).
    pub fn refusal(&self, acc: &crate::access::State, ev: &Value, writer: Writer) -> Option<String> {
        let kind = s(ev, "kind");
        let b = ev.get("body").cloned().unwrap_or(Value::Null);
        let branch = branch_of(ev);
        let login = login_of(ev);
        let writer = if crate::roles::is_agent(&login) && writer == Writer::Person { Writer::Agent { brief_open: false, brief: None } } else { writer };
        match kind {
            "item.create" => {
                let id = s(&b, "id");
                let ty = s(&b, "type");
                let ts = Some(s(&b, "teamspace")).filter(|t| !t.is_empty());
                if ty == TYPE || id.starts_with(PREFIX) {
                    if ty != TYPE { return Some(format!("{PREFIX} ids are for kinds: give it type \"kind\"")); }
                    if let Err(e) = Self::may_define(acc, &login, ts, writer) { return Some(e); }
                    if self.kinds.contains_key(&key_of(id, &branch)) { return Some(format!("{id} already exists; change it with item.edit (a new version)")); }
                    let Some(v) = b.pointer("/meta/kind") else { return Some("a kind node needs meta.kind (its name, fields and actions)".into()) };
                    return parse_def(id, v).err();
                }
                let k = self.kind_for(ty, &branch)?;
                if k.teamspace.is_some() && k.teamspace.as_deref() != ts {
                    return Some(format!("{} is {}'s own kind: make its nodes there", k.current().label, k.teamspace.as_deref().unwrap_or("")));
                }
                let def = k.current();
                if let Err(e) = check_fields(def, b.pointer("/meta/fields").unwrap_or(&Value::Null), |i| self.type_of(i)) { return Some(format!("{e}. Nothing was saved.")); }
                let st = s(&b, "status");
                (!st.is_empty() && !def.statuses.iter().any(|x| x == st)).then(|| format!("{} statuses are {}", def.label, def.statuses.join(", ")))
            }
            "item.edit" => {
                let item = s(ev, "item");
                if let Some(k) = self.kind(item, &branch).filter(|_| item.starts_with(PREFIX)) {
                    let v = b.pointer("/meta/kind")?;
                    if let Err(e) = Self::may_define(acc, &login, k.teamspace.as_deref(), writer) { return Some(e); }
                    return match parse_def(item, v) {
                        Err(e) => Some(e),
                        Ok(d) if d.name != k.name => Some("a kind keeps its name; make a new kind instead".into()),
                        Ok(_) => None,
                    };
                }
                let n = self.nodes.get(item)?;
                let fields = b.pointer("/meta/fields")?;
                let k = self.kinds.get(&key_of(&n.kind, &n.branch)).or_else(|| self.kinds.get(&n.kind))?;
                // fields: valid under the version the node was made with (old nodes never turn invalid), or the current one
                let mine = check_fields(k.version(n.version), fields, |i| self.type_of(i));
                if mine.is_ok() || check_fields(k.current(), fields, |i| self.type_of(i)).is_ok() { return None; }
                mine.err().map(|e| format!("{e}. Nothing was saved."))
            }
            "status" => {
                let n = self.nodes.get(s(ev, "item"))?;
                let k = self.kinds.get(&key_of(&n.kind, &n.branch)).or_else(|| self.kinds.get(&n.kind))?;
                // statuses and actions follow the kind as it stands now (editing a kind gives old nodes its new buttons)
                let def = k.current();
                let st = s(&b, "status");
                (!def.statuses.iter().any(|x| x == st)).then(|| format!("{} statuses are {}. Nothing was saved.", def.label, def.statuses.join(", ")))
            }
            _ => None,
        }
    }

    /// The switches `login` holds on a node of a kind (its teamspace and planet), for actions.
    fn perms_on(acc: &crate::access::State, login: &str, n: &Node) -> Perms {
        match (&n.teamspace, acc.teams()) {
            (Some(ts), Some(t)) => t.switches_at(login, ts, Some(&n.kind[PREFIX.len()..]), Some(&n.id)),
            (Some(_), None) => Perms::NONE,
            (None, _) if acc.is_owner(login) => Perms::ALL,
            (None, _) if acc.granted(login, &n.id) => Perms::of(&["read", "comment", "add_nodes", "link_move"]),
            _ => Perms::NONE,
        }
    }

    /// what_can_i_do: the actions `login` may take on a node, and why not where it can't (D-ontology: agents ask first).
    pub fn what_can_i_do(&self, acc: &crate::access::State, login: &str, node: &str, writer: Writer) -> Result<Value, String> {
        let n = self.nodes.get(node).ok_or_else(|| format!("{node} isn't a node of a defined kind"))?;
        let k = self.kinds.get(&key_of(&n.kind, &n.branch)).or_else(|| self.kinds.get(&n.kind)).ok_or("its kind is gone")?;
        let def = k.current();
        let p = Self::perms_on(acc, login, n);
        let agent = matches!(writer, Writer::Agent { .. });
        let list: Vec<Value> = def.actions.iter().map(|a| {
            let why = if !p.has(&a.needs) { Some(format!("needs the '{}' switch here", a.needs.replace('_', " "))) }
                else if agent && a.risk == "high" { Some("high risk: a person takes it in Studio".to_string()) }
                else { None };
            json!({"id": a.id, "label": a.label, "risk": a.risk, "needs": a.needs, "does": a.does, "allowed": why.is_none(), "why": why})
        }).collect();
        Ok(json!({"node": n.id, "kind": k.id, "version": n.version, "status": n.status, "fields": n.fields, "actions": list,
            "data_classes": data_classes(def)}))
    }

    /// run_action: the writes a declared action makes, as (kind, item, body), after checking the caller may take it.
    /// `input` gives what the action leaves open: {value} for set_field without a value, {target} for link,
    /// {id?, title, fields} for add_child.
    pub fn plan_action(&self, acc: &crate::access::State, login: &str, node: &str, action: &str, input: &Value, writer: Writer) -> Result<Vec<(String, Value, Value)>, String> {
        let can = self.what_can_i_do(acc, login, node, writer)?;
        let a = can["actions"].as_array().and_then(|l| l.iter().find(|x| x["id"] == action)).ok_or_else(|| format!("{node} has no action {action}"))?;
        if a["allowed"] != json!(true) { return Err(format!("{action} on {node}: {}", a["why"].as_str().unwrap_or("not allowed"))); }
        let n = &self.nodes[node];
        let does = &a["does"];
        let item = json!(node);
        Ok(match s(does, "op") {
            "set_field" => {
                let mut fields = n.fields.clone();
                let v = does.get("value").or_else(|| input.get("value")).cloned().ok_or("this action needs input.value")?;
                fields.insert(s(does, "field").to_string(), v);
                vec![("item.edit".into(), item, json!({"meta": {"fields": fields}, "action": action}))]
            }
            "set_status" => vec![("status".into(), item, json!({"status": s(does, "status"), "action": action}))],
            "link" => {
                let t = s(input, "target");
                if !valid_id(t) { return Err("this action needs input.target, a node id".into()); }
                vec![("link".into(), item, json!({"refs": [t], "rel": s(does, "rel"), "action": action}))]
            }
            _ => {
                let child = s(does, "kind");
                let id = s(input, "id");
                if !valid_id(id) { return Err("this action needs input.id for the new node".into()); }
                let mut body = json!({"id": id, "type": child, "title": s(input, "title"), "status": "open", "refs": [node],
                    "meta": {"fields": input.get("fields").cloned().unwrap_or(json!({}))}, "action": action});
                if let Some(ts) = &n.teamspace { body["teamspace"] = json!(ts); }
                vec![("item.create".into(), Value::Null, body)]
            }
        })
    }
}

/// The first kinds refusal in a Studio sync batch, naming the doc. Kinds and nodes made earlier in the same batch count.
pub fn batch_refusal(st: &State, acc: &crate::access::State, docs: &[(String, Value)]) -> Option<String> {
    let mut st = st.clone();
    for (id, ev) in docs {
        if let Some(r) = st.refusal(acc, ev, Writer::Person) { return Some(format!("{id}: {r}")); }
        st.observe(ev);
    }
    None
}

/// D-ai-infra port input: each field's data class for a version of a kind (field key → class).
pub fn data_classes(def: &Def) -> BTreeMap<String, String> {
    def.fields.iter().map(|f| (f.key.clone(), f.data_class.clone())).collect()
}

/// The most protected class among the fields a node actually holds (what the AI model port routes by).
pub fn strictest_class(def: &Def, fields: &Map<String, Value>) -> &'static str {
    let rank = |c: &str| DATA_CLASSES.iter().position(|x| *x == c).unwrap_or(DATA_CLASSES.len() - 1);
    let r = def.fields.iter().filter(|f| fields.get(&f.key).is_some_and(|v| !v.is_null())).map(|f| rank(&f.data_class)).max().unwrap_or(0);
    DATA_CLASSES[r]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{access, profiles, teamspaces};

    fn ev(author: &str, kind: &str, item: Option<&str>, body: Value) -> Value {
        json!({"ts": "2026-12-10T12:00:00.000Z", "kind": kind, "item": item, "body": body, "branch": "main",
               "author": {"id": format!("github:{author}"), "label": author}})
    }

    fn stage_def() -> Value {
        json!({"name": "payment_stage", "label": "Payment stage", "statuses": ["planned", "due", "paid", "reversed"],
            "fields": [
                {"key": "amount", "type": "money", "data_class": "business", "required": true},
                {"key": "share", "type": "percent", "data_class": "business"},
                {"key": "when", "type": "timing", "data_class": "business", "required": true},
                {"key": "payer", "type": "text", "data_class": "personal"},
                {"key": "release", "type": "choice", "data_class": "nodach_work", "options": ["approval", "auto", "evidence"]}],
            "actions": [
                {"id": "mark_due", "needs": "add_nodes", "risk": "low", "does": {"op": "set_status", "status": "due"}},
                {"id": "mark_paid", "needs": "money", "risk": "high", "does": {"op": "set_status", "status": "paid"}},
                {"id": "set_payer", "needs": "add_nodes", "risk": "low", "does": {"op": "set_field", "field": "payer"}}]})
    }

    /// nowed owns TS-a (hub owner too); rad is a member of TS-a; KIND-payment_stage defined Nodach-wide by nowed.
    fn world(extra: Vec<Value>) -> (State, access::State) {
        let mut evs = vec![
            ev("nowed", "teamspace.create", Some("TS-a"), json!({"id": "TS-a", "label": "Insydr pilot"})),
            ev("nowed", "member.invite", Some("TS-a"), json!({"teamspace": "TS-a", "profile": "P-rad", "role": "member"})),
            ev("rad", "member.join", Some("TS-a"), json!({"teamspace": "TS-a", "profile": "P-rad"})),
            ev("nowed", "item.create", None, json!({"id": "KIND-payment_stage", "type": "kind", "title": "Payment stage", "meta": {"kind": stage_def()}})),
        ];
        evs.extend(extra);
        let ids: Vec<String> = (0..evs.len()).map(|i| format!("d{i}")).collect();
        let owners = vec!["nowed".to_string()];
        let teams = teamspaces::State::fold(profiles::State::default(), &owners, ids.iter().map(String::as_str).zip(evs.iter()));
        (State::fold(evs.iter()), access::State::fold(&owners, &evs).with_teams(teams))
    }

    fn node(author: &str, id: &str, fields: Value) -> Value {
        ev(author, "item.create", None, json!({"id": id, "type": "payment_stage", "title": id, "teamspace": "TS-a", "meta": {"fields": fields}}))
    }

    fn ok_fields() -> Value { json!({"amount": {"amount": 250000, "currency": "GBP"}, "when": {"kind": "relative", "event": "start", "days": 30}}) }

    #[test]
    fn kinds_kinds_validate_and_fold() {
        let (st, _) = world(vec![]);
        assert!(st.findings.is_empty(), "{:?}", st.findings);
        let k = st.kind_for("payment_stage", "main").unwrap();
        assert_eq!(k.versions.len(), 1);
        assert_eq!(k.current().fields.len(), 5);
        assert_eq!(data_classes(k.current())["payer"], "personal");
    }

    #[test]
    fn kinds_every_field_needs_a_data_class() {
        let mut d = stage_def();
        d["fields"][0].as_object_mut().unwrap().remove("data_class");
        assert!(parse_def("KIND-payment_stage", &d).unwrap_err().contains("no data_class"));
        d["fields"][0]["data_class"] = json!("secret");
        assert!(parse_def("KIND-payment_stage", &d).unwrap_err().contains("isn't one of"));
    }

    #[test]
    fn kinds_unknown_field_types_and_actions_are_refused() {
        let mut d = stage_def();
        d["fields"][1]["type"] = json!("script");
        assert!(parse_def("KIND-payment_stage", &d).unwrap_err().contains("isn't one Nodach knows"));
        let mut d = stage_def();
        d["actions"][0]["does"]["op"] = json!("charge_card");
        assert!(parse_def("KIND-payment_stage", &d).unwrap_err().contains("isn't one the hub knows"));
        let mut d = stage_def();
        d["actions"][0]["needs"] = json!("root");
        assert!(parse_def("KIND-payment_stage", &d).unwrap_err().contains("isn't a switch"));
        let mut d = stage_def();
        d["name"] = json!("decision");
        assert!(parse_def("KIND-decision", &d).unwrap_err().contains("already a node type"));
    }

    #[test]
    fn kinds_who_may_define() {
        let (st, acc) = world(vec![]);
        let mut d = stage_def(); d["name"] = json!("deposit");
        let mk = |who: &str, ts: Option<&str>| {
            let mut b = json!({"id": "KIND-deposit", "type": "kind", "title": "Deposit", "meta": {"kind": d.clone()}});
            if let Some(t) = ts { b["teamspace"] = json!(t); }
            ev(who, "item.create", None, b)
        };
        // Nodach-wide: Foundry owners (here the hub owner) only
        assert_eq!(st.refusal(&acc, &mk("nowed", None), Writer::Person), None);
        assert!(st.refusal(&acc, &mk("rad", None), Writer::Person).unwrap().contains("Foundry"));
        // a teamspace's own: its 'change rules' holders (the Owner; a plain member lacks it)
        assert_eq!(st.refusal(&acc, &mk("nowed", Some("TS-a")), Writer::Person), None);
        assert!(st.refusal(&acc, &mk("rad", Some("TS-a")), Writer::Person).unwrap().contains("change rules"));
        // agents: only while working for an open Brief
        assert!(st.refusal(&acc, &mk("nowed", None), Writer::Agent { brief_open: false, brief: None }).unwrap().contains("Brief"));
        assert_eq!(st.refusal(&acc, &mk("nowed", None), Writer::Agent { brief_open: true, brief: Some("BRIEF-x") }), None);
    }

    #[test]
    fn kinds_nodes_are_checked_against_their_kind() {
        let (st, acc) = world(vec![]);
        assert_eq!(st.refusal(&acc, &node("rad", "PS-1", ok_fields()), Writer::Person), None);
        let mut f = ok_fields(); f.as_object_mut().unwrap().remove("amount");
        assert!(st.refusal(&acc, &node("rad", "PS-2", f), Writer::Person).unwrap().contains("needs amount"));
        let mut f = ok_fields(); f["amount"] = json!(2500);
        assert!(st.refusal(&acc, &node("rad", "PS-3", f), Writer::Person).unwrap().contains("minor units"));
        let mut f = ok_fields(); f["colour"] = json!("red");
        assert!(st.refusal(&acc, &node("rad", "PS-4", f), Writer::Person).unwrap().contains("no field colour"));
        let mut f = ok_fields(); f["when"] = json!({"kind": "someday"});
        assert!(st.refusal(&acc, &node("rad", "PS-5", f), Writer::Person).unwrap().contains("dated, relative"));
        let mut f = ok_fields(); f["share"] = json!(140);
        assert!(st.refusal(&acc, &node("rad", "PS-6", f), Writer::Person).unwrap().contains("0 to 100"));
        // statuses come from the kind
        let (st, acc) = world(vec![node("rad", "PS-1", ok_fields())]);
        assert!(st.refusal(&acc, &ev("rad", "status", Some("PS-1"), json!({"status": "agreed"})), Writer::Person).unwrap().contains("planned, due, paid"));
        assert_eq!(st.refusal(&acc, &ev("rad", "status", Some("PS-1"), json!({"status": "due"})), Writer::Person), None);
        assert_eq!(st.node("PS-1").unwrap().status, "planned");
    }

    #[test]
    fn kinds_old_nodes_keep_their_version() {
        // version 2 makes payer required; PS-1 was made under version 1, so its edits are checked against version 1
        let mut v2 = stage_def(); v2["fields"][3]["required"] = json!(true);
        let (st, acc) = world(vec![node("rad", "PS-1", ok_fields()),
            ev("nowed", "item.edit", Some("KIND-payment_stage"), json!({"meta": {"kind": v2}}))]);
        assert_eq!(st.kind_for("payment_stage", "main").unwrap().versions.len(), 2);
        assert_eq!(st.node("PS-1").unwrap().version, 1);
        let edit = ev("rad", "item.edit", Some("PS-1"), json!({"meta": {"fields": ok_fields()}}));
        assert_eq!(st.refusal(&acc, &edit, Writer::Person), None);
        // a new node meets version 2
        assert!(st.refusal(&acc, &node("rad", "PS-2", ok_fields()), Writer::Person).unwrap().contains("needs payer"));
        // statuses and actions follow the current version: v2 adds "due" and mark_due, and PS-1 (made under v1) may use them
        let mut v3 = stage_def(); v3["statuses"] = json!(["planned", "due", "paid", "reversed", "held"]);
        v3["actions"].as_array_mut().unwrap().push(json!({"id": "hold", "needs": "add_nodes", "does": {"op": "set_status", "status": "held"}}));
        let (st3, acc3) = world(vec![node("rad", "PS-1", ok_fields()), ev("nowed", "item.edit", Some("KIND-payment_stage"), json!({"meta": {"kind": v3}}))]);
        assert_eq!(st3.refusal(&acc3, &ev("rad", "status", Some("PS-1"), json!({"status": "held"})), Writer::Person), None);
        assert!(st3.plan_action(&acc3, "rad", "PS-1", "hold", &json!({}), Writer::Person).is_ok());
        // a kind keeps its name
        let mut other = stage_def(); other["name"] = json!("deposit");
        assert!(st.refusal(&acc, &ev("nowed", "item.edit", Some("KIND-payment_stage"), json!({"meta": {"kind": other}})), Writer::Person).is_some());
    }

    #[test]
    fn kinds_actions_need_their_switch() {
        let (st, acc) = world(vec![node("rad", "PS-1", ok_fields())]);
        // rad (member) may mark due, not mark paid (money switch); an agent never takes a high-risk action
        let can = st.what_can_i_do(&acc, "rad", "PS-1", Writer::Person).unwrap();
        let by = |id: &str| can["actions"].as_array().unwrap().iter().find(|a| a["id"] == id).unwrap().clone();
        assert_eq!(by("mark_due")["allowed"], json!(true));
        assert_eq!(by("mark_paid")["allowed"], json!(false));
        assert!(by("mark_paid")["why"].as_str().unwrap().contains("money"));
        assert!(st.plan_action(&acc, "rad", "PS-1", "mark_paid", &json!({}), Writer::Person).unwrap_err().contains("money"));
        let w = st.plan_action(&acc, "rad", "PS-1", "mark_due", &json!({}), Writer::Person).unwrap();
        assert_eq!(w[0].0, "status");
        assert_eq!(w[0].2["status"], "due");
        let agent = Writer::Agent { brief_open: true, brief: Some("BRIEF-x") };
        assert!(st.plan_action(&acc, "nowed", "PS-1", "mark_paid", &json!({}), agent).unwrap_err().contains("person"));
        assert!(st.plan_action(&acc, "nowed", "PS-1", "mark_paid", &json!({}), Writer::Person).is_ok());
        // set_field merges the value and the result passes the kind's own check
        let w = st.plan_action(&acc, "rad", "PS-1", "set_payer", &json!({"value": "Acme Ltd"}), Writer::Person).unwrap();
        let edit = ev("rad", &w[0].0, w[0].1.as_str(), w[0].2.clone());
        assert_eq!(st.refusal(&acc, &edit, Writer::Person), None);
        assert_eq!(strictest_class(st.kind_for("payment_stage", "main").unwrap().current(), w[0].2["meta"]["fields"].as_object().unwrap()), "personal");
    }

    #[test]
    fn kinds_on_a_switch_branch_stay_there() {
        let mut d = stage_def(); d["name"] = json!("deposit");
        let mut on_branch = ev("nowed", "item.create", None, json!({"id": "KIND-deposit", "type": "kind", "title": "Deposit", "meta": {"kind": d}}));
        on_branch["branch"] = json!("SW-deposits");
        let (st, acc) = world(vec![on_branch]);
        assert!(st.kind_for("deposit", "SW-deposits").is_some());
        assert!(st.kind_for("deposit", "main").is_none());
        // on main, a "deposit" node is an ordinary node (not checked); on the branch it is checked
        let mut n = ev("rad", "item.create", None, json!({"id": "DP-1", "type": "deposit", "title": "x", "teamspace": "TS-a", "meta": {"fields": {}}}));
        assert_eq!(st.refusal(&acc, &n, Writer::Person), None);
        n["branch"] = json!("SW-deposits");
        assert!(st.refusal(&acc, &n, Writer::Person).unwrap().contains("needs amount"));
    }
}
