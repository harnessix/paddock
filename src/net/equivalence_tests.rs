//! Step 1 of NET2 changes no decision. These tests run the decision of
//! paddock 0.2.5 before NET2 (frozen below in `old`) and the new one
//! (`net::decide` through `firewall::decide` and `Allowlist::check`) over
//! the fixtures of `src/proxy/tests.rs`, `src/proxy/allow.rs`,
//! `src/macvm/firewall_tests.rs` and `src/macvm/gate_tests.rs`, and over a
//! generated set of hosts, globs, ports, modes and identities. Every pair
//! must agree: the verdict, the rule id, and the refusal reason.

use super::rule::{Conn, Port, Rule, Scope, Verdict, BY_APPROVER, BY_PROFILE, BY_USER};
use super::sources::{self, Origin};
use super::Mode;
use crate::macvm::firewall;
use crate::proxy::allow::Allowlist;

/// The decision code before NET2, copied as it was. Do not change it: it
/// is the reference.
mod old {
    use super::super::rule::{Conn, Port, Rule, Scope, Verdict, BY_PROFILE};
    use super::super::{Decision, Mode};
    use std::net::IpAddr;

    // ---- proxy::allow -----------------------------------------------------

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Entry {
        pub host: String,
        pub subdomains: bool,
        pub port: u16,
    }

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct Allowlist {
        pub entries: Vec<Entry>,
    }

    fn norm(host: &str) -> String {
        host.trim_end_matches('.').to_ascii_lowercase()
    }

    fn is_ip(host: &str) -> bool {
        host.trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok()
    }

    impl Allowlist {
        pub fn parse<S: AsRef<str>>(items: &[S]) -> (Self, Vec<String>) {
            let mut entries = Vec::new();
            let mut bad = Vec::new();
            for raw in items {
                let raw = raw.as_ref().trim();
                let (host, port) = match raw.rsplit_once(':') {
                    Some((h, p)) if !h.contains(':') => match p.parse::<u16>() {
                        Ok(p) if p > 0 => (h, p),
                        _ => {
                            bad.push(raw.to_string());
                            continue;
                        }
                    },
                    _ => (raw, 443),
                };
                let (subdomains, host) = match host.strip_prefix("*.") {
                    Some(h) => (true, h),
                    None => (false, host),
                };
                let host = norm(host);
                let valid = !host.is_empty()
                    && !is_ip(&host)
                    && host
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
                if !valid {
                    bad.push(raw.to_string());
                    continue;
                }
                let e = Entry {
                    host,
                    subdomains,
                    port,
                };
                if !entries.contains(&e) {
                    entries.push(e);
                }
            }
            (Self { entries }, bad)
        }

        pub fn check(&self, host: &str, port: u16) -> Result<(), String> {
            if is_ip(host) {
                return Err("an IP address, not a host name".into());
            }
            let h = norm(host);
            let name_ok = |e: &Entry| {
                if e.subdomains {
                    h.len() > e.host.len() + 1 && h.ends_with(&format!(".{}", e.host))
                } else {
                    h == e.host
                }
            };
            let named: Vec<&Entry> = self.entries.iter().filter(|e| name_ok(e)).collect();
            if named.is_empty() {
                return Err("not on the list".into());
            }
            if !named.iter().any(|e| e.port == port) {
                return Err(format!("port {port} is not allowed"));
            }
            Ok(())
        }
    }

    // ---- macvm::firewall --------------------------------------------------

    fn norm_host(host: &str) -> String {
        host.trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim_end_matches('.')
            .to_ascii_lowercase()
    }

