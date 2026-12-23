//! Connector tests (D-128, F-44): every OAuth rule and every MCP tool, end to end, no network.

use foundation_core::event::KeyPair;
use hub_core::mcp::{handle, iso};
use hub_core::oauth::*;
use hub_core::Hub;
use serde_json::{json, Value};

const T0: i64 = 1_762_600_000_000; // 2025-11-08T11:06:40Z
// RFC 7636 appendix B test vector
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

fn cfg() -> Config {
    Config { issuer: "https://hub.example".into(), allowed_logins: vec!["Morami49".into()] }
}
fn p(pairs: &[(&str, &str)]) -> Params {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// Register Claude, authorise, sign in upstream as `login`, return (state, redirect URL or error).
fn sign_in(s: &mut OAuthState, login: &str) -> Result<String, OAuthError> {
    s.register(&json!({"client_name": "Claude", "redirect_uris": [CLAUDE_CALLBACK]}), "c1".into(), T0).unwrap();
    s.authorize(&cfg(), &p(&[("response_type", "code"), ("client_id", "c1"), ("redirect_uri", CLAUDE_CALLBACK),
        ("code_challenge", CHALLENGE), ("code_challenge_method", "S256"), ("state", "claude-state"),
        ("resource", "https://hub.example/mcp")]), "up1".into(), T0).unwrap();
    s.complete(&cfg(), "up1", login, "CODE-1", T0 + 1000)
}

fn exchange(s: &mut OAuthState, verifier: &str) -> Result<Value, OAuthError> {
    s.token(&p(&[("grant_type", "authorization_code"), ("code", "CODE-1"), ("client_id", "c1"),
        ("redirect_uri", CLAUDE_CALLBACK), ("code_verifier", verifier)]), "AT-1", "RT-1", T0 + 2000)
}

#[test]
fn discovery_matches_claude_requirements() {
    let c = cfg();
    let pr = c.protected_resource_metadata();
    assert_eq!(pr["resource"], "https://hub.example/mcp");
    assert_eq!(pr["authorization_servers"][0], "https://hub.example");
    let asm = c.authorization_server_metadata();
    assert_eq!(asm["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(asm["token_endpoint_auth_methods_supported"], json!(["none"]));
    assert_eq!(asm["registration_endpoint"], "https://hub.example/register");
    assert!(c.www_authenticate().starts_with("Bearer resource_metadata=\"https://hub.example/.well-known/oauth-protected-resource\""));
}

#[test]
fn pkce_and_redirects() {
    assert!(pkce_ok(VERIFIER, CHALLENGE));
    assert!(!pkce_ok("x".repeat(43).as_str(), CHALLENGE));
    assert!(!pkce_ok("short", CHALLENGE));
    assert!(redirect_allowed(CLAUDE_CALLBACK));
    assert!(redirect_allowed("http://localhost:3118/callback"));
    assert!(redirect_allowed("http://127.0.0.1:54321/callback"));
    assert!(redirect_allowed("http://localhost/callback"));
    for bad in ["https://claude.ai/api/mcp/auth_callback/x", "https://evil.example/callback", "http://localhost.evil.example/callback",
                "http://localhost:80@evil.example/callback", "http://127.0.0.1:12ab/callback", "http://localhost:3118/other"] {
        assert!(!redirect_allowed(bad), "{bad} must be refused");
    }
}

#[test]
fn registration_refuses_foreign_redirects_and_confidential_clients() {
    let mut s = OAuthState::default();
    assert_eq!(s.register(&json!({"redirect_uris": ["https://evil.example/cb"]}), "x".into(), T0).unwrap_err().error, "invalid_redirect_uri");
    assert_eq!(s.register(&json!({"redirect_uris": [CLAUDE_CALLBACK], "token_endpoint_auth_method": "client_secret_basic"}), "x".into(), T0).unwrap_err().error, "invalid_client_metadata");
    assert!(s.clients.is_empty());
}

#[test]
fn full_flow_issues_tokens_and_authenticates() {
    let mut s = OAuthState::default();
    let url = sign_in(&mut s, "morami49").unwrap(); // login match ignores case
    assert_eq!(url, "https://claude.ai/api/mcp/auth_callback?code=CODE-1&state=claude-state&iss=https%3A%2F%2Fhub.example");
    let t = exchange(&mut s, VERIFIER).unwrap();
    assert_eq!(t["access_token"], "AT-1");
    assert_eq!(t["refresh_token"], "RT-1");
    assert_eq!(s.authenticate(Some("Bearer AT-1"), T0 + 3000), Some("morami49".into()));
    assert_eq!(s.authenticate(Some("Bearer nope"), T0 + 3000), None);
    assert_eq!(s.authenticate(None, T0 + 3000), None);
    assert_eq!(s.authenticate(Some("Bearer AT-1"), T0 + 2000 + ACCESS_TTL_MS), None); // expired
    // only hashes are stored
    let dump = serde_json::to_string(&s).unwrap();
    assert!(!dump.contains("AT-1") && !dump.contains("RT-1") && !dump.contains("CODE-1"));
}

#[test]
fn strangers_cannot_sign_in() {
    let mut s = OAuthState::default();
    let e = sign_in(&mut s, "someone-else").unwrap_err();
    assert_eq!((e.status, e.error), (403, "access_denied"));
    assert!(s.codes.is_empty());
}

#[test]
fn authorize_rejects_bad_requests() {
    let mut s = OAuthState::default();
    s.register(&json!({"redirect_uris": [CLAUDE_CALLBACK]}), "c1".into(), T0).unwrap();
    let base = [("response_type", "code"), ("client_id", "c1"), ("redirect_uri", CLAUDE_CALLBACK),
                ("code_challenge", CHALLENGE), ("code_challenge_method", "S256")];
    let with = |k: &str, v: &str| { let mut q = p(&base); q.insert(k.into(), v.into()); q };
    for (q, want) in [(with("client_id", "unknown"), "invalid_client"), (with("redirect_uri", "http://localhost:1/callback"), "invalid_request"),
                      (with("code_challenge_method", "plain"), "invalid_request"), (with("response_type", "token"), "unsupported_response_type"),
                      (with("resource", "https://other.example/mcp"), "invalid_target")] {
        assert_eq!(s.authorize(&cfg(), &q, "u".into(), T0).unwrap_err().error, want);
    }
    let mut no_pkce = p(&base); no_pkce.remove("code_challenge");
    assert_eq!(s.authorize(&cfg(), &no_pkce, "u".into(), T0).unwrap_err().error, "invalid_request");
    assert!(s.pending.is_empty());
}

#[test]
fn code_rules_pkce_reuse_expiry_client_redirect() {
    // wrong verifier
    let mut s = OAuthState::default(); sign_in(&mut s, "Morami49").unwrap();
    assert_eq!(exchange(&mut s, &"a".repeat(43)).unwrap_err().error, "invalid_grant");
    // reuse revokes what the first exchange issued
    let mut s = OAuthState::default(); sign_in(&mut s, "Morami49").unwrap();
    exchange(&mut s, VERIFIER).unwrap();
    assert_eq!(exchange(&mut s, VERIFIER).unwrap_err().description, "code already used");
    assert_eq!(s.authenticate(Some("Bearer AT-1"), T0 + 3000), None);
    // expired code
    let mut s = OAuthState::default(); sign_in(&mut s, "Morami49").unwrap();
    let late = p(&[("grant_type", "authorization_code"), ("code", "CODE-1"), ("client_id", "c1"), ("redirect_uri", CLAUDE_CALLBACK), ("code_verifier", VERIFIER)]);
    assert_eq!(s.token(&late, "a", "r", T0 + 1000 + CODE_TTL_MS).unwrap_err().description, "code expired");
    // another client, or another redirect
    let mut s = OAuthState::default(); sign_in(&mut s, "Morami49").unwrap();
    let mut other = late.clone(); other.insert("client_id".into(), "c2".into());
    assert_eq!(s.token(&other, "a", "r", T0 + 2000).unwrap_err().error, "invalid_grant");
    let mut redir = late.clone(); redir.insert("redirect_uri".into(), "http://localhost:9/callback".into());
    assert_eq!(s.token(&redir, "a", "r", T0 + 2000).unwrap_err().error, "invalid_grant");
    // a stale upstream state can't be completed
    let mut s = OAuthState::default();
    s.register(&json!({"redirect_uris": [CLAUDE_CALLBACK]}), "c1".into(), T0).unwrap();
    s.authorize(&cfg(), &p(&[("response_type", "code"), ("client_id", "c1"), ("redirect_uri", CLAUDE_CALLBACK),
        ("code_challenge", CHALLENGE), ("code_challenge_method", "S256")]), "up".into(), T0).unwrap();
    assert!(s.complete(&cfg(), "up", "Morami49", "C", T0 + PENDING_TTL_MS + 1).is_err());
}

#[test]
fn refresh_rotates_and_old_token_dies() {
    let mut s = OAuthState::default(); sign_in(&mut s, "Morami49").unwrap(); exchange(&mut s, VERIFIER).unwrap();
    let r = |t: &str| p(&[("grant_type", "refresh_token"), ("refresh_token", t), ("client_id", "c1")]);
    let t2 = s.token(&r("RT-1"), "AT-2", "RT-2", T0 + 5000).unwrap();
    assert_eq!(t2["refresh_token"], "RT-2");
    assert_eq!(s.token(&r("RT-1"), "AT-3", "RT-3", T0 + 6000).unwrap_err().error, "invalid_grant"); // rotated away
    assert_eq!(s.authenticate(Some("Bearer AT-2"), T0 + 6000), Some("Morami49".into()));
    assert_eq!(s.token(&p(&[("grant_type", "password")]), "a", "r", T0).unwrap_err().error, "unsupported_grant_type");
}

#[test]
fn forms_parse_and_encode() {
    let f = parse_form("grant_type=authorization_code&redirect_uri=https%3A%2F%2Fclaude.ai%2Fapi%2Fmcp%2Fauth_callback&x=a+b&bad=%zz");
    assert_eq!(f["redirect_uri"], CLAUDE_CALLBACK);
    assert_eq!(f["x"], "a b");
    assert_eq!(f["bad"], "%zz");
    assert_eq!(enc("a b/c"), "a%20b%2Fc");
}

#[test]
fn iso_timestamps() {
    assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(iso(T0), "2025-11-08T11:06:40.000Z");
    assert_eq!(iso(951_782_400_123), "2000-02-29T00:00:00.123Z"); // leap day
}

#[test]
fn mcp_initialize_list_and_tools() {
    let mut hub = Hub::new();
    let key = KeyPair::from_seed([7; 32]);
    let imp = KeyPair::from_seed([9; 32]);
    hub.import(&imp, vec![("claude-1".into(), json!({"ts": "2026-11-08T10:00:00.000Z", "kind": "comment", "item": "D-001", "body": {"text": "hi"}}))], T0).unwrap();

    let r = handle(&mut hub, "Morami49", &key, &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}}), T0).unwrap();
    assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
    assert!(r["result"]["instructions"].as_str().unwrap().contains("call begin_answer"), "every chat is told to use the guard");
    // BQ-domain-links: chats copy addresses from here, so they must be the nodach.com ones
    let ins = r["result"]["instructions"].as_str().unwrap();
    assert!(ins.contains("https://studio.nodach.com") && ins.contains("https://staging.nodach.com/studio"), "{ins}");
    assert!(handle(&mut hub, "Morami49", &key, &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}), T0).is_none());
    let tools = handle(&mut hub, "Morami49", &key, &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}), T0).unwrap();
    let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["hub_status", "read_events", "read_item", "hub_log", "read_private", "write_private", "write_private_batch", "send_invite", "link_sign_in", "read_profiles", "begin_answer", "end_answer", "resume", "read_claims", "in_flight", "ai_routing", "run_flow", "rehearse_flow", "import_studio_events", "write_event", "what_can_i_do", "run_action"]);

    let call = |hub: &mut Hub, name: &str, args: Value| handle(hub, "Morami49", &key, &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": name, "arguments": args}}), T0 + 60_000).unwrap()["result"].clone();
    // BQ-ai-model-port: the routing table anyone can read; Claude off until SET-ai-routing turns it on
    let ai = call(&mut hub, "ai_routing", json!({}));
    assert_eq!(ai["structuredContent"]["judgment"], json!(["claude"]));
    assert_eq!(ai["structuredContent"]["services"][0]["on"], false);
    assert_eq!(ai["structuredContent"]["services"][0]["takes"], json!(["public", "nodach_work"]));
    let w = call(&mut hub, "write_event", json!({"kind": "answer", "item": "Q-duress", "body": {"code": "Q86", "text": "A"}}));
    assert_eq!(w["isError"], false);
    let doc = w["structuredContent"]["written"].as_str().unwrap().to_string();
    assert!(doc.starts_with("hub-"));
    // it is exported to Studio Web, authored by the signed-in person, and never re-imported
    let (docs, _) = hub.to_studio(0, 100);
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0].0, doc);
    assert_eq!(docs[0].1["author"]["id"], "github:Morami49");
    assert_eq!(docs[0].1["ts"], "2025-11-08T11:07:40.000Z");
    assert!(hub.import(&imp, vec![docs[0].clone()], T0 + 1).unwrap().is_empty());
    // read_events sees both the imported Studio event and the new write
    let r = call(&mut hub, "read_events", json!({"after": 0}));
    let evs = r["structuredContent"]["events"].as_array().unwrap();
    assert_eq!(evs.iter().map(|e| e["doc_id"].as_str().unwrap()).collect::<Vec<_>>(), ["claude-1", doc.as_str()]);
    assert_eq!(r["structuredContent"]["skipped_non_studio"], 2); // importer identity + connector identity (F-55)
    assert_eq!(call(&mut hub, "hub_status", json!({}))["structuredContent"]["verified"], true);
    assert_eq!(call(&mut hub, "hub_status", json!({}))["structuredContent"]["build"], hub_core::mcp::BUILD);
    // bad writes are tool errors, not crashes
    assert_eq!(call(&mut hub, "write_event", json!({"kind": "delete-everything", "body": {}}))["isError"], true);
    assert_eq!(call(&mut hub, "write_event", json!({"kind": "comment", "body": {"text": "no item"}}))["isError"], true);
    assert_eq!(call(&mut hub, "write_event", json!({"kind": "item.create", "item": null, "body": {"title": "no id"}}))["isError"], true);
    // BQ-k1-host: agents may write code versions, never approve them
    let code = call(&mut hub, "write_event", json!({"kind": "item.create", "body": {"id": "CODE-hello", "type": "code", "title": "Hello",
        "meta": {"code": {"lang": "js", "api": 1, "source": "nodach.ready(() => {})", "sha256": "x"}}}}));
    assert_eq!(code["isError"], false);
    let appr = call(&mut hub, "write_event", json!({"kind": "status", "item": "CODE-hello", "body": {"status": "approved", "sha256": "x"}}));
    assert_eq!(appr["isError"], true);
    assert!(appr["structuredContent"]["error"].as_str().unwrap().contains("person's click"));
    let unknown = handle(&mut hub, "Morami49", &key, &json!({"jsonrpc": "2.0", "id": 4, "method": "resources/list"}), T0).unwrap();
    assert_eq!(unknown["error"]["code"], -32601);
}

