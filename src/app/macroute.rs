//! Which route `paddock app run NAME` takes on macOS: Seatbelt on the Mac
//! itself, or paddock's own macOS guest VM. Pure, so the tests run on
//! Linux (`app::tests::backend_auto_cases`, `app::tests::route_from_bundle`,
//! `app::tests::routes_*`).
//!
//! In order:
//! 1. `--backend macvm` or `--backend seatbelt` for one start.
//! 2. The choice of the user, `[apps.NAME] backend` (`paddock app backend`).
//! 3. The bundle: an app that uses Apple's App Sandbox cannot run inside
//!    Seatbelt, so it runs in the guest. Every other app runs under
//!    Seatbelt, which needs no golden image.
//!
//! A route that the profile locks (`[[app.macos.unavailable]]`) is never
//! taken: paddock refuses it with the reason and the issue. ChatGPT locks
//! the guest, because it waits only 1 second for an Apple DeviceCheck
//! token, and a VM needs about 1.5 seconds.

use crate::backend::seatbelt::{AppSandbox, SandboxSource};
use crate::profile::{Profile, Unavailable};
use anyhow::{bail, Result};
use serde::Serialize;

/// The state of an app under Seatbelt, for `paddock app status`, `list`
/// and `stop`.
#[path = "sbxstate.rs"]
pub mod sbxstate;

/// Which route `paddock app run NAME` takes on macOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacRoute {
    /// paddock's own macOS guest VM, where the app runs under Apple's
    /// own sandbox and each of its windows is a host window.
    Guest,
    /// Seatbelt (`sandbox-exec`) on the Mac itself.
    Seatbelt,
}

impl MacRoute {
    /// Both routes, in the order of `routes` in the JSON outputs.
    pub const ALL: [MacRoute; 2] = [MacRoute::Seatbelt, MacRoute::Guest];

    /// The backend name of the route, as `--backend` takes it and as the
    /// JSON outputs write it.
    pub fn backend(self) -> &'static str {
        match self {
            MacRoute::Guest => crate::macvm::host::BACKEND,
            MacRoute::Seatbelt => crate::backend::seatbelt::NAME,
        }
    }

    /// The route of a backend name.
    pub fn parse(name: &str) -> Option<MacRoute> {
        MacRoute::ALL.into_iter().find(|r| r.backend() == name)
    }

    fn other(self) -> MacRoute {
        match self {
            MacRoute::Guest => MacRoute::Seatbelt,
            MacRoute::Seatbelt => MacRoute::Guest,
        }
    }

    /// "runs under Seatbelt on this Mac" or "runs in paddock's macOS guest".
    fn runs(self, label: &str) -> String {
        match self {
            MacRoute::Guest => format!("{label} runs in paddock's macOS guest"),
            MacRoute::Seatbelt => format!("{label} runs under Seatbelt on this Mac"),
        }
    }
}

/// What the route choice knows about the app.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RouteFacts {
    /// paddock has a bundle to run under Seatbelt: an app profile with
    /// `[app.macos]`, or `[apps.NAME] bundle` of `paddock app add`.
    pub profile: bool,
    /// Whether the app uses Apple's App Sandbox, and where paddock
    /// learned it.
    pub sandbox: AppSandbox,
    /// An option of the guest only was given: `--instance`, `--new` or
    /// `--bench`.
    pub guest_option: Option<&'static str>,
    /// `CFBundleShortVersionString` of the bundle, when paddock read it.
    pub version: Option<String>,
    /// `[[app.macos.unavailable]]` of the profile.
    pub locks: Vec<Unavailable>,
    /// `[apps.NAME] backend`: the route that the user chose.
    pub saved: Option<String>,
}

/// The route and the reason for it, for the start line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteChoice {
    pub route: MacRoute,
    /// One line: which route runs and why. None for a Linux backend,
    /// which the Seatbelt route refuses by name.
    pub why: Option<String>,
}

