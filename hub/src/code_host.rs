//! The code-host port on this Worker (BQ-code-host-port; logic and tests in hub_core::code_host).
//!
//! The hub drives held-PR approvals itself: its alarm (every 10 minutes) refreshes each held PR's approval item, and
//! the second device's confirm merges at once. GitHub is the first adapter, reached as the keeper App
//! (nodach-studio-keeper) with an installation token minted here from the App's key (RS256 via WebCrypto).
//!
//! Settings: CODE_HOST_MODE "live" (production), "dry-run" (staging: reads the real repository, never changes it) or
//! "off"; CODE_HOST_REPO (default Morami49/nodach-studio). Secrets, added by hand in Cloudflare
//! (RULE-seeds-never-made-by-ci): KEEPER_APP_ID and KEEPER_APP_PRIVATE_KEY (the App's .pem, as downloaded).
//! Without them the port says so in the hub log and does nothing; approved-merge.yml keeps working as the fallback.

use super::Record;
use hub_core::code_host::{self, GitHub, Mode, Transport, Write};
use hub_core::mcp;
use serde_json::{json, Value};
use worker::js_sys::{Array, Function, Object, Promise, Reflect, Uint8Array};
use worker::wasm_bindgen::{JsCast, JsValue};
use worker::wasm_bindgen_futures::JsFuture;
use worker::*;

const API: &str = "https://api.github.com";
pub(crate) const DEFAULT_REPO: &str = "Morami49/nodach-studio";
/// The alarm's period: the code-host pass runs on every tick, the hourly work once an hour.
pub(crate) const TICK_MS: i64 = 600_000;

/// Milliseconds from `now` to the next tick (a minute past each 10-minute mark).
pub(crate) fn next_tick(now: i64) -> i64 { TICK_MS - now.rem_euclid(TICK_MS) + 60_000 }

async fn gh_fetch(auth: &str, method: &str, path: &str, body: Option<Value>) -> std::result::Result<(u16, Value), String> {
    let e = |x: worker::Error| x.to_string();
    let h = Headers::new();
    h.set("accept", "application/vnd.github+json").map_err(e)?;
    h.set("x-github-api-version", "2022-11-28").map_err(e)?;
    h.set("user-agent", "nodach-hub-code-host").map_err(e)?;
    h.set("authorization", auth).map_err(e)?;
    let m = match method { "POST" => Method::Post, "PUT" => Method::Put, "DELETE" => Method::Delete, "PATCH" => Method::Patch, _ => Method::Get };
    let mut init = RequestInit::new();
    init.with_method(m).with_headers(h);
    if let Some(b) = body {
        init.with_body(Some(JsValue::from_str(&b.to_string())));
    }
    let mut r = Fetch::Request(Request::new_with_init(&format!("{API}{path}"), &init).map_err(e)?).send().await.map_err(e)?;
    let status = r.status_code();
    let text = r.text().await.unwrap_or_default();
    Ok((status, serde_json::from_str(&text).unwrap_or(Value::Null)))
}

struct Installation { token: String }

impl Transport for Installation {
    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> std::result::Result<(u16, Value), String> {
        gh_fetch(&format!("token {}", self.token), method, path, body).await
    }
}

fn js(e: JsValue) -> String { e.as_string().unwrap_or_else(|| format!("{e:?}")).chars().take(160).collect() }

/// RS256 over `data` with a PKCS#8 RSA key, by the runtime's WebCrypto (constant-time, no RSA crate in the Worker).
async fn rs256(pkcs8: &[u8], data: &[u8]) -> std::result::Result<Vec<u8>, String> {
    let crypto = Reflect::get(&worker::js_sys::global(), &"crypto".into()).map_err(js)?;
    let subtle = Reflect::get(&crypto, &"subtle".into()).map_err(js)?;
    let call = |name: &str, args: Array| -> std::result::Result<Promise, String> {
        let f: Function = Reflect::get(&subtle, &name.into()).map_err(js)?.dyn_into().map_err(js)?;
        f.apply(&subtle, &args).map_err(js)?.dyn_into::<Promise>().map_err(js)
    };
    let alg = Object::new();
    Reflect::set(&alg, &"name".into(), &"RSASSA-PKCS1-v1_5".into()).map_err(js)?;
    Reflect::set(&alg, &"hash".into(), &"SHA-256".into()).map_err(js)?;
    let usages = Array::of1(&"sign".into());
    let import = Array::of5(&"pkcs8".into(), &Uint8Array::from(pkcs8).into(), &alg, &JsValue::FALSE, &usages);
    let key = JsFuture::from(call("importKey", import)?).await.map_err(|e| format!("the keeper App key didn't import: {}", js(e)))?;
    let sig = JsFuture::from(call("sign", Array::of3(&alg, &key, &Uint8Array::from(data).into()))?).await.map_err(js)?;
    Ok(Uint8Array::new(&sig).to_vec())
}

