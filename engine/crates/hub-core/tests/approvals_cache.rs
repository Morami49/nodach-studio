//! BQ-load-comb: the approvals fold is kept between reads, as the access rules are (#145). Studio reads approvals on
//! every redraw of its Approvals view; each read used to refold the whole record. The kept fold must never show a
//! stale answer: a new confirm, or a different confirm key, gives a fresh fold.
use foundation_core::event::KeyPair;
use hub_core::approvals::{confirm_key, Confirm};
use hub_core::*;
use serde_json::{json, Value};

const T0: i64 = 1_796_800_000_000;

fn ev(kind: &str, item: Option<&str>, body: Value, n: u32) -> Value {
    json!({"ts": format!("2026-12-18T16:00:{:02}.000Z", n), "kind": kind, "item": item, "body": body,
           "author": {"id": "github:Morami49", "label": "Morami49", "role": "owner"}})
}

fn confirm(ck: &[u8; 32], device: &str, label: &str, at: i64, step: u8, n: u32) -> Value {
    let c = Confirm { login: "Morami49".into(), device: device.into(), label: label.into(), sha: "abc".into(), at };
    ev("comment", Some("APPROVAL-pr-147"), c.body(ck, "APPROVAL-pr-147", step, "", "#147"), n)
}

fn hub(key: &[u8; 32]) -> Hub {
    let mut h = Hub::new();
    h.set_owners(vec!["Morami49".into()]);
    let docs = vec![
        ev("item.create", None, json!({"id": "APPROVAL-pr-147", "type": "approval", "title": "Merge #147",
            "meta": {"target": {"kind": "pr", "repo": "Morami49/nodach-studio", "pr": 147, "sha": "abc"}}}), 1),
        confirm(key, "d1", "Laptop", T0, 1, 2),
    ];
    let docs: Vec<(String, Value)> = docs.into_iter().enumerate().map(|(i, e)| (format!("d{i}"), e)).collect();
    h.import(&KeyPair::from_seed([9; 32]), docs, 1).unwrap();
    h
}

fn state(h: &Hub, key: &[u8; 32]) -> String { h.approvals(key).get("APPROVAL-pr-147").map(|a| a.state.clone()).unwrap_or_default() }

#[test]
fn load_comb_approvals_cache_follows_every_change() {
    let key = confirm_key("test-seed");
    let mut h = hub(&key);
    // repeated reads (one per redraw) give the same answer
    assert_eq!(state(&h, &key), "confirmed-once");
    assert_eq!(state(&h, &key), "confirmed-once");
    // the second device confirms: the next read sees it, not the kept fold
    let second = confirm(&key, "d2", "Phone", T0 + 60_000, 2, 3);
    h.import(&KeyPair::from_seed([9; 32]), vec![("d-second".into(), second)], 2).unwrap();
    assert_eq!(state(&h, &key), "approved");
}

#[test]
fn load_comb_approvals_cache_is_per_confirm_key() {
    let key = confirm_key("test-seed");
    let h = hub(&key);
    assert_eq!(state(&h, &key), "confirmed-once");
    // a confirm signed with another key never counts, even right after a read with the right key was kept
    let other = confirm_key("rotated-seed");
    assert_eq!(state(&h, &other), "waiting");
    assert_eq!(state(&h, &key), "confirmed-once");
}
