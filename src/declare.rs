//! `mycelium declare` — a project's declaration, sent to a gateway once or kept current as its files change
//! (docs/plans/adopter-surface.md, X10).
//!
//! A project is a directory with `units/*.toml` and, where it has skills, `skills/<ns>/<name>.md`. One tick reads
//! both, and when anything changed since the last tick (or on the first) runs the same `wire_check::check` the
//! `wire-check` subcommand runs: with an error, the previous declaration stands and the tick says so; without one,
//! every unit is re-declared through `POST /gateway/units/declare` — the handle of the previous declaration retracted
//! through `DELETE /gateway/capability/{handle}` once the new one is declared, so a renamed capability does not linger
//! and a good edit shows no gap — and every skill file is written through `PUT /gateway/prompts/{ns}/{name}`, the route
//! that owns `prompts/`. Nothing is restarted: the loop is over data the node accepts live.
//!
//! What the watch declared is its own to remove, and it keeps track of it until the gateway confirms the removal
//! (ER13): a unit's handle, and every skill template it wrote — a removed file's template is deleted, and a deletion
//! the gateway did not confirm is tried again at the next tick. A gateway that is down or answers 5xx is not a refusal
//! of the content: the tick is an error, nothing is marked seen, and the next tick does the work again. **The limit:**
//! the record is this process's memory. A restarted watch does not know what its predecessor declared: the
//! predecessor's units lapse with their lease (under `--watch`) or live until the node restarts (once), and a skill
//! template whose file was removed while no watch ran stays until it is deleted by hand — the watch never deletes a
//! template it did not write, since another writer may own it.
//!
//! The watch polls the files' modification times and sizes on a plain timer. It runs no node and is outside every
//! recording, like `wire-check` and `doctor`; the plan's *Input*-class seam for a filesystem event source is not
//! built — a poll needs none, and a recording of a watched session is not a thing this tool produces.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::wire_check::{check, CheckOptions, Unit};
use crate::NodeCapabilityConfig;

/// Where to declare, as what, and how often the gateway should hear from us.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `WatchConfig::new(gateway, project)` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct WatchConfig {
    /// The gateway's base URL, e.g. `http://127.0.0.1:8300`.
    pub gateway: String,
    /// The bearer presented to the gateway; `cap:write` for units, `llm:write` for skills.
    pub token: Option<String>,
    /// The project directory: `units/` and, optionally, `skills/`.
    pub project: PathBuf,
    /// The advert's refresh interval, sent as `interval_secs`.
    pub interval_secs: u64,
    /// The lease the declaration lives under, when watching: `heartbeat()` must be called within every window, and
    /// a watch that dies is retracted by the node when the lease lapses. `None` — the once mode — binds the
    /// declaration to the node's lifetime, as the SDKs' `declare_units` does without a lease (#667's review, D3).
    pub lease_secs: Option<u64>,
}

impl WatchConfig {
    /// Declare `project` at `gateway` once, with no bearer and no lease, at the 30 s refresh interval that both
    /// `mycelium declare` and `POST /gateway/units/declare` use when none is named.
    pub fn new(gateway: impl Into<String>, project: impl Into<PathBuf>) -> Self {
        Self { gateway: gateway.into(), token: None, project: project.into(), interval_secs: 30, lease_secs: None }
    }
}

/// What one tick did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tick {
    /// Nothing under `units/` or `skills/` changed since the last tick.
    Unchanged,
    /// `wire-check` found errors; the previous declaration stands. `report` is its text.
    Refused { errors: usize, report: String },
    /// The gateway refused a unit the check passed (a reserved namespace, a stem-only section, a governed group);
    /// that unit's previous declaration stands — the new text is declared before the old handle is retracted, so it
    /// was never withdrawn (ER13) — the rest of the tree is declared, and the tick is not retried until a file changes
    /// (#667's review, D6). A second refused unit in one tick is named in `error`. `not_enforced` and `warnings` are
    /// the rest of the tick's, as `Declared` carries them (ER13, review round 1). A gateway that is down or answers 5xx, 408 or 429 is not a rejection: the tick is an `Err`, and retried.
    Rejected { unit: String, error: String, not_enforced: Vec<String>, warnings: Vec<String> },
    /// Declared: how many units and skills, and what the node said it does not enforce.
    Declared { units: usize, skills: usize, not_enforced: Vec<String>, warnings: Vec<String> },
}

/// A gateway's refusal: `status` is `(code, insufficient_scope)` when the gateway answered at all.
struct GatewayError {
    status: Option<(u16, bool)>,
    text: String,
}

impl GatewayError {
    /// The watch itself is refused — nothing it sends would be accepted — as opposed to one unit's content.
    fn refuses_the_watch(&self) -> bool {
        matches!(self.status, None | Some((401, _)) | Some((403, true)))
    }

    /// The gateway's state, not the content's (R10-05): a 5xx, a timeout or a throttle — the same request may be
    /// accepted later, so it is retried, never remembered as a rejection. No answer at all is `refuses_the_watch`.
    fn is_transient(&self) -> bool {
        matches!(self.status, Some((code, _)) if code >= 500 || code == 408 || code == 429)
    }
}

/// What a skill's text draws as a warning, reading its placeholders as `prompt::render_template` does: `{{ name }}`
/// with the name trimmed, so `{{ input }}` is the input (R10-12). `None` when the input is passed.
fn placeholder_warning(text: &str) -> Option<&'static str> {
    let mut other = false;
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else { break };
        if after[..end].trim() == "input" {
            return None;
        }
        other = true;
        rest = &after[end + 2..];
    }
    Some(if other {
        "no `{{input}}` placeholder — the caller's input is not passed to the model; only the template's other variables change its text"
    } else {
        "no `{{input}}` placeholder — the skill will answer this text verbatim"
    })
}

/// A watch over one project against one gateway. Holds the handles of its declarations.
pub struct Watch {
    cfg: WatchConfig,
    client: reqwest::Client,
    /// Per unit name: the handle the gateway gave, the text it was given, and what the node said it does not
    /// enforce. A unit whose text is unchanged is not declared again while its handle is held (ER13, review round 2).
    handles: BTreeMap<String, (String, String, Vec<String>)>,
    /// The skill templates this watch wrote, `(ns, name)`, and not yet confirmed deleted — so a removed file's
    /// template is deleted, and a deletion the gateway did not confirm is tried again (R10-02). A PUT the gateway
    /// answered with a refusal is not recorded; one it did not answer may have landed, so it is (an unanswered write
    /// is unknown, not refused).
    skills: std::collections::BTreeSet<(String, String)>,
    /// Handles this watch is retracting — a gone unit's, or an edited unit's previous one — whose DELETE the gateway
    /// has not confirmed, by handle, with the unit's name. Kept and tried again at every tick until the gateway
    /// confirms (or answers 404: nothing to retract), and at `retract` (ER13, review round 1). Not heartbeaten, so
    /// under a lease the node retracts one the gateway never confirms when the lease lapses.
    retiring: BTreeMap<String, String>,
    seen: BTreeMap<PathBuf, (u128, u64)>,
    ticked: bool,
}

/// A skill file's `(ns, name, text)` — `skills/<ns>/<name>.md`.
fn skill_files(project: &Path) -> Vec<(String, String, PathBuf)> {
    let mut out = Vec::new();
    let Ok(namespaces) = std::fs::read_dir(project.join("skills")) else { return out };
    for ns in namespaces.filter_map(|e| e.ok()).filter(|e| e.path().is_dir()) {
        let Ok(files) = std::fs::read_dir(ns.path()) else { continue };
        for f in files.filter_map(|e| e.ok()) {
            let p = f.path();
            if p.extension().is_some_and(|x| x == "md")
                && let Some(name) = p.file_stem().map(|s| s.to_string_lossy().into_owned())
            {
                out.push((ns.file_name().to_string_lossy().into_owned(), name, p));
            }
        }
    }
    out.sort();
    out
}

fn unit_files(project: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let dir = project.join("units");
    let mut files: Vec<(String, PathBuf)> = std::fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .filter_map(|p| p.file_stem().map(|s| (s.to_string_lossy().into_owned(), p.clone())))
        .collect();
    files.sort();
    Ok(files)
}

fn fingerprint(paths: impl Iterator<Item = PathBuf>) -> BTreeMap<PathBuf, (u128, u64)> {
    paths
        .filter_map(|p| {
            let m = std::fs::metadata(&p).ok()?;
            let modified = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
            Some((p, (modified, m.len())))
        })
        .collect()
}

