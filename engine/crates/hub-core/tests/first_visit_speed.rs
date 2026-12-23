//! BQ-first-visit-speed: the hub builds each Studio event once and keeps each login's read verdicts between requests,
//! instead of rebuilding and rechecking every event on every page. A kept answer must never go stale: a new event, new
//! owners or a later clock (114b a support access) each give a fresh one, and the pages read exactly as before.
use foundation_core::event::KeyPair;
use hub_core::*;
use serde_json::{json, Value};

fn ev(author: &str, kind: &str, item: Option<&str>, body: Value, n: u32) -> Value {
    json!({"ts": format!("2026-12-23T12:00:{:02}.000Z", n), "kind": kind, "item": item, "body": body,
           "author": {"id": format!("github:{author}"), "label": author, "role": "member"}})
}

fn import(h: &mut Hub, prefix: &str, docs: Vec<Value>) {
    let docs: Vec<(String, Value)> = docs.into_iter().enumerate().map(|(i, e)| (format!("{prefix}{i}"), e)).collect();
    h.import(&KeyPair::from_seed([9; 32]), docs, 1).unwrap();
}

fn hub() -> Hub {
    let mut h = Hub::new();
    h.set_owners(vec!["Morami49".into()]);
    let mut docs = vec![
        ev("Morami49", "item.create", None, json!({"id": "D-org", "type": "decision", "title": "Org model"}), 1),
        ev("Morami49", "item.create", None, json!({"id": "INSYDR-pilot", "type": "build", "title": "Pilot"}), 2),
        ev("nassar", "teamspace.create", Some("TS-n"), json!({"id": "TS-n", "label": "Insydr internal"}), 3),
        ev("nassar", "item.create", None, json!({"id": "N-margin", "type": "idea", "title": "Margins", "teamspace": "TS-n"}), 4),
    ];
    for n in 0..40 {
        docs.push(ev("Morami49", "comment", Some(if n % 2 == 0 { "D-org" } else { "INSYDR-pilot" }), json!({"text": format!("c{n}")}), 5 + n % 50));
    }
    import(&mut h, "d", docs);
    h
}

fn at(ts: &str) -> i64 { teamspaces::iso_ms(ts).unwrap() }
const NOW: &str = "2026-12-23T12:30:00.000Z";

fn items(h: &Hub, login: &str, now: i64) -> Vec<String> {
    let (docs, _, _, _) = h.studio_events_for(login, 0, usize::MAX, now);
    let mut v: Vec<String> = docs.iter().filter_map(|d| access::subject(d.get("event")?)).collect();
    v.sort();
    v.dedup();
    v
}

/// The page the hub served before this change, built from scratch from the raw facts (the reference).
fn fresh_page(h: &Hub, login: &str, after: usize, limit: usize, now: i64) -> (Vec<Value>, usize, usize, usize) {
    let page = h.pull(after, limit);
    let docs: Vec<Value> = page.events.iter().filter_map(|e| match e.u.kind.as_str() {
        k if k == IMPORT_KIND => Some(json!({"doc_id": e.u.body.get("doc_id"), "event": e.u.body.get("event")})),
        k if k == WRITE_KIND => Some(json!({"doc_id": studio_doc_id(&e.id), "event": e.u.body})),
        _ => None,
    }).collect();
    let skipped = page.events.len() - docs.len();
    let acc = h.access_at(Some(now));
    (docs.into_iter().filter(|d| acc.visible(login, &d["event"])).collect(), page.next, page.total, skipped)
}

#[test]
fn first_visit_speed_pages_read_exactly_as_before() {
    let mut h = hub();
    // a write made through the hub (studio.write) too, so both kinds of Studio event are in the pages
    let k = KeyPair::from_seed([7; 32]);
    h.write(&k, "connector", ev("Morami49", "comment", Some("D-org"), json!({"text": "via the hub"}), 59), 2).unwrap();
    let now = at(NOW);
    for login in ["Morami49", "nassar", "stranger"] {
        for limit in [1, 3, 7, 2000, usize::MAX] {
            let mut after = 0;
            loop {
                let kept = h.studio_events_for(login, after, limit, now);
                assert_eq!(kept, fresh_page(&h, login, after, limit, now), "{login} after {after} limit {limit}");
                // Studio's /studio/api/events text, joined from the kept JSON, is exactly what the Worker sent before
                let text = h.studio_page_json(login, after, limit, now);
                assert_eq!(text, json!({"events": kept.0, "next": kept.1, "total": kept.2}).to_string());
                after = kept.1;
                if after >= kept.2 { break; }
            }
        }
    }
    // cursors past the end, and facts that aren't Studio events (the importer's identity) still count as skipped
    let (docs, next, total, skipped) = h.studio_events(0, usize::MAX);
    assert_eq!(next, total);
    assert_eq!(docs.len() + skipped, total);
    assert!(skipped >= 2, "the importer's and the connector's identity facts");
    assert_eq!(h.studio_events(total + 5, 10), (vec![], total, total, 0));
}

