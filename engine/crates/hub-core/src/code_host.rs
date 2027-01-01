//! Code-host port (BQ-code-host-port, 413a a; D-ports): the hub drives held-PR approvals and merges itself, and the
//! code host (GitHub today, the GitLab mirror later) only carries them out.
//!
//! Before this, a GitHub Actions timer (approved-merge.yml, every 10 minutes) asked the hub what to do, and GitHub
//! drops most scheduled runs (F-approved-merge-schedule). Now the decision and the trigger are the hub's:
//!
//!   1. refresh: on its own alarm (every 10 minutes) the hub lists held PRs through the port and keeps each one's
//!      approval item (APPROVAL-pr-<n>, hub_core::approvals) current: head, review page, checks, tests;
//!   2. merge: the moment the second device confirms, and on every alarm after, each approved and unmerged PR is
//!      merged if its head is still exactly the approved one and the required tests passed on it.
//!
//! The rules are those of scripts/approved_merge.py (refresh_writes, merge_decision, hold_check_passed), moved here
//! with the same tests, and they produce the same meta, so the Actions job (kept as a fallback until the port proves
//! itself) finds nothing to change when the hub already acted.
//!
//! The port is `CodeHost`: list_held_prs, pr_state (head and checks), remove_label, merge(sha), comment. Only an adapter
//! knows a code host. `GitHub` is the first adapter: REST over a `Transport` the node supplies (the Worker's fetch
//! with the keeper App's installation token), so it is tested here against a fake GitHub. A second adapter (GitLab)
//! implements the same trait; nothing above it changes.
//!
//! Pure apart from the trait calls: the node passes the existing approvals and gets back the writes to make.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub const HOLD: &str = "hold";
pub const HOLD_CHECK: &str = "no-hold-label";
/// The required test checks (scripts/should_automerge.py REQUIRED).
pub const REQUIRED: [&str; 5] = ["engine", "hub", "studio", "actionmap", "scripts"];
/// Who the hub's code-host writes are signed as on the record.
pub const AUTHOR_ID: &str = "agent:code-host";

/// How the port acts on this hub (the CODE_HOST_MODE setting). Staging runs dry: it reads the real repository but
/// never changes it, so an approval made on the staging record can never merge anything.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode { Off, DryRun, Live }

impl Mode {
    pub fn parse(v: &str) -> Mode {
        match v.trim().to_ascii_lowercase().as_str() { "live" => Mode::Live, "dry-run" | "dry" => Mode::DryRun, _ => Mode::Off }
    }
}

pub fn approval_id(pr: u64) -> String { format!("APPROVAL-pr-{pr}") }

/// A pull request as the port sees it, whatever the host calls it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Pr {
    pub number: u64,
    pub state: String,
    pub merged: bool,
    pub base: String,
    pub head_sha: String,
    pub title: String,
    pub url: String,
    pub body: String,
    pub labels: Vec<String>,
    /// GitHub's mergeable: Some(false) when the PR conflicts with its base, None while GitHub is still working it out.
    pub mergeable: Option<bool>,
}

impl Pr {
    pub fn held(&self) -> bool { self.labels.iter().any(|l| l.eq_ignore_ascii_case(HOLD)) }
}

/// The port (D-ports). Check runs are `{name, conclusion, status, started_at, html_url}` objects.
#[allow(async_fn_in_trait)]
pub trait CodeHost {
    /// "github", "gitlab": shown on the record so the adapter in use is visible.
    fn adapter(&self) -> &str;
    fn repo(&self) -> &str;
    /// Open pull requests into main labelled hold.
    async fn list_held_prs(&self) -> Result<Vec<Pr>, String>;
    /// One pull request now, with the check runs on its head.
    async fn pr_state(&self, pr: u64) -> Result<(Pr, Vec<Value>), String>;
    /// Removes a label; returns the labels left.
    async fn remove_label(&self, pr: u64, label: &str) -> Result<Vec<String>, String>;
    /// Adds a label; returns the labels now on the PR (BQ-approvals-misfire: hold goes back on).
    async fn add_label(&self, pr: u64, label: &str) -> Result<Vec<String>, String>;
    /// Merges exactly `sha` (the host refuses if the head moved); returns the merge commit.
    async fn merge(&self, pr: u64, sha: &str, title: &str) -> Result<String, String>;
    async fn comment(&self, pr: u64, text: &str) -> Result<(), String>;
}

// ---- the rules (scripts/approved_merge.py, same behaviour and tests) ----

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }

/// The review page Nowed opens (G-review-visible): the first artifact link in the PR body, else a staging link.
pub fn review_link(body: &str) -> String {
    let mut art = None;
    let mut any = None;
    let mut rest = body;
    while let Some(i) = rest.find("https://") {
        let tail = &rest[i + 8..];
        let found = ["claude.ai/artifact/", "claude.ai/code/artifact/"].iter().find(|p| tail.starts_with(**p)).map(|p| {
            let id: String = tail[p.len()..].chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-').collect();
            (!id.is_empty()).then(|| format!("https://{p}{id}"))
        });
        match found {
            Some(Some(l)) => { art.get_or_insert(l.clone()); any.get_or_insert(l); }
            Some(None) => {}
            None => if let Some(t) = tail.strip_prefix("staging.nodach.com/") {
                let p: String = t.chars().take_while(|c| !c.is_whitespace() && !matches!(c, ')' | '>' | ']')).collect();
                any.get_or_insert(format!("https://staging.nodach.com/{p}"));
            },
        }
        rest = tail;
    }
    art.or(any).unwrap_or_default()
}

fn or_str(v: &Value, k: &str) -> Option<String> { v.get(k).and_then(Value::as_str).filter(|x| !x.is_empty()).map(str::to_string) }

/// One row per check name (its latest run), required ones first: what the approval shows.
pub fn checks_view(runs: &[Value]) -> Vec<Value> {
    let mut sorted: Vec<&Value> = runs.iter().collect();
    sorted.sort_by(|a, b| s(a, "started_at").cmp(s(b, "started_at")));
    let mut latest: Vec<(String, Value)> = vec![];
    for r in sorted {
        let name = or_str(r, "name").unwrap_or_else(|| "?".into());
        let row = json!({"name": name, "conclusion": or_str(r, "conclusion").or_else(|| or_str(r, "status")).unwrap_or_else(|| "pending".into()),
                         "url": or_str(r, "html_url").unwrap_or_default()});
        match latest.iter_mut().find(|(n, _)| *n == name) { Some(x) => x.1 = row, None => latest.push((name, row)) }
    }
    let req: Vec<&str> = std::iter::once(HOLD_CHECK).chain(REQUIRED).collect();
    let mut rows: Vec<Value> = latest.into_iter().map(|(_, r)| r).collect();
    rows.sort_by_key(|c| {
        let n = s(c, "name").to_string();
        let pos = req.iter().position(|r| *r == n);
        (pos.is_none(), pos.unwrap_or(0), n)
    });
    rows
}