impl Record {
    pub(crate) fn code_host_mode(&self) -> Mode {
        Mode::parse(&self.env.var("CODE_HOST_MODE").map(|v| v.to_string()).unwrap_or_default())
    }

    fn code_host_repo(&self) -> String {
        self.env.var("CODE_HOST_REPO").map(|v| v.to_string()).ok().filter(|r| r.contains('/')).unwrap_or_else(|| DEFAULT_REPO.into())
    }

    /// An installation token for `repo`, as the keeper App: App JWT → the repository's installation → its token.
    async fn keeper_token(&self, repo: &str, now: i64) -> std::result::Result<String, String> {
        let (Some(id), Some(pem)) = (self.secret_opt("KEEPER_APP_ID"), self.secret_opt("KEEPER_APP_PRIVATE_KEY")) else {
            return Err("not configured: add KEEPER_APP_ID and KEEPER_APP_PRIVATE_KEY to this hub's Worker in Cloudflare".into());
        };
        let input = code_host::app_jwt_input(&id, now / 1000);
        let sig = rs256(&code_host::pkcs8_der(&pem)?, input.as_bytes()).await?;
        let jwt = format!("Bearer {input}.{}", code_host::b64url(&sig));
        let (st, v) = gh_fetch(&jwt, "GET", &format!("/repos/{repo}/installation"), None).await?;
        let inst = v.get("id").and_then(Value::as_u64).filter(|_| st == 200)
            .ok_or_else(|| format!("the keeper App isn't installed on {repo} (GitHub answered {st})"))?;
        let (st, v) = gh_fetch(&jwt, "POST", &format!("/app/installations/{inst}/access_tokens"), None).await?;
        v.get("token").and_then(Value::as_str).filter(|_| st == 201).map(str::to_string)
            .ok_or_else(|| format!("GitHub refused the installation token ({st})"))
    }