impl Watch {
    pub fn new(cfg: WatchConfig) -> Self {
        Self { cfg, client: reqwest::Client::new(), handles: BTreeMap::new(), skills: Default::default(), retiring: BTreeMap::new(), seen: BTreeMap::new(), ticked: false }
    }

    /// How many declarations a retraction would act on: the handles held and the superseded ones still being
    /// retracted.
    pub fn declarations(&self) -> usize {
        self.handles.len() + self.retiring.len()
    }

    /// Retry every superseded handle; what the gateway still did not confirm stays, and is said.
    async fn retry_retiring(&mut self) -> Vec<String> {
        let mut failed = Vec::new();
        for (handle, unit) in std::mem::take(&mut self.retiring) {
            if let Err(e) = self.retire_handle(&handle).await {
                failed.push(format!("unit `{unit}`: retracting its superseded handle {handle} failed — {e}"));
                self.retiring.insert(handle, unit);
            }
        }
        failed
    }

    /// The handles this watch currently holds, by unit name.
    pub fn handles(&self) -> BTreeMap<String, String> {
        self.handles.iter().map(|(k, (h, _, _))| (k.clone(), h.clone())).collect()
    }

    async fn declare_unit(&self, toml: &str) -> Result<(String, Vec<String>), GatewayError> {
        let mut body = serde_json::json!({ "toml": toml, "interval_secs": self.cfg.interval_secs });
        if let Some(lease) = self.cfg.lease_secs {
            body["lease_secs"] = serde_json::json!(lease);
        }
        let reply = self.send_typed("/gateway/units/declare", self.request(reqwest::Method::POST, "/gateway/units/declare").json(&body)).await?;
        let handle = reply["handle_id"].as_str().ok_or_else(|| GatewayError { status: None, text: "units/declare answered without a handle_id".to_string() })?.to_string();
        let not_enforced = reply["not_enforced"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
        Ok((handle, not_enforced))
    }

    /// Retract one handle: `Err` names the route and what the gateway said, or that it did not answer — a caller
    /// says so rather than reporting the handle retracted (#767's review, M1).
    async fn drop_handle(&self, handle: &str) -> Result<(), String> {
        let route = format!("/gateway/capability/{handle}");
        self.send(&route, self.request(reqwest::Method::DELETE, &route)).await.map(|_| ())
    }

    /// Retract one handle the watch is moving off (a gone unit's, an edited unit's previous one): `Ok` when the
    /// gateway confirms, or answers 404 — the node no longer holds it, so there is nothing left to retract.
    async fn retire_handle(&self, handle: &str) -> Result<(), String> {
        let route = format!("/gateway/capability/{handle}");
        match self.send_typed(&route, self.request(reqwest::Method::DELETE, &route)).await {
            Ok(_) => Ok(()),
            Err(e) if matches!(e.status, Some((404, _))) => Ok(()),
            Err(e) => Err(e.text),
        }
    }

    fn request(&self, method: reqwest::Method, route: &str) -> reqwest::RequestBuilder {
        let r = self.client.request(method, format!("{}{}", self.cfg.gateway.trim_end_matches('/'), route));
        match &self.cfg.token {
            Some(t) => r.bearer_auth(t),
            None => r,
        }
    }

    async fn send(&self, route: &str, req: reqwest::RequestBuilder) -> Result<serde_json::Value, String> {
        self.send_typed(route, req).await.map_err(|e| e.text)
    }

    /// A refusal with its status kept, so a caller can tell the watch being refused (no credential, no scope)
    /// from one unit's content being refused (a reserved namespace, a stem-only section).
    async fn send_typed(&self, route: &str, req: reqwest::RequestBuilder) -> Result<serde_json::Value, GatewayError> {
        let resp = req.send().await.map_err(|e| GatewayError { status: None, text: format!("{route}: {e}") })?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(GatewayError { status: Some((status.as_u16(), body.contains("insufficient scope"))), text: format!("{route}: {status} {body}") });
        }
        Ok(serde_json::from_str(&body).unwrap_or(serde_json::Value::Null))
    }

    /// One pass: read, compare, and declare if anything changed.
    pub async fn tick(&mut self) -> Result<Tick, String> {
        let units = unit_files(&self.cfg.project)?;
        let skills = skill_files(&self.cfg.project);
        let now = fingerprint(units.iter().map(|(_, p)| p.clone()).chain(skills.iter().map(|(_, _, p)| p.clone())));
        // A superseded handle is retried every tick, the unchanged ones included, apart from the tree: its failure
        // never leaves the tree unseen, so it cannot make the next tick declare every unit again (ER13, review round 2
        // — it did, and each re-declaration superseded another handle, so the set grew by a unit per tick).
        let mut retire_failed = self.retry_retiring().await;
        if self.ticked && now == self.seen {
            if retire_failed.is_empty() {
                return Ok(Tick::Unchanged);
            }
            return Err(format!("{}; the declaration is unchanged, and the retraction is tried again at the next tick",
                retire_failed.join("; ")));
        }
        // The same check the `wire-check` subcommand runs, over the same loader.
        let mut parsed = Vec::with_capacity(units.len());
        for (name, path) in &units {
            match NodeCapabilityConfig::load_from_file(path) {
                Ok(config) => parsed.push((name.clone(), path.clone(), Unit { name: name.clone(), config })),
                Err(e) => {
                    self.seen = now;
                    self.ticked = true;
                    return Ok(Tick::Refused { errors: 1, report: format!("{}: {e}", path.display()) });
                }
            }
        }
        let report = check(&parsed.iter().map(|(_, _, u)| u.clone()).collect::<Vec<_>>(), &[], &CheckOptions { authority: true, ..CheckOptions::default() });
        if report.exit_code() != 0 {
            self.seen = now;
            self.ticked = true;
            let text = report.render_text();
            let errors = text.lines().filter(|l| l.starts_with("error")).count().max(1);
            return Ok(Tick::Refused { errors, report: text });
        }
        // Declare, then retract the previous handle (ER13). Since ER10 a node keeps the newer registration of a name
        // whichever handle drops first, so this order leaves no moment with no provider, and a gateway that fails the
        // new declaration leaves the previous one standing — nothing to put back. A renamed capability is still
        // retracted, once its successor is declared.
        let mut not_enforced: Vec<String> = Vec::new();
        let mut warnings = Vec::new();
        // A skill write or delete the gateway did not confirm: kept, the tick is an error naming it, and nothing is
        // marked seen, so the next tick tries again (R10-02). A retraction the gateway did not confirm is kept in
        // `retiring` instead and said in the warnings: the tree is seen, and the retraction is retried every tick.
        let mut pending: Vec<String> = Vec::new();
        // A unit whose content the gateway refused: its previous declaration stands, and the rest of the tree is still
        // declared — a refusal does not leave another unit's edit, a removed unit or a skill change undone behind a
        // tree marked seen (ER13).
        let mut rejected: Option<(String, String)> = None;
        for (name, path, _) in &parsed {
            let toml = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
            // Declared already with this text, and the handle held: nothing to do (review round 2). A handle the node
            // lost is forgotten by `heartbeat`, so its unit is declared again here.
            if let Some((_, held, ne)) = self.handles.get(name)
                && *held == toml
            {
                for s in ne {
                    if !not_enforced.contains(s) {
                        not_enforced.push(s.clone());
                    }
                }
                continue;
            }
            match self.declare_unit(&toml).await {
                Ok((handle, ne)) => {
                    if let Some((old, _, _)) = self.handles.insert(name.clone(), (handle, toml, ne.clone()))
                        && let Err(e) = self.retire_handle(&old).await
                    {
                        retire_failed.push(format!("unit `{name}`: retracting its previous handle {old} failed — {e}"));
                        self.retiring.insert(old, name.clone());
                    }
                    for s in ne {
                        if !not_enforced.contains(&s) {
                            not_enforced.push(s);
                        }
                    }
                }
                Err(error) => {
                    // The previous declaration stands either way. A watch the gateway refuses outright (no credential,
                    // no scope, no answer) is an error, and so is a gateway that is down or overloaded (5xx, 408, 429)
                    // — nothing is marked seen, so the next tick declares again (R10-05). One unit's content refused
                    // is a rejection, remembered with this tree so it is not retried every poll.
                    if error.refuses_the_watch() || error.is_transient() {
                        return Err(error.text);
                    }
                    match &mut rejected {
                        None => rejected = Some((name.clone(), error.text)),
                        Some((_, first)) => first.push_str(&format!("; unit `{name}` too: {}", error.text)),
                    }
                }
            }
        }
        // Retract units that are gone from the directory.
        let present: Vec<&String> = parsed.iter().map(|(n, _, _)| n).collect();
        let gone: Vec<String> = self.handles.keys().filter(|k| !present.contains(k)).cloned().collect();
        for name in gone {
            if let Some((old, _, _)) = self.handles.remove(&name)
                && let Err(e) = self.retire_handle(&old).await
            {
                retire_failed.push(format!("unit `{name}` is gone from the directory, and retracting its handle {old} failed — {e}"));
                self.retiring.insert(old, name);
            }
        }
        // Skills: write each file's template; delete the template of a file that is gone. What fails is kept and
        // the tick is an error naming it, with nothing marked seen, so the next tick tries again (R10-02).
        for (ns, name, path) in &skills {
            let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
            if let Some(w) = placeholder_warning(&text) {
                warnings.push(format!("{}: {w}", path.display()));
            }
            let template = serde_json::json!({ "system": "", "user_template": text, "max_tokens": 256, "temperature": 0.0, "metadata": {} });
            let route = format!("/gateway/prompts/{ns}/{name}");
            match self.send_typed(&route, self.request(reqwest::Method::PUT, &route).json(&template)).await {
                Ok(_) => {
                    self.skills.insert((ns.clone(), name.clone()));
                }
                Err(e) => {
                    if matches!(e.status, None | Some((502 | 504, _))) {
                        // Unanswered, or a proxy's 502/504 — the write may have reached the node behind it: it may have
                        // landed, so the template is ours to delete if the file goes.
                        self.skills.insert((ns.clone(), name.clone()));
                    }
                    pending.push(format!("skill `{ns}/{name}`: writing its template failed — {}", e.text));
                }
            }
        }
        let gone: Vec<(String, String)> =
            self.skills.iter().filter(|(ns, name)| !skills.iter().any(|(n, m, _)| n == ns && m == name)).cloned().collect();
        for (ns, name) in gone {
            let route = format!("/gateway/prompts/{ns}/{name}");
            match self.send(&route, self.request(reqwest::Method::DELETE, &route)).await {
                Ok(_) => {
                    self.skills.remove(&(ns, name));
                }
                Err(e) => pending.push(format!("skill `{ns}/{name}`: deleting its template failed — {e}")),
            }
        }
        let retire_failed: Vec<String> =
            retire_failed.into_iter().map(|f| format!("{f} — kept, and tried again at every tick until the gateway confirms")).collect();
        if !pending.is_empty() {
            pending.extend(retire_failed);
            return Err(format!("{}; tried again at the next tick", pending.join("; ")));
        }
        warnings.extend(retire_failed);
        self.seen = now;
        self.ticked = true;
        if let Some((unit, error)) = rejected {
            return Ok(Tick::Rejected { unit, error, not_enforced, warnings });
        }
        Ok(Tick::Declared { units: parsed.len(), skills: skills.len(), not_enforced, warnings })
    }