    pub fn host_matches(glob: &str, host: &str) -> bool {
        let glob = norm_host(glob);
        let host = norm_host(host);
        if glob == "*" {
            return true;
        }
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

    fn port_matches(p: Port, port: u16) -> bool {
        match p {
            Port::Any => true,
            Port::Num(n) => n == port,
        }
    }

    pub fn matches(rule: &Rule, conn: &Conn) -> bool {
        let app_ok = rule.app == "*"
            || rule.app == conn.app
            || conn.parent_app.is_some_and(|p| p == rule.app);
        let team_ok = match &rule.team {
            None => true,
            Some(t) => conn.team == Some(t.as_str()),
        };
        app_ok
            && team_ok
            && host_matches(&rule.host, conn.host)
            && port_matches(rule.port, conn.port)
    }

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

    pub fn decide(
        mode: Mode,
        api_list: Option<&Allowlist>,
        rules: &[Rule],
        conn: &Conn,
    ) -> Decision {
        match mode {
            Mode::None => return Decision::Deny(None),
            Mode::Api | Mode::Allowlist => {
                if api_list.is_none_or(|l| l.check(conn.host, conn.port).is_err()) {
                    return Decision::Deny(None);
                }
            }
            Mode::Egress | Mode::Ask => {}
        }
        if let Some(r) = winner(rules, conn) {
            return match r.verdict {
                Verdict::Allow => Decision::Allow(Some(r.id.clone())),
                Verdict::Deny => Decision::Deny(Some(r.id.clone())),
            };
        }
        match mode {
            Mode::Ask => Decision::Ask,
            _ => Decision::Allow(None),
        }
    }
}

// ---- Fixtures ----------------------------------------------------------------

/// The allow lists of the fixtures.
fn fixture_lists() -> Vec<Vec<String>> {
    let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    vec![
        // src/proxy/tests.rs
        l(&["localhost:40123"]),
        l(&["api.example.com"]),
        // src/proxy/allow.rs
        l(&["api.example.com:8443"]),
        l(&["*.example.com"]),
        l(&["1.2.3.4", "[::1]:443", "ok.example.com", "a b"]),
        // src/macvm/firewall_tests.rs
        l(&["api.service.example"]),
        // gate and the guest app profiles
        l(&[
            "chatgpt.com",
            "*.chatgpt.com",
            "*.openai.com",
            "*.oaiusercontent.com",
            "*.oaistatic.com",
        ]),
        l(&[
            "*.google.com",
            "accounts.google.com",
            "fonts.gstatic.com:443",
        ]),
        Vec::new(),
    ]
}

/// The targets of the fixtures, with their ports.
fn fixture_targets() -> Vec<(&'static str, u16)> {
    vec![
        ("localhost", 40123),
        ("localhost", 443),
        ("127.0.0.1", 40123),
        ("elsewhere.example.com", 443),
        ("other.example.com", 443),
        ("rand7.example.com", 443),
        ("api.example.com", 443),
        ("api.example.com", 80),
        ("api.example.com", 8443),
        ("API.Example.com.", 443),
        ("x.api.example.com", 443),
        ("example.com", 443),
        ("a.example.com", 443),
        ("a.b.example.com", 443),
        ("badexample.com", 443),
        ("a.example.com", 80),
        ("1.2.3.4", 443),
        ("::1", 443),
        ("[::1]", 443),
        ("ok.example.com", 443),
        ("chat.example", 443),
        ("chat.example", 80),
        ("chat.example.", 443),
        ("ab.chat.example", 443),
        ("evilchat.example", 443),
        ("auth.service.example", 443),
        ("service.example", 443),
        ("api.service.example", 443),
        ("evil.example", 443),
        ("t.example", 443),
        ("Telemetry.Example.com", 443),
        ("telemetry.example.com", 443),
        ("notes.example.com", 443),
        ("10.0.0.5", 443),
        ("10.0.0.50", 443),
        ("0:0:0:0:0:0:0:1", 443),
        ("chatgpt.com", 443),
        ("chatgpt.com", 80),
        ("evilopenai.com", 443),
        ("ab.chatgpt.com", 443),
        ("www.google.com", 443),
        ("ads.google.com", 443),
        ("maps.google.com", 443),
        ("google.com", 443),
        ("init.push.apple.com", 443),
        ("gateway.icloud.com", 443),
        ("approved.example", 443),
        ("q1.example", 443),
        ("x.example", 443),
    ]
}

fn rule(
    app: &str,
    host: &str,
    port: Port,
    verdict: Verdict,
    scope: Scope,
    by: &str,
    n: usize,
) -> Rule {
    Rule {
        id: format!("rule-{n:06x}"),
        app: app.into(),
        team: None,
        host: host.into(),
        port,
        verdict,
        scope,
        made: "2026-11-14T00:00:00Z".into(),
        expires: None,
        by: by.into(),
    }
}

/// The rule sets of the fixtures of `firewall_tests.rs` and `gate_tests.rs`.
fn fixture_rule_sets() -> Vec<Vec<Rule>> {
    use Scope::{Always, Session};
    use Verdict::{Allow, Deny};
    let p443 = Port::Num(443);
    let notes = "com.example.notes";
    let mut n = 0;
    let mut r = |app: &str, host: &str, port: Port, v: Verdict, s: Scope, by: &str| {
        n += 1;
        rule(app, host, port, v, s, by, n)
    };
    let mut teamed = r(notes, "chat.example", p443, Allow, Always, BY_USER);
    teamed.team = Some("T1".into());
    let mut timed = r("*", "t.example", p443, Allow, Session, BY_USER);
    timed.expires = Some(1);
    let mut later = r("*", "t.example", p443, Deny, Session, BY_USER);
    later.expires = Some(u64::MAX);
    vec![
        vec![],
        vec![
            r(notes, "chat.example", p443, Allow, Always, BY_USER),
            r(notes, "chat.example", p443, Deny, Always, BY_USER),
        ],
        vec![
            firewall::seed_rule("chat.example", 1),
            r("*", "chat.example", p443, Deny, Always, BY_USER),
        ],
        vec![
            r(notes, "chat.example", p443, Allow, Always, BY_USER),
            r(notes, "chat.example", p443, Deny, Session, BY_USER),
        ],
        vec![
            r(notes, "chat.example", p443, Deny, Always, BY_USER),
            r(notes, "chat.example", p443, Allow, Session, BY_USER),
        ],
        vec![
            r(notes, "evil.example", p443, Allow, Always, BY_USER),
            r("*", "*", p443, Allow, Always, BY_USER),
        ],
        vec![r("*", "api.service.example", p443, Deny, Always, BY_USER)],
        vec![
            r("*", "*.chat.example", p443, Allow, Always, BY_USER),
            r(notes, "ab.chat.example", p443, Deny, Always, BY_USER),
        ],
        vec![
            r("*", "*", p443, Deny, Always, BY_USER),
            r(notes, "*.chat.example", p443, Allow, Always, BY_USER),
        ],
        vec![
            r(notes, "chat.example", Port::Any, Allow, Always, BY_USER),
            r(notes, "*.chat.example", p443, Allow, Always, BY_USER),
            r(notes, "*.a.chat.example", p443, Allow, Always, BY_USER),
            r(notes, "*", p443, Allow, Always, BY_USER),
            r("*", "chat.example", p443, Deny, Always, BY_USER),
        ],
        vec![teamed],
        vec![timed, later],
        vec![
            r("*", "*", p443, Deny, Always, BY_USER),
            r("*", "*.example.com", p443, Allow, Always, BY_USER),
            r(
                "com.example.notes.helper",
                "chat.example",
                p443,
                Allow,
                Always,
                BY_USER,
            ),
        ],
        vec![
            r("*", "10.0.0.5", p443, Allow, Always, BY_USER),
            r("*", "::1", p443, Deny, Always, BY_USER),
        ],
        vec![
            r(
                "*",
                "telemetry.example.com",
                p443,
                Deny,
                Always,
                BY_APPROVER,
            ),
            r("*", "*.example.com", p443, Allow, Always, BY_USER),
            firewall::seed_rule("*.chatgpt.com", 1),
            firewall::seed_rule("chatgpt.com", 1),
        ],
        vec![r(
            "unknown",
            "approved.example",
            p443,
            Allow,
            Always,
            BY_USER,
        )],
        vec![
            r("*", "chat.example", p443, Allow, Always, BY_APPROVER),
            r("*", "chat.example", p443, Deny, Always, BY_USER),
            r("*", "chat.example", p443, Allow, Session, BY_PROFILE),
        ],
    ]
}

/// The processes of the fixtures: (app, parent, team).
fn fixture_identities() -> Vec<(&'static str, Option<&'static str>, Option<&'static str>)> {
    vec![
        ("com.example.notes", None, Some("T1")),
        ("com.example.notes", None, None),
        (
            "com.example.notes.helper",
            Some("com.example.notes"),
            Some("T1"),
        ),
        (
            "com.example.notes.helper",
            Some("com.example.notes"),
            Some("T2"),
        ),
        ("com.apple.curl", None, None),
        ("com.apple.Safari", None, None),
        ("unknown", None, None),
        ("x", None, None),
    ]
}

// ---- Generated cases ---------------------------------------------------------

/// A small deterministic generator: the cases are the same on every run.
struct Gen(u64);

impl Gen {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
        &v[(self.next() % v.len() as u64) as usize]
    }
}

