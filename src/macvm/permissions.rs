//! The permissions of the guest agent: what the last session reported,
//! for `paddock app status` and `paddock doctor`, and `paddock macvm
//! permissions [--repair] [NAME]`, which sets them again offline in the
//! golden image and in the stopped profiles.
//!
//! The agent needs Accessibility (the windows, the titles, the menu bar)
//! and Screen Recording (computer use). macOS keeps both in the TCC
//! database of the system disk, by the code requirement of the agent. A
//! golden built with an agent of a plain ad-hoc signature (the Homebrew
//! formula of 0.2.4) has rows pinned to that one build, so the next agent
//! update lost both. The repair pins every row of the agent to the
//! identifier requirement (`tcc_pin.rs`), on the stopped disk, where
//! System Integrity Protection does not guard the file. A profile loses
//! its saved state with it: the next start is a cold boot, so macOS reads
//! the new rows. The data disk is not touched.
//!
//! Pure over a [`DiskTool`], with Linux tests.

use super::diskimage::DiskTool;
use super::layout::{seal_file, unseal_file, Layout};
use super::lock::{LockError, ProfileLock};
use super::session::{remove, Profile, Stamp, What};
use super::tcc;
use super::text;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The file of the last report, in the profile folder.
pub const FILE: &str = "permissions.json";

/// What the agent of the last session reported.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permissions {
    pub accessibility: bool,
    pub screen_recording: bool,
    /// Unix seconds of the report.
    #[serde(default)]
    pub t: u64,
}

impl Permissions {
    /// The names of the permissions that the agent lacks.
    pub fn missing(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if !self.accessibility {
            out.push("Accessibility");
        }
        if !self.screen_recording {
            out.push("Screen Recording");
        }
        out
    }

    pub fn complete(&self) -> bool {
        self.accessibility && self.screen_recording
    }
}

pub fn path(profile: &Profile) -> PathBuf {
    profile.dir.join(FILE)
}

pub fn read(profile: &Profile) -> Option<Permissions> {
    let bytes = std::fs::read(path(profile)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn write(profile: &Profile, p: &Permissions) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(p).map_err(std::io::Error::other)?;
    crate::privfs::write_atomic(&path(profile), bytes)
}

/// The report changed from `last`: the new value to write, or `None`.
pub fn changed(last: Option<Permissions>, now: Permissions) -> Option<Permissions> {
    let same = last.is_some_and(|l| {
        l.accessibility == now.accessibility && l.screen_recording == now.screen_recording
    });
    (!same).then_some(now)
}

/// One disk of the repair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Golden(PathBuf),
    Profile {
        app: String,
        home: String,
        profile: Profile,
    },
}

/// The disks of a repair: the golden, when it is there, and the profiles,
/// all of them or those of `app`.
pub fn targets(layout: &Layout, app: Option<&str>) -> Vec<Target> {
    let mut out = Vec::new();
    if app.is_none() && layout.golden.disk.is_file() {
        out.push(Target::Golden(layout.golden.disk.clone()));
    }
    for (a, h, _) in layout.profile_dirs() {
        if app.is_some_and(|x| x != a) {
            continue;
        }
        let profile = layout.profile(&a, &h);
        if profile.system().is_file() {
            out.push(Target::Profile {
                app: a,
                home: h,
                profile,
            });
        }
    }
    out
}

/// The result of one disk, as a line for the terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    pub label: String,
    pub ok: bool,
    pub line: String,
}

