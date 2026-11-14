//! The subject, the sources, the walk, and the golden output of `paddock
//! net explain`, `status` and `check` for an app subject.

use super::app::{self, App};
use super::rule::{Port, Rule, Scope, Verdict, BY_PROFILE, BY_USER};
use super::sources::{self, Origin};
use super::*;
use crate::env::HostEnv;

// ---- Subjects ----------------------------------------------------------------

#[test]
fn subjects_parse_and_print() {
    for (text, kind, name, instance) in [
        ("app:notes", Kind::App, "notes", None),
        ("app:notes--2", Kind::App, "notes", Some(2)),
        ("app:notes--1", Kind::App, "notes--1", None),
        ("app:notes--02", Kind::App, "notes--02", None),
        ("app:notes--100", Kind::App, "notes--100", None),
        ("agent:claude", Kind::Agent, "claude", None),
        ("project:~/src/web", Kind::Project, "~/src/web", None),
        ("run:1a2b3c", Kind::Run, "1a2b3c", None),
        ("all", Kind::All, "", None),
    ] {
        let s = Subject::parse(text).unwrap();
        assert_eq!(
            (s.kind, s.name.as_str(), s.instance),
            (kind, name, instance),
            "{text}"
        );
        assert_eq!(s.id(), text);
        assert_eq!(Subject::parse(&s.id()).unwrap(), s);
    }
    // The key of an app is what `paddock app rules` takes, unchanged.
    for key in ["notes", "notes--2", "notes--02", "a--b", "--3"] {
        assert_eq!(Subject::app(key).key(), key);
    }
    for bad in ["notes", "host:x", "app:", "all:x", ":x"] {
        assert!(Subject::parse(bad).is_err(), "{bad}");
    }
    let j = serde_json::to_value(Subject::parse("app:notes--2").unwrap().json()).unwrap();
    assert_eq!(
        j,
        serde_json::json!({"kind": "app", "name": "notes", "instance": 2, "id": "app:notes--2"})
    );
    let j = serde_json::to_value(Subject::all().json()).unwrap();
    assert_eq!(j, serde_json::json!({"kind": "all", "id": "all"}));
}

#[test]
fn only_app_subjects_have_rules_in_step_1() {
    assert!(app::need_app(&Subject::parse("app:notes").unwrap()).is_ok());
    for s in [
        "agent:claude",
        "all",
        "run:1a2b3c",
        "project:/home/demo/src",
    ] {
        let e = app::need_app(&Subject::parse(s).unwrap()).unwrap_err();
        assert!(e.to_string().contains(s), "{e}");
    }
}

#[test]
fn targets_parse() {
    for (text, host, port) in [
        ("api.example.com", "api.example.com", 443),
        ("api.example.com:8443", "api.example.com", 8443),
        ("10.0.0.5:80", "10.0.0.5", 80),
        ("::1", "::1", 443),
        ("[::1]:8443", "::1", 8443),
        ("[::1]", "::1", 443),
    ] {
        assert_eq!(
            app::host_port(text).unwrap(),
            (host.to_string(), port),
            "{text}"
        );
    }
    for bad in ["", "x:0", "x:http", ":443", "[::1]x", "x:70000"] {
        assert!(app::host_port(bad).is_err(), "{bad:?}");
    }
}

// ---- Sources -----------------------------------------------------------------