const LABELS: &[&str] = &[
    "a", "ab", "api", "chat", "cdn", "x-y", "example", "com", "net", "evil",
];

fn gen_name(g: &mut Gen) -> String {
    let n = 1 + (g.next() % 4) as usize;
    (0..n)
        .map(|_| *g.pick(LABELS))
        .collect::<Vec<_>>()
        .join(".")
}

/// A host as a connection names it, also in odd spellings.
fn gen_host(g: &mut Gen) -> String {
    let name = gen_name(g);
    match g.next() % 14 {
        0 => name.to_ascii_uppercase(),
        1 => format!("{name}."),
        2 => format!("{name}.."),
        3 => g
            .pick(&[
                "10.0.0.5",
                "1.2.3.4",
                "127.0.0.1",
                "::1",
                "[::1]",
                "0:0:0:0:0:0:0:1",
            ])
            .to_string(),
        4 => format!("[{name}]"),
        5 => format!(" {name}"),
        6 => format!("{name}.example.com"),
        7 => format!("a.{name}"),
        _ => name,
    }
}

/// A glob of a rule or a list entry.
fn gen_glob(g: &mut Gen) -> String {
    let name = gen_name(g);
    match g.next() % 10 {
        0 => "*".into(),
        1..=3 => format!("*.{name}"),
        4 => g.pick(&["10.0.0.5", "1.2.3.4", "::1"]).to_string(),
        5 => name.to_ascii_uppercase(),
        _ => name,
    }
}

