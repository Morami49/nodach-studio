//! BQ-connector-flows slice 2 (446c a): person and approval steps pause a run until the right person answers.

use hub_core::flows::{self, hold, Hold, Node};
use serde_json::{json, Value};

fn node(step: &str, who: &str) -> Node {
    Node { id: "check".into(), step: step.into(), title: "Check the keys".into(), config: json!({"who": who, "ask": "Are the three keys in GitHub?"}) }
}
fn ev(kind: &str, item: Option<&str>, body: Value, who: &str) -> Value {
    json!({"ts": "2026-12-12T19:00:00.000Z", "kind": kind, "item": item, "body": body, "branch": "main", "author": {"id": who}})
}
fn owner(l: &str) -> bool { l.eq_ignore_ascii_case("Morami49") }
fn items() -> Vec<Value> { vec![json!({"title": "Groq"}), json!({"title": "Workers AI"})] }

/// The ask a run opened, put on the record as the runner writes it.
fn opened(step: &str, who: &str) -> (String, Vec<Value>) {
    let Hold::Ask { id, body } = hold([].iter(), &owner, "keys", &node(step, who), &items()) else { panic!("first run asks") };
    (id.clone(), vec![ev("item.create", None, body, "flow:runner")])
}

#[test]
fn connector_flows_person_step_asks_once_then_waits() {
    let (id, evs) = opened("person", "Morami49");
    assert_eq!(id, "ASK-keys-check-1");
    let body = &evs[0]["body"];
    assert_eq!((body["type"].as_str(), body["title"].as_str()), (Some("question"), Some("Are the three keys in GitHub?")));
    assert_eq!(body["meta"]["ask"]["items"].as_array().unwrap().len(), 2, "the ask holds the items for the steps after it");
    // the one step model (447a a): who acts, where, step type, hand-off
    assert_eq!((body["meta"]["step"]["acts"].as_str(), body["meta"]["step"]["where"].as_str(), body["meta"]["step"]["type"].as_str()), (Some("person"), Some("Studio"), Some("action")));
    // run again before anyone answers: wait, don't ask twice
    assert_eq!(hold(evs.iter(), &owner, "keys", &node("person", "Morami49"), &items()), Hold::Wait { id: id.clone(), who: "Morami49".into() });
}

#[test]
fn connector_flows_person_answer_lets_the_run_go_on_with_the_stored_items() {
    let (id, mut evs) = opened("person", "nassar");
    // someone else's yes doesn't count
    evs.push(ev("status", Some(&id), json!({"status": "agreed"}), "github:mallory"));
    assert!(matches!(hold(evs.iter(), &owner, "keys", &node("person", "nassar"), &[]), Hold::Wait { .. }));
    // the named person's does; a resumed run starts with no input and gets the stored items
    evs.push(ev("status", Some(&id), json!({"status": "done"}), "github:Nassar"));
    match hold(evs.iter(), &owner, "keys", &node("person", "nassar"), &[]) {
        Hold::Pass { id: a, items: got, by } => { assert_eq!((a.as_str(), by.as_str()), ("ASK-keys-check-1", "Nassar")); assert_eq!(got, items()); }
        h => panic!("{h:?}"),
    }
    // once the runner closes it, the next run that reaches the step asks again
    evs.push(ev("status", Some(&id), json!({"status": "closed"}), "flow:runner"));
    assert!(matches!(hold(evs.iter(), &owner, "keys", &node("person", "nassar"), &items()), Hold::Ask { id, .. } if id == "ASK-keys-check-2"));
}

#[test]
fn connector_flows_approval_needs_an_owner_and_a_no_stops_the_flow() {
    let (id, mut evs) = opened("approval", "");
    assert!(evs[0]["body"]["body"].as_str().unwrap().contains("waits for a hub owner"));
    evs.push(ev("status", Some(&id), json!({"status": "agreed"}), "github:rad"));
    assert!(matches!(hold(evs.iter(), &owner, "keys", &node("approval", ""), &[]), Hold::Wait { .. }), "a member can't approve");
    evs.push(ev("status", Some(&id), json!({"status": "challenged"}), "github:Morami49"));
    assert_eq!(hold(evs.iter(), &owner, "keys", &node("approval", ""), &[]), Hold::No { id: id.clone(), why: "Morami49 said no on ASK-keys-check-1".into() });
    // the steps exist for agents and Studio alike, and the ask keeps at most HOLD_ITEMS items
    assert!(flows::STEPS.contains(&"person") && flows::STEPS.contains(&"approval"));
    assert!(flows::check_event("flow.node", &json!({"id": "check", "step": "approval", "config": {"ask": "Merge?"}})).is_ok());
    let many: Vec<Value> = (0..80).map(|i| json!({"n": i})).collect();
    let Hold::Ask { body, .. } = hold([].iter(), &owner, "keys", &node("approval", ""), &many) else { panic!() };
    assert_eq!(body["meta"]["ask"]["items"].as_array().unwrap().len(), flows::HOLD_ITEMS);
}

