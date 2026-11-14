//! The `app:` subjects of `paddock net`: an app profile of the macOS guest.
//! Built on the guest code: the rules come from `macvm::rules_cli::Ctx`,
//! the mode from the session or `grants.json`, the list from the profile
//! and the user configuration, as `paddock app run` builds them. Nothing
//! here writes a file.

use super::decide::{self, Ctx as DecideCtx, Mode, Outcome, Step};
use super::rule::{check_host_glob, Conn, Rule, Scope};
use super::sources::{self, Parsed};
use super::subject::{Kind, Subject, SubjectJson};
use super::{text, V};
use crate::env::HostEnv;
use crate::macvm::connlog::{self, Entry};
use crate::macvm::rules_cli;
use anyhow::{bail, Result};
use serde::Serialize;
use std::collections::BTreeMap;

/// The mode of a session that starts without a saved or given word.
pub const DEFAULT_MODE: &str = "ask";

/// Where the mode of an app subject comes from.
pub const MODE_SESSION: &str = "session";
pub const MODE_GRANTS: &str = "grants.json";
pub const MODE_DEFAULT: &str = "default";

/// An app subject, read.
pub struct App {
    pub subject: Subject,
    pub ctx: rules_cli::Ctx,
    pub mode: Mode,
    /// `session`, `grants.json` or `default`.
    pub mode_source: &'static str,
    /// The list of `api` and `allowlist`: the endpoints of the profile and
    /// `[network] allow` of the user configuration.
    pub list: Parsed,
    /// The `seed_hosts` of the profile that are no host glob: the session
    /// skips them.
    pub bad_seeds: Vec<String>,
    /// Lines about what paddock could not read.
    pub warnings: Vec<String>,
}

/// Step 1 of NET2 has the rules of app profiles only.
pub fn need_app(s: &Subject) -> Result<()> {
    if s.kind != Kind::App {
        bail!(text::subject_not_yet(&s.id()));
    }
    Ok(())
}

/// Resolve the subject of a command: `KIND:NAME`, `all`, or a bare name.
/// A bare name is an app profile (step 1 knows no other subject), and
/// must name one: a profile, a rules file or a session.
pub fn resolve(env: &HostEnv, text: &str) -> Result<Subject> {
    if text.contains(':') || text.trim() == "all" {
        return Subject::parse(text);
    }
    let s = Subject::app(text.trim());
    if known_apps(env).contains(&s.key()) {
        return Ok(s);
    }
    bail!(super::text::subject_unknown(text.trim()))
}

/// The app subjects that paddock knows: the profiles of macOS apps, the
/// rules files, and the running sessions. Sorted, each once.
pub fn known_apps(env: &HostEnv) -> Vec<String> {
    let mut names = std::collections::BTreeSet::new();
    if let Ok(f) = crate::profile::HarnessFactory::new(env) {
        for n in f.names() {
            if f.profile(&n)
                .and_then(|p| p.app.as_ref())
                .is_some_and(|a| a.macos.is_some())
            {
                names.insert(n);
            }
        }
    }
    let dir = env.paddock_config().join("firewall");
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "toml") && p.is_file() {
                if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                    names.insert(stem.to_string());
                }
            }
        }
    }
    names.into_iter().collect()
}

fn mode_of(word: &str) -> Mode {
    // A word that no mode has cannot start a session: the closed mode.
    Mode::parse(word).unwrap_or(Mode::None)
}

impl App {
    pub fn open(env: &HostEnv, subject: &Subject) -> Result<Self> {
        need_app(subject)?;
        let key = subject.key();
        let ctx = rules_cli::Ctx::open(env, &key)?;
        let mut warnings = Vec::new();
        let (word, mode_source) = match &ctx.running {
            Some(s) => (s.network_mode.clone(), MODE_SESSION),
            None => {
                let (word, warning) = crate::macvm::grants::next_start_network(&ctx.profile);
                warnings.extend(warning);
                match word {
                    Some(w) => (w, MODE_GRANTS),
                    None => (DEFAULT_MODE.to_string(), MODE_DEFAULT),
                }
            }
        };
        let profile = crate::app::app_profile(env, &key).ok();
        let endpoints = profile
            .as_ref()
            .map(|p| p.network.endpoints.clone())
            .unwrap_or_default();
        let allow = crate::manifest::Manifest::load(env, &env.home.join(".paddock-no-project"))
            .map(|m| m.merged.network.allow)
            .unwrap_or_default();
        let list = sources::app_list(&key, &endpoints, &allow, "");
        let bad_seeds = crate::macvm::firewall::seed_hosts(profile.as_ref())
            .into_iter()
            .filter(|h| check_host_glob(h).is_err())
            .collect();
        Ok(Self {
            subject: subject.clone(),
            ctx,
            mode: mode_of(&word),
            mode_source,
            list,
            bad_seeds,
            warnings,
        })
    }

