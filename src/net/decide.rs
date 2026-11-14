//! `decide`: the one decision of paddock's network model for a connection
//! (NET2 sections 2.3 and 2.4). It replaces the body of
//! `macvm::firewall::decide` and the list check of the host proxy's
//! `ApiPolicy` (`proxy::allow::Allowlist::check`). Pure: no clock other
//! than the end of a rule with `expires`, no files, no network.
//!
//! The walk, in order. The first step that decides stops it:
//!
//! 1. Guards. Fixed, not rules. Here: an IP literal in a list mode. The
//!    host proxy applies the others when it connects (the host itself,
//!    host loopback, the LAN, an SNI that differs from the CONNECT host,
//!    plain HTTP in a list mode).
//! 2. Mode. `none` denies.
//! 3. List. In `api` and `allowlist` the host must match an allow rule of
//!    the list (`app = "*"`). A process rule never widens a list mode,
//!    because the guest or the sandbox reports the process.
//! 4. Rules. The most specific match wins (`rule::winner`).
//! 5. Default of the mode: `egress` and the list modes allow, `ask` asks.
//!
//! The guest gate adds step "system" (a process outside the app's bundle
//! in mode `ask`) and the answer of a question. They stay in
//! `macvm::gate`.

use super::rule::{norm_host, winner, Conn, Rule, Verdict};
use serde::Serialize;
use std::net::IpAddr;

/// The network mode of a subject. `host` has no decision point: no proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    None,
    Api,
    Allowlist,
    Egress,
    Ask,
}

impl Mode {
    /// Every mode with a decision, in the order of the documentation.
    pub const ALL: [Mode; 5] = [
        Mode::None,
        Mode::Api,
        Mode::Allowlist,
        Mode::Ask,
        Mode::Egress,
    ];

    pub fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "none" => Self::None,
            "api" => Self::Api,
            "allowlist" => Self::Allowlist,
            "egress" => Self::Egress,
            "ask" => Self::Ask,
            _ => return None,
        })
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Api => "api",
            Self::Allowlist => "allowlist",
            Self::Egress => "egress",
            Self::Ask => "ask",
        }
    }

    /// `api` or `allowlist`: only the hosts of the list.
    pub fn is_list(self) -> bool {
        matches!(self, Self::Api | Self::Allowlist)
    }
}

/// What happens to a connection, with the id of the rule that said so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow(Option<String>),
    Deny(Option<String>),
    Ask,
}

impl Decision {
    pub fn word(&self) -> &'static str {
        match self {
            Self::Allow(_) => "allow",
            Self::Deny(_) => "deny",
            Self::Ask => "ask",
        }
    }
}

/// The step of the walk that decided, or that a line of a trace is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Step {
    Guard,
    Mode,
    List,
    Rule,
    System,
    Default,
    Answer,
}

impl Step {
    pub fn word(self) -> &'static str {
        match self {
            Self::Guard => "guard",
            Self::Mode => "mode",
            Self::List => "list",
            Self::Rule => "rule",
            Self::System => "system",
            Self::Default => "default",
            Self::Answer => "answer",
        }
    }
}

/// What the decision reads: the mode, the list of a list mode, and the
/// rules of every layer of the subject, merged.
#[derive(Debug, Clone, Copy)]
pub struct Ctx<'a> {
    pub mode: Mode,
    /// The list of `api` and `allowlist`: allow rules with `app = "*"`.
    /// `None` in a list mode denies every host.
    pub list: Option<&'a [Rule]>,
    pub rules: &'a [Rule],
}

/// Why a host is not on the list. The reasons are the words of the
/// boundary log of today.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListMiss {
    /// The subject has no list.
    NoList,
    /// The guard: a list mode takes host names only.
    IpLiteral,
    NotListed,
    /// The name is on the list, the port is not.
    Port(u16),
}

impl ListMiss {
    /// The reason, as the host proxy writes it in the boundary log.
    pub fn reason(self) -> String {
        match self {
            Self::NoList => "no list of hosts".into(),
            Self::IpLiteral => "an IP address, not a host name".into(),
            Self::NotListed => "not on the list".into(),
            Self::Port(p) => format!("port {p} is not allowed"),
        }
    }

    /// The result word of NET2 section 2.4.
    pub fn word(self) -> &'static str {
        match self {
            Self::IpLiteral => "guard:ip-literal",
            Self::NoList | Self::NotListed | Self::Port(_) => "mode:not-listed",
        }
    }
}

fn is_ip(host: &str) -> bool {
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
        .is_ok()
}

/// Whether a list rule names a host. `host` is lowercase without trailing
/// dots. An IP rule never matches here: a list mode takes names only.
fn list_name_matches(glob: &str, host: &str) -> bool {
    let g = norm_host(glob);
    if g == "*" {
        return true;
    }
    if g.parse::<IpAddr>().is_ok() {
        return false;
    }
    match g.strip_prefix("*.") {
        Some(base) => {
            host.len() > base.len() + 1
                && host.ends_with(base)
                && host.as_bytes()[host.len() - base.len() - 1] == b'.'
        }
        None => host == g,
    }
}

