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
    assert!(c.why.unwrap().contains("no app profile"));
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

    // The ChatGPT profile: App Sandbox only as the fallback, and the
    // DeviceCheck note of the guest.
    let p = crate::profile::builtin("chatgpt-desktop").unwrap();
    let mac = p.app.unwrap().macos.unwrap();
    assert!(mac.app_sandbox);
    let note = mac.guest_note.unwrap();
    assert!(note.contains("DeviceCheck"), "{note}");
    assert!(!note.contains('\n'));
}