/// The tests in one line: how many required test checks passed, and which didn't.
pub fn tests_view(checks: &[Value]) -> Value {
    let tests: Vec<&Value> = checks.iter().filter(|c| REQUIRED.contains(&s(c, "name"))).collect();
    let bad: Vec<String> = tests.iter().filter(|c| s(c, "conclusion") != "success").map(|c| format!("{} {}", s(c, "name"), s(c, "conclusion"))).collect();
    let missing: Vec<String> = REQUIRED.iter().filter(|n| !tests.iter().any(|c| s(c, "name") == **n)).map(|n| format!("{n} not run")).collect();
    let ok = tests.len() - bad.len();
    let mut summary = format!("{ok} of {} test suites passed", REQUIRED.len());
    if !bad.is_empty() || !missing.is_empty() {
        summary.push_str(&format!("; not passed: {}", bad.iter().chain(missing.iter()).cloned().collect::<Vec<_>>().join(", ")));
    }
    let url = tests.iter().map(|c| s(c, "url")).find(|u| !u.is_empty()).unwrap_or("");
    json!({"summary": summary, "url": url, "passed": bad.is_empty() && missing.is_empty()})
}

pub fn meta_for(repo: &str, pr: &Pr, runs: &[Value]) -> Value {
    let checks = checks_view(runs);
    let tests = tests_view(&checks);
    json!({"target": {"kind": "pr", "repo": repo, "pr": pr.number, "sha": pr.head_sha, "title": pr.title, "url": pr.url},
           "review_url": review_link(&pr.body), "checks": checks, "tests": tests})
}

/// One write the node makes on the record, signed as the code-host agent. `idem` makes a repeat a no-op.
#[derive(Clone, Debug, PartialEq)]
pub struct Write {
    pub kind: &'static str,
    pub item: Option<String>,
    pub idem: String,
    pub body: Value,
}

impl Write {
    /// The Studio event for this write (the node adds nothing else but signing).
    pub fn event(&self, ts: &str, adapter: &str) -> Value {
        json!({"ts": ts, "kind": self.kind, "item": self.item, "branch": "main", "body": self.body, "idem": self.idem,
               "author": {"id": AUTHOR_ID, "label": format!("Code-host port ({adapter})"), "role": "agent"}, "via": "code-host"})
    }
}

/// The meta an existing approval holds now (from hub_core::approvals), in the shape `meta_for` makes.
pub fn existing_meta(a: &crate::approvals::Approval) -> Value {
    json!({"target": a.target, "review_url": a.review_url, "checks": a.checks, "tests": a.tests})
}

/// Writes that make the hub's approval item match the PR now (none when nothing changed).
pub fn refresh_writes(repo: &str, pr: &Pr, runs: &[Value], existing: Option<&Value>) -> Vec<Write> {
    let meta = meta_for(repo, pr, runs);
    let aid = approval_id(pr.number);
    let Some(old) = existing else {
        let title: String = format!("Merge #{}: {}", pr.number, pr.title).chars().take(200).collect();
        return vec![Write { kind: "item.create", item: None, idem: format!("approval/{aid}/create"),
            body: json!({"id": aid, "type": "approval", "title": title, "status": "open",
                "refs": ["BQ-two-device-confirm", "D-one-approval", "BQ-code-host-port"], "meta": meta,
                "body": "Approve from two of your devices (Studio → Approvals). Once both confirm, the hub removes the hold \
                         label and merges exactly this head (BQ-code-host-port)."})}];
    };
    let same = ["target", "review_url", "checks", "tests"].iter().all(|k| old.get(*k) == meta.get(*k));
    if same { return vec![]; }
    let key = serde_json::to_string(&meta).unwrap_or_default();
    let h = hex::encode(Sha256::digest(key.as_bytes()));
    vec![Write { kind: "item.edit", item: Some(aid.clone()), idem: format!("approval/{aid}/edit/{}", &h[..16]), body: json!({"meta": meta}) }]
}

/// Has the hold check passed on this head since the label came off? (its latest run is what counts)
pub fn hold_check_passed(runs: &[Value]) -> bool {
    runs.iter().filter(|r| s(r, "name") == HOLD_CHECK).max_by(|a, b| s(a, "started_at").cmp(s(b, "started_at")))
        .map(|r| s(r, "conclusion") == "success").unwrap_or(false)
}

#[derive(Debug, PartialEq)]
pub enum Decision { Merge(String), Skip(String) }

/// Merge or skip one approved PR. Merges only the exact head approved, with the required tests green on it.
pub fn merge_decision(approval_id: &str, approved_sha: &str, pr: &Pr, runs: &[Value]) -> Decision {
    let short = |x: &str| x.chars().take(7).collect::<String>();
    if pr.state != "open" || pr.merged {
        return Decision::Skip(format!("#{} is {}: nothing to do", pr.number, if pr.merged { "merged" } else { &pr.state }));
    }
    if pr.base != "main" {
        return Decision::Skip(format!("#{} targets {}, not main", pr.number, pr.base));
    }
    if pr.head_sha != approved_sha {
        return Decision::Skip(format!("#{} moved after the approval (approved {}, head now {}): the approval doesn't cover it; approve the new head",
            pr.number, short(approved_sha), short(&pr.head_sha)));
    }
    // BQ-hub-wake-rows (552b a): a PR that conflicts with main can't merge, and GitHub runs no checks on it, so the
    // hold check would never come back after hold came off. Skip it and leave hold where it is.
    if pr.mergeable == Some(false) {
        return Decision::Skip(format!("#{} conflicts with main: merge main into it first; hold stays on", pr.number));
    }
    let t = tests_view(&checks_view(runs));
    if t["passed"] != json!(true) {
        return Decision::Skip(format!("#{}: {}: merges once they pass", pr.number, s(&t, "summary")));
    }
    Decision::Merge(format!("#{} at {}: approved on the hub from two devices ({approval_id}), tests passed", pr.number, short(&pr.head_sha)))
}

/// BQ-hub-wake-rows (552b a): how many passes in a row may come back a minute later (a merge waiting on the hold check)
/// before the node returns to its 10-minute alarm. A wait that never settled kept the hub awake every minute for days.
pub const SOON_MAX: u32 = 10;
/// Come back in a minute after `passes_in_a_row` waiting passes?
pub fn soon_again(passes_in_a_row: u32) -> bool { passes_in_a_row < SOON_MAX }

// ---- the drivers: what the hub does through the port ----

/// What one pass did: the record writes to make, a line per PR for the log, and whether a merge is waiting on
/// something that settles within a minute (the hold check re-running after the label came off), so the node can
/// come back sooner than its next alarm.
#[derive(Debug, Default, PartialEq)]
pub struct Pass {
    pub writes: Vec<Write>,
    pub lines: Vec<String>,
    pub soon: bool,
    pub merged: Vec<u64>,
}