/// One route of an app, as the JSON outputs give it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RouteInfo {
    /// `seatbelt` or `macvm`.
    pub backend: &'static str,
    /// paddock can start the app on this route.
    pub available: bool,
    /// The route that paddock picks without a choice of the user.
    pub default: bool,
    /// Why the route is not available. None when it is.
    pub reason: Option<String>,
    /// The link of the bug report of a locked route.
    pub issue: Option<String>,
}

/// The routes of an app: `backend`, `backend_saved` and `routes` of
/// `paddock app list --json`, `app status --json` and `app add --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Routes {
    /// The route that the next start without `--backend` uses.
    pub backend: &'static str,
    /// True when `backend` is the choice of the user.
    pub backend_saved: bool,
    pub routes: Vec<RouteInfo>,
}

impl Routes {
    fn info(&self, r: MacRoute) -> &RouteInfo {
        self.routes
            .iter()
            .find(|i| i.backend == r.backend())
            .expect("both routes are listed")
    }
}

/// Whether `version` is in `range`, a comma list of conditions such as
/// `>=1.2, <2`. Versions compare by their numeric parts. A condition that
/// cannot be read counts as true, so a broken range keeps the lock.
pub fn version_in(range: &str, version: &str) -> bool {
    fn parts(v: &str) -> Vec<u64> {
        v.trim()
            .split(['.', '-', ' '])
            .map(|p| {
                p.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse()
                    .unwrap_or(0)
            })
            .collect()
    }
    fn cmp(a: &[u64], b: &[u64]) -> std::cmp::Ordering {
        let n = a.len().max(b.len());
        (0..n)
            .map(|i| a.get(i).unwrap_or(&0).cmp(b.get(i).unwrap_or(&0)))
            .find(|o| o.is_ne())
            .unwrap_or(std::cmp::Ordering::Equal)
    }
    let v = parts(version);
    range.split(',').all(|cond| {
        let c = cond.trim();
        let (op, rest) = ["<=", ">=", "==", "<", ">", "="]
            .iter()
            .find_map(|op| c.strip_prefix(op).map(|r| (*op, r)))
            .unwrap_or(("=", c));
        if rest.trim().is_empty() {
            return true;
        }
        let o = cmp(&v, &parts(rest));
        match op {
            "<" => o.is_lt(),
            "<=" => o.is_le(),
            ">" => o.is_gt(),
            ">=" => o.is_ge(),
            _ => o.is_eq(),
        }
    })
}

/// The lock of a route for this app version, when there is one.
fn lock_of(r: MacRoute, f: &RouteFacts) -> Option<&Unavailable> {
    f.locks.iter().find(|l| {
        l.backend == r.backend()
            && match (&l.app_versions, &f.version) {
                (None, _) | (Some(_), None) => true,
                (Some(range), Some(v)) => version_in(range, v),
            }
    })
}

/// Why paddock picks a route by itself: the bundle, the profile fallback,
/// a guest option.
fn default_why(label: &str, f: &RouteFacts) -> (MacRoute, String) {
    if !f.profile {
        return (
            MacRoute::Guest,
            format!(
                "{}, because paddock has no app bundle of it to run under Seatbelt",
                MacRoute::Guest.runs(label)
            ),
        );
    }
    if let Some(opt) = f.guest_option {
        return (
            MacRoute::Guest,
            format!(
                "{}, because {opt} is an option of the guest",
                MacRoute::Guest.runs(label)
            ),
        );
    }
    let read = match &f.sandbox.from {
        SandboxSource::Bundle(b) => format!("its bundle {}", b.display()),
        SandboxSource::Profile { reason } => {
            format!("its profile (paddock cannot read the entitlements of the bundle: {reason})")
        }
    };
    if f.sandbox.on {
        (
            MacRoute::Guest,
            format!(
                "{}, because {read} uses Apple's App Sandbox, which cannot run inside Seatbelt",
                MacRoute::Guest.runs(label)
            ),
        )
    } else {
        (
            MacRoute::Seatbelt,
            format!(
                "{}, because {read} does not use Apple's App Sandbox",
                MacRoute::Seatbelt.runs(label)
            ),
        )
    }
}