    /// Every rule that decides: the session, the file, the seeds.
    pub fn rules(&self) -> Vec<Rule> {
        self.ctx.all()
    }

    /// The walk of `net::decide` for a connection that the subject would
    /// make. Without a process, the process is `unknown`, as for a guest
    /// connection that the guest proxy cannot name.
    pub fn explain(
        &self,
        host: &str,
        port: u16,
        process: Option<&str>,
        team: Option<&str>,
    ) -> Outcome {
        let rules = self.rules();
        let app = process.unwrap_or("unknown");
        let conn = Conn {
            app,
            parent_app: None,
            team,
            host,
            port,
        };
        let ctx = DecideCtx {
            mode: self.mode,
            list: Some(&self.list.rules),
            rules: &rules,
        };
        decide::decide(&ctx, &conn)
    }
}

// ---- status ---------------------------------------------------------------

/// What the backend of a subject can see (NET2 section 6.2).
#[derive(Debug, Clone, Serialize)]
pub struct Enforcement {
    /// `guest-proxy`: the host proxy with the gate, behind the guest proxy.
    pub point: &'static str,
    pub observed: bool,
    pub observed_reason: Option<&'static str>,
    /// `reported`: the guest agent names the process.
    pub process: &'static str,
    pub can_ask: bool,
    pub notes: Vec<String>,
}

/// The guest VM of an app: every connection passes the gate.
pub fn guest_enforcement() -> Enforcement {
    Enforcement {
        point: "guest-proxy",
        observed: true,
        observed_reason: None,
        process: "reported",
        can_ask: true,
        notes: Vec::new(),
    }
}

/// The counts of the connection log of the session, or of the last one.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Counts {
    pub allowed: u64,
    pub denied: u64,
    pub asked: u64,
    /// The first decision of the log, RFC 3339.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
}

pub fn counts(entries: &[Entry]) -> (Counts, Option<u64>) {
    let mut c = Counts::default();
    let mut first: Option<u64> = None;
    let mut last: Option<u64> = None;
    for e in entries {
        match e.verdict.as_str() {
            connlog::ALLOW => c.allowed += e.count,
            connlog::DENY => c.denied += e.count,
            connlog::ASK => c.asked += e.count,
            _ => {}
        }
        first = Some(first.map_or(e.t, |f| f.min(e.t)));
        last = Some(last.map_or(e.last.max(e.t), |l| l.max(e.last.max(e.t))));
    }
    c.since = first.map(crate::waiting::format_rfc3339);
    (c, last)
}

/// One subject of `paddock net status --json`.
#[derive(Debug, Clone, Serialize)]
pub struct StatusRow {
    pub subject: SubjectJson,
    pub running: bool,
    pub backend: &'static str,
    pub mode: &'static str,
    pub mode_source: &'static str,
    pub enforcement: Enforcement,
    pub counts: Counts,
    pub rules: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// `paddock net status [SUBJECT] --json`.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub v: u32,
    pub subjects: Vec<StatusRow>,
    /// The subjects that paddock could not read, with the reason.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<SubjectError>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SubjectError {
    pub subject: SubjectJson,
    pub error: String,
}

pub fn status_row(a: &App) -> StatusRow {
    let (counts, last) = counts(&a.ctx.log());
    StatusRow {
        subject: a.subject.json(),
        running: a.ctx.running.is_some(),
        backend: "macvm",
        mode: a.mode.word(),
        mode_source: a.mode_source,
        enforcement: guest_enforcement(),
        counts,
        rules: a.rules().len(),
        last_seen: last.map(crate::waiting::format_rfc3339),
        warnings: a.warnings.clone(),
    }
}