/// Step 1: every held PR gets its approval item, kept current. `existing` gives an approval's current meta.
pub async fn refresh<H: CodeHost>(host: &H, existing: impl Fn(&str) -> Option<Value>) -> Result<Pass, String> {
    let mut pass = Pass::default();
    let held = host.list_held_prs().await?;
    for pr in &held {
        let (now, runs) = host.pr_state(pr.number).await?;
        let ws = refresh_writes(host.repo(), &now, &runs, existing(&approval_id(pr.number)).as_ref());
        pass.lines.push(format!("#{}: {}", pr.number, ws.first().map(|w| w.kind).unwrap_or("current")));
        pass.writes.extend(ws);
    }
    pass.lines.push(format!("{} held pull request(s) have an approval on the hub", held.len()));
    Ok(pass)
}

/// The port's note on an approval that it took hold off (`hold_off`) or put it back (`hold_on`), for
/// approvals::State::needs_hold (BQ-approvals-misfire rule 9).
fn hold_note(id: &str, n: u64, sha: &str, off: bool) -> Write {
    let short = &sha[..sha.len().min(7)];
    let (k, text) = if off { ("hold_off", format!("Took hold off #{n} to merge it at {short} (this approval only).")) }
        else { ("hold_on", format!("Put hold back on #{n}: this approval doesn't cover the PR as it stands ({short}).")) };
    Write { kind: "comment", item: Some(id.into()), idem: format!("approval/{id}/{k}/{sha}"),
        body: json!({"text": text, "code_host": {k: sha, "pr": n}})}
}

/// BQ-approvals-misfire: put hold back on a PR the port took it off, now that no approval covers it. With `note`,
/// writes the `hold_on` note even when nothing needed changing (the PR merged, closed or held again by hand
/// meanwhile), so needs_hold asks once; without, only when hold actually went back on.
async fn put_hold_back<H: CodeHost>(host: &H, pass: &mut Pass, id: &str, pr: &Pr, why: &str, note: bool) {
    if pr.state == "open" && !pr.merged && !pr.held() {
        match host.add_label(pr.number, HOLD).await {
            Ok(_) => {
                pass.lines.push(format!("#{}: hold back on ({why})", pr.number));
                let _ = host.comment(pr.number, &format!("Hold is back on: {why}. Approve again on the hub from two devices ({id}).\n\n---\n_Generated by the hub's code-host port (BQ-approvals-misfire)_")).await;
            }
            Err(e) => { pass.lines.push(format!("#{}: couldn't put hold back ({e}); next pass", pr.number)); return; }
        }
    } else if !note { return; }
    pass.writes.push(hold_note(id, pr.number, &pr.head_sha, false));
}

/// Step 2: each approval the hub says is approved (two devices) and not merged (`approvals::State::ready`).
/// Dry run reads everything and says what it would do, once per head, without changing the code host.
/// `only`: act on this approval alone (the second confirm merges what it approved, nothing else; BQ-approvals-misfire).
pub async fn merge_ready<H: CodeHost>(host: &H, ready: &[Value], mode: Mode, only: Option<&str>) -> Pass {
    let mut pass = Pass::default();
    if mode == Mode::Off { return pass; }
    for a in ready {
        let repo = s(a, "repo");
        if !repo.is_empty() && !repo.eq_ignore_ascii_case(host.repo()) { continue; }
        let (Some(n), id, sha) = (a.get("pr").and_then(Value::as_u64), s(a, "id"), s(a, "sha")) else { continue };
        if only.is_some_and(|o| o != id) { continue; }
        // an approval acts on its own PR only: APPROVAL-pr-98 can never take hold off #56
        if id != approval_id(n) {
            pass.lines.push(format!("skip: {id} names #{n}, but only {} may act on it", approval_id(n)));
            continue;
        }
        let (pr, runs) = match host.pr_state(n).await {
            Ok(x) => x,
            Err(e) => { pass.lines.push(format!("#{n}: couldn't read it ({e}); next pass")); continue; }
        };
        let why = match merge_decision(id, sha, &pr, &runs) {
            Decision::Skip(why) => {
                pass.lines.push(format!("skip: {why}"));
                // hold is off only while a merge is under way: a PR that can't merge now gets it back
                if mode == Mode::Live { put_hold_back(host, &mut pass, id, &pr, "the merge can't go ahead now", false).await; }
                continue;
            }
            Decision::Merge(why) => why,
        };
        if mode == Mode::DryRun {
            pass.lines.push(format!("dry run, would merge: {why}"));
            pass.writes.push(Write { kind: "comment", item: Some(id.into()), idem: format!("approval/{id}/dry-run/{sha}"),
                body: json!({"text": format!("Dry run ({}): would remove hold and merge now. {why}. This hub never changes the repository.", host.adapter()),
                             "code_host": {"adapter": host.adapter(), "mode": "dry-run", "pr": n, "sha": sha}})});
            continue;
        }
        // the label first: removing it re-runs the hold check, as a person's removal would
        if pr.held() {
            match host.remove_label(n, HOLD).await {
                Ok(left) if left.iter().any(|l| l.eq_ignore_ascii_case(HOLD)) => {
                    pass.lines.push(format!("#{n}: the hold label is still there; not merging")); continue;
                }
                Ok(_) => pass.writes.push(hold_note(id, n, sha, true)),
                Err(e) => { pass.lines.push(format!("#{n}: couldn't remove hold ({e}); next pass")); continue; }
            }
        }
        let runs = if pr.held() { host.pr_state(n).await.map(|x| x.1).unwrap_or_default() } else { runs };
        if !hold_check_passed(&runs) {
            pass.soon = true;
            pass.lines.push(format!("#{n}: hold is off; waiting for the hold check to pass on {} before merging", &sha[..sha.len().min(7)]));
            continue;
        }
        let title = format!("Merge pull request #{n} (approved on the hub from two devices: {id})");
        match host.merge(n, sha, &title).await {
            Err(e) => pass.lines.push(format!("#{n}: {} refused the merge ({e}); next pass", host.adapter())),
            Ok(merged) => {
                pass.lines.push(format!("merged #{n} as {merged}: {why}"));
                pass.merged.push(n);
                pass.writes.push(Write { kind: "status", item: Some(id.into()), idem: format!("approval/{id}/merged/{sha}"),
                    body: json!({"status": "merged", "merged_sha": merged, "run": format!("hub code-host port ({})", host.adapter())})});
                let _ = host.comment(n, &format!("Merged by the hub after two-device approval ({id}), exactly at {}.\n\n---\n_Generated by the hub's code-host port (BQ-code-host-port)_",
                    &sha[..sha.len().min(7)])).await;
            }
        }
    }
    pass
}

/// Step 3 (BQ-approvals-misfire rule 9): hold back on every PR the port took it off whose approval no longer covers
/// it (stale, withdrawn): `needs` is approvals::State::needs_hold. Dry run only says so.
pub async fn restore_holds<H: CodeHost>(host: &H, needs: &[(String, u64)], mode: Mode) -> Pass {
    let mut pass = Pass::default();
    if mode == Mode::Off { return pass; }
    for (id, n) in needs {
        let (pr, _) = match host.pr_state(*n).await {
            Ok(x) => x,
            Err(e) => { pass.lines.push(format!("#{n}: couldn't read it ({e}); next pass")); continue; }
        };
        if mode == Mode::DryRun {
            if pr.state == "open" && !pr.held() { pass.lines.push(format!("dry run, would put hold back on #{n} ({id} no longer covers it)")); }
            continue;
        }
        put_hold_back(host, &mut pass, id, &pr, &format!("{id} no longer covers it (withdrawn, or the head moved)"), true).await;
    }
    pass
}

