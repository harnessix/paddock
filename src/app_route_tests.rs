//! The route of a Mac app: from its bundle, its profile and the choice.

use super::*;

/// The route facts of an app whose bundle uses App Sandbox.
fn sandboxed_app() -> RouteFacts {
    RouteFacts {
        profile: true,
        sandbox: crate::backend::seatbelt::AppSandbox {
            on: true,
            from: crate::backend::seatbelt::SandboxSource::Bundle(
                "/Applications/ChatGPT.app".into(),
            ),
        },
        guest_option: None,
        ..Default::default()
    }
}

/// `--backend auto` on macOS picks the guest for an App Sandbox app once
/// the golden is sealed, and `--backend seatbelt` keeps Seatbelt.
#[test]
fn backend_auto_cases() {
    use crate::macvm::golden::State;
    let sb = sandboxed_app();
    // No golden: the refusal that names the one-time setup and its
    // command.
    let e = mac_route(None, "ChatGPT", None, &sb)
        .unwrap_err()
        .to_string();
    assert!(e.contains("paddock macvm setup"), "{e}");
    assert!(e.contains("ChatGPT runs in paddock's macOS guest"), "{e}");
    assert!(
        e.contains("15 GB download") && e.contains("25 GB on disk"),
        "{e}"
    );
    assert!(e.contains("30 minutes"), "{e}");
    assert_eq!(
        mac_route(Some("auto"), "ChatGPT", None, &sb)
            .unwrap_err()
            .to_string(),
        e
    );

    // A golden that is not sealed: the setup stopped half way.
    for half in State::ALL.into_iter().filter(|s| *s != State::Sealed) {
        let e = mac_route(None, "ChatGPT", Some(half), &sb)
            .unwrap_err()
            .to_string();
        assert!(e.contains("did not finish"), "{half:?}: {e}");
        assert!(e.contains("paddock macvm setup"), "{half:?}: {e}");
    }

    // Sealed: the guest, with and without the flag.
    for asked in [None, Some("auto"), Some("macvm")] {
        assert_eq!(
            mac_route(asked, "ChatGPT", Some(State::Sealed), &sb)
                .unwrap()
                .route,
            MacRoute::Guest,
            "{asked:?}"
        );
    }
    // --backend macvm does not need a sealed golden here: the route
    // itself prints the setup line.
    assert_eq!(
        mac_route(Some("macvm"), "ChatGPT", None, &sb)
            .unwrap()
            .route,
        MacRoute::Guest
    );

    // --backend seatbelt stays on Seatbelt whatever the golden is.
    for golden in [None, Some(State::Sealed)] {
        assert_eq!(
            mac_route(Some("seatbelt"), "ChatGPT", golden, &sb)
                .unwrap()
                .route,
            MacRoute::Seatbelt
        );
    }
    // A Linux backend goes to the Seatbelt route, which refuses it by name.
    for b in ["bwrap", "docker", "podman", "srt"] {
        assert_eq!(
            mac_route(Some(b), "ChatGPT", Some(State::Sealed), &sb)
                .unwrap()
                .route,
            MacRoute::Seatbelt,
            "{b}"
        );
    }

    // The label of the refusal comes from the profile's display name.
    let p = crate::profile::builtin("chatgpt-desktop").unwrap();
    assert_eq!(app_label(&p), "ChatGPT");
    let vscode = crate::profile::builtin("vscode").unwrap();
    assert_eq!(app_label(&vscode), "Visual Studio Code");
}

/// A fake app bundle under `dir`: `Info.plist` names the binary, and the
/// binary holds the entitlements XML that the fake `codesign` reads.
fn fake_bundle(dir: &std::path::Path, name: &str, app_sandbox: bool) -> PathBuf {
    let b = dir.join(format!("{name}.app"));
    std::fs::create_dir_all(b.join("Contents/MacOS")).unwrap();
    std::fs::write(
        b.join("Contents/Info.plist"),
        format!("<plist><dict><key>CFBundleExecutable</key><string>{name}</string></dict></plist>"),
    )
    .unwrap();
    let flag = if app_sandbox { "<true/>" } else { "<false/>" };
    std::fs::write(
        b.join("Contents/MacOS").join(name),
        format!("<plist><dict><key>com.apple.security.app-sandbox</key>{flag}<key>com.apple.security.cs.allow-jit</key><true/></dict></plist>"),
    )
    .unwrap();
    b
}

