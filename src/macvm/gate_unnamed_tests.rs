//! A connection whose guest process the guest proxy could not name: the
//! rules that the user made for the app of the session decide it, and the
//! default for the guest system applies only to a host with no rule.

use super::*;
use crate::macvm::firewall::{new_rule, Port, Verdict};

const APP: &str = "com.example.notes";

fn firewall_with_user_rules(t: &std::path::Path) -> Firewall {
    let mut rules = Rules::load_at(t.join("firewall").join("app.toml")).unwrap();
    let now = crate::state::now();
    for (host, verdict) in [
        ("google.com", Verdict::Allow),
        ("*.google.com", Verdict::Allow),
        ("*.gstatic.com", Verdict::Allow),
        ("ads.google.com", Verdict::Deny),
    ] {
        let r = new_rule(
            APP,
            None,
            host,
            Port::Any,
            verdict,
            Scope::Always,
            BY_USER,
            now,
        );
        rules.add(r, false).unwrap();
    }
    // A rule of the approver and a rule of another app do not count for
    // an unnamed process.
    let approver = new_rule(
        APP,
        None,
        "approved.example",
        Port::Any,
        Verdict::Allow,
        Scope::Always,
        BY_APPROVER,
        now,
    );
    rules.add(approver, false).unwrap();
    let other = new_rule(
        "com.example.other",
        None,
        "other.example",
        Port::Any,
        Verdict::Allow,
        Scope::Always,
        BY_USER,
        now,
    );
    rules.add(other, false).unwrap();
    // The owner's rules are in the file, as `paddock app rules add` saves
    // them.
    rules.save().unwrap();
    let owner = AppOwner::new(
        APP,
        &[std::path::Path::new(
            "/Users/demo/Applications/Sample Notes.app",
        )],
    );
    Firewall::new(
        Mode::Ask,
        None,
        rules,
        None,
        t.join("logs").join(connlog::FILE),
    )
    .with_owner(owner)
}

#[test]
fn a_user_rule_of_the_app_decides_a_connection_of_an_unnamed_process() {
    let t = tempfile::tempdir().unwrap();
    let fw = firewall_with_user_rules(t.path());
    let unnamed = Identity::default();
    for host in ["accounts.google.com", "www.google.com", "fonts.gstatic.com"] {
        fw.connection(host, 443, Some(&unnamed))
            .unwrap_or_else(|e| panic!("{host}: {e}"))
            .close(0, 0);
    }
    // No identity at all is the same.
    fw.connection("google.com", 443, None).unwrap().close(0, 0);
    // A deny rule of the user applies too, the most specific rule wins.
    let word = fw
        .connection("ads.google.com", 443, Some(&unnamed))
        .unwrap_err();
    assert!(word.starts_with("rule-"), "{word}");
    // A host with no rule of the user keeps the default for the guest
    // system.
    for host in ["gateway.icloud.com", "approved.example", "other.example"] {
        assert_eq!(
            fw.connection(host, 443, Some(&unnamed)).unwrap_err(),
            RULE_SYSTEM,
            "{host}"
        );
    }
    let lines = connlog::read_at(&fw.log);
    let google = lines
        .iter()
        .find(|l| l.host == "accounts.google.com")
        .unwrap();
    assert_eq!(google.verdict, connlog::ALLOW);
    assert!(google.rule.starts_with("rule-"), "{}", google.rule);
    assert_eq!(google.app, "unknown");
}

#[test]
fn a_named_process_of_the_guest_system_does_not_take_the_rules_of_the_app() {
    let t = tempfile::tempdir().unwrap();
    let fw = firewall_with_user_rules(t.path());
    let daemon = Identity {
        pid: Some(301),
        app: Some("com.apple.cloudd".into()),
        path: Some("/System/Library/PrivateFrameworks/CloudKitDaemon.framework/cloudd".into()),
        ..Default::default()
    };
    assert_eq!(
        fw.connection("www.google.com", 443, Some(&daemon))
            .unwrap_err(),
        RULE_SYSTEM
    );
}

#[test]
fn the_user_rule_for_an_unnamed_process_is_the_most_specific_of_the_user() {
    let t = tempfile::tempdir().unwrap();
    let fw = firewall_with_user_rules(t.path());
    let all = fw.rules().all();
    let r = firewall::user_rule_for_unknown(&all, APP, "ads.google.com", 443).unwrap();
    assert_eq!(r.verdict, Verdict::Deny);
    let r = firewall::user_rule_for_unknown(&all, APP, "maps.google.com", 443).unwrap();
    assert_eq!(
        (r.host.as_str(), r.verdict),
        ("*.google.com", Verdict::Allow)
    );
    assert!(firewall::user_rule_for_unknown(&all, APP, "approved.example", 443).is_none());
    assert!(firewall::user_rule_for_unknown(&all, "", "google.com", 443).is_none());
}
