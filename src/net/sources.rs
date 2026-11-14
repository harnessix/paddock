//! The rule sources that are not rule files (NET2 section 2.6). paddock
//! reads them as rules with a source word in `by` and never writes them:
//! the flag, the configuration or the profile stays the source of truth,
//! so no data moves and none is lost.
//!
//! | Source | `by` | id |
//! | :--- | :--- | :--- |
//! | `--allow X` | `cli` | `cli-` + hash |
//! | `[network] allow` of the user configuration | `config` | `cfg-` + hash |
//! | `[network] allow` of `paddock.toml` (approved) | `project` | `proj-` + hash |
//! | `[network] endpoints` of a profile | `profile` | `seed-` + hash |
//!
//! `HOST:PORT` becomes `port = PORT`, a bare host port 443, the rule of
//! mode `api` today. `*.example.com` keeps its meaning: subdomains only.
//! An IP entry becomes a rule that the list step skips, so `paddock net
//! check` can show it where the user looks for rules.

use super::rule::{hash6, Port, Rule, Scope, Verdict, BY_CLI, BY_CONFIG, BY_PROFILE, BY_PROJECT};
use crate::proxy::allow::Allowlist;
use std::net::IpAddr;

/// Where a read-only rule lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// `--allow` of one run.
    Flag,
    /// `[network] allow` of `~/.config/paddock/config.toml`.
    Config,
    /// `[network] allow` of the project's `paddock.toml`.
    Project,
    /// `[network] endpoints` of the profile with this name.
    Endpoints(String),
}

impl Origin {
    /// The `by` word of the rules of this source.
    pub fn by(&self) -> &'static str {
        match self {
            Self::Flag => BY_CLI,
            Self::Config => BY_CONFIG,
            Self::Project => BY_PROJECT,
            Self::Endpoints(_) => BY_PROFILE,
        }
    }

    fn prefix(&self) -> &'static str {
        match self {
            Self::Flag => "cli",
            Self::Config => "cfg",
            Self::Project => "proj",
            Self::Endpoints(_) => "seed",
        }
    }

    /// The place of the source, for the user: `config.toml [network] allow`.
    pub fn text(&self) -> String {
        match self {
            Self::Flag => "--allow".into(),
            Self::Config => "config.toml [network] allow".into(),
            Self::Project => "paddock.toml [network] allow".into(),
            Self::Endpoints(p) => format!("profile {p} [network] endpoints"), // not user text
        }
    }
}

/// The rules of one source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parsed {
    /// The rules that the list step reads.
    pub rules: Vec<Rule>,
    /// The IP entries: rules that the list step skips.
    pub ignored: Vec<Rule>,
    /// The entries that are no host, no `*.host` and no IP address.
    pub bad: Vec<String>,
}

/// The reason of an IP entry, for `paddock net check` and `rules`.
pub const IGNORED_IP: &str = "ignored: IP in a list mode";

/// The id of a read-only rule: the prefix of its source and a hash of the
/// glob and the port, so two spellings of one entry have one id. A seed of
/// a profile on port 443 has the id of `firewall::seed_rule` of the host.
fn id_of(origin: &Origin, glob: &str, port: u16) -> String {
    let hash = match origin {
        Origin::Endpoints(_) if port == 443 => hash6(&[glob]),
        _ => hash6(&[glob, &port.to_string()]),
    };
    format!("{}-{hash}", origin.prefix()) // not user text
}

fn rule(origin: &Origin, glob: String, port: u16, made: &str) -> Rule {
    Rule {
        id: id_of(origin, &glob, port),
        app: "*".into(),
        team: None,
        host: glob,
        port: Port::Num(port),
        verdict: Verdict::Allow,
        // `--allow` lasts as long as the run. The others are files.
        scope: if *origin == Origin::Flag {
            Scope::Session
        } else {
            Scope::Always
        },
        made: made.to_string(),
        expires: None,
        by: origin.by().to_string(),
    }
}

// An IP entry with an optional port: `1.2.3.4`, `1.2.3.4:8443`, `[::1]:443`.
fn ip_entry(raw: &str) -> Option<(String, u16)> {
    let bare = |h: &str| {
        h.trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .ok()
    };
    if let Some(ip) = bare(raw) {
        return Some((ip.to_string(), 443));
    }
    let (h, p) = raw.rsplit_once(':')?;
    let port = p.parse::<u16>().ok().filter(|p| *p > 0)?;
    // `::1` alone is an address, not `:` and port 1: only a bracket or an
    // IPv4 address takes a port.
    if h.contains(':') && !h.starts_with('[') {
        return None;
    }
    Some((bare(h)?.to_string(), port))
}

/// The rules of the entries of one source. The rules keep the order and
/// drop the duplicates, as `Allowlist::parse` does.
pub fn parse(items: &[String], origin: &Origin, made: &str) -> Parsed {
    let mut out = Parsed::default();
    for raw in items {
        let raw = raw.trim();
        let (list, bad) = Allowlist::parse(&[raw]);
        if let (true, Some(e)) = (bad.is_empty(), list.entries.first()) {
            let glob = if e.subdomains {
                format!("*.{}", e.host) // not user text
            } else {
                e.host.clone()
            };
            let r = rule(origin, glob, e.port, made);
            if !out.rules.iter().any(|o| o.id == r.id) {
                out.rules.push(r);
            }
        } else if let Some((ip, port)) = ip_entry(raw) {
            out.ignored.push(rule(origin, ip, port, made));
        } else {
            out.bad.push(raw.to_string());
        }
    }
    out
}

/// The list of an app session of the macOS guest, as `paddock app run`
/// builds it: the `[network] endpoints` of the app profile, then the
/// `[network] allow` of the user configuration.
pub fn app_list(
    profile: &str,
    endpoints: &[String],
    config_allow: &[String],
    made: &str,
) -> Parsed {
    let mut all = parse(endpoints, &Origin::Endpoints(profile.to_string()), made);
    let cfg = parse(config_allow, &Origin::Config, made);
    for r in cfg.rules {
        if !all
            .rules
            .iter()
            .any(|o| o.host == r.host && o.port == r.port)
        {
            all.rules.push(r);
        }
    }
    all.ignored.extend(cfg.ignored);
    all.bad.extend(cfg.bad);
    all
}

/// The place of a read-only rule, from its `by` word, for `origin` in the
/// JSON. `listed`: the rule is of the list of a list mode, where a rule of
/// the profile is an endpoint. Else a rule of the profile is a seed host.
/// `None` for a rule that the user can edit.
pub fn origin_of(r: &Rule, profile: &str, listed: bool) -> Option<String> {
    match r.by.as_str() {
        BY_CLI => Some(Origin::Flag.text()),
        BY_CONFIG => Some(Origin::Config.text()),
        BY_PROJECT => Some(Origin::Project.text()),
        BY_PROFILE if listed => Some(Origin::Endpoints(profile.to_string()).text()),
        BY_PROFILE => Some(format!("profile {profile} seed_hosts")), // not user text
        _ => None,
    }
}