    /// Keep every declaration alive: one heartbeat per handle. Call within every `lease_secs` window. A handle
    /// the node no longer knows — it restarted, or the lease lapsed — is forgotten here and the next `tick`
    /// declares again whether or not a file changed (#667's review, D2): the route's own contract says a 404 is
    /// *re-advertise*.
    pub async fn heartbeat(&mut self) -> Result<(), String> {
        // Only a 404 — the handle the node no longer knows, the route's *re-advertise* — forgets the handle. Any other
        // failure (no answer, 5xx, a refused token) is not evidence the declaration is gone: the handle is kept and
        // the next beat tries again, so a passing 503 does not make the next tick declare a second registration that
        // Ctrl-C would leave behind (ER13, review round 1).
        let mut lost = Vec::new();
        let mut failed = Vec::new();
        for (name, (h, _, _)) in &self.handles {
            let route = format!("/gateway/capability/{h}/heartbeat");
            match self.send_typed(&route, self.request(reqwest::Method::POST, &route)).await {
                Ok(_) => {}
                Err(e) if matches!(e.status, Some((404, _))) => lost.push((name.clone(), e.text)),
                Err(e) => failed.push(format!("{name}: {} (kept; beaten again next time)", e.text)),
            }
        }
        if lost.is_empty() && failed.is_empty() {
            return Ok(());
        }
        for (name, _) in &lost {
            self.handles.remove(name);
        }
        if !lost.is_empty() {
            self.ticked = false;
        }
        Err(lost.into_iter().map(|(n, e)| format!("{n}: {e}")).chain(failed).collect::<Vec<_>>().join("; "))
    }

    /// Retract every declaration this watch holds — its units' handles and its skill templates (ER13) — and say what
    /// each retraction did: a handle or template whose DELETE the gateway did not confirm is `failed`, never counted
    /// retracted (#767's review, M1). The watch forgets everything either way — the node retracts a failed handle when
    /// its lease lapses, or at its restart for a declaration made once; a template has no lease, and a failed one
    /// stays until it is deleted.
    pub async fn retract(&mut self) -> Retraction {
        let mut out = Retraction::default();
        for (unit, (h, _, _)) in std::mem::take(&mut self.handles) {
            match self.drop_handle(&h).await {
                Ok(()) => out.retracted.push(unit),
                Err(error) => out.failed.push(FailedRetraction { unit, handle: h, error }),
            }
        }
        // A superseded handle the watch was still retracting: a 404 means the node no longer holds it (its lease
        // lapsed), which is done, not a failure (review round 2).
        for (h, unit) in std::mem::take(&mut self.retiring) {
            match self.retire_handle(&h).await {
                Ok(()) => out.retracted.push(unit),
                Err(error) => out.failed.push(FailedRetraction { unit, handle: h, error }),
            }
        }
        for (ns, name) in std::mem::take(&mut self.skills) {
            let route = format!("/gateway/prompts/{ns}/{name}");
            match self.send(&route, self.request(reqwest::Method::DELETE, &route)).await {
                Ok(_) => out.skills_deleted.push(format!("{ns}/{name}")),
                Err(error) => out.skills_failed.push(FailedSkill { skill: format!("{ns}/{name}"), error }),
            }
        }
        out
    }

    /// Whether every retraction [`retract`](Self::retract) attempted was confirmed.
    fn all_confirmed(r: &Retraction) -> bool {
        r.failed.is_empty() && r.skills_failed.is_empty()
    }
}

/// What [`Watch::retract`] did, by unit name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Retraction {
    /// Units whose handle the gateway confirmed retracted.
    pub retracted: Vec<String>,
    /// Units whose retraction the gateway did not confirm.
    pub failed: Vec<FailedRetraction>,
    /// Skill templates, `ns/name`, whose deletion the gateway confirmed (ER13).
    pub skills_deleted: Vec<String>,
    /// Skill templates whose deletion the gateway did not confirm (ER13).
    pub skills_failed: Vec<FailedSkill>,
}

/// One skill template whose deletion the gateway did not confirm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedSkill {
    /// `ns/name`.
    pub skill: String,
    /// The route and what the gateway said, or that it did not answer.
    pub error: String,
}

/// One retraction the gateway did not confirm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedRetraction {
    pub unit: String,
    pub handle: String,
    /// The route and what the gateway said, or that it did not answer.
    pub error: String,
}

/// How the command prints what each tick did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    /// The lines a person reads.
    #[default]
    Text,
    /// One JSON object per line (identity-and-lifecycle N3), schema [`DECLARE_SCHEMA`]: once, a single line; under
    /// `--watch`, a line per event, so the stream reads as JSON Lines.
    Json,
}

/// The schema id of each line `mycelium declare --format json` prints.
pub const DECLARE_SCHEMA: &str = "mycelium.declare/1";

