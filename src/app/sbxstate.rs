//! The state of an app that runs under Seatbelt on this Mac (route
//! `seatbelt` of macroute.rs). `paddock app status`, `paddock app list`
//! and `paddock app stop` read it from the Seatbelt runs of the app: the
//! records that `paddock ps` lists (`backend` `seatbelt`, `gui` `app`).
//! The guest has no part in it, so the facts of the guest (next start,
//! golden, saved state, data disk) are null.
//!
//! Pure but for [`stop`]: the process calls go through [`Procs`], so the
//! tests run on Linux (`app::sbxstate::tests`).

use crate::env::HostEnv;
use crate::eventstream::schema::{Event, Session, SessionState};
use crate::macvm::status::{ShareStatus, State};
use crate::state::Running;
use serde::Serialize;
use std::time::Duration;

/// The backend word of a Seatbelt run and of its session events.
pub const BACKEND: &str = crate::backend::seatbelt::NAME;

/// The Seatbelt runs of the app `name` whose app process lives, oldest
/// first. A record of a run that ended without its cleanup does not count.
pub fn runs_of<'a>(
    all: &'a [Running],
    name: &str,
    alive: &dyn Fn(u32) -> bool,
) -> Vec<&'a Running> {
    let mut v: Vec<&Running> = all
        .iter()
        .filter(|r| r.backend == BACKEND && r.gui == "app" && r.harness == name)
        .filter(|r| r.pid > 1 && alive(r.pid))
        .collect();
    v.sort_by_key(|r| r.started);
    v
}

/// The Seatbelt runs of the app `name` on this host.
pub fn runs_here(env: &HostEnv, name: &str) -> Vec<Running> {
    let all = Running::list(env);
    runs_of(&all, name, &crate::state::alive)
        .into_iter()
        .cloned()
        .collect()
}

/// Whether `paddock app status NAME` shows the Seatbelt runs: the route of
/// the app is `seatbelt`, or a Seatbelt run lives while the guest has no
/// session (a start with `--backend seatbelt`).
pub fn shows_seatbelt(route: &str, runs: usize, guest_live: bool) -> bool {
    route == BACKEND || (runs > 0 && !guest_live)
}

/// One Seatbelt run, as the JSON outputs give it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunInfo {
    pub id: String,
    /// The app process (`sandbox-exec` runs the app in its place).
    pub pid: u32,
    /// The paddock process that ends the run.
    pub host_pid: u32,
    /// Seconds since the epoch.
    pub started: u64,
    pub project: std::path::PathBuf,
    pub network: String,
}

/// The network row of a Seatbelt status: the mode of the oldest run,
/// empty while the app does not run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NetworkMode {
    pub mode: String,
}

/// `paddock app status NAME --json` for the Seatbelt route. `next_start`,
/// `golden`, `host` and `data` are facts of the guest: always null here.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SeatbeltStatus {
    pub name: String,
    /// `running` or `stopped`.
    pub state: State,
    /// The app process of the oldest run.
    pub pid: Option<u32>,
    pub uptime_s: Option<u64>,
    /// The start of the oldest run, seconds since the epoch.
    pub started: Option<u64>,
    pub runs: Vec<RunInfo>,
    pub next_start: Option<String>,
    pub golden: Option<String>,
    pub host: Option<crate::macvm::status::HostStatus>,
    pub data: Option<String>,
    pub network: NetworkMode,
    pub shares: Vec<ShareStatus>,
}

/// The status of the app `name` from its live Seatbelt runs. `now` is in
/// seconds since the epoch.
pub fn status(name: &str, runs: &[&Running], now: u64) -> SeatbeltStatus {
    let first = runs.first();
    let mut shares: Vec<ShareStatus> = Vec::new();
    for r in runs {
        if !shares.iter().any(|s| s.path == r.project) {
            shares.push(ShareStatus {
                path: r.project.clone(),
                writable: true,
            });
        }
    }
    SeatbeltStatus {
        name: name.to_string(),
        state: if first.is_some() {
            State::Running
        } else {
            State::Stopped
        },
        pid: first.map(|r| r.pid),
        uptime_s: first.map(|r| now.saturating_sub(r.started)),
        started: first.map(|r| r.started),
        runs: runs
            .iter()
            .map(|r| RunInfo {
                id: r.id.clone(),
                pid: r.pid,
                host_pid: r.host_pid,
                started: r.started,
                project: r.project.clone(),
                network: r.network.clone(),
            })
            .collect(),
        next_start: None,
        golden: None,
        host: None,
        data: None,
        network: NetworkMode {
            mode: first.map(|r| r.network.clone()).unwrap_or_default(),
        },
        shares,
    }
}

/// The JSON of the status with `backend`, `backend_saved` and `routes`.
pub fn json(s: &SeatbeltStatus, routes: &super::Routes) -> serde_json::Value {
    let mut v = serde_json::to_value(s).expect("a status serializes");
    let r = serde_json::to_value(routes).expect("routes serialize");
    for k in ["backend", "backend_saved", "routes"] {
        v[k] = r[k].clone();
    }
    v
}

