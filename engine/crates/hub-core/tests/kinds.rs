//! BQ-kinds-on-record through the connector: an agent working for a Brief defines a kind on a switch's branch, makes a
//! node of it, asks what_can_i_do, and acts. Without a Brief it can't define; a wrong field is refused.
use foundation_core::event::KeyPair;
use hub_core::mcp::handle;
use hub_core::Hub;
use serde_json::{json, Value};

const T0: i64 = 1_796_900_000_000;

fn stage() -> Value {
    json!({"name": "payment_stage", "label": "Payment stage", "statuses": ["planned", "due", "paid"],
        "fields": [{"key": "amount", "type": "money", "data_class": "business", "required": true},
                   {"key": "when", "type": "timing", "data_class": "business"}],
        "actions": [{"id": "mark_due", "needs": "add_nodes", "risk": "low", "does": {"op": "set_status", "status": "due"}},
                    {"id": "mark_paid", "needs": "money", "risk": "high", "does": {"op": "set_status", "status": "paid"}}]})
}

#[test]
fn kinds_agent_defines_asks_and_acts_on_a_branch() {
    let mut hub = Hub::new();
    hub.set_owners(vec!["Morami49".into()]);
    let key = KeyPair::from_seed([5u8; 32]);
    let call = |hub: &mut Hub, name: &str, args: Value, t: i64| handle(hub, "Morami49", &key, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": name, "arguments": args}}), t).unwrap()["result"].clone();
    let ok = |r: &Value| assert_eq!(r["isError"], false, "{r}");
    let kind = json!({"kind": "item.create", "item": null, "body": {"id": "KIND-payment_stage", "type": "kind", "title": "Payment stage", "meta": {"kind": stage()}}});

    // no Brief: the connector (an agent) can't define kinds, even for an owner
    let s0 = call(&mut hub, "begin_answer", json!({"message": "define a kind", "role": "builder"}), T0)["structuredContent"]["session"].clone();
    let mut w = kind.clone(); w["session"] = s0;
    let r = call(&mut hub, "write_event", w, T0 + 1);
    assert_eq!(r["isError"], true);
    assert!(r["structuredContent"]["error"].as_str().unwrap().contains("Brief"), "{r}");

    // 407c a: a Brief whose limits don't name kinds isn't enough
    ok(&call(&mut hub, "write_event", json!({"kind": "item.create", "item": null, "body": {"id": "BRIEF-other", "type": "brief", "title": "Other", "status": "open",
        "meta": {"goal": "Something else", "done_means": "x", "limits": {"risk": "low", "touch": ["scripts/"]}}}}), T0 + 1));
    let so = call(&mut hub, "begin_answer", json!({"message": "work BRIEF-other", "role": "builder", "brief": "BRIEF-other"}), T0 + 1)["structuredContent"]["session"].clone();
    let mut w = kind.clone(); w["session"] = so;
    let r = call(&mut hub, "write_event", w, T0 + 1);
    assert_eq!(r["isError"], true);
    assert!(r["structuredContent"]["error"].as_str().unwrap().contains("name kinds"), "{r}");

    // under a Brief that names kinds, on the switch's branch
    ok(&call(&mut hub, "write_event", json!({"kind": "item.create", "item": null, "body": {"id": "BRIEF-kinds", "type": "brief", "title": "Kinds", "status": "open",
        "meta": {"goal": "Payment stage", "done_means": "defined", "limits": {"risk": "high", "touch": ["kinds"]}}}}), T0 + 2));
    let b = call(&mut hub, "begin_answer", json!({"message": "work BRIEF-kinds", "role": "explorer", "branch": "SW-stages", "brief": "BRIEF-kinds"}), T0 + 3)["structuredContent"].clone();
    let sid = b["session"].clone();
    let mut w = kind.clone(); w["session"] = sid.clone();
    ok(&call(&mut hub, "write_event", w, T0 + 4));
    assert!(hub.kinds().kind_for("payment_stage", "SW-stages").is_some());
    assert!(hub.kinds().kind_for("payment_stage", "main").is_none(), "a kind made under a switch stays on its branch until merged");

    // a node of the kind: a wrong field is refused with the reason, a right one is written
    let bad = call(&mut hub, "write_event", json!({"kind": "item.create", "item": null, "session": sid, "body": {"id": "PS-1", "type": "payment_stage", "title": "Deposit",
        "meta": {"fields": {"amount": 500}}}}), T0 + 5);
    assert_eq!(bad["isError"], true);
    assert!(bad["structuredContent"]["error"].as_str().unwrap().contains("minor units"), "{bad}");
    ok(&call(&mut hub, "write_event", json!({"kind": "item.create", "item": null, "session": sid, "body": {"id": "PS-1", "type": "payment_stage", "title": "Deposit",
        "meta": {"fields": {"amount": {"amount": 50000, "currency": "GBP"}, "when": {"kind": "dated", "date": "2027-01-15"}}}}}), T0 + 6));

    // ask first, then act; the high-risk action is a person's click
    let can = call(&mut hub, "what_can_i_do", json!({"node": "PS-1", "session": sid}), T0 + 7)["structuredContent"].clone();
    assert_eq!(can["data_classes"]["amount"], "business");
    let acts = can["actions"].as_array().unwrap();
    assert_eq!(acts[0]["allowed"], true, "{can}");
    assert_eq!(acts[1]["allowed"], false);
    assert!(acts[1]["why"].as_str().unwrap().contains("person"));
    ok(&call(&mut hub, "run_action", json!({"node": "PS-1", "action": "mark_due", "session": sid}), T0 + 8));
    assert_eq!(hub.kinds().node("PS-1").unwrap().status, "due");
    let r = call(&mut hub, "run_action", json!({"node": "PS-1", "action": "mark_paid", "session": sid}), T0 + 9);
    assert_eq!(r["isError"], true);
    // a status the kind doesn't list is refused
    let r = call(&mut hub, "write_event", json!({"kind": "status", "item": "PS-1", "session": sid, "body": {"status": "agreed"}}), T0 + 10);
    assert_eq!(r["isError"], true, "{r}");
}