// ------------------------------------------------------------ 450c a: the one step model on every step, and carry-on
#[test]
fn connector_flows_step_model_on_every_step() {
    let n = |step: &str, config: Value| Node { id: "s".into(), step: step.into(), title: "t".into(), config };
    let m = |step: &str, config: Value| { let v = flows::step_model(&n(step, config)); (v["acts"].as_str().unwrap().to_string(), v["where"].as_str().unwrap().to_string(), v["type"].as_str().unwrap().to_string()) };
    assert_eq!(m("fetch", json!({})), ("automation".into(), "Studio".into(), "action".into()));
    assert_eq!(m("ai", json!({})), ("agent".into(), "Studio".into(), "action".into()));
    assert_eq!(m("post", json!({})), ("automation".into(), "Studio".into(), "result".into()));
    assert_eq!(m("approval", json!({})), ("person".into(), "Studio".into(), "approval".into()));
    // a step done outside Nodach says where: the merge click on GitHub in PROC-build-free-routes
    assert_eq!(m("approval", json!({"where": "GitHub"})).1, "GitHub");
    assert!(flows::check_event("flow.node", &json!({"id": "merge", "step": "approval", "config": {"where": "GitHub", "carry_on": "auto"}})).is_ok());
    assert!(flows::check_event("flow.node", &json!({"id": "x", "step": "person", "config": {"where": "Slack"}})).unwrap_err().contains("config.where"));
    assert!(flows::check_event("flow.node", &json!({"id": "x", "step": "person", "config": {"carry_on": "soon"}})).unwrap_err().contains("carry_on"));
}

#[test]
fn connector_flows_answered_ask_carries_on_unless_its_step_says_manual() {
    let step = |carry: &str| ev("flow.node", None, json!({"board": "keys", "id": "check", "step": "person", "title": "Check", "config": {"who": "Morami49", "carry_on": carry}}), "github:Morami49");
    let (id, asked) = opened("person", "Morami49");
    let answered = |carry: &str| { let mut e = vec![step(carry)]; e.extend(asked.clone()); e.push(ev("status", Some(&id), json!({"status": "agreed"}), "github:Morami49")); e };
    assert_eq!(flows::answered_asks(answered("auto").iter(), &owner), vec![("keys".to_string(), "check".to_string())]);
    assert!(flows::answered_asks(answered("manual").iter(), &owner).is_empty(), "manual steps wait for Run from here");
    // 450b a: a step that doesn't say carries on by itself
    let unset = { let mut e = vec![ev("flow.node", None, json!({"board": "keys", "id": "check", "step": "person", "title": "Check", "config": {"who": "Morami49"}}), "github:Morami49")];
                  e.extend(asked.clone()); e.push(ev("status", Some(&id), json!({"status": "agreed"}), "github:Morami49")); e };
    assert_eq!(flows::answered_asks(unset.iter(), &owner).len(), 1, "carry-on is the default");
    // not yet answered, or already carried on (closed): nothing to do
    let mut open = vec![step("auto")]; open.extend(asked.clone());
    assert!(flows::answered_asks(open.iter(), &owner).is_empty());
    let mut done = answered("auto"); done.push(ev("status", Some(&id), json!({"status": "closed"}), "flow:runner"));
    assert!(flows::answered_asks(done.iter(), &owner).is_empty());
}

// ------------------------------------------------------------ 504a a: an agent answers its own steps
#[test]
fn connector_flows_agent_answers_its_own_steps_but_never_approvals() {
    let n = |step: &str, acts: &str| Node { id: "write-code".into(), step: step.into(), title: "Write the adapters".into(), config: json!({"acts": acts, "where": "GitHub"}) };
    // a person step marked 'acts: agent', in a run an agent started: answered on the spot
    assert!(flows::agent_answers(&n("person", "agent"), true));
    // the same step in a run a person or the schedule started waits, like any ask
    assert!(!flows::agent_answers(&n("person", "agent"), false));
    // a person's own step, or any approval, always waits for a person (493a a)
    assert!(!flows::agent_answers(&n("person", "person"), true));
    assert!(!flows::agent_answers(&n("approval", "agent"), true));
    // the record it leaves: the same ask, marked done by the agent, with the step model saying who acted
    let Hold::Ask { body, .. } = hold([].iter(), &owner, "proc", &n("person", "agent"), &items()) else { panic!() };
    let done = flows::agent_done(body, "Morami49");
    assert_eq!(done["status"], "done");
    assert_eq!(done["meta"]["ask"]["answered_by"], json!({"agent": true, "login": "Morami49"}));
    assert_eq!((done["meta"]["step"]["acts"].as_str(), done["meta"]["step"]["where"].as_str()), (Some("agent"), Some("GitHub")));
    assert!(done["body"].as_str().unwrap().contains("Answered by the agent running the flow"));
}
