//! The rule of paddock's network model: its fields and their file form,
//! the glob matcher for hosts, the specificity order and the winner of a
//! set of rules. Moved from `macvm::firewall`, which re-exports every item:
//! the serde form is the same, so the rules files stay byte for byte.
//!
//! A rule belongs to a subject (`super::Subject`). In step 1 of NET2 only
//! the rules of app profiles exist; their file is
//! `~/.config/paddock/firewall/<app>.toml`.

use crate::macvm::proxy_header::Identity;
use crate::macvm::text;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::net::IpAddr;

pub const BY_USER: &str = "user";
pub const BY_PROFILE: &str = "profile";
pub const BY_APPROVER: &str = "approver";
/// The read-only sources of NET2 section 2.6 (`super::sources`): `--allow`,
/// `[network] allow` of the user configuration and of a project.
pub const BY_CLI: &str = "cli";
pub const BY_CONFIG: &str = "config";
pub const BY_PROJECT: &str = "project";

/// Six hex characters of a hash, for an id.
pub(crate) fn hash6(parts: &[&str]) -> String {
    use sha2::Digest as _;
    let mut h = sha2::Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update([0]);
    }
    crate::manifest::hex(&h.finalize())[..6].to_string()
}

/// `allow` or `deny`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Allow,
    Deny,
}

impl Verdict {
    pub fn word(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
        }
    }

    pub fn parse(word: &str) -> Result<Self> {
        match word {
            "allow" => Ok(Self::Allow),
            "deny" => Ok(Self::Deny),
            w => bail!(text::bad_verdict(w)),
        }
    }
}

/// `always` (the file) or `session` (memory, gone at quit).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Always,
    Session,
}

impl Scope {
    pub fn word(self) -> &'static str {
        match self {
            Self::Always => "always",
            Self::Session => "session",
        }
    }

    pub fn parse(word: &str) -> Result<Self> {
        match word {
            "always" => Ok(Self::Always),
            "session" => Ok(Self::Session),
            w => bail!(text::bad_scope(w)),
        }
    }
}

/// A port of a rule: one port, or `*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Port {
    Any,
    Num(u16),
}

impl Port {
    pub fn text(self) -> String {
        match self {
            Self::Any => "*".into(),
            Self::Num(n) => n.to_string(),
        }
    }

    pub fn parse(word: &str) -> Result<Self> {
        if word == "*" {
            return Ok(Self::Any);
        }
        match word.parse::<u16>() {
            Ok(n) if n > 0 => Ok(Self::Num(n)),
            _ => bail!(text::bad_port(word)),
        }
    }

    pub(crate) fn matches(self, port: u16) -> bool {
        match self {
            Self::Any => true,
            Self::Num(n) => n == port,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum PortRepr {
    Num(u16),
    Word(String),
}

impl Serialize for Port {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Any => PortRepr::Word("*".into()).serialize(s),
            Self::Num(n) => PortRepr::Num(*n).serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for Port {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        match PortRepr::deserialize(d)? {
            PortRepr::Num(n) if n > 0 => Ok(Self::Num(n)),
            PortRepr::Num(n) => Err(serde::de::Error::custom(text::bad_port(&n.to_string()))),
            PortRepr::Word(w) => Self::parse(&w).map_err(serde::de::Error::custom),
        }
    }
}

/// One rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub id: String,
    /// The bundle id of the process, or `*` for any process of the session.
    pub app: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    pub host: String,
    pub port: Port,
    pub verdict: Verdict,
    pub scope: Scope,
    /// RFC 3339, UTC.
    pub made: String,
    /// Unix time at which a temporary rule stops applying.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<u64>,
    /// `user`, `profile` or `approver`.
    pub by: String,
}

/// A connection, as the decision sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conn<'a> {
    /// The bundle id of the process, or its file name, or `unknown`.
    pub app: &'a str,
    /// The outermost app of a helper process.
    pub parent_app: Option<&'a str>,
    pub team: Option<&'a str>,
    pub host: &'a str,
    pub port: u16,
}

impl<'a> Conn<'a> {
    pub fn new(app: &'a str, host: &'a str, port: u16) -> Self {
        Self {
            app,
            parent_app: None,
            team: None,
            host,
            port,
        }
    }