#[test]
fn read_only_sources_become_rules() {
    let items: Vec<String> = [
        "API.example.com.",
        "*.cdn.example.com",
        "api.example.com:8443",
        "api.example.com",
        "1.2.3.4",
        "[::1]:8443",
        "a b",
        "x:0",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let p = sources::parse(&items, &Origin::Config, "2026-11-14T00:00:00Z");
    let shown: Vec<(String, String, String)> = p
        .rules
        .iter()
        .map(|r| (r.host.clone(), r.port.text(), r.by.clone()))
        .collect();
    assert_eq!(
        shown,
        [
            ("api.example.com", "443", "config"),
            ("*.cdn.example.com", "443", "config"),
            ("api.example.com", "8443", "config"),
        ]
        .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
    );
    assert!(p
        .rules
        .iter()
        .all(|r| r.id.starts_with("cfg-") && r.app == "*"));
    assert!(p.rules.iter().all(|r| r.scope == Scope::Always));
    let ips: Vec<(&str, String)> = p
        .ignored
        .iter()
        .map(|r| (r.host.as_str(), r.port.text()))
        .collect();
    assert_eq!(
        ips,
        [("1.2.3.4", "443".to_string()), ("::1", "8443".to_string())]
    );
    assert_eq!(p.bad, ["a b", "x:0"]);

    // The flag lasts as long as the run, and the ids name the source.
    let f = sources::parse(&["api.example.com".to_string()], &Origin::Flag, "");
    assert!(f.rules[0].id.starts_with("cli-"));
    assert_eq!(f.rules[0].scope, Scope::Session);
    let pr = sources::parse(&["api.example.com".to_string()], &Origin::Project, "");
    assert!(pr.rules[0].id.starts_with("proj-"));
    // An endpoint on port 443 has the id of the seed of the same host.
    let e = sources::parse(
        &["chat.example".to_string()],
        &Origin::Endpoints("notes".into()),
        "",
    );
    assert_eq!(
        e.rules[0].id,
        crate::macvm::firewall::seed_rule("chat.example", 0).id
    );
    assert_eq!(e.rules[0].by, BY_PROFILE);
}

#[test]
fn the_app_list_is_the_list_of_app_run() {
    let endpoints = vec!["chat.example".to_string(), "*.cdn.example".to_string()];
    let allow = vec!["chat.example".to_string(), "extra.example:8443".to_string()];
    let parsed = sources::app_list("notes", &endpoints, &allow, "");
    let mut joined = endpoints.clone();
    joined.extend(allow);
    let (want, _) = crate::proxy::allow::Allowlist::parse(&joined);
    assert_eq!(
        crate::proxy::allow::Allowlist::from_rules(&parsed.rules).0,
        want
    );
    let by: Vec<&str> = parsed.rules.iter().map(|r| r.by.as_str()).collect();
    assert_eq!(by, ["profile", "profile", "config"]);
}

#[test]
fn list_misses_keep_the_reasons_of_the_boundary_log() {
    let (l, _) = crate::proxy::allow::Allowlist::parse(&["api.example.com"]);
    let rules = l.rules();
    assert_eq!(list_check(&rules, "1.2.3.4", 443), Err(ListMiss::IpLiteral));
    assert_eq!(
        list_check(&rules, "x.example.com", 443),
        Err(ListMiss::NotListed)
    );
    assert_eq!(
        list_check(&rules, "api.example.com", 80),
        Err(ListMiss::Port(80))
    );
    assert_eq!(
        list_check(&rules, "api.example.com", 443).unwrap().id,
        rules[0].id
    );
    assert_eq!(
        ListMiss::IpLiteral.reason(),
        "an IP address, not a host name"
    );
    assert_eq!(ListMiss::NotListed.reason(), "not on the list");
    assert_eq!(ListMiss::Port(80).reason(), "port 80 is not allowed");
    // A process rule or a deny rule is no list entry.
    let mut process = rules[0].clone();
    process.app = "com.example.notes".into();
    let mut deny = rules[0].clone();
    deny.verdict = Verdict::Deny;
    for r in [process, deny] {
        assert_eq!(
            list_check(std::slice::from_ref(&r), "api.example.com", 443),
            Err(ListMiss::NotListed)
        );
    }
}

// ---- An app subject ----------------------------------------------------------

const APP: &str = "sample-notes";

struct World {
    _t: tempfile::TempDir,
    env: HostEnv,
}

fn world() -> World {
    let t = tempfile::tempdir_in("/tmp").unwrap();
    let root = std::fs::canonicalize(t.path()).unwrap();
    let env = crate::privfs::tests::env_in(&root);
    let profiles = env.home.join(".config/paddock/harness.d");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::write(
        profiles.join(format!("{APP}.toml")),
        format!(
            "name = \"{APP}\"\n[network]\nendpoints = [\"api.example.com\", \"10.0.0.5\"]\n[app]\n[app.macos]\nseed_hosts = [\"login.example.com\", \"a b\"]\n"
        ),
    )
    .unwrap();
    let fw = env.paddock_config().join("firewall");
    std::fs::create_dir_all(&fw).unwrap();
    std::fs::write(
        fw.join(format!("{APP}.toml")),
        r#"[[rule]]
id = "rule-aaaaaa"
app = "*"
host = "telemetry.example.com"
port = 443
verdict = "deny"
scope = "always"
made = "2026-11-14T08:00:00Z"
by = "user"

[[rule]]
id = "rule-bbbbbb"
app = "com.example.notes"
host = "*.cdn.example.com"
port = "*"
verdict = "allow"
scope = "always"
made = "2026-11-14T08:00:00Z"
by = "user"

[[rule]]
id = "rule-cccccc"
app = "*"
host = "telemetry.example.com"
port = 443
verdict = "allow"
scope = "always"
made = "2026-11-14T08:00:00Z"
by = "approver"

[[rule]]
id = "rule-dddddd"
app = "unknown"
host = "api.example.com"
port = 443
verdict = "allow"
scope = "always"
made = "2026-11-14T08:00:00Z"
by = "user"
"#,
    )
    .unwrap();
    World { _t: t, env }
}

fn open(w: &World, mode: Mode) -> App {
    let mut a = App::open(&w.env, &Subject::app(APP)).unwrap();
    a.mode = mode;
    a
}

fn golden(name: &str, got: &str) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/net/testdata")
        .join(name);
    if std::env::var_os("PADDOCK_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, got).unwrap();
    }
    let want = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}. Run with PADDOCK_BLESS=1 once", path.display()));
    assert_eq!(got, want, "golden {name}");
}

