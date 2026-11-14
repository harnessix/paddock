//! Which route `paddock app run NAME` takes on macOS: Seatbelt on the Mac
//! itself, or paddock's own macOS guest VM. Pure, so the tests run on
//! Linux (`app::tests::backend_auto_cases`, `app::tests::route_from_bundle`).
//!
//! The bundle decides: an app that uses Apple's App Sandbox cannot run
//! inside Seatbelt, so it runs in the guest. Every other app with an app
//! profile runs under Seatbelt, which needs no golden image. Some apps
//! also refuse to work in a VM: ChatGPT waits only 1 second for an Apple
//! DeviceCheck token, and a VM needs about 1.5 seconds.

use crate::backend::seatbelt::{AppSandbox, SandboxSource};
use crate::profile::Profile;
use anyhow::{bail, Result};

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
    /// The backend name of the route, as `--backend` takes it and as
    /// `paddock app list --json` writes it in `route`.
    pub fn backend(self) -> &'static str {
        match self {
            MacRoute::Guest => crate::macvm::host::BACKEND,
            MacRoute::Seatbelt => crate::backend::seatbelt::NAME,
        }
    }
}

/// What the route choice knows about the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteFacts {
    /// The app has an `[app.macos]` profile. Without one (an app of the
    /// drag target), only the guest can run it.
    pub profile: bool,
    /// Whether the app uses Apple's App Sandbox, and where paddock
    /// learned it.
    pub sandbox: AppSandbox,
    /// An option of the guest only was given: `--instance`, `--new` or
    /// `--bench`.
    pub guest_option: Option<&'static str>,
}

/// The route and the reason for it, for the start line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteChoice {
    pub route: MacRoute,
    /// One line: which route runs and why. None for a Linux backend,
    /// which the Seatbelt route refuses by name.
    pub why: Option<String>,
}

/// The route that the app itself asks for, without `--backend`: the guest
/// for an App Sandbox app, an app without an app profile and a guest
/// option, else Seatbelt. The reason is part of the start line.
pub fn default_route(app_label: &str, f: &RouteFacts) -> (MacRoute, String) {
    let guest = format!("{app_label} runs in paddock's macOS guest");
    let seatbelt = format!("{app_label} runs under Seatbelt on this Mac");
    if !f.profile {
        return (
            MacRoute::Guest,
            format!("{guest}, because it has no app profile with [app.macos]"),
        );
    }
    if let Some(opt) = f.guest_option {
        return (
            MacRoute::Guest,
            format!("{guest}, because {opt} is an option of the guest"),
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
                "{guest}, because {read} uses Apple's App Sandbox, which cannot run inside Seatbelt"
            ),
        )
    } else {
        (
            MacRoute::Seatbelt,
            format!(
                "{seatbelt}, because {read} does not use Apple's App Sandbox. --backend macvm runs it in the macOS guest"
            ),
        )
    }
}

/// The route of an app on macOS. `golden` is the state of the golden
/// guest, None when this Mac has none.
///
/// No `--backend` and `--backend auto` take [`default_route`]. The guest
/// needs a sealed golden, and otherwise stops with the line that names
/// `paddock macvm setup`. `--backend macvm` and `--backend seatbelt` take
/// that route. Any other backend is a Linux one, and the Seatbelt route
/// refuses it by name.
pub fn mac_route(
    asked: Option<&str>,
    app_label: &str,
    golden: Option<crate::macvm::golden::State>,
    facts: &RouteFacts,
) -> Result<RouteChoice> {
    use crate::macvm::golden::State;
    use crate::macvm::host::{GOLDEN_SIZE, SETUP_MINUTES};
    use crate::macvm::text;
    let choice = |route, why: String| RouteChoice {
        route,
        why: Some(why),
    };
    match asked {
        Some(b) if b == crate::macvm::host::BACKEND => Ok(choice(
            MacRoute::Guest,
            format!("{app_label} runs in paddock's macOS guest, because --backend macvm asks for it"),
        )),
        Some(b) if b == crate::backend::seatbelt::NAME => Ok(choice(
            MacRoute::Seatbelt,
            format!("{app_label} runs under Seatbelt on this Mac, because --backend seatbelt asks for it"),
        )),
        None | Some("auto") => match default_route(app_label, facts) {
            (MacRoute::Seatbelt, why) => Ok(choice(MacRoute::Seatbelt, why)),
            (MacRoute::Guest, why) => match golden {
                Some(State::Sealed) => Ok(choice(MacRoute::Guest, why)),
                Some(_) => bail!(text::golden_unsealed()),
                None => bail!(text::no_golden(app_label, GOLDEN_SIZE, SETUP_MINUTES)),
            },
        },
        Some(_) => Ok(RouteChoice {
            route: MacRoute::Seatbelt,
            why: None,
        }),
    }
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

/// The route facts of an app on this Mac: the bundle that both routes
/// run (`[apps.NAME] bundle`, else the profile's `[app.macos] bundles`)
/// and the entitlements of its binary. The profile's `app_sandbox` is
/// the fallback when the bundle cannot be read.
#[cfg(target_os = "macos")]
pub fn facts_on_this_mac(
    env: &crate::env::HostEnv,
    name: &str,
    profile: Option<&Profile>,
    cfg: Option<&crate::manifest::AppCfg>,
    guest: &crate::macvm::host_record::GuestOptions,
) -> RouteFacts {
    use crate::macvm::host_app;
    let mac = profile
        .and_then(|p| p.app.as_ref())
        .and_then(|a| a.macos.as_ref());
    let bundle = host_app::find_bundle(
        std::path::Path::new(host_app::SYSTEM_ROOT),
        env,
        name,
        profile,
        cfg,
    );
    RouteFacts {
        profile: mac.is_some(),
        sandbox: crate::backend::seatbelt::app_sandbox_of(
            bundle,
            mac.is_some_and(|m| m.app_sandbox),
            crate::backend::seatbelt::entitlements,
        ),
        guest_option: guest_option(guest),
    }
}

/// `paddock app run NAME` on macOS: the route of [`mac_route`], with its
/// reason as the first line.
#[cfg(target_os = "macos")]
pub fn run_macos(env: &crate::env::HostEnv, o: &super::AppOptions) -> Result<i32> {
    let profile = super::app_profile(env, &o.name).ok();
    let label = profile
        .as_ref()
        .map(app_label)
        .unwrap_or_else(|| o.name.clone());
    let cfg = crate::manifest::Manifest::load(env, &env.home.join(".paddock-no-project"))
        .ok()
        .and_then(|m| m.merged.apps.get(&o.name).cloned());
    let facts = facts_on_this_mac(env, &o.name, profile.as_ref(), cfg.as_ref(), &o.guest);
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
        MacRoute::Guest => {
            let note = profile
                .as_ref()
                .and_then(|p| p.app.as_ref())
                .and_then(|a| a.macos.as_ref())
                .and_then(|m| m.guest_note.as_deref());
            if let Some(n) = note {
                eprintln!("paddock: note: {n}");
            }
            crate::macvm::host::run_app(env, o)
        }
        MacRoute::Seatbelt => {
            if profile.is_none() {
                super::app_profile(env, &o.name)?;
            }
            crate::backend::seatbelt::run_app(env, o)
        }
    }
}
