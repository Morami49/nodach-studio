//! MCP server for the hub (D-104, D-121, D-128): JSON-RPC 2.0 over Streamable HTTP (POST, JSON
//! responses). Pure logic; the worker passes the signed-in login, the connector key and `now`.
//!
//! Tools (all act on the shared record, except read_private, which serves the owner's own Private tier):
//!   hub_status   counts and whether the whole chain verifies
//!   read_events  Studio-shaped events from a cursor: imported Studio Web events + writes from other nodes
//!   hub_log      (served by the node, not here) the private request log: time, tool, outcome, duration; never contents
//!   import_studio_events  (served by the node) Studio Web's events copied in with their own authors (D-129, Q99 A)
//!   write_event  add a Studio-shaped event (answer, comment, status, item.create, item.edit, link),
//!                signed by the connector key; it reaches Studio Web through /studio-export (D-101). Profile kinds
//!                (account.link, profile.*, connection.*) are checked against the profile rules before writing (I2)
//!   link_sign_in  owner only: link an email sign-in (Google or emailed link) to your own account. The address is
//!                hashed here and dropped; only account.link {identity: email:sha256:<hash>} is written (F-two-accounts-one-person)
//!   read_profiles  the signed-in owner's account, profiles, connections (refs only) and findings (I2)
//!   begin_answer / end_answer / read_claims  the multi-chat guard (D-nodach-parallel-guard v2): duplicate-message
//!                check, item claims, roles; write_event takes the session it writes under

use crate::{Hub, studio_doc_id};
use foundation_core::event::KeyPair;
use serde_json::{json, Value};

pub const PROTOCOL_VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
/// Commit the node was built from (set by the deploy as BUILD_SHA), so a test knows which code answered.
pub const BUILD: &str = match option_env!("BUILD_SHA") { Some(b) => b, None => "dev" };
pub const WRITE_KINDS: [&str; 30] = ["answer", "comment", "status", "item.create", "item.edit", "link", "flow.node", "flow.wire",
    "account.link", "profile.create", "profile.revoke", "profile.assign", "connection.create", "connection.revoke", "access.grant", "access.revoke", "access.invite", "access.uninvite",
    "teamspace.create", "member.invite", "member.join", "member.role", "member.remove", "node.share", "support.access",
    "role.create", "role.edit", "role.assign", "override.set", "agent.allow"];