// ---- the GitHub adapter (REST v3), over whatever transport the node has ----

/// One authenticated REST call: (status, JSON body). The node adds the token, accept and user-agent headers.
#[allow(async_fn_in_trait)]
pub trait Transport {
    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> Result<(u16, Value), String>;
}

pub struct GitHub<T: Transport> {
    pub repo: String,
    pub t: T,
}

fn gh_err(what: &str, status: u16, v: &Value) -> String {
    let m = s(v, "message");
    if m.is_empty() { format!("{what}: GitHub answered {status}") } else { format!("{what}: GitHub answered {status}: {}", m.chars().take(160).collect::<String>()) }
}

pub fn pr_from_github(v: &Value) -> Pr {
    Pr {
        number: v.get("number").and_then(Value::as_u64).unwrap_or(0),
        state: s(v, "state").into(),
        merged: v.get("merged").and_then(Value::as_bool).unwrap_or(false),
        base: v.pointer("/base/ref").and_then(Value::as_str).unwrap_or("").into(),
        head_sha: v.pointer("/head/sha").and_then(Value::as_str).unwrap_or("").into(),
        title: s(v, "title").into(),
        url: s(v, "html_url").into(),
        body: s(v, "body").into(),
        labels: v.get("labels").and_then(Value::as_array).map(|a| a.iter().map(|l| s(l, "name").to_string()).collect()).unwrap_or_default(),
        mergeable: v.get("mergeable").and_then(Value::as_bool),
    }
}

impl<T: Transport> GitHub<T> {
    async fn ok(&self, what: &str, method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
        let (st, v) = self.t.send(method, path, body).await?;
        if (200..300).contains(&st) { Ok(v) } else { Err(gh_err(what, st, &v)) }
    }
}

impl<T: Transport> CodeHost for GitHub<T> {
    fn adapter(&self) -> &str { "github" }
    fn repo(&self) -> &str { &self.repo }

    async fn list_held_prs(&self) -> Result<Vec<Pr>, String> {
        let v = self.ok("list pull requests", "GET", &format!("/repos/{}/pulls?state=open&base=main&per_page=100", self.repo), None).await?;
        Ok(v.as_array().map(|a| a.iter().map(pr_from_github).filter(Pr::held).collect()).unwrap_or_default())
    }

    async fn pr_state(&self, pr: u64) -> Result<(Pr, Vec<Value>), String> {
        let p = pr_from_github(&self.ok("read the pull request", "GET", &format!("/repos/{}/pulls/{pr}", self.repo), None).await?);
        let v = self.ok("read checks", "GET", &format!("/repos/{}/commits/{}/check-runs?per_page=100", self.repo, p.head_sha), None).await?;
        let runs = v.get("check_runs").and_then(Value::as_array).map(|a| a.iter().map(|r| json!({
            "name": r.get("name"), "conclusion": r.get("conclusion"), "status": r.get("status"),
            "started_at": r.get("started_at"), "html_url": r.get("html_url")})).collect()).unwrap_or_default();
        Ok((p, runs))
    }

    async fn remove_label(&self, pr: u64, label: &str) -> Result<Vec<String>, String> {
        let (st, v) = self.t.send("DELETE", &format!("/repos/{}/issues/{pr}/labels/{label}", self.repo), None).await?;
        let v = match st {
            200..=299 => v,
            404 => self.ok("read labels", "GET", &format!("/repos/{}/issues/{pr}/labels", self.repo), None).await?, // wasn't there
            _ => return Err(gh_err("remove the label", st, &v)),
        };
        Ok(v.as_array().map(|a| a.iter().map(|l| s(l, "name").to_string()).collect()).unwrap_or_default())
    }

    async fn add_label(&self, pr: u64, label: &str) -> Result<Vec<String>, String> {
        let v = self.ok("add the label", "POST", &format!("/repos/{}/issues/{pr}/labels", self.repo), Some(json!({"labels": [label]}))).await?;
        Ok(v.as_array().map(|a| a.iter().map(|l| s(l, "name").to_string()).collect()).unwrap_or_default())
    }

    async fn merge(&self, pr: u64, sha: &str, title: &str) -> Result<String, String> {
        let v = self.ok("merge", "PUT", &format!("/repos/{}/pulls/{pr}/merge", self.repo),
            Some(json!({"merge_method": "merge", "sha": sha, "commit_title": title}))).await?;
        Ok(s(&v, "sha").to_string())
    }

    async fn comment(&self, pr: u64, text: &str) -> Result<(), String> {
        self.ok("comment", "POST", &format!("/repos/{}/issues/{pr}/comments", self.repo), Some(json!({"body": text}))).await.map(|_| ())
    }
}

// ---- the keeper App's identity: JWT parts and key format (the node signs with its own RSA, e.g. WebCrypto) ----

pub fn b64url(bytes: &[u8]) -> String {
    crate::flows::base64(bytes).trim_end_matches('=').replace('+', "-").replace('/', "_")
}

fn b64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = vec![];
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A', b'a'..=b'z' => c - b'a' + 26, b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62, b'/' | b'_' => 63, b'=' | b'\r' | b'\n' | b' ' | b'\t' => continue, _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 { bits -= 8; out.push((acc >> bits) as u8); acc &= (1 << bits) - 1; }
    }
    Some(out)
}