const PORTS: &[u16] = &[443, 80, 8443, 1];

fn gen_list(g: &mut Gen) -> Vec<String> {
    let n = (g.next() % 6) as usize;
    (0..n)
        .map(|_| {
            let glob = gen_glob(g);
            match g.next() % 5 {
                0 => format!("{glob}:{}", g.pick(PORTS)),
                1 => format!("{glob}:0"),
                _ => glob,
            }
        })
        .collect()
}

fn gen_rules(g: &mut Gen, n0: usize) -> Vec<Rule> {
    let apps = [
        "*",
        "*",
        "com.example.notes",
        "com.example.notes.helper",
        "unknown",
        "x",
    ];
    let bys = [BY_USER, BY_USER, BY_PROFILE, BY_APPROVER];
    let n = (g.next() % 7) as usize;
    (0..n)
        .map(|i| {
            let port = if g.next().is_multiple_of(3) {
                Port::Any
            } else {
                Port::Num(*g.pick(PORTS))
            };
            let verdict = if g.next().is_multiple_of(2) {
                Verdict::Allow
            } else {
                Verdict::Deny
            };
            let scope = if g.next().is_multiple_of(3) {
                Scope::Session
            } else {
                Scope::Always
            };
            let mut r = rule(
                g.pick(&apps),
                &gen_glob(g),
                port,
                verdict,
                scope,
                g.pick(&bys),
                n0 + i,
            );
            if g.next().is_multiple_of(6) {
                r.team = Some(g.pick(&["T1", "T2"]).to_string());
            }
            match g.next() % 10 {
                0 => r.expires = Some(1),
                1 => r.expires = Some(u64::MAX),
                _ => {}
            }
            r
        })
        .collect()
}

// ---- The comparisons ---------------------------------------------------------

fn same_list_check(items: &[String], targets: &[(String, u16)]) {
    let (old, old_bad) = old::Allowlist::parse(items);
    let (new, new_bad) = Allowlist::parse(items);
    assert_eq!(old_bad, new_bad, "{items:?}");
    for (host, port) in targets {
        assert_eq!(
            old.check(host, *port),
            new.check(host, *port),
            "list {items:?}, {host}:{port}"
        );
    }
    // The read-only rules of the same entries are the same list.
    let parsed = sources::parse(items, &Origin::Config, "");
    let (view, skipped) = Allowlist::from_rules(&parsed.rules);
    assert!(skipped.is_empty(), "{items:?}: {skipped:?}");
    assert_eq!(view, new, "{items:?}");
    assert_eq!(Allowlist::from_rules(&new.rules()).0, new, "{items:?}");
}

