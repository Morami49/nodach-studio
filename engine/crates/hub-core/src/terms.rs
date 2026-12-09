//! Dated meanings (BQ-term-dating; 356a, 357a a). The record is never rewritten, so an old record keeps the words it
//! was written in. When a word's meaning changes, every reader (a person in Studio, or any AI tool reading through
//! the hub) must still learn what the word meant on that record's date. Two sources, both on the Definitions planet:
//!
//! - a split: a term node whose `meta.formerly` lists `{word, until}` (e.g. DEF-permission: "capability" until
//!   2026-12-08). Before `until`, that word meant this node.
//! - a dated edit: an `item.edit` that changes a DEF- node's meaning. Before the edit's day, its word meant the old text.
//!
//! Rule 6: `changed()` is the list the resume digest carries. Rule 7: `notes()` says, for one old record, what its
//! changed words meant on its date; read_item and read_events attach it. Pure logic over Studio events, main only.

use serde_json::{json, Value};
use std::collections::BTreeMap;

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
fn on_main(e: &Value) -> bool { matches!(s(e, "branch"), "" | "main") }
fn clip(t: &str, n: usize) -> String {
    if t.chars().count() <= n { t.to_string() } else { format!("{}…", t.chars().take(n).collect::<String>()) }
}

/// One change of meaning: before `until` (a YYYY-MM-DD day), `word` meant `meant` (and, for a split, what node `now`
/// holds that old meaning); from `until` on, the word means what its own node says.
#[derive(Clone, Debug, PartialEq)]
pub struct Change { pub word: String, pub until: String, pub meant: String, pub old_meaning_at: Option<String>, pub word_now_at: Option<String> }

#[derive(Default, Debug)]
pub struct Terms { pub changes: Vec<Change> }

impl Terms {
    pub fn fold<'a>(events: impl IntoIterator<Item = &'a Value>) -> Terms {
        // id -> (title, body)
        let mut defs: BTreeMap<String, (String, String)> = BTreeMap::new();
        let mut changes = vec![];
        let mut splits = vec![];
        for e in events.into_iter().filter(|e| on_main(e)) {
            let b = e.get("body").cloned().unwrap_or(Value::Null);
            match s(e, "kind") {
                "item.create" => {
                    let id = s(&b, "id");
                    if !id.starts_with("DEF-") || defs.contains_key(id) { continue; }
                    defs.insert(id.to_string(), (s(&b, "title").to_string(), s(&b, "body").to_string()));
                    if let Some(f) = b.pointer("/meta/formerly").and_then(Value::as_array) { splits.push((id.to_string(), f.clone())); }
                }
                "item.edit" => {
                    let id = s(e, "item");
                    let Some((title, body)) = defs.get_mut(id) else { continue };
                    if let Some(nb) = b.get("body").and_then(Value::as_str) {
                        if nb != body.as_str() && !body.is_empty() {
                            let day: String = s(e, "ts").chars().take(10).collect();
                            changes.push(Change { word: title.to_lowercase(), until: day, meant: clip(body, 200), old_meaning_at: None, word_now_at: Some(id.to_string()) });
                        }
                        *body = nb.to_string();
                    }
                    if let Some(nt) = b.get("title").and_then(Value::as_str) { *title = nt.to_string(); }
                    if let Some(f) = b.pointer("/meta/formerly").and_then(Value::as_array) { splits.push((id.to_string(), f.clone())); }
                }
                _ => {}
            }
        }
        // a split names the node that now holds the old meaning; it beats a plain dated edit of the same word and day
        for (id, list) in splits {
            let meant = defs.get(&id).map(|(t, b)| format!("{t}: {}", clip(b, 160))).unwrap_or_default();
            for f in list {
                let (word, until) = (s(&f, "word").to_lowercase(), s(&f, "until").to_string());
                if word.is_empty() || until.is_empty() { continue; }
                let now = defs.iter().find(|(_, (t, _))| t.to_lowercase() == word).map(|(i, _)| i.clone());
                changes.retain(|c| !(c.word == word && c.until == until));
                changes.push(Change { word, until, meant: meant.clone(), old_meaning_at: Some(id.clone()), word_now_at: now });
            }
        }
        changes.sort_by(|a, b| a.until.cmp(&b.until).then(a.word.cmp(&b.word)));
        Terms { changes }
    }

    /// Rule 6: the words that changed, for the resume digest.
    pub fn changed(&self) -> Vec<Value> {
        self.changes.iter().map(|c| json!({"word": c.word, "until": c.until, "meant_before": c.meant,
            "old_meaning_now_at": c.old_meaning_at, "word_now_defined_at": c.word_now_at})).collect()
    }

    /// Rule 7: for a record dated `ts` holding `text`, each changed word it uses and what it meant on that date.
    pub fn notes(&self, text: &str, ts: &str) -> Vec<Value> {
        let day: String = ts.chars().take(10).collect();
        if day.is_empty() { return vec![]; }
        let low = text.to_lowercase();
        let mut out: Vec<Value> = vec![];
        for c in &self.changes {
            if day.as_str() >= c.until.as_str() || !has_word(&low, &c.word) { continue; }
            if out.iter().any(|n| n["word"] == json!(c.word)) { continue; }   // the earliest change that applies wins
            out.push(json!({"word": c.word, "meant_then": c.meant, "changed_on": c.until,
                "old_meaning_now_at": c.old_meaning_at, "word_now_defined_at": c.word_now_at}));
        }
        out
    }
}