/// One event of the command, as the JSON form prints it: a tick's outcome (`declared`, `refused`, `rejected`,
/// `error`), a heartbeat that lost a declaration (`heartbeat_lost`), or the retraction at Ctrl-C — `retracting` before
/// it, `retracted` after it with each unit's outcome. An
/// unchanged tick prints nothing, as the text form prints nothing. `previous_stands` on a refusal is whether this
/// watch holds an earlier declaration — the text's *the previous declaration stands* against *this run declared
/// nothing*.
pub fn event_json(event: &Event<'_>, gateway: &str) -> Option<serde_json::Value> {
    use serde_json::json;
    let v = match event {
        Event::Tick(Ok(Tick::Unchanged), _) => return None,
        Event::Tick(Ok(Tick::Declared { units, skills, not_enforced, warnings }), _) => {
            json!({ "event": "declared", "gateway": gateway, "units": units, "skills": skills, "not_enforced": not_enforced, "warnings": warnings })
        }
        Event::Tick(Ok(Tick::Refused { errors, report }), held) => {
            json!({ "event": "refused", "errors": errors, "report": report, "previous_stands": *held > 0 })
        }
        Event::Tick(Ok(Tick::Rejected { unit, error, not_enforced, warnings }), _) => {
            json!({ "event": "rejected", "unit": unit, "error": error, "not_enforced": not_enforced, "warnings": warnings })
        }
        Event::Tick(Err(e), _) => json!({ "event": "error", "error": e }),
        Event::HeartbeatLost(e) => json!({ "event": "heartbeat_lost", "error": e }),
        Event::Retracting(n) => json!({ "event": "retracting", "declarations": n }),
        Event::Retracted(r) => json!({
            "event": "retracted",
            "retracted": r.retracted,
            "failed": r.failed.iter().map(|f| json!({ "unit": f.unit, "handle": f.handle, "error": f.error })).collect::<Vec<_>>(),
            "skills_deleted": r.skills_deleted,
            "skills_failed": r.skills_failed.iter().map(|f| json!({ "skill": f.skill, "error": f.error })).collect::<Vec<_>>(),
        }),
    };
    let mut v = v;
    v.as_object_mut()?.insert("schema".into(), json!(DECLARE_SCHEMA));
    Some(v)
}