/// The status of one subject, or of every app subject.
pub fn status(env: &HostEnv, subject: Option<&Subject>) -> Result<Status> {
    let subjects = match subject {
        Some(s) => {
            need_app(s)?;
            vec![s.clone()]
        }
        None => known_apps(env).iter().map(|k| Subject::app(k)).collect(),
    };
    let mut out = Status {
        v: V,
        subjects: Vec::new(),
        errors: Vec::new(),
    };
    for s in &subjects {
        match App::open(env, s) {
            Ok(a) => out.subjects.push(status_row(&a)),
            // One subject: its error is the command's.
            Err(e) if subject.is_some() => return Err(e),
            Err(e) => out.errors.push(SubjectError {
                subject: s.json(),
                error: format!("{e:#}"),
            }),
        }
    }
    Ok(out)
}

// ---- explain --------------------------------------------------------------

/// `paddock net explain SUBJECT HOST[:PORT] --json`.
#[derive(Debug, Clone, Serialize)]
pub struct Explain {
    pub v: u32,
    pub subject: SubjectJson,
    pub host: String,
    pub port: u16,
    /// The process of `--process`, or null: a process that the guest
    /// proxy cannot name.
    pub process: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    pub mode: &'static str,
    pub mode_source: &'static str,
    /// `allow`, `deny` or `ask`.
    pub decision: &'static str,
    /// The step that decided.
    pub step: Step,
    /// The result word: a rule id, `guard:ip-literal`, `mode`,
    /// `mode:not-listed`, `egress`, `listed` or `ask`.
    pub rule: String,
    pub steps: Vec<ExplainStep>,
    /// What the gate of the guest does after the walk.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExplainStep {
    #[serde(flatten)]
    pub trace: decide::Trace,
    /// The source of the rule in UI words: `you`, `seed`, `profile`,
    /// `approver`, `cli`, `config`, `project`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<&'static str>,
    /// Where a read-only rule lives.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lifetime: Option<&'static str>,
}

/// The source of a rule in UI words, with the read-only sources of NET2.
pub fn source(r: &Rule) -> &'static str {
    match r.by.as_str() {
        super::rule::BY_CLI => "cli",
        super::rule::BY_CONFIG => "config",
        super::rule::BY_PROJECT => "project",
        _ => rules_cli::source(r),
    }
}

/// The source of a rule of the list: an endpoint of the profile is
/// `profile`, not `seed`.
fn list_source(r: &Rule) -> &'static str {
    match r.by.as_str() {
        super::rule::BY_PROFILE => "profile",
        _ => source(r),
    }
}

/// Parse `HOST[:PORT]`; port 443 without one. `[::1]:8443` for IPv6.
pub fn host_port(text: &str) -> Result<(String, u16)> {
    let t = text.trim();
    let bad = || anyhow::anyhow!(super::text::bad_target(t));
    if let Some(rest) = t.strip_prefix('[') {
        let (h, after) = rest.split_once(']').ok_or_else(bad)?;
        let port = match after.strip_prefix(':') {
            Some(p) => p.parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(bad)?,
            None if after.is_empty() => 443,
            None => return Err(bad()),
        };
        return Ok((h.to_string(), port));
    }
    match t.rsplit_once(':') {
        // `::1` alone: an address without a port.
        Some((h, _)) if h.contains(':') => Ok((t.to_string(), 443)),
        Some((h, p)) if !h.is_empty() => {
            let port = p.parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(bad)?;
            Ok((h.to_string(), port))
        }
        Some(_) => Err(bad()),
        None if t.is_empty() => Err(bad()),
        None => Ok((t.to_string(), 443)),
    }
}

pub fn explain(
    a: &App,
    host: &str,
    port: u16,
    process: Option<&str>,
    team: Option<&str>,
) -> Explain {
    let out = a.explain(host, port, process, team);
    let rules = a.rules();
    let key = a.subject.key();
    let steps = out
        .trace
        .iter()
        .map(|t| {
            let listed = t.step == Step::List;
            let pool = if listed { &a.list.rules } else { &rules };
            let r = t
                .rule
                .as_deref()
                .and_then(|id| pool.iter().find(|r| r.id == id));
            ExplainStep {
                trace: t.clone(),
                source: r.map(|r| if listed { list_source(r) } else { source(r) }),
                origin: r.and_then(|r| sources::origin_of(r, &key, listed)),
                lifetime: r.map(rules_cli::lifetime),
            }
        })
        .collect();
    let note = (out.decision == decide::Decision::Ask).then(text::explain_ask_note);
    Explain {
        v: V,
        subject: a.subject.json(),
        host: host.to_string(),
        port,
        process: process.map(str::to_string),
        team: team.map(str::to_string),
        mode: a.mode.word(),
        mode_source: a.mode_source,
        decision: out.decision.word(),
        step: out.step,
        rule: out.word,
        steps,
        note,
    }
}

