//! BQ-rehearsal-mode slice 1 (441a a): a flow runs on production as a pretend rehearsal; every step that would act
//! outside Nodach or ask a person is played by a stand-in that records what would have happened.

use hub_core::flows::{self, Node};
use serde_json::{json, Value};

fn n(step: &str, config: Value) -> Node { Node { id: "s1".into(), step: step.into(), title: "01 Nowed says go".into(), config } }

#[test]
fn rehearsal_mode_stand_ins_say_what_would_happen() {
    // a person step: who, where, the ask, and a stand-in's yes; the items go on untouched
    let (items, si) = flows::stand_in(&n("person", json!({"who": "Morami49", "where": "claude.ai", "ask": "Start the free-routes job?"})),
        vec![json!({"a": 1})], None, Err(String::new()));
    assert_eq!(items, vec![json!({"a": 1})]);
    assert_eq!((si["acts"].as_str(), si["who"].as_str(), si["where"].as_str()), (Some("person"), Some("Morami49"), Some("claude.ai")));
    assert!(si["would"].as_str().unwrap().contains("ask Morami49 to do: \u{201c}Start the free-routes job?\u{201d}"), "{si}");
    // an agent's step and an approval
    let (_, si) = flows::stand_in(&n("person", json!({"acts": "agent", "where": "GitHub", "ask": "Open the PR"})), vec![], None, Err(String::new()));
    assert!(si["would"].as_str().unwrap().contains("do (an agent)") && si["acts"] == "agent");
    let (_, si) = flows::stand_in(&n("approval", json!({"ask": "Merge #133?", "where": "GitHub"})), vec![], None, Err(String::new()));
    assert!(si["would"].as_str().unwrap().contains("ask any hub owner to approve: \u{201c}Merge #133?\u{201d}"), "{si}");
    // fetch: names the host only (never a key in a query), and hands on the last real sample
    let f = n("fetch", json!({"url": "https://www.reed.co.uk/api/1.0/search?keywords=temp&key=SECRET"}));
    let (items, si) = flows::stand_in(&f, vec![], Some(vec![json!({"jobId": 1}), json!({"jobId": 2})]), Err(String::new()));
    assert_eq!(items.len(), 2);
    assert_eq!(si["tool"], "www.reed.co.uk");
    assert!(!si.to_string().contains("SECRET") && si["would"].as_str().unwrap().contains("2 sample item(s)"), "{si}");
    let (items, si) = flows::stand_in(&f, vec![], None, Err(String::new()));
    assert!(items.is_empty() && si["would"].as_str().unwrap().contains("no real run yet"));
    // ai: names the service the port would choose, calls nothing, and marks each item
    let a = n("ai", json!({"set": "travel", "max_items": 2}));
    let (items, si) = flows::stand_in(&a, vec![json!({"x": 1}), json!({"x": 2}), json!({"x": 3})], None, Ok(("workers-ai".into(), "@cf/openai/gpt-oss-20b".into())));
    assert_eq!(si["tool"], "workers-ai (@cf/openai/gpt-oss-20b)");
    assert!(si["would"].as_str().unwrap().contains("2 time(s)"), "{si}");
    assert_eq!(items[0]["travel"], "(rehearsal: no AI call)");
    assert!(items[2].get("travel").is_none(), "past max_items, untouched");
    let (_, si) = flows::stand_in(&a, vec![json!({})], None, Err("refused: no service may take this routine call with personal data".into()));
    assert!(si["would"].as_str().unwrap().starts_with("be refused by the AI port"), "{si}");
    // post: how many lines, where, and the first one; nothing is written
    let p = n("post", json!({"item": "LOBBY-income", "text": "{{title}} at {{place}}", "max_items": 1}));
    let (items, si) = flows::stand_in(&p, vec![json!({"title": "Porter", "place": "Leeds"}), json!({"title": "Cook", "place": "York"})], None, Err(String::new()));
    assert_eq!(items.len(), 2);
    assert!(si["would"].as_str().unwrap().contains("post 1 line(s) to LOBBY-income, the first saying \u{201c}Porter at Leeds\u{201d}"), "{si}");
}

#[test]
fn rehearsal_mode_samples_come_from_real_runs_only() {
    let run = |rehearsal: bool, sample: Value| json!({"kind": "flow.run", "body": {"board": "b", "rehearsal": rehearsal,
        "steps": [{"id": "f", "step": "fetch", "ok": true, "sample": sample}, {"id": "x", "step": "fetch", "ok": false, "sample": [1]}]}});
    let evs = vec![run(false, json!([{"real": 1}])), run(true, json!([{"pretend": 1}]))];
    let s = flows::last_samples(evs.iter(), "b");
    assert_eq!(s.get("f"), Some(&vec![json!({"real": 1})]), "a rehearsal's stand-in output never becomes the next rehearsal's sample");
    assert!(s.get("x").is_none(), "a failed step's sample isn't used");
    assert!(flows::last_samples(evs.iter(), "other").is_empty());
}

// ------------------------------------------------------------------ slice 2: play your own steps; go for real step by step
fn ev(kind: &str, item: Option<&str>, body: Value, who: &str) -> Value {
    json!({"ts": "2026-12-23T16:00:00.000Z", "kind": kind, "item": item, "body": body, "branch": "main", "author": {"id": format!("github:{who}")}})
}
fn flow_node(id: &str, step: &str, config: Value) -> Value {
    ev("flow.node", None, json!({"board": "b", "id": id, "step": step, "title": format!("{id} title"), "config": config}), "Morami49")
}
fn owner(l: &str) -> bool { l.eq_ignore_ascii_case("Morami49") }