/// Milliseconds since 1970 → `YYYY-MM-DDTHH:MM:SS.mmmZ` (Studio's timestamp shape).
pub fn iso(ms: i64) -> String {
    let (secs, milli) = (ms.div_euclid(1000), ms.rem_euclid(1000));
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // civil-from-days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{milli:03}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn tools() -> Value {
    json!([
        {"name": "hub_status", "title": "Hub status",
         "description": "How many events the Clanstack hub holds and whether its whole signed chain verifies.",
         "inputSchema": {"type": "object", "properties": {}},
         "annotations": {"readOnlyHint": true}},
        {"name": "read_events", "title": "Read Studio events",
         "description": "Read Clanstack Studio events from the hub's shared record, oldest first, from a cursor. Returns {events:[{doc_id, event}], next}; pass next back as after to continue.",
         "inputSchema": {"type": "object", "properties": {
             "after": {"type": "integer", "minimum": 0, "description": "cursor from a previous call (0 to start)"},
             "limit": {"type": "integer", "minimum": 1, "maximum": 200}}},
         "annotations": {"readOnlyHint": true}},
        {"name": "read_item", "title": "Read one item",
         "description": "One item as it stands now (title, body, status, meta, refs) with its history of edits, status changes, answers and comments (newest 60; history_total gives the count). Only what you may read. Use this instead of scanning read_events for one item.",
         "inputSchema": {"type": "object", "required": ["id"], "properties": {"id": {"type": "string", "description": "the item id, e.g. BQ-process-fixes"}}},
         "annotations": {"readOnlyHint": true}},
        {"name": "hub_log", "title": "Request log",
         "description": "The hub's private request log, newest first: time, route, tool, outcome, ms waiting on network or storage, who (login) and build. Never contents. Includes this call. Use it to time tests and see failed calls.",
         "inputSchema": {"type": "object", "properties": {"limit": {"type": "integer", "minimum": 1, "maximum": 200}}},
         "annotations": {"readOnlyHint": true}},
        {"name": "read_private", "title": "Read your private items",
         "description": "Read the signed-in owner's Private tier: personal items kept on the hub encrypted and apart from the shared record (people, messages, profile facts, private notes). Optional path (data/users/<you>/...) narrows it; after/limit page through. Sealed items are never readable. Treat results as personal data and never copy them into shared items.",
         "inputSchema": {"type": "object", "properties": {
             "path": {"type": "string", "description": "optional, e.g. data/users/<login>/vault/events"},
             "after": {"type": "integer", "minimum": 0}, "limit": {"type": "integer", "minimum": 1, "maximum": 200}}},
         "annotations": {"readOnlyHint": true}},
        {"name": "write_private", "title": "Write to your private items",
         "description": "Add one event to the signed-in owner's Private tier (encrypted, apart from the shared record): personal notes, decisions, people, the personal trail of a conversation. path must be data/users/<you>/... (e.g. data/users/github:<login>/trail/events). event needs kind and ts (read the clock, never invent it). A repeated idempotency_key returns the first write.",
         "inputSchema": {"type": "object", "properties": {
             "path": {"type": "string"},
             "event": {"type": "object", "description": "{kind, ts, item?, body}"},
             "idempotency_key": {"type": "string", "maxLength": 200}},
           "required": ["path", "event"]},
         "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true}},
        {"name": "write_private_batch", "title": "Write many private items",
         "description": "Store up to 200 events in the signed-in owner's Private tier in one call (e.g. importing a spreadsheet). Each item is {path, event:{kind, ts, ...}, key}; the key makes re-runs safe. The whole batch is checked first: one bad item rejects it with every reason listed. Returns per-item doc ids and SHA-256 checksums, counts of new and repeated items, and one checksum for the batch, so an import can be verified row by row.",
         "inputSchema": {"type": "object", "required": ["items"], "properties": {
             "items": {"type": "array", "maxItems": 200, "items": {"type": "object", "required": ["path", "event", "key"], "properties": {
                 "path": {"type": "string"}, "event": {"type": "object"}, "key": {"type": "string", "maxLength": 200}}}}}},
         "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true}},
        {"name": "send_invite", "title": "Invite someone by email",
         "description": "Owner only. Invites a person to sign in to Studio with Google or an emailed link, optionally giving them spaces (id prefixes such as INSYDR-), and emails them a welcome with how to sign in. The address is used to send that email and is never stored: the record keeps only its SHA-256 fingerprint and the label you give.",
         "inputSchema": {"type": "object", "required": ["email", "label"], "properties": {
             "email": {"type": "string"}, "label": {"type": "string", "maxLength": 80, "description": "how they appear to you, e.g. 'Nassar (Insydr)'"},
             "prefixes": {"type": "array", "maxItems": 10, "items": {"type": "string"}, "description": "spaces to give them, e.g. [\"INSYDR-\"]"},
             "note": {"type": "string", "maxLength": 600, "description": "a line from you to include in the welcome email"},
             "send_email": {"type": "boolean", "description": "default true; false records the invite without emailing"}}},
         "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true}},
        {"name": "link_sign_in", "title": "Also sign in as me with an email",
         "description": "Owner only. Links an email address to your own account, so signing in to Studio with that address (Google or an emailed link) opens your account instead of a separate email account. The address is hashed on the hub and never stored: the record keeps only account.link {identity: email:sha256:<hash>}. An address already linked to another account is refused. unlink: true removes the link again.",
         "inputSchema": {"type": "object", "required": ["email"], "properties": {
             "email": {"type": "string"},
             "unlink": {"type": "boolean", "description": "default false; true removes an existing link"}}},
         "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true}},
        {"name": "read_profiles", "title": "Read your profiles",
         "description": "The signed-in owner's account, linked sign-ins, profiles (Personal, Developer, ...), tool connections (where each secret lives, never its value), how many items each profile owns, and any profile events the hub ignored with the reason.",
         "inputSchema": {"type": "object", "properties": {}},
         "annotations": {"readOnlyHint": true}},
        {"name": "begin_answer", "title": "Begin answering a message",
         "description": "Call before writing anything for a message from Nowed. Pass the message text (only its fingerprint is stored), your role (builder, interviewer, auditor, explorer) and the item ids you expect to change. Returns a session id to pass to write_event (plus the resume digest only when resume is true), any earlier session that already answered the same message (read its reply and add only what's missing), and any items other sessions have claimed (comment on those, don't edit them). An explorer must name a branch; its writes go there, not to main.",
         "inputSchema": {"type": "object", "required": ["message", "role"], "properties": {
             "message": {"type": "string", "description": "the message being answered; hashed, never stored"},
             "role": {"type": "string", "enum": ["builder", "interviewer", "auditor", "explorer"]},
             "items": {"type": "array", "maxItems": 50, "items": {"type": "string"}},
             "minutes": {"type": "integer", "minimum": 1, "maximum": 60, "description": "how long the claim lasts (default 15)"},
             "branch": {"type": "string", "description": "explorer only: the Studio branch to write to"},
             "resume": {"type": "boolean", "description": "true also returns the resume digest (rules, open questions, latest replies); a chat that hasn't called resume yet passes true. Default false keeps the reply short."},
             "last_reply": {"type": "string", "description": "the last R- reply this chat knows (its own last reply). The result's catch_up lists every reply, answer, decision and status written since by anyone: an edited message forks the chat, and the other fork may have written. Read them before answering"},
             "brief": {"type": "string", "description": "the Brief (BRIEF-...) this session works for, if any. While it is paused or stopped every write is refused except a report on it; each write's result carries its state and any redirect"}}},
         "annotations": {"readOnlyHint": false, "destructiveHint": false}},
        {"name": "end_answer", "title": "Finish answering",
         "description": "Release your session's claims once your reply item (R-...) is written, so other sessions can edit those items.",
         "inputSchema": {"type": "object", "required": ["session"], "properties": {
             "session": {"type": "string"}, "reply": {"type": "string", "description": "the R- item you wrote"}}},
         "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true}},
        {"name": "resume", "title": "Resume context (read first)",
         "description": "What every new chat or tool reads before answering Nowed: the active rules (G-, RULE-), open questions (Q-, Q-PACK-) with their last answer code, the latest replies (R-) from every chat, and open findings. Keeps context across compressed and parallel chats. begin_answer returns the same digest when called with resume:true.",
         "inputSchema": {"type": "object", "properties": {}},
         "annotations": {"readOnlyHint": true}},
        {"name": "read_claims", "title": "Who is working on what",
         "description": "Active session claims (session, role, items, until), so a new chat can see what other chats are doing before it starts.",
         "inputSchema": {"type": "object", "properties": {}},
         "annotations": {"readOnlyHint": true}},
        {"name": "in_flight", "title": "Briefs in flight",
         "description": "Every open Brief you can read (work handed to a person or an agent): goal, done-means, limits, holder, budget, deadline, status (open, running, paused), its latest redirect and report, the sessions working on it now, and its ledger (time and model use against its budget; ok, warn at 80%, stop at 100%) plus the week's total. Report under a Brief with write_event comment {text, report:{did, why, files, prs}}; log model use as its own comment {usage:{tokens, model, source: measured|estimated, minutes?}} (amounts only; session time is counted for you).",
         "inputSchema": {"type": "object", "properties": {}},
         "annotations": {"readOnlyHint": true}},
        {"name": "ai_routing", "title": "AI port: routing and privacy",
         "description": "How the AI model port routes a call now (BQ-ai-model-port): which services take judgment and routine work, which are switched on (SET-ai-routing), what each service does with data (learns, keeps) and so which data classes it may take under 397b a, and any refused setting versions. Every call is logged, ids and numbers only, on LOG-ai-port.",
         "inputSchema": {"type": "object", "properties": {}},
         "annotations": {"readOnlyHint": true}},
        {"name": "run_flow", "title": "Run a flow",
         "description": "Run a flow the way Studio's Run button does (BQ-connector-flows, 442a a): the hub plans the steps reachable from `start` on `board` and runs them in order, with the same monthly limits, AI port routing and logs. Owners only, as in Studio. Draw steps and wires first with write_event kinds flow.node {board, id, step, title, config, x, y} and flow.wire {board, id, from, to}; steps are fetch, filter, calc, ai and post. Returns each step's result, the options it ran with (`options`), and writes a flow.run event. To rehearse, use rehearse_flow: an older tool list that lacks it fails loudly instead of running for real (F-wh-261223-rehearsal-arg-dropped).",
         "inputSchema": {"type": "object", "required": ["start"], "properties": {
             "board": {"type": "string", "description": "the flow's board (default main)"},
             "start": {"type": "string", "description": "the id of the step to start from"},
             "rehearsal": {"type": "boolean", "description": "BQ-rehearsal-mode: run as a pretend rehearsal. Filter and calc run as usual; fetch, ai, post, person and approval steps are played by stand-ins that record what would have happened, who would act, where and with which tool. Nothing is fetched, posted, asked or sent to an AI service. The flow.run is marked rehearsal and pretend."},
             "play_self": {"type": "boolean", "description": "with rehearsal: the person steps meant for you wait on a pretend ask (ASK-<board>-<step>-r<n>) for you to play, instead of a stand-in; the rehearsal goes on once you answer it"},
             "step_by_step": {"type": "boolean", "description": "a real run that stops before each step acting outside Nodach (fetch, ai, post) on a go-ask (ASK-<board>-<step>-go<n>) quoting what the last rehearsal said it would do; the step runs only once a hub owner agrees"},
             "session": {"type": "string", "description": "the session from begin_answer"}}}},
        {"name": "rehearse_flow", "title": "Rehearse a flow (pretend)",
         "description": "BQ-rehearsal-mode: run a flow as a pretend rehearsal on production, the way Studio's Rehearse from here does. Owners only. Filter and calc run as usual; fetch, ai, post, person and approval steps are played by stand-ins that record what would have happened, who would act, where and with which tool. Nothing is fetched, posted, asked or sent to an AI service, and the flow.run is marked rehearsal and pretend. With play_self, the person steps meant for you wait on pretend asks (ASK-<board>-<step>-r<n>) for you to play. It can only ever rehearse: there is no way to make it run for real. Returns each step (stand-ins under stand_in) and `options` with rehearsal: true.",
         "inputSchema": {"type": "object", "required": ["start"], "properties": {
             "board": {"type": "string", "description": "the flow's board (default main)"},
             "start": {"type": "string", "description": "the id of the step to start from"},
             "play_self": {"type": "boolean", "description": "the person steps meant for you wait for you to play them on pretend asks, instead of a stand-in"},
             "session": {"type": "string", "description": "the session from begin_answer"}}},
         "annotations": {"readOnlyHint": false, "destructiveHint": false, "openWorldHint": false}},
        {"name": "import_studio_events", "title": "Import Studio events",
         "description": "Copy Studio Web events into the hub's shared record, keeping each event's original author (Q99 A); the hub's importer key signs the copy. Doc ids already in the hub are skipped, so repeating is safe. Used by Studio Web's sync (D-129).",
         "inputSchema": {"type": "object", "required": ["docs"], "properties": {
             "docs": {"type": "array", "maxItems": 200, "items": {"type": "object", "required": ["doc_id", "event"], "properties": {
                 "doc_id": {"type": "string"}, "event": {"type": "object"}}}}}},
         "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true}},
        {"name": "write_event", "title": "Write a Studio event",
         "description": "Add an event to the shared Clanstack record, e.g. an answer to a question, a comment, a status change or a new item. It appears in Studio Web on its next sync. Never use for private material. Flow kinds (flow.node {board,id,step,title,config,x,y}, flow.wire {board,id,from,to}; item null) draw a flow that run_flow can run. Profile kinds (account.link {identity}, profile.create {id,kind,label}, profile.revoke {profile}, profile.assign {profile,items}, connection.create {id,profile,tool,scope,secret_ref}, connection.revoke {connection}) are checked first and refused with the reason if they break a rule. With a session, the result's since_you_began lists new G-/RULE- rules, D- decisions and answers on your claimed items written since your begin_answer: read and follow them before your next step.",
         "inputSchema": {"type": "object", "required": ["kind", "body"], "properties": {
             "kind": {"type": "string", "enum": WRITE_KINDS},
             "item": {"type": ["string", "null"], "description": "target item id, e.g. Q-duress; null for item.create"},
             "idempotency_key": {"type": "string", "maxLength": 200, "description": "optional; repeating a write with the same key returns the first write instead of adding another (use one per intended change, e.g. R-261109-1/3)"},
             "session": {"type": "string", "description": "the session id from begin_answer; its role and branch apply, and the result carries since_you_began. Without one, the write still respects other sessions' claims."},
             "body": {"type": "object", "description": "event body, e.g. {text} for a comment, {code,text} for an answer, {status} for a status, {id,type,title,body,status,refs} for item.create"}}},
         "annotations": {"readOnlyHint": false, "destructiveHint": false}},
        {"name": "what_can_i_do", "title": "What can I do on this node",
         "description": "For a node of a defined kind (BQ-kinds-on-record): its kind and version, field values, each field's data class, and every declared action with whether you may take it and why not. Ask before acting (D-ontology).",
         "inputSchema": {"type": "object", "required": ["node"], "properties": {
             "node": {"type": "string"}, "session": {"type": "string", "description": "the session from begin_answer (its Brief applies)"}}},
         "annotations": {"readOnlyHint": true}},
        {"name": "run_action", "title": "Take a declared action",
         "description": "Take one action a node's kind declares (set a field, change status, link, add a child), if you hold the switch it needs. High-risk actions are a person's click in Studio. input: {value} for a set_field without a fixed value, {target} for link, {id, title, fields} for add_child.",
         "inputSchema": {"type": "object", "required": ["node", "action", "session"], "properties": {
             "node": {"type": "string"}, "action": {"type": "string"}, "input": {"type": "object"},
             "session": {"type": "string", "description": "the session from begin_answer"}}},
         "annotations": {"readOnlyHint": false, "destructiveHint": false}}
    ])
}

/// Check and unpack `import_studio_events` input: 1..=200 docs, each a doc id (1-200 chars from the
/// Studio id alphabet) and an event object with a string `ts` and `kind`. Returns the docs or an error text.
pub fn import_docs(args: &Value) -> Result<Vec<(String, Value)>, String> {
    let docs = args.get("docs").and_then(Value::as_array).ok_or("docs must be an array")?;
    if docs.is_empty() || docs.len() > 200 { return Err("send 1 to 200 docs per call".into()); }
    let mut out = Vec::with_capacity(docs.len());
    for (i, d) in docs.iter().enumerate() {
        let id = d.get("doc_id").and_then(Value::as_str).unwrap_or("");
        let ok_id = !id.is_empty() && id.len() <= 200 && id.chars().all(|c| c.is_ascii_alphanumeric() || "_-.~:@+".contains(c));
        let ev = d.get("event").filter(|e| e.is_object()).ok_or(format!("docs[{i}].event must be an object"))?;
        if !ok_id { return Err(format!("docs[{i}].doc_id is not a Studio doc id")); }
        if ev.get("ts").and_then(Value::as_str).is_none() || ev.get("kind").and_then(Value::as_str).is_none() {
            return Err(format!("docs[{i}].event needs ts and kind"));
        }
        let (kind, item) = (ev.get("kind").and_then(Value::as_str).unwrap_or(""), ev.get("item").and_then(Value::as_str));
        if let Some(e) = crate::authorship::connector_code_refusal(kind, item, ev.get("body").unwrap_or(&Value::Null)) {
            return Err(format!("docs[{i}]: {e}"));
        }
        out.push((id.to_string(), ev.clone()));
    }
    Ok(out)
}

/// The result envelope for a tool answer (used by the node for the tools it serves itself).
pub fn tool_result(v: Value, is_error: bool) -> Value { text_result(v, is_error) }

fn text_result(v: Value, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": v.to_string()}], "structuredContent": v, "isError": is_error})
}

fn call(hub: &mut Hub, login: &str, key: &KeyPair, name: &str, args: &Value, now: i64) -> Value {
    match name {
        "hub_status" => {
            let mut v = serde_json::to_value(hub.status()).unwrap_or(Value::Null);
            if let Some(o) = v.as_object_mut() { o.insert("build".into(), json!(BUILD)); }
            text_result(v, false)
        }
        "hub_log" | "import_studio_events" | "read_private" | "write_private" | "write_private_batch" | "send_invite" => text_result(json!({"error": format!("{name} is served by the node, not hub-core")}), true),
        "read_profiles" => text_result(hub.profiles().view_for(login), false),
        "link_sign_in" => {
            let email = args.get("email").and_then(Value::as_str).unwrap_or("");
            let unlink = args.get("unlink").and_then(Value::as_bool).unwrap_or(false);
            match link_sign_in(hub, login, key, email, unlink, "claude-connector", now) {
                Ok(v) => text_result(v, false),
                Err(e) => text_result(json!({"error": e, "refused": true}), true),
            }
        }
        "resume" => text_result(hub.digest_for(login, now), false),
        "read_claims" => {
            let g = hub.guard();
            text_result(json!({"active": g.active(now), "now": iso(now)}), false)
        }
        "begin_answer" => begin_answer(hub, login, key, args, now),
        "read_item" => {
            let id = args.get("id").and_then(Value::as_str).unwrap_or("").trim();
            if id.is_empty() { return text_result(json!({"error": "id is required"}), true); }
            let (docs, _, _, _) = hub.studio_events_for(login, 0, usize::MAX, now);
            match crate::catchup::item_view(docs.iter().filter_map(|d| d.get("event")), id) {
                Some(mut v) => {
                    // BQ-term-dating rule 7: what this record's changed words meant on its date
                    let t = crate::terms::Terms::fold(docs.iter().filter_map(|d| d.get("event")));
                    let text = [v.get("title"), v.get("body")].iter().filter_map(|x| x.and_then(Value::as_str)).collect::<Vec<_>>().join("\n");
                    let notes = t.notes(&text, v.get("created").and_then(Value::as_str).unwrap_or(""));
                    if !notes.is_empty() { v["words_on_its_date"] = json!(notes); }
                    text_result(v, false)
                }
                None => text_result(json!({"error": format!("{id} isn't on the record, or you can't read it")}), true),
            }
        }
        "ai_routing" => text_result(crate::model_port::table(&hub.model_routing()), false),
        // BQ-connector-flows: a run needs the network, so the hub Worker answers it before this point
        "run_flow" | "rehearse_flow" => text_result(json!({"error": format!("{name} runs on the hub Worker; this copy of the hub can't run flows")}), true),
        "in_flight" => {
            let (docs, _, _, _) = hub.studio_events_for(login, 0, usize::MAX, now);
            let briefs = crate::briefs::State::fold(docs.iter().filter_map(|d| d.get("event")));
            let mut v = briefs.in_flight(&hub.guard(), now, |_| true);
            // BQ-resource-ledger: each Brief's use against its budget, and the week's total
            let ledger = crate::ledger::State::fold(docs.iter().filter_map(|d| d.get("event")));
            ledger.annotate(&mut v, &briefs.briefs.keys().cloned().collect::<Vec<_>>(), &hub.guard(), now);
            text_result(v, false)
        }
        "what_can_i_do" | "run_action" => kinds_tool(hub, login, key, name, args, now),
        "end_answer" => {
            let session = args.get("session").and_then(Value::as_str).unwrap_or("");
            let g = hub.guard();
            match g.claims.get(session) {
                None => text_result(json!({"error": format!("session {session} doesn't exist")}), true),
                Some(c) if c.released.is_some() => text_result(json!({"ended": session, "repeat": true}), false),
                Some(_) => {
                    let mut body = json!({"session": session});
                    if let Some(r) = args.get("reply").and_then(Value::as_str) { body["reply"] = json!(r); }
                    match write_studio(hub, login, key, "session.release", Value::Null, body, "main", Some(&format!("{session}/end")), now) {
                        Ok(_) => text_result(json!({"ended": session}), false),
                        Err(e) => text_result(json!({"error": e}), true),
                    }
                }
            }
        }
        "read_events" => {
            let after = args.get("after").and_then(Value::as_u64).unwrap_or(0) as usize;
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(100).clamp(1, 200) as usize;
            // A1 d: a member gets only the spaces they were given and their own writes
            let (mut events, next, total, skipped) = hub.studio_events_for(login, after, limit, now);
            // BQ-term-dating rule 7: an old event that uses a word whose meaning has since changed says what it meant then
            let (all, _, _, _) = hub.studio_events_for(login, 0, usize::MAX, now);
            let t = crate::terms::Terms::fold(all.iter().filter_map(|d| d.get("event")));
            if !t.changes.is_empty() {
                for d in events.iter_mut() {
                    let Some(e) = d.get("event") else { continue };
                    let notes = t.notes(&crate::terms::event_text(e), e.get("ts").and_then(Value::as_str).unwrap_or(""));
                    if !notes.is_empty() { d["words_on_its_date"] = json!(notes); }
                }
            }
            // F-55: say what was skipped, so nobody guesses (a key's first fact is its identity, not a Studio event)
            text_result(json!({"events": events, "next": next, "total": total, "skipped_non_studio": skipped,
                "note": "Events that are not Studio events (e.g. a key's identity fact) are skipped and counted in skipped_non_studio. Private items are never in this shared record: they are kept apart, encrypted, and only read_private serves them to their owner."}), false)
        }
        "write_event" => {
            let kind = args.get("kind").and_then(Value::as_str).unwrap_or("");
            if !WRITE_KINDS.contains(&kind) {
                return text_result(json!({"error": format!("kind must be one of {WRITE_KINDS:?}")}), true);
            }
            let body = match args.get("body") { Some(b) if b.is_object() => b.clone(), _ => return text_result(json!({"error": "body must be an object"}), true) };
            let item = args.get("item").cloned().unwrap_or(Value::Null);
            if let Some(e) = crate::authorship::connector_code_refusal(kind, item.as_str(), &body) {
                return text_result(json!({"error": e, "refused": true}), true);
            }
            // BQ-resource-ledger: a usage entry holds amounts only
            if let Err(e) = crate::ledger::check_entry(kind, &body) {
                return text_result(json!({"error": e, "refused": true}), true);
            }
            // A1 d: members write only inside the spaces they were given; only owners grant access
            let subject = if kind == "item.create" { body.get("id").and_then(Value::as_str).map(str::to_string) } else { item.as_str().map(str::to_string) };
            if let Err(e) = hub.access().check_write(login, kind, subject.as_deref()) {
                // BQ-1 step 2: a teamspace role or a node share can allow what the spaces alone don't; decided below
                let probe = json!({"kind": kind, "item": item, "body": body, "author": {"id": format!("github:{login}")}});
                if hub.access().check_event(login, &probe).is_err() || hub.access().teams_decide(&probe).is_none() {
                    // say the teamspace's own reason when it has one (e.g. steering a Brief needs 'run agents')
                    let e = match hub.access().teams_decide(&probe) { Some(Err(te)) => te, _ => e };
                    return text_result(json!({"error": e, "refused": true}), true);
                }
            }
            // BQ-1 step 2: teamspace rules bind everyone, owners included; refusals are logged as "refused: teamspace"
            {
                let probe = json!({"kind": kind, "item": item, "body": body, "author": {"id": format!("github:{login}")}});
                if let Some(Err(e)) = hub.access().teams_decide(&probe) {
                    return text_result(json!({"error": e, "refused": true, "teamspace_refused": true}), true);
                }
            }
            // BQ-connector-flows: flow steps and wires carry their board and id in the body, with no item
            let flow_kind = matches!(kind, "flow.node" | "flow.wire");
            if flow_kind {
                if let Err(e) = crate::flows::check_event(kind, &body) { return text_result(json!({"error": e, "refused": true}), true); }
            }
            if kind != "item.create" && !flow_kind && !crate::profiles::KINDS.contains(&kind) && !crate::access::KINDS.contains(&kind) && !crate::teamspaces::KINDS.contains(&kind) && !item.is_string() {
                return text_result(json!({"error": "item is required for this kind"}), true);
            }
            if kind == "item.create" && body.get("id").and_then(Value::as_str).is_none() {
                return text_result(json!({"error": "item.create needs body.id"}), true);
            }
            // F-48: a repeated write (a retry after a timeout, a re-run turn) returns the first one
            let idem = args.get("idempotency_key").and_then(Value::as_str).filter(|k| !k.is_empty() && k.len() <= 200);
            if let Some(doc) = idem.and_then(|k| hub.written_with(k)) {
                return text_result(json!({"written": doc, "repeat": true, "note": "a write with this idempotency_key already exists; nothing was added"}), false);
            }
            // I2: profile kinds must pass the profile rules now, so a refused event never lands in the record
            if crate::profiles::KINDS.contains(&kind) {
                let probe = json!({"ts": iso(now), "kind": kind, "item": item, "body": body,
                                   "author": {"id": format!("github:{login}"), "role": "owner"}});
                if let Err(reason) = hub.profiles().check(&probe) {
                    return text_result(json!({"error": reason, "refused": true}), true);
                }
            }
            // D-nodach-parallel-guard v2: claims by other sessions, the writer's role and its branch
            let session = args.get("session").and_then(Value::as_str);
            let guard = hub.guard();
            let briefs = hub.briefs();
            let probe = json!({"kind": kind, "item": item, "body": body});
            let steer = crate::briefs::is_steer(&probe, |id| briefs.get(id).map(|_| crate::briefs::TYPE.to_string()));
            let branch = match guard.check_write(session, kind, item.as_str(), &body, now, steer) {
                Ok(b) => b,
                Err(reason) => return text_result(json!({"error": reason, "refused": true}), true),
            };
            // BQ-in-flight-briefs: a session working for a paused or stopped Brief stops; it may only report under it
            let my_brief = session.and_then(|sid| guard.claims.get(sid)).and_then(|c| c.brief.clone().map(|b| (b, c.since.clone())));
            if let Some((b, _)) = &my_brief {
                if let Err(reason) = briefs.check_session_write(b, kind, item.as_str()) {
                    return text_result(json!({"error": reason, "refused": true, "brief": briefs.notice(b, "")}), true);
                }
                // BQ-resource-ledger: a Brief whose budget is used up stops its session like a pause
                let ledger = hub.ledger();
                if let Err(reason) = ledger.check_session_write(b, kind, item.as_str(), &body, &guard, now) {
                    let mut n = briefs.notice(b, ""); n["ledger"] = ledger.line(b, &guard, now);
                    return text_result(json!({"error": reason, "refused": true, "brief": n}), true);
                }
            }
            // BQ-kinds-on-record: kind definitions (who may define, the sealed box, data classes) and nodes of defined kinds
            {
                let probe = json!({"kind": kind, "item": item, "body": body, "branch": branch, "author": {"id": format!("github:{login}")}});
                if let Some(e) = hub.kinds().refusal(&hub.access(), &probe, agent_writer(&briefs, my_brief.as_ref().map(|b| b.0.as_str()))) {
                    return text_result(json!({"error": e, "refused": true, "kinds_refused": true}), true);
                }
            }
            // F-47: say when the target isn't known here, so a typo or an unsynced item doesn't pass silently
            let warning = match (kind, item.as_str()) {
                ("item.create", _) => body.get("id").and_then(Value::as_str).filter(|id| hub.knows_item(id))
                    .map(|id| format!("{id} already exists here; Studio keeps the first and ignores this create (F-19). Use item.edit instead.")),
                (_, Some(t)) if !hub.knows_item(t) => Some(format!("{t} isn't in the hub's copy of Studio. If it's new in Studio, sync Studio first; otherwise check the id.")),
                _ => None,
            };
            let mut ev = json!({"ts": iso(now), "kind": kind, "item": item, "branch": branch, "body": body,
                            "author": {"id": format!("github:{login}"), "label": login, "role": "owner"},
                            "via": "claude-connector"});
            if let Some(k) = idem { ev["idem"] = json!(k); }
            if let Some(sid) = session { ev["session"] = json!(sid); }
            match hub.write(key, &format!("connector ({login})"), ev, now) {
                Ok(made) => {
                    let mut r = json!({"written": studio_doc_id(&made.last().map(|e| e.id.clone()).unwrap_or_default())});
                    if let Some(w) = warning { r["warning"] = json!(w); }
                    if let Some((b, since)) = &my_brief {
                        r["brief"] = hub.briefs().notice(b, since);
                        let line = hub.ledger().line(b, &hub.guard(), now);
                        if line["state"] == "warn" || line["state"] == "stop" { r["brief"]["ledger"] = line; }
                    }
                    // BQ-session-sync C: rules, decisions and answers on claimed items written since this session began
                    if let Some(c) = session.and_then(|sid| hub.guard().claims.get(sid).cloned()) {
                        let (docs, _, _, _) = hub.studio_events_for(login, 0, usize::MAX, now);
                        r["since_you_began"] = crate::catchup::since_you_began(docs.iter().filter_map(|d| d.get("event")), &c.session, &c.since, &c.items);
                    }
                    text_result(r, false)
                }
                Err(e) => text_result(json!({"error": format!("{e:?}")}), true),
            }
        }
        _ => text_result(json!({"error": format!("unknown tool {name}")}), true),
    }
}

/// The connector is the agent path (361b a): it may define kinds only for an open Brief whose limits name kinds
/// (407c a: limits.touch lists "kinds"), so a Brief about something else never lets an agent change kinds.
fn agent_writer<'a>(briefs: &crate::briefs::State, brief: Option<&'a str>) -> crate::kinds::Writer<'a> {
    let names_kinds = |b: &crate::briefs::Brief| b.limits.get("touch").and_then(Value::as_array)
        .is_some_and(|t| t.iter().any(|x| x.as_str().is_some_and(|x| x.trim().eq_ignore_ascii_case("kinds"))));
    let open = brief.is_some_and(|b| briefs.get(b).is_some_and(names_kinds) && briefs.halted(b).is_none());
    crate::kinds::Writer::Agent { brief_open: open, brief }
}

/// BQ-kinds-on-record: what_can_i_do and run_action. run_action writes what the kind declares, each write checked by
/// the same rules as write_event (teamspaces, kinds), on the node's own branch.
fn kinds_tool(hub: &mut Hub, login: &str, key: &KeyPair, name: &str, args: &Value, now: i64) -> Value {
    let node = args.get("node").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let session = args.get("session").and_then(Value::as_str);
    let guard = hub.guard();
    let briefs = hub.briefs();
    let brief = session.and_then(|sid| guard.claims.get(sid)).and_then(|c| c.brief.clone());
    let writer = agent_writer(&briefs, brief.as_deref());
    let (kinds, acc) = (hub.kinds(), hub.access());
    if !acc.visible(login, &json!({"kind": "status", "item": node, "body": {}})) {
        return text_result(json!({"error": format!("{node} isn't a node of a defined kind you can read")}), true);
    }
    if name == "what_can_i_do" {
        return match kinds.what_can_i_do(&acc, login, &node, writer) { Ok(v) => text_result(v, false), Err(e) => text_result(json!({"error": e}), true) };
    }
    let Some(sid) = session else { return text_result(json!({"error": "run_action needs the session from begin_answer"}), true) };
    if let Some(b) = &brief { if let Err(e) = briefs.check_session_write(b, "status", Some(&node)) { return text_result(json!({"error": e, "refused": true}), true); } }
    let action = args.get("action").and_then(Value::as_str).unwrap_or("");
    let input = args.get("input").cloned().unwrap_or(json!({}));
    let writes = match kinds.plan_action(&acc, login, &node, action, &input, writer) { Ok(w) => w, Err(e) => return text_result(json!({"error": e, "refused": true}), true) };
    let branch = kinds.node(&node).map(|n| n.branch.clone()).unwrap_or_else(|| "main".into());
    let mut written = Vec::new();
    for (i, (k, item, body)) in writes.into_iter().enumerate() {
        let probe = json!({"kind": k, "item": item, "body": body, "branch": branch, "author": {"id": format!("github:{login}")}});
        if let Some(Err(e)) = acc.teams_decide(&probe) { return text_result(json!({"error": e, "refused": true, "written": written}), true); }
        if let Some(e) = kinds.refusal(&acc, &probe, writer) { return text_result(json!({"error": e, "refused": true, "written": written}), true); }
        let idem = format!("{sid}/{node}/{action}/{}/{i}", iso(now));
        match write_studio(hub, login, key, &k, item, body, &branch, Some(&idem), now) {
            Ok(doc) => written.push(doc),
            Err(e) => return text_result(json!({"error": e, "written": written}), true),
        }
    }
    text_result(json!({"done": action, "node": node, "written": written}), false)
}

/// Link (or, with `unlink`, unlink) an email sign-in to the caller's own account (F-two-accounts-one-person).
/// Owner only; the caller is always the account linked to, so a link can never point at someone else. The address
/// is hashed here and never written or returned: the result names only the first 12 hex characters of its hash.
pub fn link_sign_in(hub: &mut Hub, login: &str, key: &KeyPair, email: &str, unlink: bool, via: &str, now: i64) -> Result<Value, String> {
    if !hub.access().is_owner(login) {
        return Err("only an owner can link sign-ins".into());
    }
    if login.to_ascii_lowercase().starts_with(crate::session::EMAIL_LOGIN_PREFIX) {
        return Err("sign in with your GitHub account to link an email to it".into());
    }
    if !crate::session::plausible_email(email) {
        return Err("that doesn't look like an email address".into());
    }
    let hash = crate::session::email_hash(email);
    let identity = format!("email:sha256:{hash}");
    let mut body = json!({"identity": identity, "account": format!("github:{login}"), "verified": false});
    if unlink { body["revoked"] = json!(true); }
    let ev = json!({"ts": iso(now), "kind": "account.link", "item": null, "branch": "main", "body": body,
                    "author": {"id": format!("github:{login}"), "label": login, "role": "owner"}, "via": via});
    hub.profiles().check(&ev)?;
    let made = hub.write(key, &format!("{via} ({login})"), ev, now).map_err(|e| format!("{e:?}"))?;
    let doc = studio_doc_id(&made.last().map(|e| e.id.clone()).unwrap_or_default());
    let mut out = json!({"written": doc, "account": format!("github:{login}"),
              "sign_in_as": if unlink { crate::session::email_login(email) } else { login.to_string() },
              "stored": "the address's SHA-256 fingerprint only"});
    out[if unlink { "unlinked" } else { "linked" }] = json!(format!("email:sha256:{}…", &hash[..12]));
    Ok(out)
}

/// Write one Studio-shaped event as the signed-in person (used by the guard tools).
#[allow(clippy::too_many_arguments)]
fn write_studio(hub: &mut Hub, login: &str, key: &KeyPair, kind: &str, item: Value, body: Value, branch: &str, idem: Option<&str>, now: i64) -> Result<String, String> {
    if let Some(doc) = idem.and_then(|k| hub.written_with(k)) {
        return Ok(doc.clone());
    }
    let mut ev = json!({"ts": iso(now), "kind": kind, "item": item, "branch": branch, "body": body,
                        "author": {"id": format!("github:{login}"), "label": login, "role": "owner"}, "via": "claude-connector"});
    if let Some(k) = idem { ev["idem"] = json!(k); }
    hub.write(key, &format!("connector ({login})"), ev, now).map(|made| studio_doc_id(&made.last().map(|e| e.id.clone()).unwrap_or_default())).map_err(|e| format!("{e:?}"))
}

fn begin_answer(hub: &mut Hub, login: &str, key: &KeyPair, args: &Value, now: i64) -> Value {
    use crate::guard;
    let message = args.get("message").and_then(Value::as_str).unwrap_or("");
    let role = args.get("role").and_then(Value::as_str).unwrap_or("");
    if message.trim().is_empty() { return text_result(json!({"error": "message is required (only its fingerprint is stored)"}), true); }
    if !guard::ROLES.contains(&role) { return text_result(json!({"error": format!("role must be one of {:?}", guard::ROLES)}), true); }
    let items: Vec<String> = args.get("items").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
    if items.len() > guard::MAX_ITEMS { return text_result(json!({"error": format!("claim at most {} items", guard::MAX_ITEMS)}), true); }
    let minutes = args.get("minutes").and_then(Value::as_i64).unwrap_or(guard::DEFAULT_MINUTES).clamp(1, guard::MAX_MINUTES);
    let branch = match (role, args.get("branch").and_then(Value::as_str)) {
        ("explorer", Some(b)) if guard::valid_branch(b) => b.to_string(),
        ("explorer", _) => return text_result(json!({"error": "an explorer needs a branch name (letters, digits, - _ .; not main)"}), true),
        _ => "main".to_string(),
    };
    let brief = args.get("brief").and_then(Value::as_str).map(str::trim).filter(|b| !b.is_empty()).map(String::from);
    if let Some(b) = &brief {
        // BQ-in-flight-briefs: don't start work on a Brief someone paused or stopped
        if let Some(h) = hub.briefs().halted(b) {
            return text_result(json!({"error": format!("{b} is {} (by {} at {}): don't start. Ask whoever runs agents to resume it.", h.status, h.status_by, h.status_ts),
                "refused": true, "brief": hub.briefs().notice(b, "")}), true);
        }
        // BQ-resource-ledger: nor on one whose budget is used up
        let line = hub.ledger().line(b, &hub.guard(), now);
        if line["state"] == "stop" {
            return text_result(json!({"error": format!("{b}'s budget is used up: don't start. Ask its owner to extend it (meta.allowance)."),
                "refused": true, "brief": {"id": b, "ledger": line}}), true);
        }
    }
    let fp = guard::fingerprint(message);
    let g = hub.guard();
    let duplicate = g.duplicate_of(&fp).cloned();
    let locked: Vec<Value> = g.locked(&items, now, None).into_iter()
        .map(|(it, c)| json!({"item": it, "session": c.session, "role": c.role, "until": iso(c.until_ms)})).collect();
    let mine: Vec<String> = items.iter().filter(|i| !locked.iter().any(|l| l["item"] == json!(i))).cloned().collect();
    let session = guard::session_id(&fp, login, now);
    if branch != "main" && !g.branches.contains(&branch) {
        if let Err(e) = write_studio(hub, login, key, "branch.create", Value::Null, json!({"name": branch, "fork_ts": iso(now), "from": "main"}), "main", None, now) {
            return text_result(json!({"error": e}), true);
        }
    }
    // BQ-reply-number-reserve: the next free reply id is held by this session (its claim records it), so the next
    // begin_answer skips it and nobody else may create it while this session runs
    let (docs, _, _, _) = hub.studio_events_for(login, 0, usize::MAX, now);
    let evs: Vec<&Value> = docs.iter().filter_map(|d| d.get("event")).collect();
    let day = iso(now);
    let next_reply = crate::catchup::next_free_reply(evs.iter().copied(), &format!("{}{}{}", &day[2..4], &day[5..7], &day[8..10]), g.reply_holds());
    let mut body = json!({"session": session, "role": role, "items": mine, "fingerprint": fp, "branch": branch, "until_ms": now + minutes * 60_000, "reply_hold": next_reply});
    if let Some(b) = &brief { body["brief"] = json!(b); }
    if let Err(e) = write_studio(hub, login, key, "session.claim", Value::Null, body, "main", Some(&format!("{session}/claim")), now) {
        return text_result(json!({"error": e}), true);
    }
    // BQ-hub-short-mode (137b a): the digest is ~7k tokens, so it comes back only when asked for.
    let mut r = json!({"session": session, "role": role, "branch": branch, "claimed": mine, "until": iso(now + minutes * 60_000), "locked_by_others": locked});
    // BQ-process-fixes 2 and 6: the next free reply number, and what other sessions (or forks) wrote since this chat's last reply
    {
        r["next_reply"] = json!(next_reply);
        r["next_reply_held"] = json!("held for this session until end_answer or the claim runs out; use it for your reply");
        if let Some(last) = args.get("last_reply").and_then(Value::as_str).filter(|x| !x.is_empty()) {
            r["catch_up"] = crate::catchup::since(evs.iter().copied(), last);
        }
    }
    if let Some(b) = &brief {
        let mut n = hub.briefs().notice(b, "");
        if let Some(x) = hub.briefs().get(b) {
            n["goal"] = json!(x.goal); n["done_means"] = json!(x.done_means); n["limits"] = x.limits.clone();
            n["budget"] = json!(x.budget); n["deadline"] = json!(x.deadline);
            if let Some(r) = &x.redirect { n["redirect"] = json!({"text": r.text, "by": r.by, "at": r.ts}); }
            n["ledger"] = hub.ledger().line(b, &hub.guard(), now);
        }
        r["brief"] = n;
    }
    if args.get("resume").and_then(Value::as_bool).unwrap_or(false) {
        r["resume"] = hub.digest_for(login, now);
    } else {
        r["resume_omitted"] = json!("call resume (or begin_answer with resume:true) if this chat hasn't read it yet");
    }
    if let Some(d) = duplicate {
        r["duplicate_of"] = json!({"session": d.session, "role": d.role, "since": d.since, "reply": d.reply, "still_working": d.released.is_none() && now < d.until_ms});
        r["note"] = json!("Another session already took this message. Read its reply (or its recent writes) and add only what's missing.");
    }
    text_result(r, false)
}

/// Handle one JSON-RPC message. Returns None for notifications. `made` collects new events to persist.
pub fn handle(hub: &mut Hub, login: &str, key: &KeyPair, msg: &Value, now: i64) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let id = id?; // notifications (no id) get no response
    let ok = |r: Value| Some(json!({"jsonrpc": "2.0", "id": id.clone(), "result": r}));
    let err = |code: i64, m: &str| Some(json!({"jsonrpc": "2.0", "id": id.clone(), "error": {"code": code, "message": m}}));
    match method {
        "initialize" => {
            let asked = msg.pointer("/params/protocolVersion").and_then(Value::as_str).unwrap_or("");
            let v = if PROTOCOL_VERSIONS.contains(&asked) { asked } else { PROTOCOL_VERSIONS[0] };
            ok(json!({"protocolVersion": v, "capabilities": {"tools": {"listChanged": false}},
                      "serverInfo": {"name": "clanstack-hub", "title": "Clanstack hub", "version": format!("{}+{}", env!("CARGO_PKG_VERSION"), BUILD)},
                      "instructions": "Clanstack's shared record. hub_status: counts, chain check and build. read_events: Studio events from a cursor. hub_log: the request log (time, tool, outcome, duration; never contents); use it whenever asked for the hub log. import_studio_events: used by Studio Web's sync. write_event: answers, comments, status changes and items (shared record only; never put private material there). read_private / write_private: the signed-in owner's Private tier, stored apart and encrypted (personal material goes there, never into write_event); Sealed items are never readable. Several chats and AI tools work on this record at once (D-nodach-parallel-guard): before writing anything for a message, call begin_answer with the message, your role and the items you expect to change, pass the returned session to every write_event, and call end_answer with your reply id when done. If begin_answer reports duplicate_of, another session already took the message: read its reply and add only what is missing. Items in locked_by_others take comments only. read_claims shows who is working on what; a new chat calls resume (or begin_answer with resume:true) before replying; later begin_answer calls leave the digest out: it lists the rules every chat follows, the open questions and the latest replies from every chat. Give people nodach.com addresses: Studio is https://studio.nodach.com, staging is https://staging.nodach.com/studio; the workers.dev addresses are fallbacks for when nodach.com is down."}))
        }
        "ping" => ok(json!({})),
        "tools/list" => ok(json!({"tools": tools()})),
        "tools/call" => {
            let name = msg.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
            let args = msg.pointer("/params/arguments").cloned().unwrap_or(json!({}));
            ok(call(hub, login, key, name, &args, now))
        }
        "" => err(-32600, "invalid request"),
        _ => err(-32601, "method not found"),
    }
}