/// Whether a rule takes part in the list: an allow rule for every process
/// (`app = "*"`, no team) that has not ended.
pub fn in_list(r: &Rule, now: u64) -> bool {
    r.verdict == Verdict::Allow
        && r.app == "*"
        && r.team.is_none()
        && r.expires.is_none_or(|e| e > now)
}

/// The list step: the rule of the list that lets `host:port` through, or
/// why none does. The host proxy's `Allowlist::check` is this function.
pub fn list_check<'r>(list: &'r [Rule], host: &str, port: u16) -> Result<&'r Rule, ListMiss> {
    if is_ip(host) {
        return Err(ListMiss::IpLiteral);
    }
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    let now = crate::state::now();
    let mut named = list
        .iter()
        .filter(|r| in_list(r, now) && list_name_matches(&r.host, &h))
        .peekable();
    if named.peek().is_none() {
        return Err(ListMiss::NotListed);
    }
    named
        .find(|r| r.port.matches(port))
        .ok_or(ListMiss::Port(port))
}

/// One line of the walk, for `paddock net explain`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Trace {
    pub step: Step,
    /// `pass`, `allow`, `deny` or `ask`.
    pub result: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
}

impl Trace {
    fn pass(step: Step, detail: impl Into<String>) -> Self {
        Self {
            step,
            result: "pass",
            detail: Some(detail.into()),
            rule: None,
        }
    }
}

/// The decision, the step that made it, its result word and the walk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub decision: Decision,
    pub step: Step,
    /// The result word of section 2.4: a rule id, `guard:ip-literal`,
    /// `mode`, `mode:not-listed`, `egress`, `listed` or `ask`. The logs
    /// keep their words of today; this word is for `explain`.
    pub word: String,
    pub trace: Vec<Trace>,
}

/// The texts of the walk. Not user input: fixed words and rule ids.
const GUARDS_AT_CONNECT: &str =
    "the proxy applies the fixed guards when it connects: the host itself, host loopback, the LAN";
const GUARDS_LIST: &str =
    "a host name. The proxy also refuses plain HTTP and an SNI that differs from the host";

/// The decision for one connection. See the module comment for the walk.
pub fn decide(ctx: &Ctx, conn: &Conn) -> Outcome {
    let mut trace = Vec::with_capacity(5);
    let end = |trace: Vec<Trace>, decision, step, word: &str| Outcome {
        decision,
        step,
        word: word.to_string(),
        trace,
    };
    // 1. Guards.
    if ctx.mode.is_list() && is_ip(conn.host) {
        trace.push(Trace {
            step: Step::Guard,
            result: "deny",
            detail: Some(ListMiss::IpLiteral.reason()),
            rule: None,
        });
        let word = ListMiss::IpLiteral.word();
        return end(trace, Decision::Deny(None), Step::Guard, word);
    }
    trace.push(Trace::pass(
        Step::Guard,
        if ctx.mode.is_list() {
            GUARDS_LIST
        } else {
            GUARDS_AT_CONNECT
        },
    ));
    // 2. Mode.
    if ctx.mode == Mode::None {
        trace.push(Trace {
            step: Step::Mode,
            result: "deny",
            detail: Some(Mode::None.word().into()),
            rule: None,
        });
        return end(trace, Decision::Deny(None), Step::Mode, "mode");
    }
    trace.push(Trace::pass(Step::Mode, ctx.mode.word()));
    // 3. List.
    if ctx.mode.is_list() {
        let hit = match ctx.list {
            None => Err(ListMiss::NoList),
            Some(list) => list_check(list, conn.host, conn.port),
        };
        match hit {
            Ok(r) => trace.push(Trace {
                step: Step::List,
                result: "pass",
                detail: None,
                rule: Some(r.id.clone()),
            }),
            Err(miss) => {
                trace.push(Trace {
                    step: Step::List,
                    result: "deny",
                    detail: Some(miss.reason()),
                    rule: None,
                });
                return end(trace, Decision::Deny(None), Step::List, miss.word());
            }
        }
    }
    // 4. Rules.
    if let Some(r) = winner(ctx.rules, conn) {
        let (decision, result) = match r.verdict {
            Verdict::Allow => (Decision::Allow(Some(r.id.clone())), "allow"),
            Verdict::Deny => (Decision::Deny(Some(r.id.clone())), "deny"),
        };
        trace.push(Trace {
            step: Step::Rule,
            result,
            detail: None,
            rule: Some(r.id.clone()),
        });
        let id = r.id.clone();
        return end(trace, decision, Step::Rule, &id);
    }
    trace.push(Trace::pass(Step::Rule, "no rule matches"));
    // 5. Default of the mode.
    let (decision, result, word) = match ctx.mode {
        Mode::Ask => (Decision::Ask, "ask", "ask"),
        Mode::Api | Mode::Allowlist => (Decision::Allow(None), "allow", "listed"),
        Mode::Egress | Mode::None => (Decision::Allow(None), "allow", "egress"),
    };
    trace.push(Trace {
        step: Step::Default,
        result,
        detail: Some(ctx.mode.word().into()),
        rule: None,
    });
    end(trace, decision, Step::Default, word)
}