#[test]
fn f46_pull_with_unbounded_limit_after_writes_does_not_panic() {
    // The worker asks for "everything after N" with usize::MAX after every /mcp call. Once the hub held
    // events, start + usize::MAX overflowed and every later call crashed (found in Nowed's W6 test, 8 Nov).
    let mut hub = Hub::new();
    let key = KeyPair::from_seed([7; 32]);
    let w = |hub: &mut Hub, n: u64| handle(hub, "Morami49", &key, &json!({"jsonrpc": "2.0", "id": n, "method": "tools/call",
        "params": {"name": "write_event", "arguments": {"kind": "comment", "item": "D-128", "body": {"text": format!("write {n}")}}}}), T0 + n as i64).unwrap();
    w(&mut hub, 1);
    let before = hub.status().events;
    assert_eq!(hub.pull(before, usize::MAX).events.len(), 0);
    w(&mut hub, 2);
    assert_eq!(hub.pull(before, usize::MAX).events.len(), 1);
    assert_eq!(hub.pull(usize::MAX, usize::MAX).events.len(), 0);
    let st = handle(&mut hub, "Morami49", &key, &json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": "hub_status", "arguments": {}}}), T0).unwrap();
    assert_eq!(st["result"]["structuredContent"]["events"], 3); // connector identity + 2 writes
}

#[test]
fn import_docs_checks_input_and_import_keeps_authors() {
    use hub_core::mcp::import_docs;
    assert!(import_docs(&json!({})).is_err());
    assert!(import_docs(&json!({"docs": []})).is_err());
    assert!(import_docs(&json!({"docs": [{"doc_id": "a/b", "event": {"ts": "x", "kind": "comment"}}]})).is_err());
    assert!(import_docs(&json!({"docs": [{"doc_id": "a", "event": {"kind": "comment"}}]})).is_err());
    let approve = json!({"ts": "2026-12-08T10:00:00.000Z", "kind": "status", "item": "CODE-x", "body": {"status": "approved", "sha256": "ab"}});
    assert!(import_docs(&json!({"docs": [{"doc_id": "a", "event": approve}]})).unwrap_err().contains("person's click"));
    let ev = json!({"ts": "2026-11-08T22:19:01.000Z", "kind": "comment", "item": "F-58", "branch": "main",
                    "author": {"id": "claude", "label": "Claude", "role": "agent"}, "body": {"text": "hi"}});
    let docs = import_docs(&json!({"docs": [{"doc_id": "claude-11082219-q01", "event": ev}]})).unwrap();
    let mut hub = Hub::new();
    let importer = KeyPair::from_seed([7u8; 32]);
    let made = hub.import(&importer, docs.clone(), T0).unwrap();
    assert_eq!(made.len(), 2); // importer identity + the event
    assert_eq!(hub.import(&importer, docs, T0).unwrap().len(), 0); // repeating is safe
    let key = KeyPair::from_seed([9u8; 32]);
    let r = handle(&mut hub, "Morami49", &key, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "read_events", "arguments": {"after": 0}}}), T0).unwrap();
    let got = &r["result"]["structuredContent"]["events"][0];
    assert_eq!(got["doc_id"], "claude-11082219-q01");
    assert_eq!(got["event"]["author"]["id"], "claude"); // Q99 A: original author kept
}

