//! The texts of `paddock net`: errors, the lines of `status`, `explain`,
//! `check` and `mode`. Every user-visible sentence of `crate::net` is here.

use super::app::{Check, Explain, Status, StatusRow};

// ---- Subjects ------------------------------------------------------------

pub fn subject_bare(text: &str) -> String {
    format!("{text:?} is no subject. Write app:NAME, agent:HARNESS, project:PATH, run:ID or all")
}

pub fn subject_bad_kind(kind: &str) -> String {
    format!("{kind:?} is no kind of subject. The kinds are app, agent, project, run and all")
}

pub fn subject_all_has_no_name(text: &str) -> String {
    format!("{text:?}: the subject all has no name. Write all")
}

pub fn subject_no_name(kind: &str) -> String {
    format!("the subject {kind}: has no name. Write {kind}:NAME")
}

/// A subject of a kind that comes with a later step of NET2.
pub fn subject_not_yet(id: &str) -> String {
    format!(
        "paddock net has the rules of app profiles only in this version, so {id} has no rules yet. For an agent, use --network and --allow of paddock run, and paddock explain HARNESS"
    )
}

/// A bare name that is no app profile, rules file or session.
pub fn subject_unknown(name: &str) -> String {
    format!(
        "no app profile, rules file or app session has the name {name:?}. paddock net status lists the subjects. For an agent, write agent:{name}"
    )
}

pub fn bad_target(text: &str) -> String {
    format!("{text:?} is not HOST or HOST:PORT with a port from 1 to 65535")
}

// ---- status ----------------------------------------------------------------

fn running(r: &StatusRow) -> &'static str {
    if r.running {
        "running"
    } else {
        "stopped"
    }
}

/// The lines of `paddock net status`.
pub fn status(s: &Status) -> String {
    let mut out = String::new();
    if s.subjects.is_empty() && s.errors.is_empty() {
        out.push_str("No subject has network rules yet. paddock app add creates an app profile.\n");
        return out;
    }
    for r in &s.subjects {
        out.push_str(&format!(
            "{:<24} {:<8} mode {:<9} ({}) {:>3} rules  {} allowed, {} denied, {} asked\n",
            r.subject.id,
            running(r),
            r.mode,
            r.mode_source,
            r.rules,
            r.counts.allowed,
            r.counts.denied,
            r.counts.asked,
        ));
        for w in &r.warnings {
            out.push_str(&format!("  warning: {w}\n"));
        }
    }
    for e in &s.errors {
        out.push_str(&format!("{:<24} cannot read: {}\n", e.subject.id, e.error));
    }
    out
}

// ---- mode ------------------------------------------------------------------

/// `paddock net mode SUBJECT` without a mode.
pub fn mode_line(id: &str, mode: &str, source: &str, running: bool) -> String {
    let when = if running {
        "The session runs with this mode"
    } else {
        "The next start uses this mode"
    };
    format!("{id}: mode {mode} (from {source}). {when}.")
}

// ---- explain ---------------------------------------------------------------

/// What the gate of the guest does with a connection that the walk asks.
pub fn explain_ask_note() -> String {
    "In mode ask, paddock asks you. The gate denies a process outside the app at once, as a connection of the guest system (system).".into()
}

/// The lines of `paddock net explain`.
pub fn explain(e: &Explain) -> String {
    let process = e.process.as_deref().unwrap_or("unknown (no --process)");
    let mut out = format!(
        "{}  {}:{}  process {}  mode {} ({})\n",
        e.subject.id, e.host, e.port, process, e.mode, e.mode_source
    );
    for s in &e.steps {
        let mut what = Vec::new();
        if let Some(r) = &s.trace.rule {
            let mut words = Vec::new();
            words.extend(s.source);
            words.extend(s.lifetime);
            if words.is_empty() {
                what.push(r.clone());
            } else {
                what.push(format!("{r} ({})", words.join(", ")));
            }
        }
        if let Some(o) = &s.origin {
            what.push(format!("from {o}"));
        }
        if let Some(d) = &s.trace.detail {
            what.push(d.clone());
        }
        out.push_str(&format!(
            "  {:<8} {:<6} {}\n",
            s.trace.step.word(),
            s.trace.result,
            what.join(", ")
        ));
    }
    out.push_str(&format!("decision: {} ({})\n", e.decision, e.rule));
    if let Some(n) = &e.note {
        out.push_str(n);
        out.push('\n');
    }
    out
}

// ---- check -----------------------------------------------------------------

pub fn check_ip_entry(ip: &str) -> String {
    format!("{ip} is an IP address in [network] endpoints or allow. Modes api and allowlist take host names only, so paddock ignores it")
}

pub fn check_bad_entry(entry: &str) -> String {
    format!("{entry:?} in [network] endpoints or allow is not HOST, HOST:PORT or *.HOST, and paddock skips it")
}

pub fn check_bad_seed(host: &str) -> String {
    format!("{host:?} in seed_hosts is not a host name, an IP address or *.name, and the session skips it")
}

pub fn check_unknown_process(id: &str) -> String {
    format!(
        "{id} is a rule for the process unknown. It matches only connections that the guest proxy cannot name. Use * for every process"
    )
}

pub fn check_shadowed(id: &str, by: &str) -> String {
    format!("{id} never decides: {by} has the same process, host and port and wins the tie")
}

/// The lines of `paddock net check`.
pub fn check(c: &Check) -> String {
    let mut out = String::new();
    for f in &c.findings {
        out.push_str(&format!(
            "{:<24} {:<7} {}\n",
            f.subject.id, f.level, f.detail
        ));
    }
    let errors = c.findings.iter().filter(|f| f.level == "error").count();
    let warnings = c.findings.len() - errors;
    out.push_str(&format!(
        "{} subjects, {errors} errors, {warnings} warnings\n",
        c.subjects
    ));
    out
}