/// `word` appears in `text` (both lower case) as a whole word, so "capability" doesn't match "capabilityx".
fn has_word(text: &str, word: &str) -> bool {
    let w = |ch: Option<char>| ch.map_or(false, |c| c.is_alphanumeric() || c == '_' || c == '-');
    let mut from = 0;
    while let Some(i) = text[from..].find(word) {
        let at = from + i;
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        if !w(before) && !w(after) { return true; }
        from = at + word.len();
    }
    false
}

/// All the text of an event's body worth checking: title, body and text fields.
pub fn event_text(e: &Value) -> String {
    let b = e.get("body").cloned().unwrap_or(Value::Null);
    ["title", "body", "text"].iter().map(|k| s(&b, k)).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(kind: &str, item: Option<&str>, body: Value, ts: &str) -> Value {
        json!({"kind": kind, "item": item, "body": body, "ts": ts, "branch": "main"})
    }

    fn record() -> Vec<Value> {
        vec![
            ev("item.create", None, json!({"id": "DEF-capability", "type": "term", "title": "Capability", "body": "fact.write, intent.write, branch, merge, grant, or *."}), "2026-11-29T22:40:00Z"),
            ev("item.create", None, json!({"id": "R-old", "type": "reply", "title": "Grants", "body": "A grant gives a capability to a key."}), "2026-11-18T10:00:00Z"),
            ev("item.create", None, json!({"id": "DEF-permission", "type": "term", "title": "Permission", "body": "What a key may do.",
                "meta": {"formerly": [{"word": "capability", "until": "2026-12-08"}]}}), "2026-12-08T15:40:00Z"),
            ev("item.edit", Some("DEF-capability"), json!({"body": "An underlying function of Nodach."}), "2026-12-08T15:40:01Z"),
            ev("item.edit", Some("DEF-capability"), json!({"body": "x"}), "2026-12-09T00:00:00Z").clone(),
        ]
    }

    #[test]
    fn a_split_names_where_the_old_meaning_lives_and_where_the_word_lives_now() {
        let t = Terms::fold(record().iter().take(4));
        assert_eq!(t.changes.len(), 1, "{:?}", t.changes);   // the split replaces the plain edit of the same day
        let c = &t.changes[0];
        assert_eq!((c.word.as_str(), c.until.as_str()), ("capability", "2026-12-08"));
        assert_eq!(c.old_meaning_at.as_deref(), Some("DEF-permission"));
        assert_eq!(c.word_now_at.as_deref(), Some("DEF-capability"));
        assert!(c.meant.starts_with("Permission: What a key may do."));
        assert_eq!(t.changed()[0]["old_meaning_now_at"], json!("DEF-permission"));
    }

    #[test]
    fn an_old_record_gets_a_note_and_a_new_one_does_not() {
        let t = Terms::fold(record().iter().take(4));
        let n = t.notes("A grant gives a capability to a key.", "2026-11-18T10:00:00Z");
        assert_eq!(n.len(), 1);
        assert_eq!(n[0]["word"], json!("capability"));
        assert!(t.notes("A grant gives a capability to a key.", "2026-12-08T16:00:00Z").is_empty());
        assert!(t.notes("capabilityx and incapable", "2026-11-18T10:00:00Z").is_empty());   // whole words only
        assert_eq!(t.notes("Capability-based", "2026-11-18T10:00:00Z").len(), 0);
        assert_eq!(t.notes("the Capability.", "2026-11-18T10:00:00Z").len(), 1);
    }

    #[test]
    fn a_plain_dated_edit_counts_too() {
        let t = Terms::fold(record().iter());
        assert_eq!(t.changes.len(), 2);
        let late = t.changes.iter().find(|c| c.until == "2026-12-09").unwrap();
        assert_eq!(late.meant, "An underlying function of Nodach.");
        assert_eq!(late.old_meaning_at, None);
        // a record from 8 Dec gets the 9 Dec change's old meaning; one from 1 Dec gets the split's (earliest wins)
        assert_eq!(t.notes("capability", "2026-12-08T20:00:00Z")[0]["changed_on"], json!("2026-12-09"));
        assert_eq!(t.notes("capability", "2026-12-01T20:00:00Z")[0]["changed_on"], json!("2026-12-08"));
    }

    #[test]
    fn record_branches_and_non_terms_change_nothing() {
        let mut evs = record();
        evs[3]["branch"] = json!("sw-x");
        evs.push(ev("item.edit", Some("R-old"), json!({"body": "rewritten"}), "2026-12-10T00:00:00Z"));
        let t = Terms::fold(evs.iter().take(4).chain(evs.iter().skip(5)));
        assert_eq!(t.changes.len(), 1);
        assert_eq!(event_text(&evs[1]), "Grants\nA grant gives a capability to a key.");
    }
}
