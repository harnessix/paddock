use super::*;
use std::cell::RefCell;
use std::collections::BTreeSet;

fn run(id: &str, harness: &str, backend: &str, gui: &str, pid: u32, started: u64) -> Running {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "harness": harness,
        "project": format!("/Users/demo/src/{id}"),
        "backend": backend,
        "network": "localhost",
        "gui": gui,
        "pid": pid,
        "started": started,
        "host_pid": pid + 1000,
    }))
    .unwrap()
}

fn chat(id: &str, pid: u32, started: u64) -> Running {
    run(id, "chatgpt-desktop", BACKEND, "app", pid, started)
}

fn routes(backend: &str) -> super::super::Routes {
    let saved = Some(backend.to_string());
    super::super::routes(
        "ChatGPT",
        &super::super::RouteFacts {
            profile: true,
            saved,
            ..Default::default()
        },
    )
}

#[test]
fn only_the_live_seatbelt_runs_of_the_app_count() {
    let all = vec![
        chat("b", 20, 200),
        chat("a", 10, 100),
        chat("dead", 30, 50),
        run("other-app", "notes", BACKEND, "app", 40, 10),
        run("terminal", "chatgpt-desktop", BACKEND, "none", 50, 10),
        run("linux", "chatgpt-desktop", "bwrap", "app", 60, 10),
    ];
    let alive = |pid: u32| pid != 30;
    let ids: Vec<&str> = runs_of(&all, "chatgpt-desktop", &alive)
        .iter()
        .map(|r| r.id.as_str())
        .collect();
    assert_eq!(ids, ["a", "b"]);
}

#[test]
fn a_run_that_ended_without_cleanup_is_stopped() {
    // The record stays, its app process is gone.
    let all = vec![chat("stale", 10, 100)];
    let runs = runs_of(&all, "chatgpt-desktop", &|_| false);
    let s = status("chatgpt-desktop", &runs, 500);
    assert_eq!(s.state, State::Stopped);
    assert_eq!(s.pid, None);
    assert!(s.runs.is_empty());
}

#[test]
fn the_status_has_the_oldest_run_and_no_guest_facts() {
    let all = vec![chat("b", 20, 200), chat("a", 10, 100)];
    let runs = runs_of(&all, "chatgpt-desktop", &|_| true);
    let s = status("chatgpt-desktop", &runs, 500);
    assert_eq!(s.state, State::Running);
    assert_eq!(s.pid, Some(10));
    assert_eq!(s.started, Some(100));
    assert_eq!(s.uptime_s, Some(400));
    assert_eq!(s.runs.len(), 2);
    assert_eq!(s.network.mode, "localhost");
    assert_eq!(s.shares.len(), 2);
    let v = json(&s, &routes(BACKEND));
    assert_eq!(v["state"], "running");
    assert_eq!(v["backend"], BACKEND);
    assert_eq!(v["routes"].as_array().unwrap().len(), 2);
    for k in ["next_start", "golden", "host", "data"] {
        assert!(v.get(k).is_some_and(|x| x.is_null()), "{k}: {v}");
    }
    // The guest status words: a launcher reads `state` the same way.
    let none = json(&status("chatgpt-desktop", &[], 500), &routes(BACKEND));
    assert_eq!(none["state"], "stopped");
    assert_eq!(none["pid"], serde_json::Value::Null);
    assert_eq!(none["network"]["mode"], "");
}

/// The fixture of the launcher has the keys of the output.
#[test]
fn the_status_has_the_shape_of_the_fixture() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/launcher/json/app-status-seatbelt.json"
    ))
    .unwrap();
    let all = vec![chat("a", 10, 100)];
    let runs = runs_of(&all, "chatgpt-desktop", &|_| true);
    let got = json(&status("chatgpt-desktop", &runs, 500), &routes(BACKEND));
    let keys = |v: &serde_json::Value| {
        let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    };
    assert_eq!(keys(&fixture), keys(&got));
    assert_eq!(keys(&fixture["runs"][0]), keys(&got["runs"][0]));
}

#[test]
fn the_route_or_a_lone_seatbelt_run_picks_the_seatbelt_status() {
    assert!(shows_seatbelt(BACKEND, 0, false));
    assert!(shows_seatbelt(BACKEND, 0, true));
    assert!(shows_seatbelt(BACKEND, 2, false));
    // The guest route: its status, unless only a Seatbelt run lives.
    assert!(!shows_seatbelt("macvm", 0, false));
    assert!(!shows_seatbelt("macvm", 1, true));
    assert!(shows_seatbelt("macvm", 1, false));
}

#[test]
fn the_screen_names_the_runs() {
    let all = vec![chat("b", 20, 200), chat("a", 10, 100)];
    let runs = runs_of(&all, "chatgpt-desktop", &|_| true);
    let text = render(&status("chatgpt-desktop", &runs, 3700));
    assert!(
        text.contains("running (pid 10, 1h 0m) under Seatbelt"),
        "{text}"
    );
    assert!(text.contains("/Users/demo/src/a"), "{text}");
    assert!(text.contains("runs"), "{text}");
    let text = render(&status("chatgpt-desktop", &[], 0));
    assert!(text.contains("stopped. It runs under Seatbelt"), "{text}");
}