/// The fake `codesign`: the entitlements are the content of the binary.
fn fake_codesign(exe: &std::path::Path) -> anyhow::Result<String> {
    Ok(std::fs::read_to_string(exe)?)
}

/// The bundle decides the route of a start without `--backend`, and the
/// profile flag answers only when the bundle cannot be read.
#[test]
fn route_from_bundle() {
    use crate::backend::seatbelt::{app_sandbox_of, SandboxSource};
    use crate::macvm::golden::State;
    let t = tempfile::tempdir().unwrap();
    let plain = fake_bundle(t.path(), "ChatGPT", false);
    let boxed = fake_bundle(&t.path().join("old"), "ChatGPT", true);
    let facts = |bundle: anyhow::Result<PathBuf>, flag: bool| RouteFacts {
        profile: true,
        sandbox: app_sandbox_of(bundle, flag, fake_codesign),
        guest_option: None,
        ..Default::default()
    };

    // No App Sandbox in the bundle: Seatbelt, even when the profile flag
    // says App Sandbox, and with no golden at all.
    let f = facts(Ok(plain.clone()), true);
    assert!(!f.sandbox.on);
    assert_eq!(f.sandbox.from, SandboxSource::Bundle(plain.clone()));
    for golden in [None, Some(State::Sealed), Some(State::ALL[0])] {
        for asked in [None, Some("auto")] {
            let c = mac_route(asked, "ChatGPT", golden, &f).unwrap();
            assert_eq!(c.route, MacRoute::Seatbelt, "{asked:?} {golden:?}");
            let why = c.why.unwrap();
            assert!(why.starts_with("ChatGPT runs under Seatbelt"), "{why}");
            assert!(why.contains("does not use Apple's App Sandbox"), "{why}");
            assert!(why.contains(&plain.display().to_string()), "{why}");
            assert!(why.contains("--backend macvm"), "{why}");
        }
    }
    // --backend macvm still runs it in the guest, and says so.
    let c = mac_route(Some("macvm"), "ChatGPT", None, &f).unwrap();
    assert_eq!(c.route, MacRoute::Guest);
    assert!(c.why.unwrap().contains("--backend macvm asks for it"));
    let c = mac_route(Some("seatbelt"), "ChatGPT", None, &f).unwrap();
    assert_eq!(c.route, MacRoute::Seatbelt);
    assert!(c.why.unwrap().contains("--backend seatbelt asks for it"));

    // App Sandbox in the bundle: the guest, even when the profile flag is
    // off, and the golden is needed.
    let f = facts(Ok(boxed.clone()), false);
    assert!(f.sandbox.on);
    let c = mac_route(None, "ChatGPT", Some(State::Sealed), &f).unwrap();
    assert_eq!(c.route, MacRoute::Guest);
    let why = c.why.unwrap();
    assert!(
        why.starts_with("ChatGPT runs in paddock's macOS guest"),
        "{why}"
    );
    assert!(why.contains("uses Apple's App Sandbox"), "{why}");
    assert!(why.contains("cannot run inside Seatbelt"), "{why}");
    let e = mac_route(None, "ChatGPT", None, &f)
        .unwrap_err()
        .to_string();
    assert!(e.contains("paddock macvm setup"), "{e}");

    // The bundle cannot be read: the profile flag answers, and the line
    // says why paddock fell back to it.
    std::fs::create_dir_all(t.path().join("Empty.app/Contents")).unwrap();
    let empty = t.path().join("Empty.app");
    let unreadable: [(&dyn Fn() -> anyhow::Result<PathBuf>, &str); 2] = [
        (
            &|| anyhow::bail!("ChatGPT is not installed"),
            "not installed",
        ),
        // A bundle without a binary.
        (&|| Ok(empty.clone()), "Empty.app"),
    ];
    for (bundle, missing) in unreadable {
        let on = facts(bundle(), true);
        assert!(on.sandbox.on);
        assert!(matches!(on.sandbox.from, SandboxSource::Profile { .. }));
        let c = mac_route(None, "ChatGPT", Some(State::Sealed), &on).unwrap();
        assert_eq!(c.route, MacRoute::Guest);
        let why = c.why.unwrap();
        assert!(why.contains("its profile"), "{why}");
        assert!(why.contains(missing), "{why}");
        let off = facts(bundle(), false);
        assert!(!off.sandbox.on);
        let c = mac_route(None, "ChatGPT", None, &off).unwrap();
        assert_eq!(c.route, MacRoute::Seatbelt);
        assert!(c.why.unwrap().contains("its profile"));
    }
    // codesign itself fails: the profile flag answers too.
    let failing = app_sandbox_of(Ok(plain.clone()), true, |_| {
        anyhow::bail!("cannot run codesign")
    });
    assert!(failing.on);
    assert_eq!(
        failing.from,
        SandboxSource::Profile {
            reason: "cannot run codesign".into()
        }
    );
    // An unsigned binary has no entitlements: no App Sandbox.
    assert!(!app_sandbox_of(Ok(plain.clone()), true, |_| Ok(String::new())).on);

    // An app without an app profile (the drag target) and a guest option
    // keep the guest whatever the bundle says.
    let mut f = facts(Ok(plain.clone()), false);
    f.profile = false;
    let c = mac_route(None, "Notes", Some(State::Sealed), &f).unwrap();
    assert_eq!(c.route, MacRoute::Guest);
    assert!(c.why.unwrap().contains("no app bundle of it"));
    let mut f = facts(Ok(plain.clone()), false);
    for (g, opt) in [
        (
            crate::macvm::host_record::GuestOptions {
                instance: Some(2),
                ..Default::default()
            },
            "--instance",
        ),
        (
            crate::macvm::host_record::GuestOptions {
                new_instance: true,
                ..Default::default()
            },
            "--new",
        ),
        (
            crate::macvm::host_record::GuestOptions {
                bench: true,
                ..Default::default()
            },
            "--bench",
        ),
    ] {
        f.guest_option = guest_option(&g);
        let c = mac_route(None, "ChatGPT", Some(State::Sealed), &f).unwrap();
        assert_eq!(c.route, MacRoute::Guest, "{opt}");
        assert!(c.why.unwrap().contains(opt));
    }
    assert_eq!(guest_option(&Default::default()), None);

    // A Linux backend gets no route line: the Seatbelt route refuses it.
    assert_eq!(
        mac_route(Some("bwrap"), "ChatGPT", None, &f).unwrap().why,
        None
    );
    assert_eq!(MacRoute::Guest.backend(), "macvm");
    assert_eq!(MacRoute::Seatbelt.backend(), "seatbelt");

    // The ChatGPT profile: App Sandbox only as the fallback, and the lock
    // of the guest with the DeviceCheck reason.
    let p = crate::profile::builtin("chatgpt-desktop").unwrap();
    let mac = p.app.unwrap().macos.unwrap();
    assert!(mac.app_sandbox);
    assert_eq!(mac.unavailable.len(), 1);
    let lock = &mac.unavailable[0];
    assert_eq!(lock.backend, "macvm");
    assert!(lock.reason.contains("DeviceCheck"), "{}", lock.reason);
    assert_eq!(
        lock.issue.as_deref(),
        Some("https://github.com/openai/codex/issues/56551")
    );
    assert_eq!(lock.app_versions, None);
}