#[test]
fn an_app_subject_reads_its_mode_list_and_rules() {
    let w = world();
    let a = App::open(&w.env, &Subject::app(APP)).unwrap();
    assert_eq!((a.mode, a.mode_source), (Mode::Ask, app::MODE_DEFAULT));
    let hosts: Vec<&str> = a.list.rules.iter().map(|r| r.host.as_str()).collect();
    assert_eq!(hosts, ["api.example.com"]);
    assert_eq!(a.list.ignored[0].host, "10.0.0.5");
    assert_eq!(a.bad_seeds, ["a b"]);
    let ids: Vec<String> = a.rules().iter().map(|r| r.id.clone()).collect();
    assert_eq!(ids.len(), 5, "4 rules of the file and 1 seed: {ids:?}");
    assert!(app::known_apps(&w.env).contains(&APP.to_string()));
    assert_eq!(app::resolve(&w.env, APP).unwrap(), Subject::app(APP));
    assert!(app::resolve(&w.env, "no-such-app").is_err());
}

/// One case per step of the walk: (golden name, mode, host, port, process).
const EXPLAIN_CASES: &[(&str, Mode, &str, u16, Option<&str>)] = &[
    ("guard", Mode::Allowlist, "10.0.0.5", 443, None),
    ("mode", Mode::None, "api.example.com", 443, None),
    (
        "list-miss",
        Mode::Allowlist,
        "other.example.com",
        443,
        Some("com.example.notes"),
    ),
    ("list-port", Mode::Api, "api.example.com", 8443, None),
    (
        "list-hit-rule",
        Mode::Allowlist,
        "api.example.com",
        443,
        None,
    ),
    (
        "list-hit-default",
        Mode::Api,
        "api.example.com",
        443,
        Some("com.example.notes"),
    ),
    (
        "rule-deny",
        Mode::Ask,
        "telemetry.example.com",
        443,
        Some("com.example.notes"),
    ),
    (
        "rule-allow-process",
        Mode::Egress,
        "a.cdn.example.com",
        80,
        Some("com.example.notes"),
    ),
    ("rule-seed", Mode::Ask, "login.example.com", 443, None),
    (
        "default-ask",
        Mode::Ask,
        "new.example.com",
        443,
        Some("com.example.notes"),
    ),
    ("default-egress", Mode::Egress, "new.example.com", 443, None),
];

#[test]
fn explain_golden_output_per_step() {
    let w = world();
    let mut text = String::new();
    for (name, mode, host, port, process) in EXPLAIN_CASES {
        let a = open(&w, *mode);
        let e = app::explain(&a, host, *port, *process, None);
        text.push_str(&format!("# {name}\n"));
        text.push_str(&super::text::explain(&e));
        text.push('\n');
        let mut j = serde_json::to_string_pretty(&e).unwrap();
        j.push('\n');
        golden(&format!("explain-{name}.json"), &j);
        // The walk ends with the step that decided, and agrees with the
        // decision of the guest firewall.
        assert_eq!(e.steps.last().unwrap().trace.step, e.step, "{name}");
        let conn = Conn {
            app: process.unwrap_or("unknown"),
            parent_app: None,
            team: None,
            host,
            port: *port,
        };
        let (list, _) = crate::proxy::allow::Allowlist::from_rules(&a.list.rules);
        let d = crate::macvm::firewall::decide(*mode, Some(&list), &a.rules(), &conn);
        assert_eq!(d.word(), e.decision, "{name}");
    }
    golden("explain.snap", &text);
}