/// Why a route is not available, and its issue: a lock of the profile,
/// App Sandbox or no bundle for Seatbelt.
fn unavailable(label: &str, r: MacRoute, f: &RouteFacts) -> Option<(String, Option<String>)> {
    if let Some(l) = lock_of(r, f) {
        return Some((l.reason.clone(), l.issue.clone()));
    }
    if r == MacRoute::Seatbelt {
        if !f.profile {
            return Some((
                format!("paddock has no app bundle of {label} to run under Seatbelt"),
                None,
            ));
        }
        if f.sandbox.on {
            return Some((
                format!(
                    "{label} uses Apple's App Sandbox, which cannot run inside Seatbelt (it stops with forbidden-sandbox-reinit)"
                ),
                None,
            ));
        }
    }
    None
}

/// The routes of an app, and the one that the next start without
/// `--backend` takes: the choice of the user when it is available, else
/// the default. The default is the route of the bundle, or the other
/// route when that one is locked.
pub fn routes(label: &str, f: &RouteFacts) -> Routes {
    let (natural, _) = default_why(label, f);
    let ok = |r| unavailable(label, r, f).is_none();
    let default = if ok(natural) || !ok(natural.other()) {
        natural
    } else {
        natural.other()
    };
    let saved = f
        .saved
        .as_deref()
        .and_then(MacRoute::parse)
        .filter(|r| ok(*r) && f.guest_option.is_none());
    let list = MacRoute::ALL
        .into_iter()
        .map(|r| {
            let no = unavailable(label, r, f);
            RouteInfo {
                backend: r.backend(),
                available: no.is_none(),
                default: r == default,
                issue: no.as_ref().and_then(|(_, i)| i.clone()),
                reason: no.map(|(why, _)| why),
            }
        })
        .collect();
    Routes {
        backend: saved.unwrap_or(default).backend(),
        backend_saved: saved.is_some(),
        routes: list,
    }
}

/// The refusal of a route that is not available, with the other route
/// when that one is available.
fn refusal(label: &str, r: MacRoute, all: &Routes) -> String {
    let info = all.info(r);
    let mut s = format!(
        "{label} cannot run on the {} route: {}",
        r.backend(),
        info.reason.as_deref().unwrap_or("it is not available")
    );
    if let Some(i) = &info.issue {
        s.push_str(&format!(" ({i})"));
    }
    if all.info(r.other()).available {
        s.push_str(&format!(". It runs with --backend {}", r.other().backend()));
    }
    s
}

/// The route of an app on macOS. `golden` is the state of the golden
/// guest, None when this Mac has none.
///
/// `--backend macvm` and `--backend seatbelt` take that route, the saved
/// choice comes next, then the default of [`routes`]. A route that is not
/// available is refused with its reason and issue. The guest needs a
/// sealed golden only when paddock picks it by itself: `--backend macvm`
/// prints the setup line on its own. Any other backend is a Linux one, and
/// the Seatbelt route refuses it by name.
pub fn mac_route(
    asked: Option<&str>,
    app_label: &str,
    golden: Option<crate::macvm::golden::State>,
    facts: &RouteFacts,
) -> Result<RouteChoice> {
    use crate::macvm::golden::State;
    use crate::macvm::host::{GOLDEN_SIZE, SETUP_MINUTES};
    use crate::macvm::text;
    let all = routes(app_label, facts);
    let check = |r: MacRoute, why: String| -> Result<RouteChoice> {
        if !all.info(r).available {
            bail!(refusal(app_label, r, &all));
        }
        Ok(RouteChoice {
            route: r,
            why: Some(why),
        })
    };
    if let Some(r) = asked.and_then(MacRoute::parse) {
        // Asked for by name: only a lock refuses it here. The Seatbelt
        // route refuses an App Sandbox app itself, after it read the
        // signature again (app_sandbox_message).
        if lock_of(r, facts).is_some() {
            bail!(refusal(app_label, r, &all));
        }
        return Ok(RouteChoice {
            route: r,
            why: Some(format!(
                "{}, because --backend {} asks for it",
                r.runs(app_label),
                r.backend()
            )),
        });
    }
    if !matches!(asked, None | Some("auto")) {
        return Ok(RouteChoice {
            route: MacRoute::Seatbelt,
            why: None,
        });
    }
    let (natural, natural_why) = default_why(app_label, facts);
    // A guest option needs the guest, whatever the default is.
    let r = if facts.guest_option.is_some() {
        MacRoute::Guest
    } else {
        MacRoute::parse(all.backend).expect("a route name")
    };
    let other = r.other();
    let why = if all.backend_saved {
        format!(
            "{}, because you chose it (paddock app backend NAME auto goes back to the default)",
            r.runs(app_label)
        )
    } else {
        let mut why = if natural == r {
            natural_why
        } else {
            format!(
                "{}, because the {} route does not work: {}",
                r.runs(app_label),
                natural.backend(),
                all.info(natural).reason.as_deref().unwrap_or("")
            )
        };
        if let Some(saved) = facts.saved.as_deref() {
            why.push_str(&format!(
                ". Your choice {saved} ([apps.NAME] backend) is not available"
            ));
        }
        if all.info(other).available && facts.guest_option.is_none() {
            why.push_str(&format!(". --backend {} runs it there", other.backend()));
        }
        why
    };
    let choice = check(r, why)?;
    if r == MacRoute::Guest {
        match golden {
            Some(State::Sealed) => {}
            Some(_) => bail!(text::golden_unsealed()),
            None => bail!(text::no_golden(app_label, GOLDEN_SIZE, SETUP_MINUTES)),
        }
    }
    Ok(choice)
}