// ---- check ----------------------------------------------------------------

/// One finding of `paddock net check`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub subject: SubjectJson,
    /// `error`: a source that paddock cannot read. `warning`: a rule or an
    /// entry that does not do what it seems to.
    pub level: &'static str,
    /// `parse`, `ip-in-list`, `bad-entry`, `unknown-process`, `shadowed`.
    pub what: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    pub detail: String,
}

/// `paddock net check --json`.
#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub v: u32,
    /// No finding of level `error`.
    pub ok: bool,
    pub subjects: usize,
    pub findings: Vec<Finding>,
}

/// The rules that never decide because another rule with the same
/// process, team, host and port wins every tie (NET2 2.4, step 4). Pairs
/// of the loser and the winner.
pub fn shadowed(rules: &[Rule]) -> Vec<(&Rule, &Rule)> {
    type Key<'a> = (&'a str, Option<&'a str>, String, String);
    let mut groups: BTreeMap<Key, Vec<&Rule>> = BTreeMap::new();
    for r in rules {
        let k = (
            r.app.as_str(),
            r.team.as_deref(),
            super::rule::norm_host(&r.host),
            r.port.text(),
        );
        groups.entry(k).or_default().push(r);
    }
    let mut out = Vec::new();
    for group in groups.values().filter(|g| g.len() > 1) {
        // The tie-break of `rule::winner`, for rules of one shape.
        let rank = |r: &Rule| {
            (
                r.by != super::rule::BY_PROFILE,
                r.scope == Scope::Session,
                r.verdict == super::rule::Verdict::Deny,
            )
        };
        // A rule with an end can stop applying; then the next one decides.
        if group.iter().any(|r| r.expires.is_some()) {
            continue;
        }
        let best = group
            .iter()
            .copied()
            .max_by_key(|r| rank(r))
            .expect("not empty");
        for r in group.iter().copied().filter(|r| !std::ptr::eq(*r, best)) {
            out.push((r, best));
        }
    }
    out
}

/// The findings of one app subject.
pub fn check_app(a: &App) -> Vec<Finding> {
    let subject = a.subject.json();
    let mut out = Vec::new();
    let mut push = |level, what, rule: Option<&str>, detail: String| {
        out.push(Finding {
            subject: subject.clone(),
            level,
            what,
            rule: rule.map(str::to_string),
            detail,
        })
    };
    for w in &a.warnings {
        push("warning", "parse", None, w.clone());
    }
    for r in &a.list.ignored {
        push(
            "warning",
            "ip-in-list",
            Some(&r.id),
            text::check_ip_entry(&r.host),
        );
    }
    for b in &a.list.bad {
        push("warning", "bad-entry", None, text::check_bad_entry(b));
    }
    for h in &a.bad_seeds {
        push("warning", "bad-entry", None, text::check_bad_seed(h));
    }
    let rules = a.rules();
    for r in rules.iter().filter(|r| r.app == "unknown") {
        push(
            "warning",
            "unknown-process",
            Some(&r.id),
            text::check_unknown_process(&r.id),
        );
    }
    for (loser, winner) in shadowed(&rules) {
        push(
            "warning",
            "shadowed",
            Some(&loser.id),
            text::check_shadowed(&loser.id, &winner.id),
        );
    }
    out
}

pub fn check(env: &HostEnv, subject: Option<&Subject>) -> Result<Check> {
    let subjects = match subject {
        Some(s) => {
            need_app(s)?;
            vec![s.clone()]
        }
        None => known_apps(env).iter().map(|k| Subject::app(k)).collect(),
    };
    let mut findings = Vec::new();
    for s in &subjects {
        match App::open(env, s) {
            Ok(a) => findings.extend(check_app(&a)),
            Err(e) => findings.push(Finding {
                subject: s.json(),
                level: "error",
                what: "parse",
                rule: None,
                detail: format!("{e:#}"),
            }),
        }
    }
    Ok(Check {
        v: V,
        ok: !findings.iter().any(|f| f.level == "error"),
        subjects: subjects.len(),
        findings,
    })
}
