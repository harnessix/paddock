//! The JSON of `v = 1` of `paddock app rules` and `paddock app
//! connections`, byte for byte (NET2 step 1: `paddock net rules|log` are
//! aliases and must print the same bytes). The golden files were written
//! by the code before NET2 and must not change. The clock time of a seed
//! is `NOW` in them.

use super::*;

const APP: &str = "sample-notes";

const RULES: &str = r#"[[rule]]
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
team = "EXAMPLE123"
host = "*.cdn.example.com"
port = "*"
verdict = "allow"
scope = "always"
made = "2026-11-14T08:00:00Z"
by = "approver"

[[rule]]
id = "session-cccccc"
app = "*"
host = "10.0.0.5"
port = 8443
verdict = "allow"
scope = "session"
made = "2026-11-14T08:00:00Z"
expires = 4102444800
by = "user"
"#;

struct World {
    _t: tempfile::TempDir,
    root: String,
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
        format!("name = \"{APP}\"\n[app]\n[app.macos]\nseed_hosts = [\"login.example.com\", \"*.cdn.example.com\"]\n"),
    )
    .unwrap();
    let layout = Layout::new(&env);
    let profile = layout.profile(APP, DEFAULT_HOME);
    std::fs::create_dir_all(&profile.dir).unwrap();
    let path = firewall::Rules::path(&env, APP);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, RULES).unwrap();
    let log = profile.connections_log();
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    for (t, host, port, verdict, rule, count) in [
        (
            1_763_107_200u64,
            "telemetry.example.com",
            443u16,
            "deny",
            "rule-aaaaaa",
            3u64,
        ),
        (
            1_763_107_300,
            "a.cdn.example.com",
            443,
            "allow",
            "rule-bbbbbb",
            7,
        ),
        (
            1_763_107_400,
            "login.example.com",
            443,
            "allow",
            "seed-0",
            1,
        ),
        (1_763_107_500, "new.example.com", 443, "ask", "ask", 1),
    ] {
        let mut e = Entry::new(
            t,
            "com.example.notes",
            Some("EXAMPLE123"),
            host,
            port,
            verdict,
            rule,
        );
        e.count = count;
        e.last = t + 30;
        e.up = 100 * count;
        e.down = 2000 * count;
        connlog::record_at(&log, e).unwrap();
    }
    World {
        _t: t,
        root: root.display().to_string(),
        env,
    }
}

fn golden(w: &World, name: &str, value: &impl Serialize) {
    let got = serde_json::to_string_pretty(value)
        .unwrap()
        .replace(&w.root, "/home/demo");
    // A seed is made at the read: its time is the clock's.
    let got = got
        .lines()
        .map(|l| match l.trim_start().strip_prefix("\"made\": \"") {
            Some(v) if !v.starts_with("2026-11-14T08:00:00Z") => {
                format!("{}\"made\": \"NOW\",", &l[..l.len() - l.trim_start().len()])
            }
            _ => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/macvm/testdata/rules_v1")
        .join(name);
    if std::env::var_os("PADDOCK_BLESS_V1").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("{got}\n")).unwrap();
    }
    let want = std::fs::read_to_string(&path).unwrap();
    assert_eq!(format!("{got}\n"), want, "{name}");
}

#[test]
fn the_v1_json_stays_byte_for_byte() {
    let w = world();
    let mut ctx = Ctx::open(&w.env, APP).unwrap();
    golden(&w, "list.json", &listing(&ctx));
    golden(
        &w,
        "connections.json",
        &connections(&w.env, APP, 200).unwrap(),
    );
    golden(
        &w,
        "connections-limit.json",
        &connections(&w.env, APP, 2).unwrap(),
    );
    // A refused change: nothing changes, the list is read again.
    let refused = remove(&w.env, &mut ctx, &["seed-nothing".to_string()]);
    golden(&w, "refused.json", &outcome(&w.env, APP, &refused));
    let seed = ctx.rules.seeds[0].id.clone();
    let refused = remove(&w.env, &mut ctx, &[seed]);
    golden(&w, "refused-seed.json", &outcome(&w.env, APP, &refused));
    // A removal of a rule of the file.
    let done = remove(&w.env, &mut ctx, &["rule-aaaaaa".to_string()]);
    golden(&w, "removed.json", &outcome(&w.env, APP, &done));
    // Every rule, one by one, as `rule_json` prints it.
    let used = usage(&ctx.log());
    let all: Vec<RuleJson> = ctx.all().iter().map(|r| rule_json(r, &used)).collect();
    golden(&w, "rules.json", &all);
}