#[test]
fn explain_steps_name_each_step() {
    let w = world();
    let step =
        |mode, host, port, process| app::explain(&open(&w, mode), host, port, process, None).step;
    assert_eq!(step(Mode::Allowlist, "10.0.0.5", 443, None), Step::Guard);
    assert_eq!(step(Mode::None, "api.example.com", 443, None), Step::Mode);
    assert_eq!(step(Mode::Api, "other.example.com", 443, None), Step::List);
    assert_eq!(
        step(Mode::Ask, "telemetry.example.com", 443, None),
        Step::Rule
    );
    assert_eq!(step(Mode::Ask, "new.example.com", 443, None), Step::Default);
}

#[test]
fn check_finds_what_does_not_do_what_it_seems() {
    let w = world();
    // One subject: the built-in profiles stay out of the golden files.
    let c = app::check(&w.env, Some(&Subject::app(APP))).unwrap();
    assert!(c.ok);
    let found: Vec<(&str, Option<&str>)> = c
        .findings
        .iter()
        .map(|f| (f.what, f.rule.as_deref()))
        .collect();
    assert!(found.contains(&(
        "ip-in-list",
        found.iter().find(|f| f.0 == "ip-in-list").and_then(|f| f.1)
    )));
    assert!(found.contains(&("bad-entry", None)), "{found:?}");
    assert!(
        found.contains(&("unknown-process", Some("rule-dddddd"))),
        "{found:?}"
    );
    // The approver's allow and the user's deny of one shape: deny wins.
    assert!(
        found.contains(&("shadowed", Some("rule-cccccc"))),
        "{found:?}"
    );
    let mut j = serde_json::to_string_pretty(&c).unwrap();
    j.push('\n');
    golden("check.json", &j);
    golden("check.snap", &super::text::check(&c));

    // A file that does not parse is an error, and the exit is 1.
    let fw = w.env.paddock_config().join("firewall");
    std::fs::write(fw.join("broken.toml"), "[[rule]\n").unwrap();
    let c = app::check(&w.env, None).unwrap();
    assert!(!c.ok);
    assert!(c
        .findings
        .iter()
        .any(|f| f.level == "error" && f.subject.id == "app:broken"));
}

#[test]
fn status_golden_output() {
    let w = world();
    let s = app::status(&w.env, Some(&Subject::app(APP))).unwrap();
    assert_eq!(s.v, 2);
    let mut j = serde_json::to_string_pretty(&s).unwrap();
    j.push('\n');
    golden("status.json", &j);
    golden("status.snap", &super::text::status(&s));
    let every = app::status(&w.env, None).unwrap();
    assert!(every
        .subjects
        .iter()
        .any(|r| r.subject.id == format!("app:{APP}")));
    assert!(app::status(&w.env, Some(&Subject::parse("agent:claude").unwrap())).is_err());
}

#[test]
fn shadowed_rules_are_of_one_shape() {
    let r = |id: &str, v: Verdict, scope: Scope, by: &str| Rule {
        id: id.into(),
        app: "*".into(),
        team: None,
        host: "x.example".into(),
        port: Port::Num(443),
        verdict: v,
        scope,
        made: String::new(),
        expires: None,
        by: by.into(),
    };
    let rules = vec![
        r("a", Verdict::Allow, Scope::Always, BY_USER),
        r("b", Verdict::Deny, Scope::Always, BY_USER),
        r("c", Verdict::Allow, Scope::Session, BY_PROFILE),
    ];
    let pairs: Vec<(&str, &str)> = app::shadowed(&rules)
        .into_iter()
        .map(|(l, w)| (l.id.as_str(), w.id.as_str()))
        .collect();
    assert_eq!(pairs, [("a", "b"), ("c", "b")]);
    // The winner of the walk is the same rule.
    let conn = Conn::new("x", "x.example", 443);
    assert_eq!(super::rule::winner(&rules, &conn).unwrap().id, "b");
    // A rule with an end can stop: no finding then.
    let mut timed = rules.clone();
    timed[1].expires = Some(u64::MAX);
    assert!(app::shadowed(&timed).is_empty());
}