#[test]
fn first_visit_speed_a_kept_answer_follows_a_new_event() {
    let mut h = hub();
    let now = at(NOW);
    // Nassar sees his own teamspace only; the kept verdicts say so on every repeat read
    assert_eq!(items(&h, "nassar", now), vec!["N-margin", "TS-n"]);
    assert_eq!(items(&h, "nassar", now), vec!["N-margin", "TS-n"]);
    // an owner's grant lands: older events about INSYDR- become his to see on the very next read
    import(&mut h, "g", vec![ev("Morami49", "access.grant", None, json!({"login": "nassar", "prefixes": ["INSYDR-"]}), 50)]);
    assert_eq!(items(&h, "nassar", now), vec!["INSYDR-pilot", "N-margin", "TS-n"]);
    // and a revoke takes them away again
    import(&mut h, "r", vec![ev("Morami49", "access.revoke", None, json!({"login": "nassar", "prefixes": ["INSYDR-"]}), 51)]);
    assert_eq!(items(&h, "nassar", now), vec!["N-margin", "TS-n"]);
    // a new event shows in the owner's next page too, at the end of the record
    let (_, _, total, _) = h.studio_events_for("Morami49", 0, usize::MAX, now);
    import(&mut h, "n", vec![ev("Morami49", "comment", Some("D-org"), json!({"text": "fresh"}), 52)]);
    let (page, next, total2, _) = h.studio_events_for("Morami49", total, 2000, now);
    assert_eq!(total2, total + 1);
    assert_eq!(next, total2);
    assert_eq!(page.len(), 1);
    assert_eq!(page[0]["event"]["body"]["text"], "fresh");
    assert!(h.studio_page_json("Morami49", total, 2000, now).contains("fresh"));
}

#[test]
fn first_visit_speed_a_kept_answer_follows_new_owners() {
    let mut h = hub();
    let now = at(NOW);
    assert!(!items(&h, "joy", now).contains(&"D-org".to_string()), "not an owner: no governance");
    assert!(!items(&h, "joy", now).contains(&"D-org".to_string()));
    // the hub's owners change (OWNER_GITHUB_LOGINS) with no new event: the kept verdicts must not be reused
    h.set_owners(vec!["Morami49".into(), "joy".into()]);
    assert!(items(&h, "joy", now).contains(&"D-org".to_string()), "an owner now");
    h.set_owners(vec!["Morami49".into()]);
    assert!(!items(&h, "joy", now).contains(&"D-org".to_string()), "and not once taken off");
}

#[test]
fn first_visit_speed_a_kept_answer_follows_a_later_clock() {
    let mut h = hub();
    let opened = at("2026-12-23T12:00:59.000Z");
    import(&mut h, "s", vec![ev("Morami49", "support.access", Some("TS-n"), json!({"teamspace": "TS-n", "reason": "Nassar asked for help"}), 59)]);
    let sees = |h: &Hub, t: i64| items(h, "Morami49", t).contains(&"N-margin".to_string());
    // the same record and owners, read again and again at later clocks: support access opens, then closes by itself
    assert!(!sees(&h, opened - 1), "not before it was asked for");
    assert!(!sees(&h, opened - 1));
    assert!(sees(&h, opened), "open from the event's time");
    assert!(sees(&h, opened + 60_000));
    assert!(sees(&h, opened + teamspaces::SUPPORT_MS - 1));
    assert!(!sees(&h, opened + teamspaces::SUPPORT_MS), "closed after 24 hours, though nothing was written");
    assert!(!sees(&h, opened + teamspaces::SUPPORT_MS + 3_600_000));
    // and an earlier clock again (a request that was slow to arrive) is judged at its own time
    assert!(sees(&h, opened + 60_000));
    let acc = h.access_at(Some(opened + 60_000));
    assert_eq!(acc.clock_window(opened + 60_000), (opened, opened + teamspaces::SUPPORT_MS));
}

#[test]
fn first_visit_speed_logins_are_kept_apart() {
    let mut h = hub();
    import(&mut h, "g", vec![ev("Morami49", "access.grant", None, json!({"login": "nassar", "items": ["D-org"]}), 50)]);
    let now = at(NOW);
    // reads by different logins, interleaved, never borrow each other's verdicts
    for _ in 0..3 {
        assert!(items(&h, "nassar", now).contains(&"D-org".to_string()));
        assert!(!items(&h, "stranger", now).contains(&"D-org".to_string()));
        assert!(!items(&h, "Morami49", now).contains(&"N-margin".to_string()), "the hub owner isn't in TS-n");
        assert!(items(&h, "nassar", now).contains(&"N-margin".to_string()));
    }
}
