//! The firewall layer of the macOS guest route: the rules of an app profile
//! and their file, the glob matcher for hosts, the specificity order, and
//! `decide`, the pure decision for one connection. Pure: tests on Linux.
//!
//! The rules file, one per app profile, `~/.config/paddock/firewall/
//! <app>.toml`, mode 0600, written whole and renamed into place:
//!
//! ```toml
//! [[rule]]
//! id = "rule-1a2b3c"
//! app = "com.example.notes"      # bundle id, or "*" for any process
//! team = "EXAMPLE123"          # optional
//! host = "*.example.com"        # "*", "*.x.y", "x.y", or an IP
//! port = 443                   # or "*"
//! verdict = "allow"            # allow | deny
//! scope = "always"             # always | session
//! made = "2026-11-04T10:22:00Z"
//! by = "user"                  # user | profile | approver
//! ```
//!
//! Three sets of rules take part in a decision: the file, the rules of
//! the running session (`scope = "session"`, in memory, gone at quit),
//! and the seeds of the profile (`seed_hosts` of `[app.macos]`, `by =
//! "profile"`, never in the file). The most specific rule wins; at the
//! same specificity a user rule beats a seed, a session rule beats an
//! always rule, and deny beats allow.

use super::text;
use crate::broker::ConnectAnswer;
use crate::env::HostEnv;
use crate::proxy::allow::Allowlist;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::SystemTime;

#[cfg(test)]
thread_local! {
    pub(super) static READ_HOOK: std::cell::RefCell<Option<Box<dyn Fn()>>> = std::cell::RefCell::new(None);
}

// The rule, its matcher and its order live in `crate::net`, the network
// model of every backend. The paths under `firewall` stay for the guest code.
pub use crate::net::rule::{
    all_hosts_allow, check_host_glob, host_matches, matches, specificity, winner, Conn, Port, Rule,
    Scope, Specificity, Verdict, BY_APPROVER, BY_PROFILE, BY_USER,
};
pub(crate) use crate::net::rule::{norm_host, valid_name};
pub use crate::net::{Decision, Mode};

// Whether two supported host patterns can match the same host. Unknown
// patterns are treated as overlapping: file contents are not necessarily
// produced by `add`, and an uncertain overlap must not create a grant.
pub(super) fn hosts_overlap(a: &str, b: &str) -> bool {
    if check_host_glob(a).is_err() || check_host_glob(b).is_err() {
        return true;
    }
    let a = norm_host(a);
    let b = norm_host(b);
    if a == "*" || b == "*" {
        return true;
    }
    match (a.strip_prefix("*."), b.strip_prefix("*.")) {
        (Some(x), Some(y)) => x == y || host_matches(&a, y) || host_matches(&b, x),
        (Some(_), None) => host_matches(&a, &b),
        (None, Some(_)) => host_matches(&b, &a),
        (None, None) => host_matches(&a, &b),
    }
}

// An app rule can match either the process or its parent, so even two
// differently named apps can overlap. Teams and ports have one value each.
pub(super) fn rule_scopes_overlap(a: &Rule, b: &Rule) -> bool {
    let teams_overlap = match (&a.team, &b.team) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    };
    let ports_overlap = a.port == Port::Any || b.port == Port::Any || a.port == b.port;
    teams_overlap && ports_overlap && hosts_overlap(&a.host, &b.host)
}

/// The rule of the user that decides a connection whose guest process the
/// guest proxy could not name: the most specific rule that the user made
/// (`by = "user"`) for the app of the session, `app`, as if the app made
/// the connection. A seed or a rule of the approver does not count, and
/// a rule of another app does not either. `None` keeps the default of the
/// mode for such a connection.
pub fn user_rule_for_unknown<'r>(
    rules: &'r [Rule],
    app: &str,
    host: &str,
    port: u16,
) -> Option<&'r Rule> {
    if app.is_empty() {
        return None;
    }
    let conn = Conn::new(app, host, port);
    let mine: Vec<&Rule> = rules.iter().filter(|r| r.by == BY_USER).collect();
    let best = mine
        .iter()
        .filter(|r| r.expires.is_none_or(|e| e > crate::state::now()) && matches(r, &conn))
        .max_by_key(|r| {
            (
                specificity(r),
                r.scope == Scope::Session,
                r.verdict == Verdict::Deny,
            )
        })?;
    Some(*best)
}

// ---- The decision ----------------------------------------------------------

