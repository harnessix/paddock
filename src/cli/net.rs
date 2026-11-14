//! `paddock net`: one network control for every subject (NET2). This
//! version has the subjects `app:NAME` of the macOS guest. `rules`, `log`
//! and `mode` are the commands `paddock app rules`, `paddock app
//! connections` and `paddock app network`, with the same output and JSON
//! (`v = 1`). Those old commands come through here too. `status`,
//! `explain` and `check` are new and print JSON of `v = 2`.

use anyhow::Result;
use clap::Subcommand;
use paddock::env::HostEnv;
use paddock::net::{self, app, Subject};

pub(crate) const NET_HELP: &str = "\
A subject is the owner of a set of rules: app:NAME (an app profile, app:NAME--N for an instance), \
agent:HARNESS, project:PATH, run:ID or all. A bare NAME is an app profile. \
This version has the rules of app profiles only.

Examples:
  paddock net status
  paddock net rules app:notes allow api.example.com
  paddock net explain app:notes api.example.com:443 --process com.example.notes
  paddock net check --json";

#[derive(Subcommand)]
pub(crate) enum NetCmd {
    /// The subjects, their mode, their rules and the counts of their
    /// connection log (default).
    Status {
        subject: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// The rules of a subject: list (default), add, allow, deny, remove,
    /// change. The same as paddock app rules NAME.
    Rules {
        subject: String,
        #[command(subcommand)]
        cmd: Option<super::rules::RulesCmd>,
    },
    /// The recent connections of a subject, the newest first. The same as
    /// paddock app connections NAME.
    Log {
        subject: String,
        /// The most rows.
        #[arg(long, default_value_t = 200)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Show the network mode of a subject, or set it. Setting it is the
    /// same as paddock app network NAME MODE.
    Mode {
        subject: String,
        #[arg(value_parser = ["ask", "allowlist", "egress", "none"])]
        mode: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Why a connection of a subject is allowed, denied or asked: each
    /// step of the decision, without a connection.
    Explain {
        subject: String,
        /// HOST or HOST:PORT. Port 443 without one.
        #[arg(value_name = "HOST[:PORT]")]
        target: String,
        /// The process: a bundle id or a file name. Without it, a process
        /// that the guest proxy cannot name.
        #[arg(long)]
        process: Option<String>,
        /// The team id of the signature of the process.
        #[arg(long)]
        team: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Read every rule source: files that do not parse, IP entries in a
    /// list, entries that are no host, rules that never decide. Exit 1
    /// when a source cannot be read.
    Check {
        subject: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

pub(crate) fn run(env: &HostEnv, cmd: Option<NetCmd>) -> Result<i32> {
    match cmd.unwrap_or(NetCmd::Status {
        subject: None,
        json: false,
    }) {
        NetCmd::Status { subject, json } => status(env, subject.as_deref(), json),
        NetCmd::Rules { subject, cmd } => rules(env, &app::resolve(env, &subject)?, cmd),
        NetCmd::Log {
            subject,
            limit,
            json,
        } => log(env, &app::resolve(env, &subject)?, limit, json),
        NetCmd::Mode {
            subject,
            mode,
            json,
        } => mode_cmd(env, &app::resolve(env, &subject)?, mode.as_deref(), json),
        NetCmd::Explain {
            subject,
            target,
            process,
            team,
            json,
        } => explain(
            env,
            &app::resolve(env, &subject)?,
            &target,
            process.as_deref(),
            team.as_deref(),
            json,
        ),
        NetCmd::Check { subject, json } => check(env, subject.as_deref(), json),
    }
}

fn print_json<T: serde::Serialize>(v: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

/// `paddock net rules SUBJECT ...` and `paddock app rules NAME ...`.
pub(crate) fn rules(
    env: &HostEnv,
    subject: &Subject,
    cmd: Option<super::rules::RulesCmd>,
) -> Result<i32> {
    app::need_app(subject)?;
    super::rules::rules(env, &subject.key(), cmd)
}

/// `paddock net log SUBJECT` and `paddock app connections NAME`.
pub(crate) fn log(env: &HostEnv, subject: &Subject, limit: usize, json: bool) -> Result<i32> {
    app::need_app(subject)?;
    super::rules::connections(env, &subject.key(), limit, json)
}

/// The JSON of `paddock net mode SUBJECT --json` without a mode.
#[derive(serde::Serialize)]
struct ModeJson {
    v: u32,
    subject: net::SubjectJson,
    running: bool,
    mode: &'static str,
    mode_source: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<String>,
}

/// `paddock net mode SUBJECT [MODE]` and `paddock app network NAME MODE`.
pub(crate) fn mode_cmd(
    env: &HostEnv,
    subject: &Subject,
    mode: Option<&str>,
    json: bool,
) -> Result<i32> {
    app::need_app(subject)?;
    if let Some(mode) = mode {
        return paddock::macvm::grants_cli::network(env, &subject.key(), mode, json);
    }
    let a = app::App::open(env, subject)?;
    let running = a.ctx.running.is_some();
    if json {
        print_json(&ModeJson {
            v: net::V,
            subject: subject.json(),
            running,
            mode: a.mode.word(),
            mode_source: a.mode_source,
            warnings: a.warnings.clone(),
        })?;
        return Ok(0);
    }
    for w in &a.warnings {
        eprintln!("{w}");
    }
    println!(
        "{}",
        net::text::mode_line(&subject.id(), a.mode.word(), a.mode_source, running)
    );
    Ok(0)
}

fn status(env: &HostEnv, subject: Option<&str>, json: bool) -> Result<i32> {
    let subject = subject.map(|s| app::resolve(env, s)).transpose()?;
    let s = app::status(env, subject.as_ref())?;
    if json {
        print_json(&s)?;
    } else {
        print!("{}", net::text::status(&s));
    }
    Ok(0)
}

fn explain(
    env: &HostEnv,
    subject: &Subject,
    target: &str,
    process: Option<&str>,
    team: Option<&str>,
    json: bool,
) -> Result<i32> {
    let (host, port) = app::host_port(target)?;
    let a = app::App::open(env, subject)?;
    let e = app::explain(&a, &host, port, process, team);
    if json {
        print_json(&e)?;
    } else {
        for w in &a.warnings {
            eprintln!("{w}");
        }
        print!("{}", net::text::explain(&e));
    }
    Ok(0)
}

fn check(env: &HostEnv, subject: Option<&str>, json: bool) -> Result<i32> {
    let subject = subject.map(|s| app::resolve(env, s)).transpose()?;
    let c = app::check(env, subject.as_ref())?;
    if json {
        print_json(&c)?;
    } else {
        print!("{}", net::text::check(&c));
    }
    Ok(if c.ok { 0 } else { 1 })
}