#[allow(clippy::too_many_arguments)]
fn same_decision(
    mode: Mode,
    items: Option<&[String]>,
    rules: &[Rule],
    app: &str,
    parent: Option<&str>,
    team: Option<&str>,
    host: &str,
    port: u16,
) {
    let conn = Conn {
        app,
        parent_app: parent,
        team,
        host,
        port,
    };
    let old_list = items.map(|i| old::Allowlist::parse(i).0);
    let new_list = items.map(|i| Allowlist::parse(i).0);
    let want = old::decide(mode, old_list.as_ref(), rules, &conn);
    let got = firewall::decide(mode, new_list.as_ref(), rules, &conn);
    let ctx = format!("mode {mode:?}, list {items:?}, rules {rules:?}, conn {conn:?}");
    assert_eq!(want, got, "{ctx}");
    // The list as read-only rules of `net::sources` decides the same.
    let source_rules = items.map(|i| sources::parse(i, &Origin::Flag, "").rules);
    let walk = super::decide(
        &super::Ctx {
            mode,
            list: source_rules.as_deref(),
            rules,
        },
        &conn,
    );
    assert_eq!(want, walk.decision, "{ctx}");
    assert_eq!(walk.trace.last().map(|t| t.step), Some(walk.step), "{ctx}");
    assert_eq!(
        old::winner(rules, &conn).map(|r| &r.id),
        super::rule::winner(rules, &conn).map(|r| &r.id),
        "{ctx}"
    );
}

#[test]
fn the_list_check_is_the_same_for_every_fixture() {
    let targets: Vec<(String, u16)> = fixture_targets()
        .into_iter()
        .map(|(h, p)| (h.to_string(), p))
        .collect();
    for items in fixture_lists() {
        same_list_check(&items, &targets);
    }
}

#[test]
fn the_decision_is_the_same_for_every_fixture() {
    let lists = fixture_lists();
    let mut cases = 0;
    for mode in Mode::ALL {
        for items in lists.iter().map(|l| Some(l.as_slice())).chain([None]) {
            for rules in fixture_rule_sets() {
                for (app, parent, team) in fixture_identities() {
                    for (host, port) in fixture_targets() {
                        same_decision(mode, items, &rules, app, parent, team, host, port);
                        cases += 1;
                    }
                }
            }
        }
    }
    assert!(cases > 50_000, "{cases}");
}

#[test]
fn the_list_check_is_the_same_for_generated_lists() {
    let mut g = Gen(0x5eed_0001);
    for _ in 0..600 {
        let items = gen_list(&mut g);
        let mut targets: Vec<(String, u16)> = (0..40)
            .map(|_| (gen_host(&mut g), *g.pick(PORTS)))
            .collect();
        // The entries themselves, as hosts, hit the edges of the globs.
        for i in &items {
            let h = i.trim_start_matches("*.").split(':').next().unwrap_or("");
            targets.push((h.to_string(), 443));
            targets.push((format!("x.{h}"), 443));
        }
        same_list_check(&items, &targets);
    }
}

#[test]
fn the_decision_is_the_same_for_generated_cases() {
    let mut g = Gen(0x5eed_0002);
    let ids = fixture_identities();
    let mut cases = 0;
    for set in 0..400 {
        let items = gen_list(&mut g);
        let rules = gen_rules(&mut g, set * 16);
        for _ in 0..30 {
            let (app, parent, team) = *g.pick(&ids);
            let host = if g.next().is_multiple_of(3) {
                // A host that a rule names, so rules match often.
                rules
                    .get((g.next() % rules.len().max(1) as u64) as usize)
                    .map(|r| r.host.trim_start_matches("*.").to_string())
                    .unwrap_or_else(|| gen_host(&mut g))
            } else {
                gen_host(&mut g)
            };
            let port = *g.pick(PORTS);
            let list = match g.next() % 4 {
                0 => None,
                _ => Some(items.as_slice()),
            };
            for mode in Mode::ALL {
                same_decision(mode, list, &rules, app, parent, team, &host, port);
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 400 * 30 * 5);
}
