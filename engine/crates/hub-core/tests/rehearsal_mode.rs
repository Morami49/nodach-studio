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