/// The decision for a connection, in this order: the mode first (`none`
/// denies, `api` and `allowlist` deny a host outside their list before any
/// rule, because the identity in a rule can be forged), the rules second,
/// and with no match the default of the mode: `egress`, `api` and
/// `allowlist` allow, `ask` asks. A wrapper of [`crate::net::decide`].
pub fn decide(mode: Mode, api_list: Option<&Allowlist>, rules: &[Rule], conn: &Conn) -> Decision {
    let list = api_list.map(Allowlist::rules);
    let ctx = crate::net::Ctx {
        mode,
        list: list.as_deref(),
        rules,
    };
    crate::net::decide(&ctx, conn).decision
}

// ---- Making rules ----------------------------------------------------------

use crate::net::rule::hash6;

mod rule_creation;
pub use rule_creation::{new_rule, rule_of_answer, seed_rule};

pub mod site;

// ---- The rules of a profile ------------------------------------------------

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default, rename = "rule")]
    rules: Vec<Rule>,
}

/// The rules of an app profile: the file, the session rules and the
/// seeds.
#[derive(Debug, Clone)]
pub struct Rules {
    pub path: PathBuf,
    pub file: Vec<Rule>,
    pub session: Vec<Rule>,
    pub seeds: Vec<Rule>,
    /// The modification time of the file at the last read, for
    /// `reload_if_changed`.
    modified: Option<SystemTime>,
    /// Exact contents last read or saved, for detecting stale writers.
    snapshot: Option<String>,
    /// The file did not parse: `save` refuses, so the file stays as the
    /// user left it, and the session runs with the rules it gets.
    broken: bool,
}

/// A cooperating writer committed after this snapshot was read. This is
/// different from an I/O failure: the edit must not be applied as-is.
#[derive(Debug)]
pub struct SaveConflict;

impl std::fmt::Display for SaveConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("firewall rules changed on disk; reload and retry")
    }
}

impl std::error::Error for SaveConflict {}

impl Rules {
    /// The rules file of an app profile:
    /// `~/.config/paddock/firewall/<app>.toml`.
    pub fn path(env: &HostEnv, app: &str) -> PathBuf {
        super::report::rules_file(env, app)
    }

    /// The rules of the file of `app`, or none when there is no file.
    pub fn load(env: &HostEnv, app: &str) -> Result<Self> {
        Self::load_at(Self::path(env, app))
    }

    pub fn load_at(path: PathBuf) -> Result<Self> {
        let mut r = Self::broken(path);
        r.broken = false;
        r.read()?;
        Ok(r)
    }

    /// No rules of the file, and no save of it: for a file that does not
    /// parse. The seeds and the session rules work as usual.
    pub fn broken(path: PathBuf) -> Self {
        Self {
            path,
            file: Vec::new(),
            session: Vec::new(),
            seeds: Vec::new(),
            modified: None,
            snapshot: None,
            broken: true,
        }
    }

    fn read(&mut self) -> Result<()> {
        #[cfg(test)]
        READ_HOOK.with(|hook| {
            if let Some(hook) = hook.borrow().as_ref() {
                hook();
            }
        });
        let text = match self.read_text()? {
            Some(text) => text,
            None => {
                self.file.clear();
                self.modified = None;
                self.snapshot = None;
                return Ok(());
            }
        };
        let f: File = toml::from_str(&text)
            .map_err(|e| anyhow::anyhow!(text::rules_file_invalid(&self.path, &e.to_string())))?;
        self.file = f.rules;
        self.snapshot = Some(text);
        self.modified = std::fs::metadata(&self.path)
            .and_then(|m| m.modified())
            .ok();
        Ok(())
    }