    /// One write, signed as the code-host agent; a write whose key is already on the record is skipped.
    fn code_host_write(&self, w: &Write, now: i64) -> std::result::Result<bool, String> {
        if self.hub.borrow().as_ref().unwrap().written_with(&w.idem).is_some() { return Ok(false); }
        let key = self.connector_key().map_err(|e| e.to_string())?;
        let made = self.hub.borrow_mut().as_mut().unwrap().write(&key, "code host", w.event(&mcp::iso(now), "github"), now)
            .map_err(|e| format!("{e:?}"))?;
        self.persist(&made).map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// The port as the keeper App, or why not (logged).
    async fn code_host_host(&self, now: i64, mode_s: &str) -> std::result::Result<GitHub<Installation>, Value> {
        let repo = self.code_host_repo();
        match self.keeper_token(&repo, now).await {
            Ok(token) => Ok(GitHub { repo, t: Installation { token } }),
            Err(e) => {
                self.log(now, "/code-host", "token", if e.starts_with("not configured") { "not configured" } else { "failed" }, "code-host");
                Err(json!({"mode": mode_s, "error": e}))
            }
        }
    }

    /// One pass through the port: refresh held PRs' approvals (when `refresh`), then merge what two devices approved,
    /// then put hold back where an approval no longer covers its PR (BQ-approvals-misfire). `only`: the second
    /// confirm's pass acts on its own approval and nothing else.
    /// Returns what it did and whether to come back in a minute (a merge waiting on the hold check).
    pub(crate) async fn code_host_pass(&self, now: i64, refresh: bool, only: Option<&str>) -> (Value, bool) {
        let mode = self.code_host_mode();
        if mode == Mode::Off { return (json!({"mode": "off"}), false); }
        let mode_s = if mode == Mode::Live { "live" } else { "dry-run" };
        let host = match self.code_host_host(now, mode_s).await { Ok(h) => h, Err(v) => return (v, false) };
        let (mut lines, mut written, mut soon, mut merged) = (vec![], 0, false, vec![]);
        let mut apply = |writes: &[Write], lines: &mut Vec<String>| for w in writes {
            match self.code_host_write(w, now) { Ok(true) => written += 1, Ok(false) => {}, Err(e) => lines.push(format!("{}: write refused: {e}", w.idem)) }
        };
        if refresh {
            let st = self.approvals_state();
            let existing = |id: &str| st.as_ref().and_then(|s| s.get(id)).map(code_host::existing_meta);
            match code_host::refresh(&host, existing).await {
                Ok(p) => { apply(&p.writes, &mut lines); lines.extend(p.lines); }
                Err(e) => lines.push(format!("refresh: {e}")),
            }
        }
        let ready = self.approvals_state().map(|s| s.ready()).unwrap_or_default();
        if !ready.is_empty() {
            let p = code_host::merge_ready(&host, &ready, mode, only).await;
            apply(&p.writes, &mut lines);
            lines.extend(p.lines);
            soon = p.soon;
            merged = p.merged;
        }
        let needs: Vec<(String, u64)> = self.approvals_state().map(|s| s.needs_hold()).unwrap_or_default()
            .into_iter().filter(|(id, _)| only.is_none_or(|o| o == id)).collect();
        if !needs.is_empty() {
            let p = code_host::restore_holds(&host, &needs, mode).await;
            apply(&p.writes, &mut lines);
            lines.extend(p.lines);
        }
        let outcome = if !merged.is_empty() { "merged" } else if soon { "waiting" } else { "ok" };
        self.log(now, "/code-host", if refresh { "pass" } else { "confirm" }, outcome, "code-host");
        (json!({"mode": mode_s, "adapter": "github", "written": written, "merged": merged, "soon": soon, "lines": lines}), soon)
    }

    /// BQ-approvals-misfire: a withdrawn approval's PR gets hold back at once, whoever took it off.
    pub(crate) async fn code_host_hold_back(&self, now: i64, id: &str, pr: u64) -> Value {
        let mode = self.code_host_mode();
        if mode == Mode::Off { return json!({"mode": "off"}); }
        let mode_s = if mode == Mode::Live { "live" } else { "dry-run" };
        let host = match self.code_host_host(now, mode_s).await { Ok(h) => h, Err(v) => return v };
        let p = code_host::restore_holds(&host, &[(id.to_string(), pr)], mode).await;
        let mut lines = p.lines;
        for w in &p.writes {
            if let Err(e) = self.code_host_write(w, now) { lines.push(format!("{}: write refused: {e}", w.idem)); }
        }
        self.log(now, "/code-host", "hold back", "ok", "code-host");
        json!({"mode": mode_s, "lines": lines})
    }

    /// Come back in a minute (a merge waits on the hold check), unless the alarm is already sooner.
    pub(crate) async fn code_host_soon(&self) {
        let st = self.state.storage();
        // BQ-hub-wake-rows (552b a): at most SOON_MAX minute-by-minute passes in a row, then back to the 10-minute alarm
        let n: u32 = st.get::<u32>("code_host_soon").await.ok().flatten().unwrap_or(0);
        let _ = st.put("code_host_soon", n + 1).await;
        if !code_host::soon_again(n) {
            self.log(Date::now().as_millis() as i64, "/code-host", "pass", "waiting: back to every 10 minutes", "code-host");
            return;
        }
        let now = Date::now().as_millis() as i64;
        let at = st.get_alarm().await.ok().flatten();
        if at.map(|a| a > now + 60_000).unwrap_or(true) {
            if let Err(e) = st.set_alarm(60_000i64).await { console_error!("code-host alarm: {e}"); }
        }
    }

    /// A pass that isn't waiting resets the count of minute-by-minute passes.
    pub(crate) async fn code_host_settled(&self) {
        let st = self.state.storage();
        if st.get::<u32>("code_host_soon").await.ok().flatten().unwrap_or(0) > 0 { let _ = st.put("code_host_soon", 0u32).await; }
    }
}