/// The lock of the guest, as in the ChatGPT profile.
fn guest_lock(versions: Option<&str>) -> crate::profile::Unavailable {
    crate::profile::Unavailable {
        backend: "macvm".into(),
        reason: "ChatGPT waits only 1 second for an Apple DeviceCheck token".into(),
        issue: Some("https://github.com/openai/codex/issues/56551".into()),
        app_versions: versions.map(str::to_string),
    }
}

/// A Seatbelt app without App Sandbox, read from its bundle.
fn plain_app() -> RouteFacts {
    RouteFacts {
        profile: true,
        sandbox: crate::backend::seatbelt::AppSandbox {
            on: false,
            from: crate::backend::seatbelt::SandboxSource::Bundle(
                "/Applications/ChatGPT.app".into(),
            ),
        },
        ..Default::default()
    }
}

/// A locked route is refused with its reason and issue, also when asked
/// for, and never becomes the default.
#[test]
fn routes_refuse_a_locked_route() {
    use crate::macvm::golden::State;
    let mut f = plain_app();
    f.locks = vec![guest_lock(None)];
    let r = routes("ChatGPT", &f);
    assert_eq!(r.backend, "seatbelt");
    assert!(!r.backend_saved);
    assert_eq!(r.routes.len(), 2);
    let guest = &r.routes[1];
    assert_eq!(guest.backend, "macvm");
    assert!(!guest.available && !guest.default);
    assert!(guest.reason.as_deref().unwrap().contains("DeviceCheck"));
    assert!(guest.issue.as_deref().unwrap().contains("56551"));
    assert!(r.routes[0].available && r.routes[0].default);
    assert_eq!(r.routes[0].reason, None);

    let e = mac_route(Some("macvm"), "ChatGPT", Some(State::Sealed), &f)
        .unwrap_err()
        .to_string();
    assert!(
        e.starts_with("ChatGPT cannot run on the macvm route: ChatGPT waits"),
        "{e}"
    );
    assert!(
        e.contains("(https://github.com/openai/codex/issues/56551)"),
        "{e}"
    );
    assert!(e.contains("It runs with --backend seatbelt"), "{e}");
    // The start line does not offer the locked route.
    let c = mac_route(None, "ChatGPT", None, &f).unwrap();
    assert_eq!(c.route, MacRoute::Seatbelt);
    assert!(!c.why.unwrap().contains("--backend macvm"));
    // A guest option needs the guest: refused too.
    f.guest_option = Some("--instance");
    assert!(mac_route(None, "ChatGPT", Some(State::Sealed), &f).is_err());

    // An App Sandbox app whose guest is locked: no route at all.
    let mut f = sandboxed_app();
    f.locks = vec![guest_lock(None)];
    let r = routes("ChatGPT", &f);
    assert!(r.routes.iter().all(|i| !i.available));
    assert!(r.routes[0]
        .reason
        .as_deref()
        .unwrap()
        .contains("App Sandbox"));
    let e = mac_route(None, "ChatGPT", Some(State::Sealed), &f)
        .unwrap_err()
        .to_string();
    assert!(e.contains("DeviceCheck"), "{e}");
    assert!(!e.contains("It runs with"), "{e}");
    // --backend seatbelt goes on to the Seatbelt route, which refuses an
    // App Sandbox app with this line after it read the signature again.
    let c = mac_route(Some("seatbelt"), "ChatGPT", None, &f).unwrap();
    assert_eq!(c.route, MacRoute::Seatbelt);
    let e = crate::backend::seatbelt::app_sandbox_message("chatgpt-desktop");
    assert!(e.contains("forbidden-sandbox-reinit"), "{e}");
    assert!(e.contains("--backend macvm"), "{e}");

    // A lock of Seatbelt makes the guest the default of a plain app.
    let mut f = plain_app();
    f.locks = vec![crate::profile::Unavailable {
        backend: "seatbelt".into(),
        reason: "the app needs its own sandbox".into(),
        ..Default::default()
    }];
    let r = routes("Notes", &f);
    assert_eq!(r.backend, "macvm");
    assert!(r.routes[1].default && !r.routes[0].default);
    let c = mac_route(None, "Notes", Some(State::Sealed), &f).unwrap();
    assert_eq!(c.route, MacRoute::Guest);
    let why = c.why.unwrap();
    assert!(
        why.contains("the seatbelt route does not work: the app needs its own sandbox"),
        "{why}"
    );
}