/// The App JWT's signing input (`header.claims`, RS256), valid from a minute ago for nine minutes, as GitHub asks.
pub fn app_jwt_input(app_id: &str, now_s: i64) -> String {
    let h = b64url(br#"{"alg":"RS256","typ":"JWT"}"#);
    let c = b64url(json!({"iat": now_s - 60, "exp": now_s + 540, "iss": app_id.trim()}).to_string().as_bytes());
    format!("{h}.{c}")
}

fn der_len(n: usize) -> Vec<u8> {
    if n < 0x80 { vec![n as u8] } else if n < 0x100 { vec![0x81, n as u8] } else if n < 0x10000 { vec![0x82, (n >> 8) as u8, n as u8] }
    else { vec![0x83, (n >> 16) as u8, (n >> 8) as u8, n as u8] }
}

/// The App's private key as PKCS#8 DER, which WebCrypto imports. GitHub hands out PKCS#1 ("BEGIN RSA PRIVATE KEY");
/// that is wrapped in the PKCS#8 envelope for rsaEncryption. A PKCS#8 PEM ("BEGIN PRIVATE KEY") passes through.
pub fn pkcs8_der(pem: &str) -> Result<Vec<u8>, String> {
    let pkcs1 = pem.contains("BEGIN RSA PRIVATE KEY");
    if !pkcs1 && !pem.contains("BEGIN PRIVATE KEY") {
        return Err("the keeper App key isn't a PEM private key (expected BEGIN RSA PRIVATE KEY)".into());
    }
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    let der = b64_decode(&body).filter(|d| d.len() > 64).ok_or("the keeper App key's PEM body isn't valid base64")?;
    if !pkcs1 { return Ok(der); }
    // PrivateKeyInfo ::= SEQUENCE { INTEGER 0, AlgorithmIdentifier { rsaEncryption, NULL }, OCTET STRING pkcs1 }
    let alg: [u8; 18] = [0x02, 0x01, 0x00, 0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00];
    let mut octet = vec![0x04];
    octet.extend(der_len(der.len()));
    octet.extend(&der);
    let mut inner = alg.to_vec();
    inner.extend(octet);
    let mut out = vec![0x30];
    out.extend(der_len(inner.len()));
    out.extend(inner);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::future::Future;
    use std::pin::pin;
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

    /// The fakes answer at once, so a future finishes on its first poll.
    fn run<F: Future>(f: F) -> F::Output {
        fn raw() -> RawWaker { RawWaker::new(std::ptr::null(), &VT) }
        static VT: RawWakerVTable = RawWakerVTable::new(|_| raw(), |_| {}, |_| {}, |_| {});
        let waker = unsafe { Waker::from_raw(raw()) };
        match pin!(f).as_mut().poll(&mut Context::from_waker(&waker)) { Poll::Ready(v) => v, Poll::Pending => panic!("fake pended") }
    }

    const REPO: &str = "Morami49/nodach-studio";
    fn sha(c: char) -> String { std::iter::repeat_n(c, 40).collect() }
    fn green() -> Vec<Value> {
        REQUIRED.iter().map(|n| json!({"name": n, "conclusion": "success", "started_at": "2026-12-09T15:00:00Z", "html_url": format!("https://gh/runs/{n}")})).collect()
    }
    fn pr() -> Pr {
        Pr { number: 121, state: "open".into(), merged: false, base: "main".into(), head_sha: sha('a'), title: "Two-device confirm".into(),
             url: "https://github.com/x/pull/121".into(), labels: vec!["hold".into()],
             body: "**HIGH RISK**\nReview: https://claude.ai/code/artifact/abc-123 and https://staging.nodach.com/studio#approvals".into(), mergeable: None }
    }

    // the approved_merge.py cases, one for one (scripts/test_approved_merge.py)

    #[test]
    fn code_host_port_review_link_prefers_the_artifact() {
        assert_eq!(review_link(&pr().body), "https://claude.ai/code/artifact/abc-123");
        assert_eq!(review_link("see https://staging.nodach.com/studio#approvals."), "https://staging.nodach.com/studio#approvals.");
        assert_eq!(review_link(""), "");
    }

    #[test]
    fn code_host_port_approval_shows_checks_and_tests() {
        let mut runs = green();
        runs.push(json!({"name": "no-hold-label", "conclusion": "failure", "started_at": "2026-12-09T15:00:00Z"}));
        runs.push(json!({"name": "engine", "conclusion": "failure", "started_at": "2026-12-09T14:00:00Z"})); // an older run
        let checks = checks_view(&runs);
        assert_eq!(checks.iter().take(2).map(|c| s(c, "name")).collect::<Vec<_>>(), ["no-hold-label", "engine"]);
        assert_eq!(s(checks.iter().find(|c| s(c, "name") == "engine").unwrap(), "conclusion"), "success", "the latest run counts");
        let t = tests_view(&checks);
        assert_eq!(t["passed"], true);
        assert_eq!(s(&t, "summary"), "5 of 5 test suites passed");
        let mut runs: Vec<Value> = green().into_iter().filter(|r| s(r, "name") != "studio").collect();
        runs.push(json!({"name": "hub", "conclusion": "failure", "started_at": "z"}));
        let bad = tests_view(&checks_view(&runs));
        assert_eq!(bad["passed"], false);
        assert!(s(&bad, "summary").contains("hub failure") && s(&bad, "summary").contains("studio not run"));
        let m = meta_for(REPO, &pr(), &green());
        assert_eq!(m["target"], json!({"kind": "pr", "repo": REPO, "pr": 121, "sha": sha('a'), "title": "Two-device confirm", "url": "https://github.com/x/pull/121"}));
        assert!(s(&m, "review_url").starts_with("https://claude.ai/code/artifact/"));
    }

    #[test]
    fn code_host_port_meta_matches_the_actions_fallback() {
        // made by scripts/approved_merge.py meta_for on the same input: equal meta means the fallback writes nothing
        let runs: Vec<Value> = serde_json::from_str(r#"[{"name":"engine","conclusion":"success","started_at":"2026-12-09T15:00:00Z","html_url":"https://gh/runs/engine"},{"name":"hub","conclusion":"success","started_at":"2026-12-09T15:00:00Z","html_url":"https://gh/runs/hub"},{"name":"studio","conclusion":"success","started_at":"2026-12-09T15:00:00Z","html_url":"https://gh/runs/studio"},{"name":"actionmap","conclusion":"success","started_at":"2026-12-09T15:00:00Z","html_url":"https://gh/runs/actionmap"},{"name":"no-hold-label","conclusion":null,"status":"in_progress","started_at":"2026-12-09T15:01:00Z","html_url":null},{"name":"zeta","conclusion":"failure","started_at":"a"},{"name":"scripts","conclusion":"failure","started_at":"2026-12-09T15:00:00Z","html_url":""}]"#).unwrap();
        let python: Value = serde_json::from_str(r#"{"target":{"kind":"pr","repo":"Morami49/nodach-studio","pr":121,"sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","title":"T","url":"u"},"review_url":"https://claude.ai/artifact/R2Lx-7_k","checks":[{"name":"no-hold-label","conclusion":"in_progress","url":""},{"name":"engine","conclusion":"success","url":"https://gh/runs/engine"},{"name":"hub","conclusion":"success","url":"https://gh/runs/hub"},{"name":"studio","conclusion":"success","url":"https://gh/runs/studio"},{"name":"actionmap","conclusion":"success","url":"https://gh/runs/actionmap"},{"name":"scripts","conclusion":"failure","url":""},{"name":"zeta","conclusion":"failure","url":""}],"tests":{"summary":"4 of 5 test suites passed; not passed: scripts failure","url":"https://gh/runs/engine","passed":false}}"#).unwrap();
        let p = Pr { title: "T".into(), url: "u".into(), body: "x https://staging.nodach.com/studio#a) y https://claude.ai/artifact/R2Lx-7_k.".into(), ..pr() };
        assert_eq!(meta_for(REPO, &p, &runs), python);
    }

    #[test]
    fn code_host_port_refresh_creates_then_edits_only_on_change() {
        let first = refresh_writes(REPO, &pr(), &green(), None);
        assert_eq!(first.len(), 1);
        assert_eq!((first[0].kind, s(&first[0].body, "id"), s(&first[0].body, "type")), ("item.create", "APPROVAL-pr-121", "approval"));
        assert_eq!(first[0].idem, "approval/APPROVAL-pr-121/create", "the same key as the Actions fallback, so the two never double up");
        let same = first[0].body["meta"].clone();
        assert!(refresh_writes(REPO, &pr(), &green(), Some(&same)).is_empty());
        let moved = Pr { head_sha: sha('b'), ..pr() };
        let w = refresh_writes(REPO, &moved, &green(), Some(&same));
        assert_eq!(w[0].kind, "item.edit");
        assert_eq!(w[0].body["meta"]["target"]["sha"], json!(sha('b')));
    }

    #[test]
    fn code_host_port_merges_only_the_approved_head_with_tests_green() {
        let id = "APPROVAL-pr-121";
        assert!(matches!(merge_decision(id, &sha('a'), &pr(), &green()), Decision::Merge(_)));
        let Decision::Skip(why) = merge_decision(id, &sha('a'), &Pr { head_sha: sha('b'), ..pr() }, &green()) else { panic!() };
        assert!(why.contains("moved after the approval"));
        let Decision::Skip(why) = merge_decision(id, &sha('a'), &pr(), &green()[..4]) else { panic!() };
        assert!(why.contains("not run"));
        assert!(matches!(merge_decision(id, &sha('a'), &Pr { state: "closed".into(), ..pr() }, &green()), Decision::Skip(_)));
        assert!(matches!(merge_decision(id, &sha('a'), &Pr { merged: true, ..pr() }, &green()), Decision::Skip(_)));
        assert!(matches!(merge_decision(id, &sha('a'), &Pr { base: "b-other".into(), ..pr() }, &green()), Decision::Skip(_)));
    }

    #[test]
    fn code_host_port_waits_for_the_hold_check() {
        let at = |c: Value, t: &str| json!({"name": "no-hold-label", "conclusion": c, "started_at": t});
        assert!(!hold_check_passed(&[]));
        assert!(!hold_check_passed(&[at(json!("failure"), "2026-12-09T15:00:00Z")]));
        assert!(hold_check_passed(&[at(json!("failure"), "2026-12-09T15:00:00Z"), at(json!("success"), "2026-12-09T15:05:00Z")]));
        assert!(!hold_check_passed(&[at(Value::Null, "2026-12-09T15:06:00Z"), at(json!("success"), "2026-12-09T15:05:00Z")]), "a re-run still going");
    }

    // a fake GitHub behind the real adapter: REST paths in, JSON out, state kept like GitHub keeps it

    struct FakeGitHub {
        pr: RefCell<Value>,
        runs: RefCell<Vec<Value>>,
        /// GitHub re-runs hold.yml when a label is removed; the fake passes it at once (or not, to test the wait)
        hold_reruns_pass: bool,
        calls: RefCell<Vec<String>>,
        merged_with: RefCell<Option<String>>,
    }

    impl FakeGitHub {
        fn new(labels: &[&str]) -> Self {
            let mut runs = green();
            runs.push(json!({"name": "no-hold-label", "conclusion": "failure", "status": "completed", "started_at": "2026-12-09T15:00:00Z", "html_url": ""}));
            FakeGitHub { pr: RefCell::new(json!({"number": 121, "state": "open", "merged": false, "base": {"ref": "main"}, "head": {"sha": sha('a')},
                "title": "Two-device confirm", "html_url": "https://github.com/x/pull/121", "body": pr().body,
                "labels": labels.iter().map(|l| json!({"name": l})).collect::<Vec<_>>()})),
                runs: RefCell::new(runs), hold_reruns_pass: true, calls: RefCell::new(vec![]), merged_with: RefCell::new(None) }
        }
        fn labels(&self) -> Value { self.pr.borrow()["labels"].clone() }
    }

    impl Transport for &FakeGitHub {
        async fn send(&self, method: &str, path: &str, body: Option<Value>) -> Result<(u16, Value), String> {
            self.calls.borrow_mut().push(format!("{method} {path}"));
            let base = format!("/repos/{REPO}");
            let p = path.strip_prefix(&base).ok_or("other repo")?;
            Ok(match (method, p) {
                ("GET", "/pulls?state=open&base=main&per_page=100") => {
                    let pr = self.pr.borrow().clone();
                    (200, if pr["state"] == "open" { json!([pr, {"number": 7, "state": "open", "labels": [], "head": {"sha": "x"}}]) } else { json!([]) })
                }
                ("GET", "/pulls/121") => (200, self.pr.borrow().clone()),
                ("GET", x) if x.starts_with("/commits/") => (200, json!({"check_runs": self.runs.borrow().clone()})),
                ("DELETE", "/issues/121/labels/hold") => {
                    let had = self.labels().as_array().unwrap().iter().any(|l| l["name"] == "hold");
                    if !had { return Ok((404, json!({"message": "Label does not exist"}))); }
                    let left: Vec<Value> = self.labels().as_array().unwrap().iter().filter(|l| l["name"] != "hold").cloned().collect();
                    self.pr.borrow_mut()["labels"] = json!(left);
                    let c = if self.hold_reruns_pass { json!("success") } else { Value::Null };
                    self.runs.borrow_mut().push(json!({"name": "no-hold-label", "conclusion": c, "started_at": "2026-12-11T16:00:00Z"}));
                    (200, json!(left))
                }
                ("GET", "/issues/121/labels") => (200, self.labels()),
                ("POST", "/issues/121/labels") => {
                    let mut l = self.labels().as_array().unwrap().clone();
                    for n in body.unwrap_or_default()["labels"].as_array().unwrap() {
                        if !l.iter().any(|x| x["name"] == *n) { l.push(json!({"name": n})); }
                    }
                    self.pr.borrow_mut()["labels"] = json!(l);
                    (200, json!(l))
                }
                ("PUT", "/pulls/121/merge") => {
                    let b = body.unwrap_or_default();
                    let held = self.labels().as_array().unwrap().iter().any(|l| l["name"] == "hold");
                    if b["sha"] != self.pr.borrow()["head"]["sha"] { (409, json!({"message": "Head branch was modified"})) }
                    else if held || !hold_check_passed(&self.runs.borrow()) { (405, json!({"message": "Required status check \"no-hold-label\" is failing"})) }
                    else {
                        self.pr.borrow_mut()["state"] = json!("closed");
                        self.pr.borrow_mut()["merged"] = json!(true);
                        *self.merged_with.borrow_mut() = Some(s(&b, "sha").to_string());
                        (200, json!({"sha": sha('m'), "merged": true}))
                    }
                }
                ("POST", "/issues/121/comments") => (201, json!({"id": 1})),
                _ => (404, json!({"message": "Not Found"})),
            })
        }
    }

    fn ready(head: &str) -> Vec<Value> { vec![json!({"id": "APPROVAL-pr-121", "repo": REPO, "pr": 121, "sha": head})] }

    #[test]
    fn code_host_port_github_adapter_refreshes_held_prs_without_the_actions_schedule() {
        let gh = FakeGitHub::new(&["hold"]);
        let host = GitHub { repo: REPO.into(), t: &gh };
        let pass = run(refresh(&host, |_| None)).unwrap();
        assert_eq!(pass.writes.len(), 1, "only the held PR (#7 isn't held)");
        assert_eq!(pass.writes[0].kind, "item.create");
        assert_eq!(pass.writes[0].body["meta"], meta_for(REPO, &pr_from_github(&gh.pr.borrow()), &gh.runs.borrow()));
        let same = pass.writes[0].body["meta"].clone();
        assert!(run(refresh(&host, |_| Some(same.clone()))).unwrap().writes.is_empty(), "nothing changed, nothing written");
        let ev = pass.writes[0].event("2026-12-11T16:00:00.000Z", host.adapter());
        assert_eq!((s(&ev, "idem"), ev.pointer("/author/id").and_then(Value::as_str)), ("approval/APPROVAL-pr-121/create", Some(AUTHOR_ID)));
    }

    #[test]
    fn code_host_port_confirm_triggers_merge() {
        // the second confirm makes the approval ready; the hub's pass removes hold and merges exactly that head
        let gh = FakeGitHub::new(&["hold", "other"]);
        let host = GitHub { repo: REPO.into(), t: &gh };
        let pass = run(merge_ready(&host, &ready(&sha('a')), Mode::Live, None));
        assert_eq!(pass.merged, vec![121], "{:?}", pass.lines);
        assert_eq!(gh.merged_with.borrow().as_deref(), Some(sha('a').as_str()));
        assert_eq!(gh.labels(), json!([{"name": "other"}]), "only hold came off");
        let st = pass.writes.iter().find(|w| w.kind == "status").unwrap();
        assert_eq!((st.body["status"].as_str(), st.idem.as_str()), (Some("merged"), format!("approval/APPROVAL-pr-121/merged/{}", sha('a')).as_str()));
        assert_eq!(st.body["merged_sha"], json!(sha('m')));
        assert!(gh.calls.borrow().iter().any(|c| c == &format!("POST /repos/{REPO}/issues/121/comments")));
        // a second pass (the alarm, or the Actions fallback) finds the PR merged and changes nothing
        let again = run(merge_ready(&host, &ready(&sha('a')), Mode::Live, None));
        assert!(again.writes.is_empty() && again.merged.is_empty() && again.lines[0].contains("is merged"));
    }

    #[test]
    fn code_host_port_stale_head_refuses() {
        let gh = FakeGitHub::new(&["hold"]);
        gh.pr.borrow_mut()["head"]["sha"] = json!(sha('b'));
        let host = GitHub { repo: REPO.into(), t: &gh };
        let pass = run(merge_ready(&host, &ready(&sha('a')), Mode::Live, None));
        assert!(pass.merged.is_empty() && pass.writes.is_empty());
        assert!(pass.lines[0].contains("moved after the approval"), "{:?}", pass.lines);
        assert_eq!(gh.labels(), json!([{"name": "hold"}]), "hold stays on");
        assert!(!gh.calls.borrow().iter().any(|c| c.starts_with("PUT") || c.starts_with("DELETE")), "nothing changed on GitHub");
        // and GitHub itself refuses a merge whose head moved between the read and the merge
        let gh = FakeGitHub::new(&[]);
        assert!(run(GitHub { repo: REPO.into(), t: &gh }.merge(121, &sha('c'), "t")).unwrap_err().contains("409"));
    }

    #[test]
    fn code_host_port_waits_a_minute_for_the_hold_check_then_merges() {
        let mut gh = FakeGitHub::new(&["hold"]);
        gh.hold_reruns_pass = false; // hold.yml is still running after the label came off
        let host = GitHub { repo: REPO.into(), t: &gh };
        let pass = run(merge_ready(&host, &ready(&sha('a')), Mode::Live, None));
        assert!(pass.soon && pass.merged.is_empty(), "{:?}", pass.lines);
        gh.runs.borrow_mut().push(json!({"name": "no-hold-label", "conclusion": "success", "started_at": "2026-12-11T16:01:00Z"}));
        let pass = run(merge_ready(&host, &ready(&sha('a')), Mode::Live, None));
        assert_eq!(pass.merged, vec![121], "{:?}", pass.lines);
    }

    #[test]
    fn hub_wake_rows_a_conflicting_pr_is_skipped_and_keeps_hold() {
        // #98 (24 Dec): approved by the 18 Dec misfire, conflicting with main, tests green on its head. The pass took
        // hold off and waited a minute for a hold check GitHub never runs on a conflicting PR, every minute, for days.
        let gh = FakeGitHub::new(&["hold"]);
        gh.pr.borrow_mut()["mergeable"] = json!(false);
        let host = GitHub { repo: REPO.into(), t: &gh };
        let pass = run(merge_ready(&host, &ready(&sha('a')), Mode::Live, None));
        assert!(!pass.soon && pass.merged.is_empty(), "{:?}", pass.lines);
        assert!(pass.lines.iter().any(|l| l.contains("conflicts with main")), "{:?}", pass.lines);
        assert!(gh.labels().as_array().unwrap().iter().any(|l| l["name"] == "hold"), "hold stays on");
        assert!(gh.calls.borrow().iter().all(|c| c.starts_with("GET")), "nothing changed: {:?}", gh.calls.borrow());
        // GitHub still working it out (null) is not a conflict
        assert_eq!(pr_from_github(&json!({"mergeable": null})).mergeable, None);
    }

    #[test]
    fn hub_wake_rows_minute_retries_stop_after_soon_max() {
        assert!(soon_again(0) && soon_again(SOON_MAX - 1));
        assert!(!soon_again(SOON_MAX) && !soon_again(SOON_MAX + 50));
    }

    #[test]
    fn code_host_port_dry_run_and_off_never_change_the_repository() {
        let gh = FakeGitHub::new(&["hold"]);
        let host = GitHub { repo: REPO.into(), t: &gh };
        let pass = run(merge_ready(&host, &ready(&sha('a')), Mode::DryRun, None));
        assert_eq!(pass.writes.len(), 1);
        assert_eq!((pass.writes[0].kind, pass.writes[0].idem.as_str()), ("comment", format!("approval/APPROVAL-pr-121/dry-run/{}", sha('a')).as_str()));
        assert!(gh.calls.borrow().iter().all(|c| c.starts_with("GET")), "{:?}", gh.calls.borrow());
        assert_eq!(run(merge_ready(&host, &ready(&sha('a')), Mode::Off, None)), Pass::default());
        // another repository's approval is not this adapter's business
        let other = vec![json!({"id": "APPROVAL-pr-121", "repo": "someone/else", "pr": 121, "sha": sha('a')})];
        assert!(run(merge_ready(&host, &other, Mode::Live, None)).lines.is_empty());
        assert_eq!((Mode::parse("live"), Mode::parse("dry-run"), Mode::parse(""), Mode::parse("LIVE ")), (Mode::Live, Mode::DryRun, Mode::Off, Mode::Live));
    }

    #[test]
    fn code_host_port_keeper_app_key_and_jwt() {
        // a PKCS#1 body is wrapped as PKCS#8 for rsaEncryption; a PKCS#8 one passes through
        let inner: Vec<u8> = (0..200u8).collect();
        // a made-up body; the markers are put together at run time so secret scanners don't take the test for a key
        let wrap = |kind: &str, body: &str| format!("-----BEGIN {kind}-----\n{body}\n-----END {kind}-----\n");
        let pem = wrap("RSA PRIVATE KEY", &crate::flows::base64(&inner));
        let der = pkcs8_der(&pem).unwrap();
        assert_eq!(&der[..4], &[0x30, 0x81, 0xdd, 0x02], "SEQUENCE of 221 bytes, then version");
        assert_eq!(&der[der.len() - 200..], &inner[..]);
        assert_eq!(&der[8..19], &[0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01], "rsaEncryption");
        let p8 = wrap("PRIVATE KEY", &crate::flows::base64(&inner));
        assert_eq!(pkcs8_der(&p8).unwrap(), inner);
        assert!(pkcs8_der("not a key").is_err());
        // with a real key: CODE_HOST_PEM_CHECK=<pkcs1.pem>:<openssl pkcs8 -topk8 -nocrypt -outform DER> must match
        if let Ok(v) = std::env::var("CODE_HOST_PEM_CHECK") {
            let (pem, der) = v.split_once(':').unwrap();
            assert_eq!(pkcs8_der(&std::fs::read_to_string(pem).unwrap()).unwrap(), std::fs::read(der).unwrap(), "same bytes as openssl");
        }
        assert_eq!(der_len(300), vec![0x82, 0x01, 0x2c]);
        let j = app_jwt_input(" 12345 ", 1_000_000);
        let (h, c) = j.split_once('.').unwrap();
        assert_eq!(b64_decode(h).unwrap(), br#"{"alg":"RS256","typ":"JWT"}"#);
        let claims: Value = serde_json::from_slice(&b64_decode(c).unwrap()).unwrap();
        assert_eq!(claims, json!({"iat": 999_940, "exp": 1_000_540, "iss": "12345"}));
        assert!(!j.contains('=') && !j.contains('+') && !j.contains('/'));
    }
    // ---- BQ-approvals-misfire: hold comes off only for the approval being merged, and goes back when it can't

    #[test]
    fn approvals_misfire_the_second_confirm_merges_only_what_it_approved() {
        // 18 Dec: confirming #145 ran a pass over every approved PR. Now the confirm's pass acts on its own approval.
        let gh = FakeGitHub::new(&["hold"]);
        let host = GitHub { repo: REPO.into(), t: &gh };
        let pass = run(merge_ready(&host, &ready(&sha('a')), Mode::Live, Some("APPROVAL-pr-145")));
        assert_eq!(pass, Pass::default(), "another approval's confirm leaves #121 alone");
        assert!(gh.calls.borrow().is_empty());
        let pass = run(merge_ready(&host, &ready(&sha('a')), Mode::Live, Some("APPROVAL-pr-121")));
        assert_eq!(pass.merged, vec![121], "{:?}", pass.lines);
        // the port noted that it took hold off, for this approval only
        let off = pass.writes.iter().find(|w| w.body.pointer("/code_host/hold_off").is_some()).unwrap();
        assert_eq!((off.item.as_deref(), off.idem.as_str()), (Some("APPROVAL-pr-121"), format!("approval/APPROVAL-pr-121/hold_off/{}", sha('a')).as_str()));
    }

    #[test]
    fn approvals_misfire_an_approval_acts_on_its_own_pr_only() {
        let gh = FakeGitHub::new(&["hold"]);
        let host = GitHub { repo: REPO.into(), t: &gh };
        let crossed = vec![json!({"id": "APPROVAL-pr-98", "repo": REPO, "pr": 121, "sha": sha('a')})];
        let pass = run(merge_ready(&host, &crossed, Mode::Live, None));
        assert!(pass.merged.is_empty() && pass.writes.is_empty() && pass.lines[0].contains("only APPROVAL-pr-121"), "{:?}", pass.lines);
        assert!(gh.calls.borrow().is_empty(), "nothing read, nothing changed");
    }

    #[test]
    fn approvals_misfire_hold_goes_back_when_a_waiting_merge_cant_go_ahead() {
        // #76/#77 on 18 Dec: hold came off, the merge waited on the hold check, keep-fresh moved the head, and the
        // PRs sat without hold for two days. Now the next pass puts it back.
        let mut gh = FakeGitHub::new(&["hold"]);
        gh.hold_reruns_pass = false;
        let host = GitHub { repo: REPO.into(), t: &gh };
        let pass = run(merge_ready(&host, &ready(&sha('a')), Mode::Live, None));
        assert!(pass.soon && gh.labels() == json!([]), "{:?}", pass.lines);
        gh.pr.borrow_mut()["mergeable"] = json!(false); // main moved on and now conflicts
        let pass = run(merge_ready(&host, &ready(&sha('a')), Mode::Live, None));
        assert!(pass.merged.is_empty() && !pass.soon, "{:?}", pass.lines);
        assert_eq!(gh.labels(), json!([{"name": "hold"}]), "hold back on: {:?}", pass.lines);
        let on = pass.writes.iter().find(|w| w.body.pointer("/code_host/hold_on").is_some()).unwrap();
        assert_eq!(on.item.as_deref(), Some("APPROVAL-pr-121"));
        assert!(gh.calls.borrow().iter().any(|c| c == &format!("POST /repos/{REPO}/issues/121/comments")), "the PR says why");
    }

    #[test]
    fn approvals_misfire_restore_holds_after_withdraw_or_a_moved_head() {
        let gh = FakeGitHub::new(&[]);
        let host = GitHub { repo: REPO.into(), t: &gh };
        let needs = vec![("APPROVAL-pr-121".to_string(), 121)];
        // dry run (staging) only says it would
        let pass = run(restore_holds(&host, &needs, Mode::DryRun));
        assert!(pass.writes.is_empty() && pass.lines[0].contains("would put hold back"), "{:?}", pass.lines);
        assert_eq!(gh.labels(), json!([]));
        let pass = run(restore_holds(&host, &needs, Mode::Live));
        assert_eq!(gh.labels(), json!([{"name": "hold"}]));
        assert_eq!(pass.writes.len(), 1);
        assert_eq!(pass.writes[0].body["code_host"]["hold_on"], json!(sha('a')));
        // already held (by hand): no label change, but the note still clears needs_hold
        let pass = run(restore_holds(&host, &needs, Mode::Live));
        assert_eq!(pass.writes.len(), 1);
        assert_eq!(gh.calls.borrow().iter().filter(|c| c.starts_with("POST") && c.ends_with("/labels")).count(), 1);
        // merged meanwhile: nothing to hold, note written
        gh.pr.borrow_mut()["state"] = json!("closed"); gh.pr.borrow_mut()["merged"] = json!(true);
        let pass = run(restore_holds(&host, &needs, Mode::Live));
        assert_eq!(pass.writes.len(), 1);
        assert_eq!(run(restore_holds(&host, &needs, Mode::Off)), Pass::default());
    }
}
