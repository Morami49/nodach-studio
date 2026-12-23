//! BQ-first-visit-speed: time a first visit natively. Builds a record shaped like production (about 5,000 Studio
//! events: items, comments, answers, statuses, a few teamspaces with members) and reads it the way Studio does on a
//! first visit, 2,000 events a page. Run: cargo run --release -p hub-core --example first_visit_bench
use foundation_core::event::KeyPair;
use hub_core::Hub;
use serde_json::{json, Value};
use std::time::Instant;

const T0: i64 = 1_798_000_000_000;

fn ev(who: &str, kind: &str, item: Option<&str>, body: Value, n: usize) -> Value {
    json!({"ts": format!("2026-12-{:02}T{:02}:{:02}:{:02}.{:03}Z", 1 + n / 86400 % 28, n / 3600 % 24, n / 60 % 60, n % 60, n % 1000),
           "kind": kind, "item": item, "branch": "main", "body": body,
           "author": {"id": format!("github:{who}"), "label": who, "role": "owner"}})
}

pub fn record(n: usize) -> Vec<(String, Value)> {
    let mut v = vec![];
    let mut i = 0;
    let push = |v: &mut Vec<(String, Value)>, e: Value| { v.push((format!("web-{}", v.len()), e)); };
    for t in ["TS-nodach-foundry", "TS-pilot", "TS-insydr"] {
        push(&mut v, ev("Morami49", "teamspace.create", Some(t), json!({"id": t, "label": t}), i)); i += 1;
    }
    push(&mut v, ev("Morami49", "member.invite", Some("TS-pilot"), json!({"teamspace": "TS-pilot", "profile": "P-nassar", "role": "member"}), i)); i += 1;
    push(&mut v, ev("nassar", "member.join", Some("TS-pilot"), json!({"teamspace": "TS-pilot"}), i)); i += 1;
    let text = "A paragraph of plain words, the length of an ordinary comment on a build item, with a link and a number 528b a. ".repeat(3);
    let mut items = vec![];
    while v.len() < n {
        let k = v.len();
        if k % 8 == 0 || items.is_empty() {
            let id = format!("BQ-item-{k}");
            let ts = match k % 24 { 0 => "TS-nodach-foundry", 8 => "TS-pilot", _ => "" };
            let mut b = json!({"id": id, "type": "build", "title": format!("Item {k}"), "body": text, "status": "queued", "refs": ["BQ-load-comb"]});
            if !ts.is_empty() { b["teamspace"] = json!(ts); }
            push(&mut v, ev("Morami49", "item.create", None, b, i));
            items.push(id);
        } else {
            let it = items[k % items.len()].clone();
            let (kind, body) = match k % 5 { 0 => ("answer", json!({"code": "528a a", "text": text})), 1 => ("status", json!({"status": "done"})), _ => ("comment", json!({"text": text})) };
            push(&mut v, ev("Morami49", kind, Some(&it), body, i));
        }
        i += 1;
    }
    v
}

fn main() {
    let n: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(5000);
    let mut h = Hub::new();
    h.set_owners(vec!["Morami49".into()]);
    h.import(&KeyPair::from_seed([9; 32]), record(n), T0).unwrap();
    let total = h.pull(0, 0).total;
    println!("record: {total} facts");
    for (label, login) in [("owner", "Morami49"), ("member", "nassar")] {
        for round in 0..3 {
            let mut after = 0;
            let t = Instant::now();
            let mut pages = vec![];
            loop {
                let p = Instant::now();
                // what /studio/api/events sends: the page as JSON text
                let body = h.studio_page_json(login, after, 2000, T0 + round);
                pages.push(format!("{:.1} ms ({} KB)", p.elapsed().as_secs_f64() * 1e3, body.len() / 1024));
                let v: Value = serde_json::from_str(&body).unwrap();
                let (next, tot) = (v["next"].as_u64().unwrap() as usize, v["total"].as_u64().unwrap() as usize);
                after = next;
                if next >= tot { break; }
            }
            println!("{label} visit {round}: {:.1} ms total; pages {}", t.elapsed().as_secs_f64() * 1e3, pages.join(", "));
        }
    }
    // a write lands between two pages: the next page refolds the access rules and the owner's verdicts once
    let mut h = h;
    h.import(&KeyPair::from_seed([9; 32]), vec![("web-new".into(), ev("Morami49", "comment", Some("BQ-item-8"), json!({"text": "new"}), 1))], T0).unwrap();
    let t = Instant::now(); let _ = h.studio_page_json("Morami49", 2000, 2000, T0); println!("page after a new write (owner): {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    let t = Instant::now(); let _ = h.studio_page_json("Morami49", 4000, 2000, T0); println!("next page (owner): {:.2} ms", t.elapsed().as_secs_f64() * 1e3);
    // where the time goes, one page of 2000
    let t = Instant::now(); let _ = h.pull(0, 2000); println!("pull 2000 (clone events): {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    let t = Instant::now(); let _ = h.studio_events(0, 2000); println!("studio_events 2000: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    let t = Instant::now(); let _ = h.access_at(Some(T0)); println!("access_at (kept fold, clone + clock): {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    let (docs, _, _, _) = h.studio_events(0, 2000);
    let acc = h.access_at(Some(T0));
    let t = Instant::now(); let c = docs.iter().filter(|d| acc.visible("Morami49", &d["event"])).count(); println!("visible x2000 owner: {:.1} ms ({c})", t.elapsed().as_secs_f64() * 1e3);
    let t = Instant::now(); let c = docs.iter().filter(|d| acc.visible("nassar", &d["event"])).count(); println!("visible x2000 member: {:.1} ms ({c})", t.elapsed().as_secs_f64() * 1e3);
    let t = Instant::now(); let s = serde_json::to_string(&docs).unwrap(); println!("serialize 2000: {:.1} ms ({} KB)", t.elapsed().as_secs_f64() * 1e3, s.len() / 1024);
}