/// Repair every target with `tool`. A running profile is skipped with
/// its line; a failure of one disk does not stop the others. `mnt` is
/// the mount folder.
pub fn repair(targets: &[Target], tool: &mut dyn DiskTool, mnt: &Path) -> Vec<Done> {
    targets
        .iter()
        .map(|t| match t {
            Target::Golden(disk) => {
                let label = "golden".to_string();
                match repair_golden(tool, disk, mnt) {
                    Ok(p) => Done {
                        line: text::permissions_repaired(&label, p.repinned),
                        label,
                        ok: true,
                    },
                    Err(e) => Done {
                        line: text::permissions_repair_failed(&label, &format!("{e:#}")),
                        label,
                        ok: false,
                    },
                }
            }
            Target::Profile { app, home, profile } => {
                let label = format!("{app}/{home}"); // not user text
                match repair_profile(tool, profile, mnt) {
                    Ok(p) => Done {
                        line: text::permissions_repaired(&label, p.repinned),
                        label,
                        ok: true,
                    },
                    Err(e) => Done {
                        line: text::permissions_repair_failed(&label, &format!("{e:#}")),
                        label,
                        ok: false,
                    },
                }
            }
        })
        .collect()
}

/// The golden is sealed (0444, `uchg`): unseal, pin, seal again, also
/// after a failure.
fn repair_golden(tool: &mut dyn DiskTool, disk: &Path, mnt: &Path) -> anyhow::Result<tcc::Pinned> {
    unseal_file(disk)?;
    let r = tcc::pin_disk(tool, disk, mnt);
    let s = seal_file(disk);
    let pinned = r?;
    s?;
    Ok(pinned)
}

/// A profile: its lock (a running session refuses), the saved state goes
/// (the next start is cold, so macOS reads the rows), then the pin of its
/// system disk.
fn repair_profile(
    tool: &mut dyn DiskTool,
    profile: &Profile,
    mnt: &Path,
) -> anyhow::Result<tcc::Pinned> {
    let _lock = match ProfileLock::take(profile) {
        Ok(l) => l,
        Err(LockError::Held { pid }) => {
            anyhow::bail!(text::permissions_profile_running(pid.unwrap_or(0)))
        }
        Err(LockError::Io(e)) => return Err(e.into()),
    };
    remove(profile, What::State)?;
    if let Ok(mut stamp) = Stamp::read(&profile.stamp()) {
        stamp.state_id = None;
        stamp.state_len = None;
        stamp.write(&profile.stamp())?;
    }
    let pinned = tcc::pin_disk(tool, &profile.system(), mnt)?;
    // The next session reports the permissions again.
    let _ = std::fs::remove_file(path(profile));
    Ok(pinned)
}

/// `paddock macvm permissions [NAME] [--repair]`: what the last session
/// of each profile reported, or with `--repair` the offline repair of the
/// golden (without NAME) and of the stopped profiles. Exit 1 when a disk
/// failed or a profile lacks a permission.
pub fn cmd(env: &crate::env::HostEnv, app: Option<&str>, repair_now: bool) -> anyhow::Result<i32> {
    let layout = Layout::new(env);
    if !repair_now {
        let mut code = 0;
        let mut any = false;
        for t in targets(&layout, app) {
            if let Target::Profile { app, home, profile } = t {
                any = true;
                let label = format!("{app}/{home}"); // not user text
                match read(&profile) {
                    Some(p) => {
                        if !p.complete() {
                            code = 1;
                        }
                        let row = text::permissions_row(&p.missing(), &app);
                        println!("{}", text::permissions_profile_line(&label, &row));
                    }
                    None => println!(
                        "{}",
                        text::permissions_profile_line(&label, &text::permissions_unknown())
                    ),
                }
            }
        }
        if !any {
            println!("{}", text::permissions_nothing());
        }
        return Ok(code);
    }
    if !cfg!(target_os = "macos") {
        anyhow::bail!(text::macvm_macos_only());
    }
    let all = targets(&layout, app);
    if all.is_empty() {
        println!("{}", text::permissions_nothing());
        return Ok(0);
    }
    // No setup or update writes the golden meanwhile.
    let _setup = super::setup::lock(&layout)?;
    let mut tool = super::diskimage::Hdiutil;
    let done = repair(&all, &mut tool, &layout.root.join("permissions-mnt"));
    for d in &done {
        println!("{}", d.line);
    }
    Ok(if done.iter().all(|d| d.ok) { 0 } else { 1 })
}

#[cfg(test)]
#[path = "permissions_tests.rs"]
mod tests;