/// The screen of `paddock app status NAME` for the Seatbelt route.
pub fn render(s: &SeatbeltStatus) -> String {
    use crate::macvm::text::status_row;
    let mut out = match (s.pid, s.uptime_s) {
        (Some(pid), Some(up)) => format!(
            "{} under Seatbelt on this Mac",
            crate::macvm::text::status_running(&s.name, pid, Duration::from_secs(up), None)
        ),
        _ => status_row(&s.name, "stopped. It runs under Seatbelt on this Mac"),
    };
    out.push('\n');
    if s.runs.len() > 1 {
        out.push_str(&status_row("runs", &s.runs.len().to_string()));
        out.push('\n');
    }
    for r in &s.runs {
        out.push_str(&status_row(
            "run",
            &format!(
                "{} in {} (network {})",
                r.id,
                r.project.display(),
                r.network
            ),
        ));
        out.push('\n');
    }
    out
}

/// A `session` line of the launcher event stream for a Seatbelt run.
pub fn session_event(name: &str, state: SessionState, text: &str) -> Event {
    Event::Session(Session {
        app: name.to_string(),
        home: crate::macvm::host::DEFAULT_HOME.to_string(),
        state,
        phase: None,
        text: text.to_string(),
        backend: Some(BACKEND.to_string()),
    })
}

/// The `session` line of the end of a Seatbelt run: `stopped` when the app
/// quit or a stop signal ended it, `error` for any other end.
pub fn end_event(name: &str, code: Option<i32>, signal: Option<i32>) -> Event {
    match (code, signal) {
        (Some(0), _) => session_event(name, SessionState::Stopped, "the app quit"),
        (_, Some(s)) if [libc::SIGTERM, libc::SIGKILL, libc::SIGINT, libc::SIGHUP].contains(&s) => {
            session_event(
                name,
                SessionState::Stopped,
                &format!("stopped by signal {s}"),
            )
        }
        (_, Some(s)) => session_event(name, SessionState::Error, &format!("ended by signal {s}")),
        (Some(c), None) => session_event(name, SessionState::Error, &format!("exit status {c}")),
        (None, None) => session_event(name, SessionState::Error, "ended"),
    }
}

/// The process calls of [`stop`].
pub trait Procs {
    fn alive(&self, pid: u32) -> bool;
    fn signal(&self, pid: u32, sig: i32);
    fn sleep(&self, d: Duration);
}

/// The processes of this host.
pub struct System;

impl Procs for System {
    fn alive(&self, pid: u32) -> bool {
        crate::state::alive(pid)
    }
    fn signal(&self, pid: u32, sig: i32) {
        // SAFETY: a signal to the app process that the run record names.
        unsafe { libc::kill(pid as i32, sig) };
    }
    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// What [`stop`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Stopped {
    /// The runs that ended.
    pub runs: usize,
    /// The runs that SIGTERM did not end in time: SIGKILL ended them.
    pub killed: usize,
    /// The runs whose paddock process was gone: this stop removed their
    /// run folder and sockets and published their end.
    pub cleaned: usize,
}

const STEP: Duration = Duration::from_millis(100);
/// How long the paddock process of a run gets for its end steps.
const CLEANUP: Duration = Duration::from_secs(5);

fn steps(d: Duration) -> u128 {
    (d.as_millis() / STEP.as_millis()).max(1)
}

/// Stop the Seatbelt runs `runs` as a run ends by itself: SIGTERM to the
/// app, SIGKILL after `wait`. The paddock process of each run then removes
/// the run folder, ends the proxy and publishes the end. When that process
/// is gone (a run that ended without its cleanup), this does those steps.
pub fn stop(env: &HostEnv, name: &str, runs: &[Running], wait: Duration, p: &dyn Procs) -> Stopped {
    let mut out = Stopped::default();
    for r in runs {
        p.signal(r.pid, libc::SIGTERM);
    }
    let live = |rs: &[Running]| rs.iter().filter(|r| p.alive(r.pid)).count();
    let mut n = 0;
    while live(runs) > 0 && n < steps(wait) {
        p.sleep(STEP);
        n += 1;
    }
    for r in runs.iter().filter(|r| p.alive(r.pid)) {
        p.signal(r.pid, libc::SIGKILL);
        out.killed += 1;
    }
    let run = env.paddock_run();
    for r in runs {
        let dir = run.join(&r.id);
        let mut n = 0;
        while r.host_pid > 1 && p.alive(r.host_pid) && dir.exists() && n < steps(CLEANUP) {
            p.sleep(STEP);
            n += 1;
        }
        if !(r.host_pid > 1 && p.alive(r.host_pid)) {
            if dir.exists() {
                let _ = std::fs::remove_dir_all(&dir);
            }
            crate::sockpath::remove_run_sockets(&run, env.uid, &r.id);
            crate::eventstream::publish(
                env,
                session_event(name, SessionState::Stopped, "stopped by paddock app stop"),
            );
            out.cleaned += 1;
        }
        out.runs += 1;
    }
    out
}

/// The line of `paddock app stop NAME` after [`stop`].
pub fn stopped_line(label: &str, s: &Stopped) -> String {
    let mut line = match s.runs {
        1 => format!("{label} stopped (it ran under Seatbelt)"),
        n => format!("{label} stopped: {n} runs under Seatbelt"),
    };
    if s.killed > 0 {
        line.push_str(&format!(
            ". {} did not quit after SIGTERM and got SIGKILL",
            s.killed
        ));
    }
    line
}

#[cfg(test)]
#[path = "sbxstate_tests.rs"]
mod tests;