/// What the command prints about: a tick's result with the number of declarations the watch held after it, a lost
/// heartbeat, the retraction of `n` declarations about to start, or what that retraction did.
#[derive(Debug)]
pub enum Event<'a> {
    Tick(&'a Result<Tick, String>, usize),
    HeartbeatLost(&'a str),
    Retracting(usize),
    Retracted(&'a Retraction),
}

/// The text form of one event, as the command has always printed it.
fn event_text(event: &Event<'_>, gateway: &str) -> Option<String> {
    Some(match event {
        Event::Tick(Ok(Tick::Unchanged), _) => return None,
        Event::Tick(Ok(Tick::Refused { errors, report }), held) => format!(
            "{report}\nrefused: wire-check found {errors} error(s); {}",
            if *held == 0 { "this run declared nothing" } else { "the previous declaration stands" }
        ),
        Event::Tick(Ok(Tick::Rejected { unit, error, warnings, .. }), _) => {
            warnings.iter().map(|w| format!("warning: {w}\n")).collect::<String>() + &format!("rejected: the gateway refused unit `{unit}` — {error}; its previous declaration stands, and the rest is declared")
        }
        Event::Tick(Ok(Tick::Declared { units, skills, not_enforced, warnings }), _) => {
            let mut out = String::new();
            for wn in warnings {
                out.push_str(&format!("warning: {wn}\n"));
            }
            out.push_str(&format!(
                "declared {units} unit(s) and {skills} skill(s) to {gateway}{}",
                if not_enforced.is_empty() { String::new() } else { format!("; not enforced by this node: {}", not_enforced.join(", ")) }
            ));
            out
        }
        Event::Tick(Err(e), _) => format!("declare: {e}"),
        Event::HeartbeatLost(e) => format!("heartbeat failed — a handle the node no longer knows is declared again at the next tick, any other is kept: {e}"),
        Event::Retracting(n) => format!("retracting {n} declaration(s)"),
        // The text form printed nothing after a retraction that worked, and says only what did not.
        Event::Retracted(r) if Watch::all_confirmed(r) => return None,
        Event::Retracted(r) => r
            .failed
            .iter()
            .map(|f| format!("retracting unit `{}` (handle {}) failed — {}; the node retracts it when its lease lapses", f.unit, f.handle, f.error))
            .chain(r.skills_failed.iter().map(|f| format!("deleting skill `{}` failed — {}; its template stays until it is deleted", f.skill, f.error)))
            .collect::<Vec<_>>()
            .join("\n"),
    })
}

fn print_event(event: &Event<'_>, gateway: &str, format: Format) {
    let line = match format {
        Format::Text => event_text(event, gateway),
        Format::Json => event_json(event, gateway).map(|v| v.to_string()),
    };
    if let Some(line) = line {
        println!("{line}");
    }
}

/// The command: declare once, or watch until Ctrl-C, printing what each tick did. Returns the exit code: 0; 1 when
/// the first declaration was refused by `wire-check` or by the gateway, or when a retraction at Ctrl-C was not
/// confirmed.
pub async fn run(cfg: WatchConfig, watch: bool, poll: Duration) -> i32 {
    run_with(cfg, watch, poll, Format::Text).await
}

/// Poll `f` once: `true` when it resolved on that poll — the caller must then not poll it again — `false` when it is
/// pending, with whatever its first poll installs now installed.
async fn ready_now<F: std::future::Future>(mut f: std::pin::Pin<&mut F>) -> bool {
    std::future::poll_fn(|cx| std::task::Poll::Ready(f.as_mut().poll(cx).is_ready())).await
}

/// [`run`], printing each event in `format`.
pub async fn run_with(cfg: WatchConfig, watch: bool, poll: Duration, format: Format) -> i32 {
    let mut w = Watch::new(cfg.clone());
    // Beat within every lease window whatever the poll (#667's review, D4): the sleep is the shorter of the poll
    // and the time to the next beat. One `ctrl_c` future for the whole run, so a signal during a tick is kept — once
    // its handler is installed, which `ctrl_c` does on its first poll. Under `--watch` that poll is here, before the
    // first tick's first request; it used to be the first `select!`, after the first tick printed, so a SIGINT during
    // the first tick took the default action and nothing was retracted (#767's review, L5). Once, no handler is
    // installed: nothing would act on it, and Ctrl-C keeps its default.
    let beat_every = cfg.lease_secs.map(|l| Duration::from_secs((l / 3).max(1)));
    let mut last_beat = crate::sim_seam::mono_instant();
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);
    // The poll's answer is kept: a future that resolved on it must not be polled again (an `async fn` panics when
    // resumed after completion), so an early `Ready` is the signal itself and the `select!` below takes it without
    // touching the future (#767's confirm round, 1).
    let signalled = watch && ready_now(ctrl_c.as_mut()).await;
    let mut first = true;
    loop {
        let tick = w.tick().await;
        let code = match &tick {
            Ok(Tick::Unchanged | Tick::Declared { .. }) => 0,
            Ok(Tick::Refused { .. } | Tick::Rejected { .. }) | Err(_) => 1,
        };
        print_event(&Event::Tick(&tick, w.handles().len()), &cfg.gateway, format);
        if !watch {
            return code;
        }
        if first && code != 0 {
            return code;
        }
        first = false;
        let until_beat = beat_every.map(|every| every.saturating_sub(crate::sim_seam::mono_elapsed(&last_beat)));
        let wait = until_beat.map_or(poll, |u| u.min(poll));
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = async { if !signalled { let _ = (&mut ctrl_c).await; } } => {
                // A second Ctrl-C while the retraction runs is not acted on: the handler is still installed. The
                // retraction is bounded by the gateway's answers; what it does not confirm lapses with the lease.
                print_event(&Event::Retracting(w.declarations()), &cfg.gateway, format);
                let r = w.retract().await;
                print_event(&Event::Retracted(&r), &cfg.gateway, format);
                return if Watch::all_confirmed(&r) { 0 } else { 1 };
            }
        }
        if let Some(every) = beat_every
            && crate::sim_seam::mono_elapsed(&last_beat) >= every
        {
            if let Err(e) = w.heartbeat().await {
                print_event(&Event::HeartbeatLost(&e), &cfg.gateway, format);
            }
            last_beat = crate::sim_seam::mono_instant();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GossipAgent, GossipConfig, NodeId};
    use std::sync::Arc;

    async fn gateway_node() -> (Arc<GossipAgent>, String) {
        let port = crate::test_util::alloc_port();
        let http = crate::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.http_port = Some(http);
        cfg.gateway_auth_token = Some("s3cret".into());
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        agent.start().await.expect("starts");
        let base = format!("http://127.0.0.1:{http}");
        let client = reqwest::Client::new();
        for _ in 0..100 {
            if client.get(format!("{base}/health")).send().await.is_ok_and(|r| r.status().is_success()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        (agent, base)
    }

    fn project(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mycelium-declare-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("units")).unwrap();
        dir
    }

    fn unit(dir: &Path, cap: &str, attr: &str) {
        std::fs::write(
            dir.join("units/a.toml"),
            format!("principal = \"a\"\n\n[[capability]]\nns = \"demo\"\nname = \"{cap}\"\nttl_secs = 30\n  [capability.attrs]\n  v = \"{attr}\"\n"),
        )
        .unwrap();
    }

    fn cfg(base: &str, dir: &Path) -> WatchConfig {
        WatchConfig { gateway: base.to_string(), token: Some("s3cret".into()), project: dir.to_path_buf(), interval_secs: 30, lease_secs: Some(90) }
    }

    async fn providers(base: &str, name: &str) -> Vec<serde_json::Value> {
        let r = reqwest::Client::new().get(format!("{base}/gateway/capability/resolve?ns=demo&name={name}")).bearer_auth("s3cret").send().await.unwrap();
        r.json::<serde_json::Value>().await.unwrap()["providers"].as_array().cloned().unwrap_or_default()
    }

    /// The gateway answers a declare or a retract before the advert's write or the tombstone lands (the persist
    /// task's first tick), so a reader polls to a deadline, as the HTTP tests do (#667's review, D1).
    async fn wait_for(base: &str, name: &str, want: impl Fn(&[serde_json::Value]) -> bool) -> Vec<serde_json::Value> {
        let deadline = crate::sim_seam::mono_instant() + Duration::from_secs(5);
        loop {
            let p = providers(base, name).await;
            if want(&p) || crate::sim_seam::mono_instant() >= deadline {
                return p;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The row's exit: a unit edit under the watch changes what the fleet reports within one declare, and a renamed
    /// capability is retracted, not left lingering beside the new one.
    #[tokio::test]
    async fn a_unit_edit_is_redeclared_and_the_old_handle_retracted() {
        let (agent, base) = gateway_node().await;
        let dir = project("edit");
        unit(&dir, "thing", "1");
        let mut w = Watch::new(cfg(&base, &dir));
        let t = w.tick().await.unwrap();
        assert!(matches!(t, Tick::Declared { units: 1, skills: 0, .. }), "{t:?}");
        let p = wait_for(&base, "thing", |p| !p.is_empty()).await;
        assert_eq!(p[0]["attributes"]["v"], "1", "{p:?}");
        assert_eq!(w.tick().await.unwrap(), Tick::Unchanged, "nothing changed");
        unit(&dir, "other", "2");
        let t = w.tick().await.unwrap();
        assert!(matches!(t, Tick::Declared { units: 1, .. }), "{t:?}");
        let p = wait_for(&base, "other", |p| !p.is_empty()).await;
        assert_eq!(p[0]["attributes"]["v"], "2", "{p:?}");
        assert!(wait_for(&base, "thing", |p| p.is_empty()).await.is_empty(), "the renamed capability's old advert is retracted");
        w.retract().await;
        assert!(wait_for(&base, "other", |p| p.is_empty()).await.is_empty(), "retract removes the declaration");
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A unit `wire-check` refuses leaves the previous declaration in place; the tick says so.
    #[tokio::test]
    async fn a_unit_wire_check_refuses_keeps_the_previous_declaration() {
        let (agent, base) = gateway_node().await;
        let dir = project("refuse");
        unit(&dir, "thing", "1");
        let mut w = Watch::new(cfg(&base, &dir));
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { .. }));
        // A requirement nobody in the declaration offers: an error, not a warning.
        std::fs::write(dir.join("units/b.toml"), "principal = \"b\"\n\n[[requirement]]\nns = \"nobody\"\nname = \"offers\"\n").unwrap();
        let t = w.tick().await.unwrap();
        assert!(matches!(t, Tick::Refused { .. }), "{t:?}");
        assert_eq!(wait_for(&base, "thing", |p| !p.is_empty()).await.len(), 1, "the previous declaration stands");
        assert_eq!(w.handles().len(), 1);
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A unit the check passes but the gateway refuses (a reserved namespace) is rejected once — not retried every
    /// poll — and its previous declaration stands (since ER13 it is never withdrawn), so a refused edit still changes
    /// nothing (#667's review, D6).
    #[tokio::test]
    async fn a_unit_the_gateway_refuses_is_rejected_once_and_its_previous_declaration_put_back() {
        let (agent, base) = gateway_node().await;
        let dir = project("rejected");
        unit(&dir, "thing", "1");
        let mut w = Watch::new(cfg(&base, &dir));
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { .. }));
        wait_for(&base, "thing", |p| !p.is_empty()).await;
        // The same unit, now also offering a capability in a namespace the gateway reserves.
        std::fs::write(
            dir.join("units/a.toml"),
            "principal = \"a\"\n\n[[capability]]\nns = \"demo\"\nname = \"thing\"\nttl_secs = 30\n  [capability.attrs]\n  v = \"1\"\n\n[[capability]]\nns = \"llm-meta\"\nname = \"x\"\nttl_secs = 30\n",
        )
        .unwrap();
        let t = w.tick().await.unwrap();
        assert!(matches!(&t, Tick::Rejected { unit, .. } if unit == "a"), "{t:?}");
        assert_eq!(wait_for(&base, "thing", |p| !p.is_empty()).await.len(), 1, "the previous declaration stands");
        assert_eq!(w.handles().len(), 1, "and its handle is held");
        assert_eq!(w.tick().await.unwrap(), Tick::Unchanged, "the refusal is not retried while nothing changed");
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A handle the node no longer knows — here retracted behind the watch's back, as a restart or a lapsed lease
    /// would — fails the heartbeat, and the next tick declares again although no file changed (#667's review, D2).
    #[tokio::test]
    async fn a_lost_handle_is_declared_again_at_the_next_tick() {
        let (agent, base) = gateway_node().await;
        let dir = project("lost");
        unit(&dir, "thing", "1");
        let mut w = Watch::new(cfg(&base, &dir));
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { .. }));
        wait_for(&base, "thing", |p| !p.is_empty()).await;
        assert!(w.heartbeat().await.is_ok(), "a live handle beats");
        let handle = w.handles().values().next().unwrap().clone();
        reqwest::Client::new().delete(format!("{base}/gateway/capability/{handle}")).bearer_auth("s3cret").send().await.unwrap();
        wait_for(&base, "thing", |p| p.is_empty()).await;
        let err = w.heartbeat().await.expect_err("a lost handle fails the heartbeat");
        assert!(err.contains("404"), "{err}");
        assert!(w.handles().is_empty(), "the lost handle is forgotten");
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { .. }), "declared again with no file changed");
        assert_eq!(wait_for(&base, "thing", |p| !p.is_empty()).await.len(), 1);
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A unit removed from the directory is retracted at the next tick.
    #[tokio::test]
    async fn a_unit_removed_from_the_directory_is_retracted() {
        let (agent, base) = gateway_node().await;
        let dir = project("removed");
        unit(&dir, "thing", "1");
        let mut w = Watch::new(cfg(&base, &dir));
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { units: 1, .. }));
        wait_for(&base, "thing", |p| !p.is_empty()).await;
        std::fs::remove_file(dir.join("units/a.toml")).unwrap();
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { units: 0, .. }));
        assert!(wait_for(&base, "thing", |p| p.is_empty()).await.is_empty(), "retracted");
        assert!(w.handles().is_empty());
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every event the command prints has a JSON line (identity-and-lifecycle N3) carrying the schema and the event's
    /// facts — an unchanged tick prints nothing in either form — and the text form is the lines the command printed
    /// before the JSON form existed.
    #[test]
    fn every_event_has_a_json_line_and_the_text_is_unchanged() {
        use serde_json::json;
        let gw = "http://127.0.0.1:8300";
        let declared: Result<Tick, String> =
            Ok(Tick::Declared { units: 2, skills: 1, not_enforced: vec!["mandate".into()], warnings: vec!["w1".into()] });
        let refused: Result<Tick, String> = Ok(Tick::Refused { errors: 1, report: "error: x".into() });
        let rejected: Result<Tick, String> = Ok(Tick::Rejected { unit: "a".into(), error: "403".into(), not_enforced: vec![], warnings: vec![] });
        let failed: Result<Tick, String> = Err("/gateway/units/declare: 401".into());
        let unchanged: Result<Tick, String> = Ok(Tick::Unchanged);
        let all_retracted = Retraction { retracted: vec!["a".into()], ..Retraction::default() };
        let one_failed = Retraction {
            failed: vec![FailedRetraction { unit: "a".into(), handle: "h1".into(), error: "/gateway/capability/h1: connection refused".into() }],
            ..Retraction::default()
        };
        let cases: Vec<(Event<'_>, Option<serde_json::Value>, Option<&str>)> = vec![
            (Event::Tick(&declared, 2), Some(json!({ "schema": DECLARE_SCHEMA, "event": "declared", "gateway": gw, "units": 2, "skills": 1, "not_enforced": ["mandate"], "warnings": ["w1"] })),
             Some("warning: w1\ndeclared 2 unit(s) and 1 skill(s) to http://127.0.0.1:8300; not enforced by this node: mandate")),
            (Event::Tick(&refused, 0), Some(json!({ "schema": DECLARE_SCHEMA, "event": "refused", "errors": 1, "report": "error: x", "previous_stands": false })),
             Some("error: x\nrefused: wire-check found 1 error(s); this run declared nothing")),
            (Event::Tick(&refused, 1), Some(json!({ "schema": DECLARE_SCHEMA, "event": "refused", "errors": 1, "report": "error: x", "previous_stands": true })),
             Some("error: x\nrefused: wire-check found 1 error(s); the previous declaration stands")),
            (Event::Tick(&rejected, 1), Some(json!({ "schema": DECLARE_SCHEMA, "event": "rejected", "unit": "a", "error": "403", "not_enforced": [], "warnings": [] })),
             Some("rejected: the gateway refused unit `a` — 403; its previous declaration stands, and the rest is declared")),
            (Event::Tick(&failed, 0), Some(json!({ "schema": DECLARE_SCHEMA, "event": "error", "error": "/gateway/units/declare: 401" })),
             Some("declare: /gateway/units/declare: 401")),
            (Event::HeartbeatLost("a: 404"), Some(json!({ "schema": DECLARE_SCHEMA, "event": "heartbeat_lost", "error": "a: 404" })),
             Some("heartbeat failed — a handle the node no longer knows is declared again at the next tick, any other is kept: a: 404")),
            (Event::Retracting(3), Some(json!({ "schema": DECLARE_SCHEMA, "event": "retracting", "declarations": 3 })), Some("retracting 3 declaration(s)")),
            (Event::Retracted(&all_retracted), Some(json!({ "schema": DECLARE_SCHEMA, "event": "retracted", "retracted": ["a"], "failed": [], "skills_deleted": [], "skills_failed": [] })), None),
            (Event::Retracted(&one_failed), Some(json!({ "schema": DECLARE_SCHEMA, "event": "retracted", "retracted": [],
                "failed": [{ "unit": "a", "handle": "h1", "error": "/gateway/capability/h1: connection refused" }],
                "skills_deleted": [], "skills_failed": [] })),
             Some("retracting unit `a` (handle h1) failed — /gateway/capability/h1: connection refused; the node retracts it when its lease lapses")),
            (Event::Tick(&unchanged, 1), None, None),
        ];
        for (event, want_json, want_text) in cases {
            assert_eq!(event_json(&event, gw), want_json, "{event:?}");
            assert_eq!(event_text(&event, gw).as_deref(), want_text, "{event:?}");
        }
    }

    /// A retraction the gateway does not confirm — here the node is gone — is reported failed, unit by unit, never
    /// counted retracted (#767's review, M1). Seen failing first: `retract` discarded the DELETE's error.
    #[tokio::test]
    async fn a_retraction_with_the_gateway_down_is_reported_failed() {
        let (agent, base) = gateway_node().await;
        let dir = project("retract-down");
        unit(&dir, "thing", "1");
        let mut w = Watch::new(cfg(&base, &dir));
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { units: 1, .. }));
        agent.shutdown().await;
        let r = w.retract().await;
        assert!(r.retracted.is_empty(), "{r:?}");
        assert_eq!(r.failed.len(), 1, "{r:?}");
        assert_eq!(r.failed[0].unit, "a");
        assert!(r.failed[0].error.contains("/gateway/capability/"), "{r:?}");
        assert!(w.handles().is_empty(), "the watch forgets the handle either way");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The eager poll keeps its answer (#767's confirm round, 1): a future that resolves on it is reported, so the
    /// caller never polls it again; a pending one has run to its first await and stays pollable.
    #[tokio::test]
    async fn the_eager_poll_reports_a_future_that_resolved_on_it() {
        let done = async {};
        tokio::pin!(done);
        assert!(ready_now(done.as_mut()).await, "resolved on the one poll");
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let started = std::sync::atomic::AtomicBool::new(false);
        let waiting = async {
            started.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = rx.await;
        };
        tokio::pin!(waiting);
        assert!(!ready_now(waiting.as_mut()).await, "pending");
        assert!(started.load(std::sync::atomic::Ordering::SeqCst), "and it ran to its first await, as `ctrl_c` installs its handler");
        tx.send(()).unwrap();
        waiting.await;
    }

    /// The wrong token is an error naming the route and the status, not a silent nothing.
    #[tokio::test]
    async fn a_refused_token_is_an_error_naming_the_route() {
        let (agent, base) = gateway_node().await;
        let dir = project("token");
        unit(&dir, "thing", "1");
        let mut c = cfg(&base, &dir);
        c.token = Some("wrong".into());
        let mut w = Watch::new(c);
        let err = w.tick().await.expect_err("refused");
        assert!(err.contains("/gateway/units/declare") && err.contains("401"), "{err}");
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A skill file becomes the prompt template under `prompts/{ns}/{name}`, and an edit replaces it.
    #[cfg(feature = "llm")]
    #[tokio::test]
    async fn a_skill_file_becomes_a_prompt_template() {
        let (agent, base) = gateway_node().await;
        let dir = project("skill");
        unit(&dir, "thing", "1");
        std::fs::create_dir_all(dir.join("skills/demo")).unwrap();
        std::fs::write(dir.join("skills/demo/greeting.md"), "Greet {{input}}.").unwrap();
        let mut w = Watch::new(cfg(&base, &dir));
        let t = w.tick().await.unwrap();
        assert!(matches!(t, Tick::Declared { skills: 1, .. }), "{t:?}");
        assert_eq!(agent.llm().get_prompt("demo", "greeting").unwrap().user_template, "Greet {{input}}.");
        std::fs::write(dir.join("skills/demo/greeting.md"), "Wave at {{input}}.").unwrap();
        // The same second is the same mtime on a coarse filesystem; the size differs here, which is enough.
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { .. }));
        assert_eq!(agent.llm().get_prompt("demo", "greeting").unwrap().user_template, "Wave at {{input}}.");
        std::fs::write(dir.join("skills/demo/greeting.md"), "No placeholder here at all.").unwrap();
        let t = w.tick().await.unwrap();
        assert!(matches!(&t, Tick::Declared { warnings, .. } if warnings.len() == 1), "{t:?}");
        // A removed skill file deletes its template (#667's review, Q7).
        std::fs::remove_file(dir.join("skills/demo/greeting.md")).unwrap();
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { skills: 0, .. }));
        assert!(agent.llm().get_prompt("demo", "greeting").is_none(), "the template is deleted with the file");
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ── ER13: the watch keeps track of what it declared (R10-02, R10-05, R10-12) ──────────────────────────────────

    /// The next `n` requests whose method is `method` and whose path starts with `path` answer 503.
    #[derive(Clone, Default)]
    struct Faults(Arc<papaya::HashMap<(String, String), Arc<std::sync::atomic::AtomicUsize>>>);

    impl Faults {
        fn fail(&self, method: &str, path: &str, n: usize) {
            self.0.pin().insert((method.to_string(), path.to_string()), Arc::new(std::sync::atomic::AtomicUsize::new(n)));
        }
        fn take(&self, method: &str, path: &str) -> bool {
            use std::sync::atomic::Ordering::SeqCst;
            let rules = self.0.pin();
            rules.iter().any(|((m, p), left)| {
                m == method && path.starts_with(p.as_str()) && left.fetch_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_ok()
            })
        }
    }

    /// A gateway in front of the gateway: it forwards every request, but answers 503 to the ones `Faults` names — the
    /// transient failure the reviewer injected (R10-02, R10-05).
    async fn faulty_proxy(upstream: String) -> (String, Faults) {
        use axum::response::IntoResponse;
        let faults = Faults::default();
        let f = faults.clone();
        let client = reqwest::Client::new();
        let app = axum::Router::new().fallback(
            move |method: axum::http::Method, uri: axum::http::Uri, headers: axum::http::HeaderMap, body: axum::body::Bytes| {
                let (f, client, upstream) = (f.clone(), client.clone(), upstream.clone());
                async move {
                    if f.take(method.as_str(), uri.path()) {
                        return (axum::http::StatusCode::SERVICE_UNAVAILABLE, "injected 503".to_string()).into_response();
                    }
                    let m = reqwest::Method::from_bytes(method.as_str().as_bytes()).unwrap();
                    let path = uri.path_and_query().map_or("/", |p| p.as_str());
                    let mut req = client.request(m, format!("{upstream}{path}"));
                    for (k, v) in &headers {
                        if k != "host" && k != "content-length" {
                            req = req.header(k.as_str(), v.as_bytes());
                        }
                    }
                    let resp = req.body(body.to_vec()).send().await.unwrap();
                    let status = axum::http::StatusCode::from_u16(resp.status().as_u16()).unwrap();
                    (status, resp.text().await.unwrap_or_default()).into_response()
                }
            },
        );
        let port = crate::test_util::alloc_port();
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://127.0.0.1:{port}"), faults)
    }

    /// Whether `name` keeps a provider for the whole of `ms`: a withdrawal lands on the persist task's tick, so a
    /// reader watches for a while rather than reading once.
    async fn stays(base: &str, name: &str, ms: u64) -> bool {
        let deadline = crate::sim_seam::mono_instant() + Duration::from_millis(ms);
        while crate::sim_seam::mono_instant() < deadline {
            if providers(base, name).await.is_empty() {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        true
    }

    /// R10-05: a 503 is the gateway's state, not the unit's content — the tick is an error, nothing is remembered, and
    /// the next tick declares the unchanged file, once. Seen failing first: the 503 was a `Rejected` and every later
    /// tick `Unchanged`, with no provider.
    #[tokio::test]
    async fn a_5xx_on_a_unit_declare_is_retried_at_the_next_tick() {
        let (agent, base) = gateway_node().await;
        let (proxy, faults) = faulty_proxy(base.clone()).await;
        let dir = project("retry-5xx");
        unit(&dir, "thing", "1");
        let mut w = Watch::new(cfg(&proxy, &dir));
        faults.fail("POST", "/gateway/units/declare", 1);
        let t = w.tick().await;
        assert!(matches!(&t, Err(e) if e.contains("503")), "a 503 is not a rejection of the unit: {t:?}");
        let t = w.tick().await;
        assert!(matches!(t, Ok(Tick::Declared { units: 1, .. })), "the unchanged file is declared once the gateway answers: {t:?}");
        assert_eq!(wait_for(&base, "thing", |p| !p.is_empty()).await.len(), 1);
        assert_eq!(w.tick().await.unwrap(), Tick::Unchanged);
        assert_eq!(providers(&base, "thing").await.len(), 1, "one registration");
        assert_eq!(w.handles().len(), 1);
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An edit declares the new text before it retracts the old handle (ER10 keeps the newer registration in either
    /// order), so a gateway that fails the new declaration leaves the previous one standing — never a healthy unit
    /// undeclared. Seen failing first: the old handle was retracted first, the put-back failed too, and the unit was
    /// gone, reported `Rejected`.
    #[tokio::test]
    async fn an_edit_the_gateway_fails_leaves_the_previous_declaration_standing() {
        let (agent, base) = gateway_node().await;
        let (proxy, faults) = faulty_proxy(base.clone()).await;
        let dir = project("edit-5xx");
        unit(&dir, "thing", "1");
        let mut w = Watch::new(cfg(&proxy, &dir));
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { units: 1, .. }));
        wait_for(&base, "thing", |p| !p.is_empty()).await;
        let before = w.handles();
        unit(&dir, "thing", "2-edited");
        faults.fail("POST", "/gateway/units/declare", 2);
        let t = w.tick().await;
        assert!(t.is_err(), "a 503 is retried, not a rejection: {t:?}");
        assert!(stays(&base, "thing", 1_500).await, "the previous declaration was never withdrawn");
        assert_eq!(providers(&base, "thing").await[0]["attributes"]["v"], "1");
        assert_eq!(w.handles(), before, "and the watch still holds its handle");
        // The gateway answers again (the unfixed code spent the second failure on its put-back): the edit lands, and
        // only the new registration remains.
        faults.fail("POST", "/gateway/units/declare", 0);
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { units: 1, .. }));
        let p = wait_for(&base, "thing", |p| p.len() == 1 && p[0]["attributes"]["v"] == "2-edited").await;
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!(p[0]["attributes"]["v"], "2-edited", "{p:?}");
        assert!(stays(&base, "thing", 600).await, "retracting the old handle did not withdraw the new one");
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A unit the gateway refuses does not hold back the rest of the tree: another unit's change in the same tick is
    /// declared, and the tree is marked seen only once the rest is done. Seen failing first: the refusal returned
    /// before the next unit, marked the tree seen, and the new unit was never declared.
    #[tokio::test]
    async fn a_rejected_unit_does_not_hold_back_the_rest_of_the_tree() {
        let (agent, base) = gateway_node().await;
        let dir = project("rejected-rest");
        unit(&dir, "thing", "1");
        let mut w = Watch::new(cfg(&base, &dir));
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { units: 1, .. }));
        // `a` gains a capability in a reserved namespace; `b` is new.
        std::fs::write(
            dir.join("units/a.toml"),
            "principal = \"a\"\n\n[[capability]]\nns = \"demo\"\nname = \"thing\"\nttl_secs = 30\n  [capability.attrs]\n  v = \"1\"\n\n[[capability]]\nns = \"llm-meta\"\nname = \"x\"\nttl_secs = 30\n",
        )
        .unwrap();
        std::fs::write(dir.join("units/b.toml"), "principal = \"b\"\n\n[[capability]]\nns = \"demo\"\nname = \"other\"\nttl_secs = 30\n").unwrap();
        let t = w.tick().await.unwrap();
        assert!(matches!(&t, Tick::Rejected { unit, .. } if unit == "a"), "{t:?}");
        assert_eq!(wait_for(&base, "other", |p| !p.is_empty()).await.len(), 1, "the other unit is declared");
        assert_eq!(wait_for(&base, "thing", |p| !p.is_empty()).await.len(), 1, "the refused unit's previous declaration stands");
        assert_eq!(w.handles().len(), 2);
        assert_eq!(w.tick().await.unwrap(), Tick::Unchanged, "the refusal is not retried while nothing changed");
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// R10-02, first path: a removed skill whose DELETE fails is still the watch's to remove — the tick says so, and
    /// the next tick deletes it. Seen failing first: the tick reported `Declared` and the next `Unchanged`, with the
    /// template still served.
    #[cfg(feature = "llm")]
    #[tokio::test]
    async fn a_skill_delete_the_gateway_fails_is_retried() {
        let (agent, base) = gateway_node().await;
        let (proxy, faults) = faulty_proxy(base.clone()).await;
        let dir = project("skill-delete-5xx");
        unit(&dir, "thing", "1");
        std::fs::create_dir_all(dir.join("skills/demo")).unwrap();
        std::fs::write(dir.join("skills/demo/greeting.md"), "Greet {{input}}.").unwrap();
        let mut w = Watch::new(cfg(&proxy, &dir));
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { skills: 1, .. }));
        std::fs::remove_file(dir.join("skills/demo/greeting.md")).unwrap();
        faults.fail("DELETE", "/gateway/prompts/demo/greeting", 1);
        let t = w.tick().await;
        assert!(matches!(&t, Err(e) if e.contains("demo/greeting")), "the failed delete is said: {t:?}");
        assert!(agent.llm().get_prompt("demo", "greeting").is_some());
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { skills: 0, .. }), "retried with no file changed");
        assert!(agent.llm().get_prompt("demo", "greeting").is_none(), "the template is deleted");
        assert_eq!(w.tick().await.unwrap(), Tick::Unchanged);
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// R10-02, second path: a tick whose second PUT fails still holds the first skill it wrote, so removing that
    /// file deletes its template. Seen failing first: the written skill was not recorded and its template stayed.
    #[cfg(feature = "llm")]
    #[tokio::test]
    async fn a_skill_written_in_a_failed_tick_is_still_tracked() {
        let (agent, base) = gateway_node().await;
        let (proxy, faults) = faulty_proxy(base.clone()).await;
        let dir = project("skill-partial");
        unit(&dir, "thing", "1");
        std::fs::create_dir_all(dir.join("skills/demo")).unwrap();
        std::fs::write(dir.join("skills/demo/alpha.md"), "Alpha {{input}}.").unwrap();
        std::fs::write(dir.join("skills/demo/bravo.md"), "Bravo {{input}}.").unwrap();
        let mut w = Watch::new(cfg(&proxy, &dir));
        faults.fail("PUT", "/gateway/prompts/demo/bravo", 1);
        assert!(w.tick().await.is_err());
        assert!(agent.llm().get_prompt("demo", "alpha").is_some());
        assert!(agent.llm().get_prompt("demo", "bravo").is_none());
        std::fs::remove_file(dir.join("skills/demo/alpha.md")).unwrap();
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { skills: 1, .. }));
        assert!(agent.llm().get_prompt("demo", "alpha").is_none(), "the skill the failed tick wrote is deleted with its file");
        assert!(agent.llm().get_prompt("demo", "bravo").is_some());
        assert_eq!(w.tick().await.unwrap(), Tick::Unchanged);
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `retract` removes what the watch declared — its skill templates as well as its units. Seen failing first: the
    /// template outlived Ctrl-C.
    #[cfg(feature = "llm")]
    #[tokio::test]
    async fn retract_deletes_the_skill_templates_too() {
        let (agent, base) = gateway_node().await;
        let dir = project("skill-retract");
        unit(&dir, "thing", "1");
        std::fs::create_dir_all(dir.join("skills/demo")).unwrap();
        std::fs::write(dir.join("skills/demo/greeting.md"), "Greet {{input}}.").unwrap();
        let mut w = Watch::new(cfg(&base, &dir));
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { skills: 1, .. }));
        let _r = w.retract().await;
        assert!(agent.llm().get_prompt("demo", "greeting").is_none(), "the template is deleted at the retraction");
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// R10-12: the warning reads the template as the renderer does — `{{ input }}` is the input, and a template with
    /// only context variables is not answered verbatim. Seen failing first: both drew "answer this text verbatim".
    #[cfg(feature = "llm")]
    #[tokio::test]
    async fn the_placeholder_warning_reads_the_template_as_the_renderer_does() {
        let (agent, base) = gateway_node().await;
        let dir = project("skill-warning");
        unit(&dir, "thing", "1");
        std::fs::create_dir_all(dir.join("skills/demo")).unwrap();
        let mut w = Watch::new(cfg(&base, &dir));
        let warnings = |t: Tick| match t { Tick::Declared { warnings, .. } => warnings, other => panic!("{other:?}") };
        std::fs::write(dir.join("skills/demo/ticket.md"), "Ticket {{ input }} / {{team}}").unwrap();
        assert_eq!(warnings(w.tick().await.unwrap()), Vec::<String>::new(), "a spaced placeholder is the input");
        std::fs::write(dir.join("skills/demo/ticket.md"), "Ticket for the {{team}} team, please.").unwrap();
        let wn = warnings(w.tick().await.unwrap());
        assert_eq!(wn.len(), 1, "{wn:?}");
        assert!(!wn[0].contains("verbatim") && wn[0].contains("input"), "context variables still change the text: {wn:?}");
        std::fs::write(dir.join("skills/demo/ticket.md"), "No placeholder here at all, none.").unwrap();
        let wn = warnings(w.tick().await.unwrap());
        assert!(wn.len() == 1 && wn[0].contains("verbatim"), "{wn:?}");
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A 503 on a heartbeat is the gateway's state, not "a handle the node no longer knows": the watch keeps the live
    /// handle, so the next tick declares nothing twice and Ctrl-C retracts what it declared. Seen failing first: the
    /// handle was forgotten, re-declared, and the forgotten one still advertised after the retraction.
    #[tokio::test]
    async fn a_503_heartbeat_keeps_the_live_handle() {
        let (agent, base) = gateway_node().await;
        let (proxy, faults) = faulty_proxy(base.clone()).await;
        let dir = project("rev-hb-503");
        unit(&dir, "thing", "1");
        let mut w = Watch::new(cfg(&proxy, &dir));
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { units: 1, .. }));
        wait_for(&base, "thing", |p| !p.is_empty()).await;
        faults.fail("POST", "/gateway/capability/", 1);
        let hb = w.heartbeat().await;
        assert!(matches!(&hb, Err(e) if e.contains("kept")), "a failed beat is said, and the handle kept: {hb:?}");
        assert_eq!(w.handles().len(), 1, "the live handle is kept");
        assert_eq!(w.tick().await.unwrap(), Tick::Unchanged, "nothing is declared a second time");
        let r = w.retract().await;
        assert!(r.failed.is_empty(), "{r:?}");
        assert!(wait_for(&base, "thing", |p| p.is_empty()).await.is_empty(),
            "after Ctrl-C the watch's declaration is gone, with no forgotten handle advertising");
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A gone unit whose DELETE fails is kept and tried again, as the module doc says. Seen failing first: it was
    /// forgotten after one warning and its advert stayed.
    #[tokio::test]
    async fn a_gone_units_failed_retraction_is_tried_again() {
        let (agent, base) = gateway_node().await;
        let (proxy, faults) = faulty_proxy(base.clone()).await;
        let dir = project("rev-gone-503");
        unit(&dir, "thing", "1");
        std::fs::write(dir.join("units/b.toml"), "principal = \"b\"\n\n[[capability]]\nns = \"demo\"\nname = \"other\"\nttl_secs = 30\n").unwrap();
        let mut w = Watch::new(cfg(&proxy, &dir));
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { units: 2, .. }));
        wait_for(&base, "other", |p| !p.is_empty()).await;
        std::fs::remove_file(dir.join("units/b.toml")).unwrap();
        let hb = w.handles()["b"].clone();
        faults.fail("DELETE", &format!("/gateway/capability/{hb}"), 1);
        let t = w.tick().await;
        assert!(matches!(&t, Ok(Tick::Declared { warnings, .. }) if warnings.iter().any(|w| w.contains("503") && w.contains("tried again"))),
            "the failed retraction is said, and kept: {t:?}");
        assert_eq!(w.tick().await, Ok(Tick::Unchanged), "the retry is confirmed on an unchanged tick");
        assert!(wait_for(&base, "other", |p| p.is_empty()).await.is_empty(), "the gone unit's advert was retracted on a retry");
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A DELETE that keeps failing while declarations succeed (a proxy answering 405, or 5xx on DELETE only) does not
    /// churn: the failed retraction leaves the tree seen, no unit is declared again, and the one superseded handle is
    /// retried every tick until the gateway confirms (ER13, review round 2; the reviewer's probe). Seen failing first:
    /// every tick re-declared both units and superseded two more handles — the retiring set grew 2, 4, … 12.
    #[tokio::test]
    async fn a_persistent_delete_failure_does_not_churn() {
        let (agent, base) = gateway_node().await;
        let (proxy, faults) = faulty_proxy(base.clone()).await;
        let dir = project("rev2-churn");
        unit(&dir, "thing", "1");
        std::fs::write(dir.join("units/b.toml"), "principal = \"b\"\n\n[[capability]]\nns = \"demo\"\nname = \"other\"\nttl_secs = 30\n").unwrap();
        let mut w = Watch::new(cfg(&proxy, &dir));
        assert!(matches!(w.tick().await.unwrap(), Tick::Declared { units: 2, .. }));
        faults.fail("DELETE", "/gateway/capability/", 1_000_000);
        unit(&dir, "thing", "2");
        let edited = w.tick().await;
        assert!(matches!(&edited, Ok(Tick::Declared { .. })), "the edit is declared; its old handle's retraction is a warning: {edited:?}");
        let held = w.handles();
        for i in 0..5 {
            let t = w.tick().await;
            assert!(t.is_err(), "tick {i}: the unconfirmed retraction is said: {t:?}");
            assert_eq!(w.handles(), held, "tick {i}: no unit is declared again");
            assert_eq!(w.retiring.len(), 1, "tick {i}: one edit, one superseded handle");
        }
        faults.fail("DELETE", "/gateway/capability/", 0);
        assert_eq!(w.tick().await, Ok(Tick::Unchanged), "the retraction is confirmed once the gateway answers");
        assert!(w.retiring.is_empty());
        let p = wait_for(&base, "thing", |p| p.len() == 1 && p[0]["attributes"]["v"] == "2").await;
        assert_eq!(p.len(), 1, "only the edited registration remains: {p:?}");
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