#[test]
fn session_events_name_the_backend() {
    let line = crate::eventstream::Line::at(0, session_event("demo", SessionState::Running, "x"));
    let v: serde_json::Value = serde_json::from_str(&line.to_text()).unwrap();
    assert_eq!(v["kind"], "session");
    assert_eq!(v["backend"], BACKEND);
    assert_eq!(v["home"], "default");
    assert_eq!(v["state"], "running");
    let state = |e: Event| match e {
        Event::Session(s) => s.state,
        _ => panic!("a session event"),
    };
    assert_eq!(
        state(end_event("demo", Some(0), None)),
        SessionState::Stopped
    );
    assert_eq!(
        state(end_event("demo", None, Some(libc::SIGTERM))),
        SessionState::Stopped
    );
    assert_eq!(
        state(end_event("demo", None, Some(libc::SIGSEGV))),
        SessionState::Error
    );
    assert_eq!(state(end_event("demo", Some(1), None)), SessionState::Error);
}

/// Processes in a set: SIGTERM ends each one but the stubborn ones,
/// SIGKILL ends every one.
#[derive(Default)]
struct Fake {
    alive: RefCell<BTreeSet<u32>>,
    stubborn: BTreeSet<u32>,
    signals: RefCell<Vec<(u32, i32)>>,
}

impl Procs for Fake {
    fn alive(&self, pid: u32) -> bool {
        self.alive.borrow().contains(&pid)
    }
    fn signal(&self, pid: u32, sig: i32) {
        self.signals.borrow_mut().push((pid, sig));
        if sig == libc::SIGKILL || !self.stubborn.contains(&pid) {
            self.alive.borrow_mut().remove(&pid);
        }
    }
    fn sleep(&self, _: Duration) {}
}

fn env_in(t: &tempfile::TempDir) -> HostEnv {
    HostEnv::from_parts(
        t.path().join("home"),
        "demo".into(),
        1,
        1,
        Default::default(),
    )
}

fn run_dir(env: &HostEnv, id: &str) -> std::path::PathBuf {
    let d = env.paddock_run().join(id);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("info.json"), "{}").unwrap();
    d
}

#[test]
fn stop_ends_two_runs_and_leaves_the_cleanup_to_their_paddock() {
    let t = tempfile::tempdir().unwrap();
    let env = env_in(&t);
    let runs = vec![chat("a", 10, 100), chat("b", 20, 200)];
    let dirs: Vec<_> = runs.iter().map(|r| run_dir(&env, &r.id)).collect();
    // The apps and their paddock processes live.
    let p = Fake {
        alive: RefCell::new([10, 20, 1010, 1020].into()),
        ..Default::default()
    };
    let s = stop(&env, "chatgpt-desktop", &runs, Duration::from_secs(1), &p);
    assert_eq!(
        s,
        Stopped {
            runs: 2,
            killed: 0,
            cleaned: 0
        }
    );
    assert_eq!(
        *p.signals.borrow(),
        [(10, libc::SIGTERM), (20, libc::SIGTERM)]
    );
    // Their own paddock removes the run folders.
    assert!(dirs.iter().all(|d| d.exists()));
    assert_eq!(
        stopped_line("chatgpt-desktop", &s),
        "chatgpt-desktop stopped: 2 runs under Seatbelt"
    );
}

#[test]
fn stop_cleans_up_a_run_whose_paddock_is_gone() {
    let t = tempfile::tempdir().unwrap();
    let env = env_in(&t);
    let runs = vec![chat("stale", 10, 100)];
    let dir = run_dir(&env, "stale");
    // The app lives, its paddock process (1010) ended without cleanup.
    let p = Fake {
        alive: RefCell::new([10].into()),
        ..Default::default()
    };
    let s = stop(&env, "chatgpt-desktop", &runs, Duration::from_secs(1), &p);
    assert_eq!(s.runs, 1);
    assert_eq!(s.cleaned, 1);
    assert!(!dir.exists());
    assert_eq!(
        stopped_line("chatgpt-desktop", &s),
        "chatgpt-desktop stopped (it ran under Seatbelt)"
    );
}

#[test]
fn stop_kills_an_app_that_ignores_sigterm() {
    let t = tempfile::tempdir().unwrap();
    let env = env_in(&t);
    let runs = vec![chat("a", 10, 100), chat("b", 20, 200)];
    let p = Fake {
        alive: RefCell::new([10, 20].into()),
        stubborn: [20].into(),
        ..Default::default()
    };
    let s = stop(
        &env,
        "chatgpt-desktop",
        &runs,
        Duration::from_millis(300),
        &p,
    );
    assert_eq!(s.killed, 1);
    assert!(p.signals.borrow().contains(&(20, libc::SIGKILL)));
    assert!(!p.signals.borrow().contains(&(10, libc::SIGKILL)));
    assert!(p.alive.borrow().is_empty());
    assert!(stopped_line("chatgpt-desktop", &s).contains("1 did not quit after SIGTERM"));
}