#[test]
fn rehearsal_mode_pretend_asks_never_cross_real_ones() {
    use flows::{AskKind, Hold};
    let mut evs = vec![flow_node("s9", "person", json!({"who": "Morami49", "ask": "Get a free Groq key", "carry_on": "manual"}))];
    let node = flows::fold(evs.iter(), "b").nodes["s9"].clone();
    let me = AskKind::Rehearsal { player: "Morami49".into() };
    // a rehearsal opens its own pretend ask, marked so everywhere
    let Hold::Ask { id, body } = flows::hold_as(evs.iter(), &owner, "b", &node, &[json!({"a": 1})], &me) else { panic!() };
    assert_eq!(id, "ASK-b-s9-r1");
    assert!(body["title"].as_str().unwrap().starts_with("Rehearsal: Get a free Groq key"));
    assert_eq!((body["meta"]["pretend"].as_bool(), body["meta"]["ask"]["rehearsal"].as_bool(), body["meta"]["ask"]["player"].as_str()), (Some(true), Some(true), Some("Morami49")));
    evs.push(ev("item.create", None, body, "flow:runner"));
    // agreed: the rehearsal goes on; a real run at the same step still asks for real
    evs.push(ev("status", Some("ASK-b-s9-r1"), json!({"status": "agreed"}), "Morami49"));
    assert!(matches!(flows::hold_as(evs.iter(), &owner, "b", &node, &[], &me), Hold::Pass { .. }));
    let Hold::Ask { id, .. } = flows::hold(evs.iter(), &owner, "b", &node, &[]) else { panic!("a pretend yes must not let a real run through") };
    assert_eq!(id, "ASK-b-s9-1");
    assert!(flows::answered_asks(evs.iter(), &owner).is_empty(), "the real carry-on ignores pretend asks");
    // the hourly carry-on goes on with the rehearsal as its player, even though the step is carry_on manual
    let more = flows::answered_rehearsal_asks(evs.iter(), &owner);
    assert_eq!(more, vec![("b".to_string(), "s9".to_string(), AskKind::Rehearsal { player: "Morami49".into() })]);
    // and a real yes never answers a rehearsal
    let mut evs2 = vec![evs[0].clone(), ev("item.create", None, json!({"id": "ASK-b-s9-1", "type": "question", "meta": {"ask": {"board": "b", "step": "s9"}}}), "flow:runner"),
                        ev("status", Some("ASK-b-s9-1"), json!({"status": "agreed"}), "Morami49")];
    assert!(matches!(flows::hold_as(evs2.iter(), &owner, "b", &node, &[], &me), Hold::Ask { .. }));
    evs2.clear();
}

#[test]
fn rehearsal_mode_who_plays_and_what_go_quotes() {
    let node = |step: &str, c: Value| Node { id: "x".into(), step: step.into(), title: "t".into(), config: c };
    assert!(flows::plays_self(&node("person", json!({"who": "morami49"})), "Morami49"));
    assert!(flows::plays_self(&node("approval", json!({})), "Morami49"));
    assert!(!flows::plays_self(&node("person", json!({"who": "nassar"})), "Morami49"));
    assert!(!flows::plays_self(&node("person", json!({"acts": "agent"})), "Morami49"), "an agent's step is never played by a person");
    assert!(!flows::plays_self(&node("post", json!({})), "Morami49"));
    let evs = vec![
        ev("flow.run", None, json!({"board": "b", "rehearsal": true, "steps": [{"id": "p", "stand_in": {"would": "post 4 line(s) to LOBBY-income"}}]}), "flow:runner"),
        ev("flow.run", None, json!({"board": "b", "steps": [{"id": "p", "stand_in": {"would": "a real run never says this"}}]}), "flow:runner"),
    ];
    assert_eq!(flows::last_would(evs.iter(), "b").get("p").map(String::as_str), Some("post 4 line(s) to LOBBY-income"));
}

#[test]
fn rehearsal_mode_go_for_real_needs_an_owner() {
    use flows::{AskKind, Hold};
    let mut evs = vec![flow_node("p", "post", json!({"item": "LOBBY-income", "text": "{{t}}"}))];
    let node = flows::fold(evs.iter(), "b").nodes["p"].clone();
    let go = AskKind::Go { would: "post 4 line(s) to LOBBY-income".into() };
    let Hold::Ask { id, body } = flows::hold_as(evs.iter(), &owner, "b", &node, &[json!({"t": "x"})], &go) else { panic!() };
    assert_eq!(id, "ASK-b-p-go1");
    assert!(body["title"].as_str().unwrap().starts_with("Go for real?"));
    assert!(body["body"].as_str().unwrap().contains("would post 4 line(s) to LOBBY-income"), "{body}");
    evs.push(ev("item.create", None, body, "flow:runner"));
    // a non-owner's yes doesn't count; an owner's does, and the carry-on picks it up
    evs.push(ev("status", Some("ASK-b-p-go1"), json!({"status": "agreed"}), "nassar"));
    assert!(matches!(flows::hold_as(evs.iter(), &owner, "b", &node, &[], &go), Hold::Wait { .. }));
    assert!(flows::answered_rehearsal_asks(evs.iter(), &owner).is_empty());
    evs.push(ev("status", Some("ASK-b-p-go1"), json!({"status": "agreed"}), "Morami49"));
    let Hold::Pass { items, .. } = flows::hold_as(evs.iter(), &owner, "b", &node, &[], &go) else { panic!() };
    assert_eq!(items, vec![json!({"t": "x"})], "the step runs on the items the go-ask held");
    assert!(matches!(flows::answered_rehearsal_asks(evs.iter(), &owner)[0].2, AskKind::Go { .. }));
}