#[test]
fn f48_repeat_writes_and_f47_unknown_items() {
    let mut hub = Hub::new();
    let key = KeyPair::from_seed([9u8; 32]);
    let call = |hub: &mut Hub, args: Value| handle(hub, "Morami49", &key, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "write_event", "arguments": args}}), T0).unwrap()["result"]["structuredContent"].clone();
    // F-47: an unknown target still writes, with a warning
    let a = call(&mut hub, json!({"kind": "comment", "item": "Q-nope", "body": {"text": "x"}, "idempotency_key": "R-1/1"}));
    assert!(a["warning"].as_str().unwrap().contains("Q-nope"));
    let created = call(&mut hub, json!({"kind": "item.create", "item": null, "body": {"id": "Q-new", "type": "question", "title": "t"}}));
    assert!(created.get("warning").is_none());
    let b = call(&mut hub, json!({"kind": "comment", "item": "Q-new", "body": {"text": "y"}}));
    assert!(b.get("warning").is_none());
    let dup = call(&mut hub, json!({"kind": "item.create", "item": null, "body": {"id": "Q-new", "type": "question", "title": "again"}}));
    assert!(dup["warning"].as_str().unwrap().contains("already exists"));
    // F-48: same key → same doc, nothing added, also after a cold start
    let before = hub.status().events;
    let again = call(&mut hub, json!({"kind": "comment", "item": "Q-nope", "body": {"text": "x"}, "idempotency_key": "R-1/1"}));
    assert_eq!(again["written"], a["written"]);
    assert_eq!(again["repeat"], true);
    assert_eq!(hub.status().events, before);
    let all = hub.pull(0, usize::MAX).events;
    let (mut cold, _) = Hub::restore(all);
    let after_restart = call(&mut cold, json!({"kind": "comment", "item": "Q-nope", "body": {"text": "x"}, "idempotency_key": "R-1/1"}));
    assert_eq!(after_restart["written"], a["written"]);
    assert!(cold.knows_item("Q-new"));
}