/// The name of an app for a user line: its `display_name`, else the
/// profile name.
pub fn app_label(profile: &Profile) -> String {
    profile
        .app
        .as_ref()
        .map(|a| a.display_name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| profile.name.clone())
}

/// The guest option of an app start, when one was given.
pub fn guest_option(g: &crate::macvm::host_record::GuestOptions) -> Option<&'static str> {
    if g.instance.is_some() {
        Some("--instance")
    } else if g.new_instance {
        Some("--new")
    } else if g.bench {
        Some("--bench")
    } else {
        None
    }
}

/// The route facts of an app: the bundle that both routes run
/// (`[apps.NAME] bundle`, else the profile's `[app.macos] bundles`, looked
/// up under `root`), the entitlements of its binary through `read`
/// (`codesign` on a Mac), its version, the locks of the profile and the
/// choice of the user. The profile's `app_sandbox` is the fallback when
/// the bundle cannot be read.
pub fn facts_of(
    root: &std::path::Path,
    env: &crate::env::HostEnv,
    name: &str,
    profile: Option<&Profile>,
    cfg: Option<&crate::manifest::AppCfg>,
    read: &dyn Fn(&std::path::Path) -> Result<String>,
) -> RouteFacts {
    let mac = profile
        .and_then(|p| p.app.as_ref())
        .and_then(|a| a.macos.as_ref());
    let bundle = crate::macvm::host_app::find_bundle(root, env, name, profile, cfg);
    let version = bundle.as_ref().ok().and_then(|b| {
        let x = crate::backend::seatbelt::plist_xml(
            &std::fs::read(b.join("Contents/Info.plist")).ok()?,
        )?;
        crate::backend::seatbelt::plist_string(&x, "CFBundleShortVersionString")
    });
    RouteFacts {
        profile: mac.is_some() || cfg.is_some_and(|c| c.bundle.is_some()),
        sandbox: crate::backend::seatbelt::app_sandbox_of(
            bundle,
            mac.is_some_and(|m| m.app_sandbox),
            read,
        ),
        guest_option: None,
        version,
        locks: mac.map(|m| m.unavailable.clone()).unwrap_or_default(),
        saved: cfg.and_then(|c| c.backend.clone()),
    }
}

/// The `codesign` reader of this system: [`crate::backend::seatbelt::entitlements`]
/// on a Mac, an error elsewhere (so the profile flag answers).
pub fn system_reader(exe: &std::path::Path) -> Result<String> {
    #[cfg(target_os = "macos")]
    return crate::backend::seatbelt::entitlements(exe);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = exe;
        bail!("codesign runs only on macOS")
    }
}