    // A dangling rules link is uninspectable state, not an absent file.
    fn read_text(&self) -> Result<Option<String>> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                match std::fs::symlink_metadata(&self.path) {
                    Err(missing) if missing.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Ok(_) => Err(e).with_context(|| text::cannot_read(&self.path)),
                    Err(error) => Err(error).with_context(|| text::cannot_read(&self.path)),
                }
            }
            Err(e) => Err(e).with_context(|| text::cannot_read(&self.path)),
        }
    }

    /// Serialize a rule decision with cooperating writers of the rules file.
    /// The lock inode is permanent; removing it would split the lock domain.
    pub fn decision_lock(&self) -> std::io::Result<std::fs::File> {
        use std::os::unix::io::AsRawFd;
        let mut name = self.path.as_os_str().to_os_string();
        name.push(".lock");
        let file = crate::privfs::append(&PathBuf::from(name))?;
        loop {
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == 0 {
                return Ok(file);
            }
            let e = std::io::Error::last_os_error();
            if e.kind() != std::io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }

    /// Read the file again when another process wrote it (`paddock app
    /// rules add` while the session runs). `Ok(true)` when it changed.
    pub fn reload_if_changed(&mut self) -> Result<bool> {
        // A replacement can retain the same timestamp. Compare the actual
        // rules instead of treating metadata equality as proof of identity.
        let before = self.file.clone();
        let modified = self.modified;
        self.read()?;
        Ok(before != self.file || modified != self.modified)
    }

    /// Write the file: 0600, whole, renamed into place. The session rules
    /// and the seeds stay out of it.
    pub fn save(&mut self) -> Result<()> {
        let lock = self.decision_lock()?;
        self.save_locked(&lock)
    }

    /// Save while the caller retains the same cooperating decision lock.
    pub(super) fn save_locked(&mut self, _lock: &std::fs::File) -> Result<()> {
        if self.broken {
            bail!(text::rules_file_invalid(&self.path, "not read"));
        }
        let current = self.read_text()?;
        if current != self.snapshot {
            return Err(SaveConflict.into());
        }
        let f = File {
            rules: self.file.clone(),
        };
        let body = toml::to_string(&f).context("firewall rules")?; // not user text
        let text = format!("{}\n{body}", text::rules_file_header()); // not user text
        crate::privfs::write_atomic(&self.path, &text)
            .with_context(|| text::cannot_write(&self.path))?;
        self.snapshot = Some(text);
        self.modified = std::fs::metadata(&self.path)
            .and_then(|m| m.modified())
            .ok();
        Ok(())
    }

    /// Add a rule: a session rule to the session, any other to the file
    /// (not saved yet). A rule for every host with `allow` needs
    /// `yes_all_hosts`. A rule with the same app, team, host, port and
    /// scope replaces the old one.
    pub fn add(&mut self, mut rule: Rule, yes_all_hosts: bool) -> Result<&Rule> {
        rule.host = check_host_glob(&rule.host)?;
        if rule.app.trim().is_empty() {
            rule.app = "*".into();
        }
        if all_hosts_allow(&rule) && !yes_all_hosts {
            bail!(text::all_hosts_needs_flag());
        }
        let same = |r: &Rule| {
            r.app == rule.app && r.team == rule.team && r.host == rule.host && r.port == rule.port
        };
        let list = match rule.scope {
            Scope::Session => &mut self.session,
            Scope::Always => &mut self.file,
        };
        list.retain(|r| !same(r));
        list.push(rule);
        Ok(list.last().expect("just pushed"))
    }

    /// Remove a rule of the file or of the session by id. A seed cannot
    /// go: it is not in the file.
    pub fn remove(&mut self, id: &str, app: &str) -> Result<Rule> {
        if let Some(i) = self.file.iter().position(|r| r.id == id) {
            return Ok(self.file.remove(i));
        }
        if let Some(i) = self.session.iter().position(|r| r.id == id) {
            return Ok(self.session.remove(i));
        }
        if self.seeds.iter().any(|r| r.id == id) {
            bail!(text::rule_is_seed(id, app));
        }
        bail!(text::no_rule(id, app))
    }

    /// Seed the hosts of the profile (`seed_hosts` of `[app.macos]`): an
    /// allow rule each, `by = "profile"`, port 443. A host that is no
    /// glob is skipped.
    pub fn seed(&mut self, hosts: &[String], now: u64) {
        self.seeds = hosts
            .iter()
            .filter(|h| check_host_glob(h).is_ok())
            .map(|h| seed_rule(h, now))
            .collect();
    }

    /// Every rule that takes part in a decision: the session, the file,
    /// the seeds.
    pub fn all(&self) -> Vec<Rule> {
        let mut v = self.session.clone();
        v.extend(self.file.iter().cloned());
        v.extend(self.seeds.iter().cloned());
        v
    }

    pub fn find(&self, id: &str) -> Option<&Rule> {
        self.session
            .iter()
            .chain(self.file.iter())
            .chain(self.seeds.iter())
            .find(|r| r.id == id)
    }
}

mod report;
pub use report::{rule_line, rules_file_if_any, seed_hosts};

#[cfg(test)]
#[path = "firewall_tests.rs"]
mod tests;
