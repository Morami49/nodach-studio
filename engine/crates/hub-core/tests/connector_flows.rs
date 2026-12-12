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