/// The app profile of `name` on macOS: the built-in or user profile, else
/// a profile made from `[apps.NAME] bundle` of `paddock app add`, so that
/// an added app runs under Seatbelt too.
pub fn mac_profile(
    env: &crate::env::HostEnv,
    name: &str,
    cfg: Option<&crate::manifest::AppCfg>,
) -> Result<Profile> {
    match super::app_profile(env, name) {
        Ok(p) => Ok(p),
        Err(e) => {
            let Some(bundle) = cfg.and_then(|c| c.bundle.as_deref()) else {
                return Err(e);
            };
            let path = env.expand(bundle, &env.home);
            let display = crate::macvm::appcopy::read(&path)
                .map(|b| b.display_name)
                .unwrap_or_else(|_| name.to_string());
            added_profile(name, &display, &path.display().to_string())
        }
    }
}

/// The app profile of an added bundle.
pub fn added_profile(name: &str, display: &str, bundle: &str) -> Result<Profile> {
    #[derive(Serialize)]
    struct Mac<'a> {
        bundles: [&'a str; 1],
    }
    #[derive(Serialize)]
    struct App<'a> {
        display_name: &'a str,
        macos: Mac<'a>,
    }
    #[derive(Serialize)]
    struct Doc<'a> {
        name: &'a str,
        description: String,
        app: App<'a>,
    }
    let doc = toml::to_string(&Doc {
        name,
        description: format!("{display}, added with paddock app add"),
        app: App {
            display_name: display,
            macos: Mac { bundles: [bundle] },
        },
    })?;
    Ok(toml::from_str(&doc)?)
}

/// The user configuration of `[apps.NAME]`.
pub fn app_cfg(env: &crate::env::HostEnv, name: &str) -> Option<crate::manifest::AppCfg> {
    crate::manifest::Manifest::load(env, &env.home.join(".paddock-no-project"))
        .ok()
        .and_then(|m| m.merged.apps.get(name).cloned())
}

/// The label and the route facts of an app on this Mac.
pub fn facts_on_this_mac(env: &crate::env::HostEnv, name: &str) -> (String, RouteFacts) {
    let cfg = app_cfg(env, name);
    let profile = mac_profile(env, name, cfg.as_ref()).ok();
    let label = profile
        .as_ref()
        .map(app_label)
        .unwrap_or_else(|| name.to_string());
    let facts = facts_of(
        std::path::Path::new(crate::macvm::host_app::SYSTEM_ROOT),
        env,
        name,
        profile.as_ref(),
        cfg.as_ref(),
        &system_reader,
    );
    (label, facts)
}

/// The routes of an app on this Mac, for the JSON outputs.
pub fn routes_on_this_mac(env: &crate::env::HostEnv, name: &str) -> Routes {
    let (label, facts) = facts_on_this_mac(env, name);
    routes(&label, &facts)
}

/// `paddock app run NAME` on macOS: the route of [`mac_route`], with its
/// reason as the first line.
#[cfg(target_os = "macos")]
pub fn run_macos(env: &crate::env::HostEnv, o: &super::AppOptions) -> Result<i32> {
    let cfg = app_cfg(env, &o.name);
    let profile = mac_profile(env, &o.name, cfg.as_ref()).ok();
    let label = profile
        .as_ref()
        .map(app_label)
        .unwrap_or_else(|| o.name.clone());
    let mut facts = facts_of(
        std::path::Path::new(crate::macvm::host_app::SYSTEM_ROOT),
        env,
        &o.name,
        profile.as_ref(),
        cfg.as_ref(),
        &system_reader,
    );
    facts.guest_option = guest_option(&o.guest);
    let golden = crate::macvm::layout::Layout::new(env)
        .golden
        .read_manifest()
        .ok()
        .flatten()
        .map(|m| m.state);
    let choice = mac_route(o.backend.as_deref(), &label, golden, &facts)?;
    if let Some(why) = &choice.why {
        eprintln!("paddock: {why}");
    }
    match choice.route {
        MacRoute::Guest => crate::macvm::host::run_app(env, o),
        MacRoute::Seatbelt => crate::backend::seatbelt::run_app(env, o),
    }
}