#[test]
fn i2_profile_writes_are_checked_first_and_read_back() {
    let mut hub = Hub::new();
    let key = KeyPair::from_seed([9u8; 32]);
    let call = |hub: &mut Hub, name: &str, args: Value| handle(hub, "Morami49", &key, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": name, "arguments": args}}), T0).unwrap()["result"].clone();
    let dev = call(&mut hub, "write_event", json!({"kind": "profile.create", "item": null, "body": {"id": "P-dev", "kind": "developer", "label": "Developer"}}));
    assert_eq!(dev["isError"], false, "{dev}");
    let before = hub.status().events;
    // refused before writing: nothing lands in the record
    for bad in [json!({"kind": "profile.create", "body": {"id": "P-dev", "kind": "work"}}),
                json!({"kind": "account.link", "body": {"identity": "email:nowed@example.com"}}),
                json!({"kind": "connection.create", "body": {"id": "C1", "profile": "P-dev", "tool": "github", "scope": "repo", "secret_ref": "ghp_live"}}),
                json!({"kind": "profile.revoke", "body": {"profile": "P-morami49"}})] {
        let r = call(&mut hub, "write_event", bad.clone());
        assert_eq!(r["isError"], true, "{bad} should be refused");
        assert_eq!(r["structuredContent"]["refused"], true);
    }
    assert_eq!(hub.status().events, before);
    assert_eq!(call(&mut hub, "write_event", json!({"kind": "profile.assign", "body": {"profile": "P-dev", "items": ["D-171"], "migration": true}}))["isError"], false);
    let v = call(&mut hub, "read_profiles", json!({}))["structuredContent"].clone();
    let ids: Vec<&str> = v["profiles"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["P-dev", "P-morami49"]);
    assert_eq!(v["assigned_items"]["P-dev"], 1);
    assert_eq!(hub.profiles().owner_profile("D-171", "Morami49"), "P-dev");
}

#[test]
fn guard_replays_the_17_nov_double_answer() {
    // Two chats get Nowed's "d + can't afford a solicitor" message. The first claims A-spec-identity and answers;
    // the second is told it's a duplicate, can't edit the claimed item, but can still comment.
    let mut hub = Hub::new();
    let key = KeyPair::from_seed([9u8; 32]);
    let call = |hub: &mut Hub, name: &str, args: Value, t: i64| handle(hub, "Morami49", &key, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": name, "arguments": args}}), t).unwrap()["result"].clone();
    let msg = "d. on point 3, I cannot afford a solicitor's check yet";
    let a = call(&mut hub, "begin_answer", json!({"message": msg, "role": "builder", "items": ["A-spec-identity"]}), T0)["structuredContent"].clone();
    let sa = a["session"].as_str().unwrap().to_string();
    assert_eq!(a["claimed"], json!(["A-spec-identity"]));
    assert!(a.get("duplicate_of").is_none());
    assert!(a.get("resume").is_none() && a["resume_omitted"].is_string(), "short mode: no digest unless asked (BQ-hub-short-mode)");
    // a second chat, a minute later, same message with different spacing
    let b = call(&mut hub, "begin_answer", json!({"message": "D. on point 3,  i cannot afford a solicitor's check yet", "role": "builder", "items": ["A-spec-identity", "R-2"]}), T0 + 60_000)["structuredContent"].clone();
    let sb = b["session"].as_str().unwrap().to_string();
    assert_eq!(b["duplicate_of"]["session"], json!(sa));
    assert_eq!(b["duplicate_of"]["still_working"], true);
    assert_eq!(b["claimed"], json!(["R-2"]));
    assert_eq!(b["locked_by_others"][0]["item"], "A-spec-identity");
    let edit = call(&mut hub, "write_event", json!({"kind": "item.edit", "item": "A-spec-identity", "session": sb, "body": {"title": "x"}}), T0 + 61_000);
    assert_eq!(edit["isError"], true);
    let comment = call(&mut hub, "write_event", json!({"kind": "comment", "item": "A-spec-identity", "session": sb, "body": {"text": "adds the missing part"}}), T0 + 62_000);
    assert_eq!(comment["isError"], false, "{comment}");
    assert_eq!(call(&mut hub, "write_event", json!({"kind": "item.edit", "item": "A-spec-identity", "session": sa, "body": {"title": "v1.1"}}), T0 + 63_000)["isError"], false);
    assert_eq!(call(&mut hub, "read_claims", json!({}), T0 + 64_000)["structuredContent"]["active"].as_array().unwrap().len(), 2);
    // the first chat finishes; the item is free again, and a third chat sees the reply id
    assert_eq!(call(&mut hub, "end_answer", json!({"session": sa, "reply": "R-261117-7"}), T0 + 65_000)["isError"], false);
    assert_eq!(call(&mut hub, "write_event", json!({"kind": "item.edit", "item": "A-spec-identity", "body": {"title": "y"}}), T0 + 66_000)["isError"], false);
    let c = call(&mut hub, "begin_answer", json!({"message": msg, "role": "auditor"}), T0 + 67_000)["structuredContent"].clone();
    assert_eq!(c["duplicate_of"]["reply"], "R-261117-7");
    let first = call(&mut hub, "begin_answer", json!({"message": "a new chat's first message", "role": "builder", "resume": true}), T0 + 67_500)["structuredContent"].clone();
    assert!(first["resume"]["rules"].is_array() && first.get("resume_omitted").is_none(), "resume:true still returns the full digest");
    let sc = c["session"].as_str().unwrap();
    assert_eq!(call(&mut hub, "write_event", json!({"kind": "status", "item": "D-1", "session": sc, "body": {"status": "done"}}), T0 + 68_000)["isError"], true, "auditors don't change status");
    // an explorer writes to its own branch, created on first use
    let e = call(&mut hub, "begin_answer", json!({"message": "what if shifts first", "role": "explorer", "items": ["D-work-lane"], "branch": "what-if-shifts"}), T0 + 70_000)["structuredContent"].clone();
    let se = e["session"].as_str().unwrap();
    assert_eq!(call(&mut hub, "write_event", json!({"kind": "item.edit", "item": "D-work-lane", "session": se, "body": {"title": "t"}}), T0 + 71_000)["isError"], false);
    let (docs, _) = hub.to_studio(0, 500);
    let last = &docs.last().unwrap().1;
    assert_eq!(last["branch"], "what-if-shifts");
    assert!(docs.iter().any(|(_, ev)| ev["kind"] == "branch.create" && ev["body"]["name"] == "what-if-shifts"));
    assert!(!docs.iter().any(|(_, ev)| ev.to_string().contains("solicitor")), "the message text is never stored");
    assert_eq!(call(&mut hub, "begin_answer", json!({"message": "x", "role": "explorer"}), T0)["isError"], true);
}

#[test]
fn reply_number_reserve_two_chats_never_get_the_same_reply_id() {
    // The 10-11 Dec case (R-261210-400, -409, R-261211-415): two chats at once were both told the same next_reply.
    let mut hub = Hub::new();
    let key = KeyPair::from_seed([9u8; 32]);
    let call = |hub: &mut Hub, name: &str, args: Value, t: i64| handle(hub, "Morami49", &key, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": name, "arguments": args}}), t).unwrap()["result"].clone();
    let a = call(&mut hub, "begin_answer", json!({"message": "go on the lead", "role": "builder"}), T0)["structuredContent"].clone();
    let b = call(&mut hub, "begin_answer", json!({"message": "go on the other lane", "role": "builder"}), T0 + 1000)["structuredContent"].clone();
    let (sa, sb) = (a["session"].as_str().unwrap().to_string(), b["session"].as_str().unwrap().to_string());
    assert_eq!(a["next_reply"], "R-251108-1");
    assert_eq!(b["next_reply"], "R-251108-2", "the second chat skips the number the first holds");
    // (1) the second chat can't write the first's number, and is told who holds it
    let stolen = call(&mut hub, "write_event", json!({"kind": "item.create", "session": sb, "body": {"id": "R-251108-1", "type": "reply", "title": "x"}}), T0 + 2000);
    assert_eq!(stolen["isError"], true);
    assert!(stolen.to_string().contains(&format!("held by session {sa}")), "{stolen}");
    let lead = call(&mut hub, "write_event", json!({"kind": "item.create", "session": sa, "body": {"id": "R-251108-1", "type": "reply", "title": "lead"}}), T0 + 3000);
    assert_eq!(lead["isError"], false, "{lead}");
    // (3)(4) the other chat still adds to the lead reply, as an addendum; the lead hears of it
    let add = call(&mut hub, "write_event", json!({"kind": "comment", "item": "R-251108-1", "session": sb, "body": {"text": "and the costs", "addendum": true}}), T0 + 4000);
    assert_eq!(add["isError"], false, "{add}");
    let c = call(&mut hub, "begin_answer", json!({"message": "next", "role": "builder", "last_reply": "R-251108-1"}), T0 + 5000)["structuredContent"].clone();
    assert_eq!(c["catch_up"]["writes"][0]["kind"], "addendum", "{c}");
    // (2) an unused hold is skipped for good: b never wrote 2, so c gets 3 and, after b ends, d gets 4
    assert_eq!(c["next_reply"], "R-251108-3");
    assert_eq!(call(&mut hub, "end_answer", json!({"session": sb}), T0 + 6000)["isError"], false);
    let d = call(&mut hub, "begin_answer", json!({"message": "after", "role": "builder"}), T0 + 7000)["structuredContent"].clone();
    assert_eq!(d["next_reply"], "R-251108-4");
    // once b's session has ended, its number may be written (a late write isn't lost), but is never handed out again
    assert_eq!(call(&mut hub, "write_event", json!({"kind": "item.create", "body": {"id": "R-251108-2", "type": "reply", "title": "late"}}), T0 + 8000)["isError"], false);
}

#[test]
fn a_tenant_sees_and_writes_only_their_space() {
    // A1 d step one: before Insydr signs in, a member must never see Nodach's governance or other spaces.
    let mut hub = Hub::new();
    hub.set_owners(vec!["Morami49".into()]);
    let key = KeyPair::from_seed([9u8; 32]);
    let call = |hub: &mut Hub, who: &str, name: &str, args: Value| handle(hub, who, &key, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": name, "arguments": args}}), T0).unwrap()["result"].clone();
    let w = |hub: &mut Hub, who: &str, args: Value| call(hub, who, "write_event", args);
    assert_eq!(w(&mut hub, "Morami49", json!({"kind": "item.create", "item": null, "body": {"id": "D-nodach-org-model", "type": "decision", "title": "ownership"}}))["isError"], false);
    assert_eq!(w(&mut hub, "Morami49", json!({"kind": "item.create", "item": null, "body": {"id": "INSYDR-pilot", "type": "asset", "title": "pilot board"}}))["isError"], false);
    // a member can't grant themselves anything
    let forged = w(&mut hub, "nassar-insydr", json!({"kind": "access.grant", "item": null, "body": {"login": "nassar-insydr", "prefixes": ["D-"]}}));
    assert_eq!(forged["structuredContent"]["refused"], true, "{forged}");
    assert_eq!(w(&mut hub, "Morami49", json!({"kind": "access.grant", "item": null, "body": {"login": "nassar-insydr", "prefixes": ["INSYDR-"]}}))["isError"], false);
    let seen = call(&mut hub, "nassar-insydr", "read_events", json!({"after": 0, "limit": 200}))["structuredContent"]["events"].clone();
    let ids: Vec<String> = seen.as_array().unwrap().iter().filter_map(|d| d["event"]["body"]["id"].as_str().map(String::from)).collect();
    assert_eq!(ids, ["INSYDR-pilot"], "the member sees their space only");
    assert_eq!(w(&mut hub, "nassar-insydr", json!({"kind": "comment", "item": "INSYDR-pilot", "body": {"text": "start with the hotel fit-out"}}))["isError"], false);
    assert_eq!(w(&mut hub, "nassar-insydr", json!({"kind": "comment", "item": "D-nodach-org-model", "body": {"text": "hi"}}))["structuredContent"]["refused"], true);
    let owner_sees = call(&mut hub, "Morami49", "read_events", json!({"after": 0, "limit": 200}))["structuredContent"]["events"].as_array().unwrap().len();
    assert_eq!(owner_sees, 4, "the owner sees everything: two items, the grant and the tenant's comment");
}

#[test]
fn link_sign_in_hashes_the_address_and_is_owner_only() {
    // F-two-accounts-one-person: the owner links their Gmail once; the record holds only its hash.
    let mut hub = Hub::new();
    hub.set_owners(vec!["Morami49".into()]);
    let key = KeyPair::from_seed([9u8; 32]);
    let call = |hub: &mut Hub, who: &str, args: Value| handle(hub, who, &key, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "link_sign_in", "arguments": args}}), T0).unwrap()["result"].clone();
    let r = call(&mut hub, "friend", json!({"email": "owner.test@gmail.com"}));
    assert_eq!(r["structuredContent"]["refused"], true, "non-owners can't link: {r}");
    let r = call(&mut hub, "Morami49", json!({"email": "Owner.Test@gmail.com"}));
    assert_eq!(r["isError"], false, "{r}");
    assert_eq!(r["structuredContent"]["sign_in_as"], "Morami49");
    assert!(!r.to_string().to_ascii_lowercase().contains("owner.test"), "the address is never returned");
    let (docs, _) = hub.to_studio(0, 500);
    assert!(!docs.iter().any(|(_, ev)| ev.to_string().to_ascii_lowercase().contains("owner.test")), "nor stored");
    let h = hub_core::session::email_hash("owner.test@gmail.com");
    assert_eq!(hub.profiles().sign_in_login_for_email_hash(&h).as_deref(), Some("morami49"));
    assert_eq!(call(&mut hub, "Morami49", json!({"email": "owner.test@gmail.com"}))["isError"], true, "already linked");
    assert_eq!(call(&mut hub, "Morami49", json!({"email": "not an email"}))["isError"], true);
    let r = call(&mut hub, "Morami49", json!({"email": "owner.test@gmail.com", "unlink": true}));
    assert_eq!(r["isError"], false, "{r}");
    assert_eq!(hub.profiles().sign_in_login_for_email_hash(&h), hub_core::session::login_for_hash(&h));
}

#[test]
fn a_brief_pauses_redirects_and_resumes_an_agent() {
    // BQ-in-flight-briefs (215b a, 215c c): Nowed briefs an agent account; it works under a session tied to the Brief.
    // Pausing it stops the agent's next write (a report still goes through); a member without 'run agents' can't steer.
    let mut hub = Hub::new();
    hub.set_owners(vec!["Morami49".into()]);
    let key = KeyPair::from_seed([9u8; 32]);
    let call = |hub: &mut Hub, who: &str, name: &str, args: Value, t: i64| handle(hub, who, &key, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": name, "arguments": args}}), t).unwrap()["result"].clone();
    let ok = |r: &Value| assert_eq!(r["isError"], false, "{r}");
    ok(&call(&mut hub, "Morami49", "write_event", json!({"kind": "teamspace.create", "item": "TS-f", "body": {"id": "TS-f", "label": "Foundry"}}), T0));
    for who in ["sam", "nassar"] {
        ok(&call(&mut hub, "Morami49", "write_event", json!({"kind": "member.invite", "item": "TS-f", "body": {"teamspace": "TS-f", "profile": format!("P-{who}"), "role": "member"}}), T0));
        ok(&call(&mut hub, who, "write_event", json!({"kind": "member.join", "item": "TS-f", "body": {"teamspace": "TS-f"}}), T0));
    }
    ok(&call(&mut hub, "Morami49", "write_event", json!({"kind": "item.create", "item": null, "body": {"id": "BRIEF-deploy", "type": "brief", "title": "Fix the deploy check",
        "status": "open", "teamspace": "TS-f", "meta": {"goal": "Green deploy check", "done_means": "RUNS-hub-deploy passes", "limits": {"touch": ["scripts/"], "risk": "low"},
        "holder": "sam", "budget": "2 h", "deadline": "2026-11-28"}}}), T0));
    ok(&call(&mut hub, "Morami49", "write_event", json!({"kind": "item.create", "item": null, "body": {"id": "N-check", "type": "idea", "title": "Deploy check", "teamspace": "TS-f"}}), T0));

    let b = call(&mut hub, "sam", "begin_answer", json!({"message": "work BRIEF-deploy", "role": "builder", "items": ["N-check"], "brief": "BRIEF-deploy"}), T0 + 1000)["structuredContent"].clone();
    let sid = b["session"].as_str().unwrap().to_string();
    assert_eq!((b["brief"]["status"].as_str(), b["brief"]["goal"].as_str()), (Some("open"), Some("Green deploy check")), "{b}");
    let flight = call(&mut hub, "Morami49", "in_flight", json!({}), T0 + 2000)["structuredContent"].clone();
    assert_eq!(flight["in_flight"][0]["id"], "BRIEF-deploy");
    assert_eq!(flight["in_flight"][0]["claims"][0]["session"], json!(sid), "In flight shows who holds it now");
    let w = call(&mut hub, "sam", "write_event", json!({"kind": "item.edit", "item": "N-check", "session": sid, "body": {"title": "Deploy check v2"}}), T0 + 3000);
    ok(&w);
    assert_eq!(w["structuredContent"]["brief"]["status"], "open");

    // a member can't steer; the Owner can, even though the agent's session is live
    let r = call(&mut hub, "nassar", "write_event", json!({"kind": "status", "item": "BRIEF-deploy", "body": {"status": "paused"}}), T0 + 4000);
    assert_eq!(r["structuredContent"]["refused"], true, "{r}");
    assert!(r.to_string().contains("run agents"), "{r}");
    ok(&call(&mut hub, "Morami49", "write_event", json!({"kind": "comment", "item": "BRIEF-deploy", "body": {"text": "Only touch smoke_hub.py", "redirect": true}}), T0 + 5000));
    let w = call(&mut hub, "sam", "write_event", json!({"kind": "item.edit", "item": "N-check", "session": sid, "body": {"title": "v3"}}), T0 + 6000);
    assert_eq!(w["structuredContent"]["brief"]["redirect"]["text"], "Only touch smoke_hub.py", "the next write tells the agent: {w}");
    ok(&call(&mut hub, "Morami49", "write_event", json!({"kind": "status", "item": "BRIEF-deploy", "body": {"status": "paused"}}), T0 + 7000));

    // paused: the agent's next step is refused; its report is not; it can't resume itself or start a new session
    let w = call(&mut hub, "sam", "write_event", json!({"kind": "item.edit", "item": "N-check", "session": sid, "body": {"title": "v4"}}), T0 + 8000);
    assert_eq!(w["structuredContent"]["refused"], true);
    assert!(w["structuredContent"]["error"].as_str().unwrap().contains("paused by Morami49"), "{w}");
    ok(&call(&mut hub, "sam", "write_event", json!({"kind": "comment", "item": "BRIEF-deploy", "session": sid,
        "body": {"text": "Stopped after the title edit", "report": {"did": "renamed N-check", "why": "the brief's goal"}}}), T0 + 9000));
    assert_eq!(call(&mut hub, "sam", "write_event", json!({"kind": "status", "item": "BRIEF-deploy", "session": sid, "body": {"status": "running"}}), T0 + 9500)["isError"], true);
    assert_eq!(call(&mut hub, "sam", "begin_answer", json!({"message": "again", "role": "builder", "brief": "BRIEF-deploy"}), T0 + 10_000)["isError"], true);
    let flight = call(&mut hub, "Morami49", "in_flight", json!({}), T0 + 11_000)["structuredContent"].clone();
    assert_eq!(flight["in_flight"][0]["status"], "paused");
    assert_eq!(flight["in_flight"][0]["last_report"]["report"]["did"], "renamed N-check");

    // resumed: work goes on; stopped: it leaves In flight
    ok(&call(&mut hub, "Morami49", "write_event", json!({"kind": "status", "item": "BRIEF-deploy", "body": {"status": "running"}}), T0 + 12_000));
    ok(&call(&mut hub, "sam", "write_event", json!({"kind": "item.edit", "item": "N-check", "session": sid, "body": {"title": "v5"}}), T0 + 13_000));
    ok(&call(&mut hub, "Morami49", "write_event", json!({"kind": "status", "item": "BRIEF-deploy", "body": {"status": "stopped"}}), T0 + 14_000));
    assert_eq!(call(&mut hub, "Morami49", "in_flight", json!({}), T0 + 15_000)["structuredContent"]["in_flight"], json!([]));
}

#[test]
fn a_fork_catches_up_and_reads_one_item() {
    // AUD-process-261127 L: an edited message forks the chat. Fork 1 wrote R-261128-258; fork 2 only knows R-261128-257.
    let mut hub = Hub::new();
    hub.set_owners(vec!["Morami49".into()]);
    let key = KeyPair::from_seed([9u8; 32]);
    let call = |hub: &mut Hub, name: &str, args: Value, t: i64| handle(hub, "Morami49", &key, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": name, "arguments": args}}), t).unwrap()["result"].clone();
    let w = |hub: &mut Hub, args: Value, t: i64| assert_eq!(call(hub, "write_event", args, t)["isError"], false);
    w(&mut hub, json!({"kind": "item.create", "item": null, "body": {"id": "R-261128-257", "type": "reply", "title": "send the mind map"}}), T0);
    w(&mut hub, json!({"kind": "item.create", "item": null, "body": {"id": "D-grid-rules", "type": "decision", "title": "Grid rules", "body": "v1"}}), T0 + 1000);
    w(&mut hub, json!({"kind": "answer", "item": "R-261128-257", "body": {"code": "257a b", "text": "screenshot"}}), T0 + 2000);
    w(&mut hub, json!({"kind": "item.create", "item": null, "body": {"id": "R-261128-258", "type": "reply", "title": "yes, I can read it"}}), T0 + 3000);
    w(&mut hub, json!({"kind": "item.edit", "item": "D-grid-rules", "body": {"body": "v2"}}), T0 + 4000);
    let b = call(&mut hub, "begin_answer", json!({"message": "the same edited message", "role": "builder", "last_reply": "R-261128-257"}), T0 + 5000)["structuredContent"].clone();
    assert_eq!(b["next_reply"], "R-251108-259", "one past the highest number, dated today: {b}");
    let ids: Vec<&str> = b["catch_up"]["writes"].as_array().unwrap().iter().filter_map(|x| x["id"].as_str().or(x["item"].as_str())).collect();
    assert_eq!(ids, ["D-grid-rules", "R-261128-257", "R-261128-258", "D-grid-rules"], "{b}");
    let item = call(&mut hub, "read_item", json!({"id": "D-grid-rules"}), T0 + 6000)["structuredContent"].clone();
    assert_eq!((item["body"].as_str(), item["history_total"].as_u64()), (Some("v2"), Some(1)));
    assert_eq!(call(&mut hub, "read_item", json!({"id": "D-nope"}), T0 + 6000)["isError"], true);
}

#[test]
fn an_ai_reading_an_old_record_learns_what_its_words_meant_then() {
    // BQ-term-dating (357a a): 'capability' became 'permission'; a reply written before still says 'capability'
    let mut hub = Hub::new();
    hub.set_owners(vec!["Morami49".into()]);
    let key = KeyPair::from_seed([9u8; 32]);
    let call = |hub: &mut Hub, name: &str, args: Value, t: i64| handle(hub, "Morami49", &key, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": name, "arguments": args}}), t).unwrap()["result"].clone();
    let w = |hub: &mut Hub, args: Value, t: i64| assert_eq!(call(hub, "write_event", args, t)["isError"], false);
    let day = 86_400_000;
    w(&mut hub, json!({"kind": "item.create", "item": null, "body": {"id": "DEF-capability", "type": "term", "title": "Capability", "body": "What a key may do."}}), T0);
    w(&mut hub, json!({"kind": "item.create", "item": null, "body": {"id": "R-old", "type": "reply", "title": "Grants", "body": "A grant hands over a capability."}}), T0 + 1000);
    let until = iso(T0 + 2 * day)[..10].to_string();
    w(&mut hub, json!({"kind": "item.create", "item": null, "body": {"id": "DEF-permission", "type": "term", "title": "Permission", "body": "What a key may do.",
        "meta": {"formerly": [{"word": "capability", "until": until}]}}}), T0 + 2 * day);
    w(&mut hub, json!({"kind": "item.edit", "item": "DEF-capability", "body": {"body": "An underlying function."}}), T0 + 2 * day + 1000);
    w(&mut hub, json!({"kind": "item.create", "item": null, "body": {"id": "R-new", "type": "reply", "title": "Capabilities", "body": "A new capability: relays."}}), T0 + 3 * day);
    let old = call(&mut hub, "read_item", json!({"id": "R-old"}), T0 + 4 * day)["structuredContent"].clone();
    assert_eq!(old["words_on_its_date"][0]["word"], "capability", "{old}");
    assert_eq!(old["words_on_its_date"][0]["old_meaning_now_at"], "DEF-permission");
    let new = call(&mut hub, "read_item", json!({"id": "R-new"}), T0 + 4 * day)["structuredContent"].clone();
    assert!(new.get("words_on_its_date").is_none(), "{new}");
    let r = call(&mut hub, "resume", json!({}), T0 + 4 * day)["structuredContent"].clone();
    assert_eq!(r["words_changed"][0]["word"], "capability", "{r}");
    let page = call(&mut hub, "read_events", json!({"after": 0, "limit": 50}), T0 + 4 * day)["structuredContent"].clone();
    let noted: Vec<&str> = page["events"].as_array().unwrap().iter().filter(|d| d.get("words_on_its_date").is_some())
        .filter_map(|d| d["event"]["body"]["id"].as_str()).collect();
    // the term's own first event used the old meaning too, so it gets the note as well
    assert_eq!(noted, ["DEF-capability", "R-old"], "{page}");
}

#[test]
fn a_running_session_learns_of_a_decision_made_after_it_began() {
    // BQ-session-sync C (F-sessions-diverge 3): the K1 session began before D-one-approval was settled, so it still asked
    // Nowed to test on staging. Now its next write carries the decision, and Nowed's answer on its claimed item.
    let mut hub = Hub::new();
    hub.set_owners(vec!["Morami49".into()]);
    let key = KeyPair::from_seed([9u8; 32]);
    let call = |hub: &mut Hub, name: &str, args: Value, t: i64| handle(hub, "Morami49", &key, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": name, "arguments": args}}), t).unwrap()["result"].clone();
    let ok = |r: &Value| { assert_eq!(r["isError"], false, "{r}"); r["structuredContent"].clone() };
    ok(&call(&mut hub, "write_event", json!({"kind": "item.create", "item": null, "body": {"id": "BQ-k1", "type": "build", "title": "K1"}}), T0));
    ok(&call(&mut hub, "write_event", json!({"kind": "item.create", "item": null, "body": {"id": "G-old", "type": "rule", "title": "already known"}}), T0));
    let k1 = ok(&call(&mut hub, "begin_answer", json!({"message": "build K1", "role": "builder", "items": ["BQ-k1"]}), T0 + 1000));
    let sid = k1["session"].as_str().unwrap().to_string();
    let w = ok(&call(&mut hub, "write_event", json!({"kind": "comment", "item": "BQ-k1", "session": sid, "body": {"text": "step 1"}}), T0 + 2000));
    assert_eq!(w["since_you_began"]["count"], 0, "nothing new yet, and the session's own writes never count: {w}");

    // another chat settles a decision and Nowed answers on K1's item
    let other = ok(&call(&mut hub, "begin_answer", json!({"message": "one approval?", "role": "builder", "items": ["D-one-approval"]}), T0 + 3000));
    ok(&call(&mut hub, "write_event", json!({"kind": "item.create", "item": null, "session": other["session"],
        "body": {"id": "D-one-approval", "type": "decision", "title": "One approval per change", "status": "agreed"}}), T0 + 4000));
    // Nowed answers in Studio Web (claims lock the item for other sessions; his own answer comes in by Studio's sync)
    hub.import(&key, vec![("web-1".into(), json!({"ts": iso(T0 + 5000), "kind": "answer", "item": "BQ-k1", "branch": "main",
        "body": {"code": "370b a", "text": "an agent runs the staging trial"}, "author": {"id": "github:Morami49", "role": "owner"}}))], T0 + 5000).unwrap();
    ok(&call(&mut hub, "write_event", json!({"kind": "answer", "item": "G-old", "body": {"code": "x", "text": "not K1's item"}}), T0 + 5500));

    let w = ok(&call(&mut hub, "write_event", json!({"kind": "comment", "item": "BQ-k1", "session": sid, "body": {"text": "step 2"}}), T0 + 6000));
    let s = &w["since_you_began"];
    assert_eq!(s["count"], 2, "{w}");
    assert_eq!((s["writes"][0]["kind"].as_str(), s["writes"][0]["id"].as_str()), (Some("new"), Some("D-one-approval")));
    assert_eq!((s["writes"][1]["kind"].as_str(), s["writes"][1]["code"].as_str()), (Some("answer"), Some("370b a")));
    assert_eq!(s["since"], json!(iso(T0 + 1000)));
    let plain = ok(&call(&mut hub, "write_event", json!({"kind": "comment", "item": "BQ-k1", "body": {"text": "no session"}}), T0 + 7000));
    assert!(plain.get("since_you_began").is_none(), "only a session has a start to compare with");
}

// ------------------------------------------------------------ BQ-connector-flows (442a a)
fn flow_call(hub: &mut Hub, who: &str, name: &str, args: Value) -> Value {
    let key = KeyPair::from_seed([7; 32]);
    handle(hub, who, &key, &json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": name, "arguments": args}}), T0 + 60_000).unwrap()["result"].clone()
}

#[test]
fn connector_flows_agent_draws_a_flow_the_hub_can_plan() {
    let mut hub = Hub::new();
    hub.set_owners(vec!["Morami49".into()]);
    let node = |id: &str, step: &str, config: Value| json!({"kind": "flow.node", "item": null,
        "body": {"board": "agent-demo", "id": id, "step": step, "title": format!("{step} step"), "config": config, "x": 40, "y": 80}});
    for n in [node("items", "fetch", json!({"url": "https://example.org/list.json", "list": "items"})),
              node("sort", "ai", json!({"prompt": "One word for {{title}}", "data_class": "public", "set": "tag"})),
              node("post", "post", json!({"item": "LOBBY-agent-demo", "text": "{{title}}: {{tag}}"}))] {
        let r = flow_call(&mut hub, "Morami49", "write_event", n);
        assert_eq!(r["isError"], false, "{r}");
    }
    for (id, from, to) in [("w1", "items", "sort"), ("w2", "sort", "post")] {
        let r = flow_call(&mut hub, "Morami49", "write_event", json!({"kind": "flow.wire", "item": null, "body": {"board": "agent-demo", "id": id, "from": from, "to": to}}));
        assert_eq!(r["isError"], false, "{r}");
    }
    // the hub reads the agent's drawing exactly as it reads Studio's canvas, and plans it from the first step
    let (docs, _, _, _) = hub.studio_events(0, usize::MAX);
    let evs: Vec<Value> = docs.iter().filter_map(|d| d.get("event").cloned()).collect();
    let flow = hub_core::flows::fold(&evs, "agent-demo");
    assert_eq!(flow.nodes.len(), 3);
    assert_eq!(hub_core::flows::plan(&flow, "items").unwrap(), ["items", "sort", "post"]);
    assert_eq!(evs[0]["via"], "claude-connector", "the record says an agent drew it");
}

#[test]
fn connector_flows_refuse_bad_shapes_and_non_owners() {
    let mut hub = Hub::new();
    hub.set_owners(vec!["Morami49".into()]);
    let w = |hub: &mut Hub, who: &str, kind: &str, body: Value| flow_call(hub, who, "write_event", json!({"kind": kind, "item": null, "body": body}));
    let bad = [("flow.node", json!({"id": "a", "step": "shell", "title": "x"}), "step must be one of"),
               ("flow.node", json!({"id": "a b", "step": "ai"}), "needs an id"),
               ("flow.node", json!({"id": "a", "step": "ai", "config": "rm -rf"}), "config is an object"),
               ("flow.wire", json!({"id": "w", "from": "a", "to": "a"}), "can't join a step to itself"),
               ("flow.wire", json!({"id": "w", "from": "a"}), "needs from and to")];
    for (kind, body, why) in bad {
        let r = w(&mut hub, "Morami49", kind, body);
        assert_eq!(r["isError"], true);
        assert!(r["structuredContent"]["error"].as_str().unwrap().contains(why), "{r}");
    }
    // deleting a step needs only its id
    assert_eq!(w(&mut hub, "Morami49", "flow.node", json!({"id": "a", "deleted": true}))["isError"], false);
    // someone who isn't an owner can't draw on the shared canvas
    let r = w(&mut hub, "mallory", "flow.node", json!({"id": "a", "step": "ai"}));
    assert_eq!(r["structuredContent"]["refused"], true, "{r}");
    // running needs the hub Worker (network); this copy says so instead of pretending
    let r = flow_call(&mut hub, "Morami49", "run_flow", json!({"board": "agent-demo", "start": "items"}));
    assert!(r["structuredContent"]["error"].as_str().unwrap().contains("hub Worker"), "{r}");
}

/// F-wh-261223-rehearsal-arg-dropped (540b a): rehearsing has a tool of its own that can only rehearse, so a chat
/// whose tool list predates it fails loudly ("no such tool") instead of quietly running for real.
#[test]
fn rehearsal_mode_rehearse_flow_tool_can_only_rehearse() {
    let mut hub = Hub::new();
    let key = KeyPair::from_seed([7; 32]);
    let tools = handle(&mut hub, "Morami49", &key, &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}), T0).unwrap();
    let list = tools["result"]["tools"].as_array().unwrap();
    let t = |n: &str| list.iter().find(|t| t["name"] == n).unwrap().clone();
    let rf = t("rehearse_flow");
    let props: Vec<&str> = rf["inputSchema"]["properties"].as_object().unwrap().keys().map(String::as_str).collect();
    assert!(props.contains(&"start") && props.contains(&"play_self"));
    assert!(!props.contains(&"rehearsal") && !props.contains(&"step_by_step"), "nothing in it can turn a rehearsal into a real run: {props:?}");
    assert!(rf["description"].as_str().unwrap().contains("can only ever rehearse"));
    assert!(t("run_flow")["description"].as_str().unwrap().contains("To rehearse, use rehearse_flow"));
    // this copy of the hub can't run flows, and says so for both
    let r = flow_call(&mut hub, "Morami49", "rehearse_flow", json!({"board": "b", "start": "s"}));
    assert!(r["structuredContent"]["error"].as_str().unwrap().contains("rehearse_flow runs on the hub Worker"), "{r}");
}