/// A lock with `app_versions` holds only for those versions, and for a
/// bundle whose version paddock cannot read.
#[test]
fn routes_lock_only_the_listed_versions() {
    let mut f = plain_app();
    f.locks = vec![guest_lock(Some("<1.2026.200"))];
    let guest = |f: &RouteFacts| routes("ChatGPT", f).routes[1].available;
    f.version = Some("1.2026.120".into());
    assert!(!guest(&f));
    f.version = Some("1.2026.200".into());
    assert!(guest(&f));
    f.version = Some("1.2027.1".into());
    assert!(guest(&f));
    f.version = None;
    assert!(!guest(&f));

    assert!(version_in(">=1.2, <2", "1.10"));
    assert!(!version_in(">=1.2, <2", "1.1"));
    assert!(!version_in(">=1.2, <2", "2.0"));
    assert!(version_in("<=2", "2.0.0"));
    assert!(version_in("=1.5", "1.5.0"));
    assert!(version_in("1.5", "1.5"));
    assert!(!version_in(">1.5", "1.5"));
    assert!(version_in("<1.10", "1.9"));
    // A condition without a version keeps the lock.
    assert!(version_in("<", "9"));
}

/// The saved choice of the user wins over the default, while its route is
/// available; `--backend` wins over the choice for one start.
#[test]
fn routes_follow_the_saved_choice() {
    use crate::macvm::golden::State;
    let mut f = plain_app();
    f.saved = Some("macvm".into());
    let r = routes("Notes", &f);
    assert_eq!(r.backend, "macvm");
    assert!(r.backend_saved);
    // The default stays the route of the bundle.
    assert!(r.routes[0].default);
    let c = mac_route(None, "Notes", Some(State::Sealed), &f).unwrap();
    assert_eq!(c.route, MacRoute::Guest);
    assert!(c.why.unwrap().contains("because you chose it"));
    // The saved guest still needs the golden.
    assert!(mac_route(None, "Notes", None, &f).is_err());
    let c = mac_route(Some("seatbelt"), "Notes", None, &f).unwrap();
    assert_eq!(c.route, MacRoute::Seatbelt);

    // A saved route that is locked or cannot run does not count, and the
    // start line says so.
    f.locks = vec![guest_lock(None)];
    let r = routes("Notes", &f);
    assert_eq!(r.backend, "seatbelt");
    assert!(!r.backend_saved);
    let why = mac_route(None, "Notes", None, &f).unwrap().why.unwrap();
    assert!(why.contains("Your choice macvm"), "{why}");
    let mut f = sandboxed_app();
    f.saved = Some("seatbelt".into());
    assert_eq!(routes("Notes", &f).backend, "macvm");
    // A word that is no route counts as no choice.
    let mut f = plain_app();
    f.saved = Some("bwrap".into());
    assert!(!routes("Notes", &f).backend_saved);
}

/// An added bundle gets an app profile of its own, so that it runs
/// under Seatbelt.
#[test]
fn an_added_bundle_gets_a_profile() {
    let p = added_profile("notes", "Sample Notes", "/Applications/Sample Notes.app").unwrap();
    assert_eq!(p.name, "notes");
    assert_eq!(app_label(&p), "Sample Notes");
    let mac = p.app.unwrap().macos.unwrap();
    assert_eq!(
        mac.bundles,
        vec!["/Applications/Sample Notes.app".to_string()]
    );
    assert!(!mac.app_sandbox && mac.unavailable.is_empty());
    // Quotes in a name stay data.
    let q = added_profile("q", "A \"quoted\" app", "/Applications/Q.app").unwrap();
    assert_eq!(app_label(&q), "A \"quoted\" app");
}