    /// The connection of a guest process. `app_name` is
    /// `Identity::app_name()` of the same identity, owned by the caller.
    pub fn of(id: &'a Identity, app_name: &'a str, host: &'a str, port: u16) -> Self {
        Self {
            app: app_name,
            parent_app: id.parent_app.as_deref(),
            team: id.team.as_deref(),
            host,
            port,
        }
    }
}

// ---- Matching --------------------------------------------------------------

pub(crate) fn norm_host(host: &str) -> String {
    host.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

/// Whether a host glob matches a host: `*` every host, `*.x.y` every
/// name under `x.y` (not `x.y` itself), `x.y` the name itself, and an
/// IP address the same address in any spelling. Case and a trailing dot
/// do not count.
pub fn host_matches(glob: &str, host: &str) -> bool {
    let glob = norm_host(glob);
    let host = norm_host(host);
    if glob == "*" {
        return true;
    }
    // An address is no name: only `*` or the same address matches it.
    if let Ok(b) = host.parse::<IpAddr>() {
        return glob.parse::<IpAddr>().is_ok_and(|a| a == b);
    }
    if let Some(base) = glob.strip_prefix("*.") {
        return host.len() > base.len() + 1
            && host.ends_with(base)
            && host.as_bytes()[host.len() - base.len() - 1] == b'.';
    }
    glob == host
}

pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
}

/// Check a host glob for `add`: `*`, `*.name`, a host name, or an IP.
pub fn check_host_glob(glob: &str) -> Result<String> {
    let g = norm_host(glob);
    let ok = !glob.trim().ends_with('.')
        && (g == "*"
            || g.strip_prefix("*.")
                .map(valid_name)
                .unwrap_or_else(|| valid_name(&g) || g.parse::<IpAddr>().is_ok()));
    if !ok {
        bail!(text::bad_host_glob(glob));
    }
    Ok(g)
}

/// The security guard of checklist item 19: a rule that allows every
/// host needs `--yes-all-hosts`.
pub fn all_hosts_allow(rule: &Rule) -> bool {
    norm_host(&rule.host) == "*" && rule.verdict == Verdict::Allow
}

/// Whether a rule matches a connection: the app (the process or its
/// outermost app), the team when the rule names one, the host glob and
/// the port.
pub fn matches(rule: &Rule, conn: &Conn) -> bool {
    let app_ok =
        rule.app == "*" || rule.app == conn.app || conn.parent_app.is_some_and(|p| p == rule.app);
    let team_ok = match &rule.team {
        None => true,
        Some(t) => conn.team == Some(t.as_str()),
    };
    app_ok && team_ok && host_matches(&rule.host, conn.host) && rule.port.matches(conn.port)
}

/// How specific a rule is, most specific first: an exact app, then the
/// host (exact, then `*.x.y` with more labels first, then `*`), then an
/// exact port. "Wildcards from the right": a wildcard port costs the
/// least, a wildcard app the most.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Specificity {
    pub app_exact: bool,
    pub host: u8,
    pub host_labels: usize,
    pub port_exact: bool,
}

pub fn specificity(rule: &Rule) -> Specificity {
    let host = norm_host(&rule.host);
    let (h, labels) = if host == "*" {
        (0, 0)
    } else if let Some(base) = host.strip_prefix("*.") {
        (1, base.split('.').count())
    } else {
        (2, host.split('.').count())
    };
    Specificity {
        app_exact: rule.app != "*",
        host: h,
        host_labels: labels,
        port_exact: rule.port != Port::Any,
    }
}

/// The rule that decides a connection: the most specific match; at the
/// same specificity a user rule beats a seed of the profile, a session
/// rule beats an always rule, and deny beats allow.
pub fn winner<'r>(rules: &'r [Rule], conn: &Conn) -> Option<&'r Rule> {
    rules
        .iter()
        .filter(|r| r.expires.is_none_or(|e| e > crate::state::now()) && matches(r, conn))
        .max_by_key(|r| {
            (
                specificity(r),
                r.by != BY_PROFILE,
                r.scope == Scope::Session,
                r.verdict == Verdict::Deny,
            )
        })
}
