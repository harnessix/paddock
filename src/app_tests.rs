use super::*;

#[test]
fn notification_text_that_starts_with_a_dash_is_never_an_argument() {
    use std::os::unix::fs::PermissionsExt;
    let t = tempfile::tempdir().unwrap();
    // A fake notify-send that records any arguments it gets.
    let bin = t.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let record = t.path().join("argv.txt");
    let script = bin.join("notify-send");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >> '{}'\n",
            record.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut vars = std::collections::BTreeMap::new();
    vars.insert("PATH".to_string(), bin.display().to_string());
    let env = HostEnv::from_parts(t.path().join("home"), "demo".into(), 1000, 1000, vars);

    // A branch and a worktree path that a sandbox chose, and error text.
    let w = build::Worktree {
        repo: PathBuf::from("/home/demo/src/app"),
        path: PathBuf::from("/home/demo/.local/share/paddock/worktrees/--help"),
        branch: "--version".into(),
        base: "main".into(),
    };
    let n = worktree_note("-x", &w, 2, Some(1));
    assert_eq!(n.summary, "-x worked on branch --version");
    assert!(n.body.contains("worktrees/--help"), "{}", n.body);
    assert!(n.body.ends_with("log --version"), "{}", n.body);
    let keys: Vec<&str> = n.actions.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["merge", "remove"]);
    // A button for a worktree that paddock does not know changes nothing.
    let a = worktree_action(&env, &w.path, "remove");
    assert!(a.summary.contains("could not remove"), "{}", a.summary);
    let e = start_error_note("app", &anyhow::anyhow!("--icon=/home/demo/x"));
    assert_eq!(e.body, "--icon=/home/demo/x");

    // The text goes to the session bus as D-Bus strings, which are never
    // parsed as options. Without a bus there is no notification, and no
    // fallback to a process.
    desktop_notice(&env, &n);
    desktop_notice(&env, &e);
    assert!(!record.exists(), "notify-send ran");
}

#[test]
fn editors_get_their_folders_and_chat_apps_do_not() {
    let editor: Profile = toml::from_str("name = \"e\"\n[app]\nopen_roots = true\n").unwrap();
    let chat: Profile = toml::from_str("name = \"c\"\n[app]\n").unwrap();
    let roots = [PathBuf::from("/w/a"), PathBuf::from("/w/b")];
    let link = ["x://y".to_string()];
    assert_eq!(app_args(&editor, &roots, &link), ["/w/a", "/w/b", "x://y"]);
    assert_eq!(app_args(&chat, &roots, &link), ["x://y"]);
}

#[test]
fn links_must_use_the_app_scheme() {
    let s = vec!["claude".to_string()];
    assert!(valid_link("claude://login/callback?code=abc", &s).is_ok());
    assert!(valid_link("codex://x", &s).is_err());
    assert!(valid_link("https://example.com", &s).is_err());
    assert!(valid_link("claude://a\nb", &s).is_err());
    assert!(valid_link(&format!("claude://{}", "a".repeat(9000)), &s).is_err());
}

#[test]
fn flatpak_never_gets_the_full_bus_or_host_commands() {
    let fs = ["--filesystem=/w/two:rw".to_string()];
    let a = flatpak_args("org.example.App", None, &fs, false);
    assert_eq!(&a[..2], ["run", "--sandbox"]);
    assert!(a.contains(&"--session-bus".to_string()));
    assert!(!a
        .iter()
        .any(|x| x == "--socket=session-bus" || x == "--socket=system-bus"));
    assert!(a.contains(&"--no-talk-name=org.freedesktop.Flatpak".to_string()));
    assert!(!a
        .iter()
        .any(|x| x.starts_with("--filesystem=home") || x.starts_with("--filesystem=host")));
    assert!(a.contains(&"--filesystem=/w/two:rw".to_string()));
    assert_eq!(a.last().unwrap(), "org.example.App");
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@localhost"])
        .args(args)
        .stdout(Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

fn repo(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "one"]);
}

fn test_env(t: &std::path::Path) -> HostEnv {
    HostEnv::from_parts(
        t.join("home"),
        "demo".into(),
        1000,
        1000,
        Default::default(),
    )
}

fn test_spec(env: &HostEnv, project: &std::path::Path) -> SandboxSpec {
    SandboxSpec::new(
        "t".into(),
        "f",
        project,
        env.home.join("sandbox"),
        &env.home,
        1000,
        1000,
        "demo",
    )
}

fn workspace(env: &HostEnv, m: &Manifest, roots: &[PathBuf]) -> Result<FlatpakWorkspace> {
    let mut spec = test_spec(env, &roots[0]);
    flatpak_workspace(env, &mut spec, m, roots)
}

#[test]
fn flatpak_folders_keep_git_files_read_only() {
    let t = tempfile::tempdir().unwrap();
    let env = test_env(t.path());
    std::fs::create_dir_all(&env.home).unwrap();
    let (a, b) = (t.path().join("a"), t.path().join("b"));
    repo(&a);
    repo(&b);
    let ws = workspace(&env, &Manifest::default(), &[a.clone(), b.clone()]).unwrap();
    assert!(ws.exposed.is_empty());
    // The second folder is protected like the first.
    for root in [&a, &b] {
        let has = |p: PathBuf, mode: &str| {
            let want = format!("--filesystem={}:{mode}", p.display());
            assert!(ws.args.contains(&want), "{want} in {:?}", ws.args);
        };
        let dot = root.join(".git");
        has(root.to_path_buf(), "rw");
        // Its own mount point, so the app cannot rename it.
        has(dot.clone(), "rw");
        for f in [
            "hooks",
            "config",
            "config.worktree",
            "commondir",
            "objects/info/alternates",
        ] {
            has(dot.join(f), "ro");
        }
    }
}

// Flatpak app mode is Linux.
#[cfg(target_os = "linux")]
#[test]
fn flatpak_keeps_a_worktree_dot_git_file_read_only() {
    let t = tempfile::tempdir().unwrap();
    let env = test_env(t.path());
    std::fs::create_dir_all(&env.home).unwrap();
    let main = t.path().join("main");
    repo(&main);
    let wt = t.path().join("wt");
    git(&main, &["worktree", "add", "-q", wt.to_str().unwrap()]);
    let ws = workspace(&env, &Manifest::default(), std::slice::from_ref(&wt)).unwrap();
    let want = format!("--filesystem={}:ro", wt.join(".git").display());
    assert!(ws.args.contains(&want), "{:?}", ws.args);
    let want = format!("--filesystem={}:ro", main.join(".git/config").display());
    assert!(ws.args.contains(&want), "{:?}", ws.args);
}

// Flatpak app mode is Linux.
#[cfg(target_os = "linux")]
#[test]
fn a_flatpak_worktree_can_commit_and_keeps_git_files_read_only() {
    let t = tempfile::tempdir().unwrap();
    let env = test_env(t.path());
    std::fs::create_dir_all(&env.home).unwrap();
    let main = t.path().join("main");
    repo(&main);
    let other = t.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    let (w, roots) = flatpak_worktree(&env, "f", &[main.clone(), other.clone()]).unwrap();
    assert_eq!(roots, [w.path.clone(), other]);
    assert!(w.branch.starts_with("paddock/f-"), "{}", w.branch);
    let ws = workspace(&env, &Manifest::default(), &roots).unwrap();
    let has = |p: PathBuf, mode: &str| {
        let want = format!("--filesystem={}:{mode}", p.display());
        assert!(ws.args.contains(&want), "{want} in {:?}", ws.args);
    };
    let common = main.join(".git");
    let meta = std::fs::read_dir(common.join("worktrees"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    // The worktree, the object store and the worktree metadata are
    // writable: the common dir holds both.
    has(w.path.clone(), "rw");
    has(common.clone(), "rw");
    assert!(meta.starts_with(&common) && common.join("objects").is_dir());
    has(w.path.join(".git"), "ro");
    for dir in [&common, &meta] {
        has(dir.join("hooks"), "ro");
        for f in ["config", "config.worktree", "commondir"] {
            has(dir.join(f), "ro");
        }
    }
    has(meta.join("gitdir"), "ro");
    // Nothing hides or writes over the object store or the metadata.
    for p in [common.join("objects"), meta.clone()] {
        let p = p.display();
        for bad in [
            format!("--filesystem={p}:ro"),
            format!("--nofilesystem={p}"),
        ] {
            assert!(!ws.args.contains(&bad), "{bad} in {:?}", ws.args);
        }
    }
}

#[test]
fn a_flatpak_worktree_needs_a_git_repository() {
    let t = tempfile::tempdir().unwrap();
    let env = test_env(t.path());
    let plain = t.path().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let e = flatpak_worktree(&env, "f", std::slice::from_ref(&plain))
        .unwrap_err()
        .to_string();
    assert!(e.contains("--worktree needs a git repository"), "{e}");
}

#[test]
fn flatpak_refuses_secret_files_unless_the_user_opts_out() {
    let t = tempfile::tempdir().unwrap();
    let env = test_env(t.path());
    std::fs::create_dir_all(&env.home).unwrap();
    let (a, b) = (t.path().join("a"), t.path().join("b"));
    std::fs::create_dir_all(b.join("deploy")).unwrap();
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(b.join("deploy/.env"), "TOKEN=x").unwrap();
    std::fs::write(b.join(".env.example"), "TOKEN=").unwrap();
    let ws = workspace(&env, &Manifest::default(), &[a, b.clone()]).unwrap();
    assert_eq!(ws.exposed, [b.join("deploy/.env")]);
    let e = check_exposed("f", &ws.exposed, false)
        .unwrap_err()
        .to_string();
    assert!(
        e.contains(&b.join("deploy/.env").display().to_string()),
        "{e}"
    );
    assert!(e.contains("unprotected_workspaces = true"), "{e}");
    let w = check_exposed("f", &ws.exposed, true).unwrap().unwrap();
    assert!(w.contains("deploy/.env"), "{w}");
    assert_eq!(check_exposed("f", &[], false).unwrap(), None);
}

#[test]
fn flatpak_needs_approval_for_a_project_reveal() {
    let tmp = tempfile::tempdir().unwrap();
    let env = HostEnv::from_parts(
        tmp.path().join("home"),
        "demo".into(),
        1,
        1,
        Default::default(),
    );
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(ws.join(".env"), "TOKEN=x").unwrap();
    std::fs::write(ws.join("paddock.toml"), "[secrets]\nreveal = [\".env\"]\n").unwrap();
    // Tests have no terminal: an unapproved widening is refused.
    let e = approved_manifest(&env, &ws).unwrap_err().to_string();
    assert!(e.contains("not approved"), "{e}");
    // After approval it loads, with the reveal.
    let loaded = Manifest::load(&env, &ws).unwrap();
    let (file, m) = loaded.project.clone().unwrap();
    crate::manifest::approve(&env, &file, &m, &loaded.base).unwrap();
    assert!(!approved_manifest(&env, &ws)
        .unwrap()
        .secrets
        .reveal
        .is_empty());
}

// Flatpak app mode is Linux.
#[cfg(target_os = "linux")]
#[test]
fn flatpak_hides_a_secret_folder() {
    let t = tempfile::tempdir().unwrap();
    let env = test_env(t.path());
    std::fs::create_dir_all(&env.home).unwrap();
    let a = t.path().join("a");
    std::fs::create_dir_all(a.join("private")).unwrap();
    let mut m = Manifest::default();
    m.secrets.hide.push("private".into());
    let ws = workspace(&env, &m, std::slice::from_ref(&a)).unwrap();
    let want = format!("--nofilesystem={}", a.join("private").display());
    assert!(ws.args.contains(&want), "{:?}", ws.args);
}

#[test]
fn flatpak_refuses_denied_folders() {
    let t = tempfile::tempdir().unwrap();
    let env = test_env(t.path());
    for d in [".ssh", ".config/gh", "src"] {
        std::fs::create_dir_all(env.home.join(d)).unwrap();
    }
    for root in [
        env.home.clone(),
        env.home.join(".ssh"),
        env.home.join(".config"),
        t.path().to_path_buf(),
    ] {
        let e = workspace(
            &env,
            &Manifest::default(),
            &[env.home.join("src"), root.clone()],
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("policy"), "{}: {e}", root.display());
    }
    assert!(workspace(&env, &Manifest::default(), &[env.home.join("src")]).is_ok());
    // flatpak would split a path at ':'.
    let odd = t.path().join("a:ro");
    std::fs::create_dir_all(&odd).unwrap();
    assert!(workspace(&env, &Manifest::default(), &[odd]).is_err());
}

#[test]
fn the_flatpak_opt_out_comes_from_the_user_configuration_only() {
    let t = tempfile::tempdir().unwrap();
    let env = test_env(t.path());
    let cfg = env.paddock_config();
    std::fs::create_dir_all(&cfg).unwrap();
    let project = t.path().join("p");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join(crate::manifest::PROJECT_FILE),
        "[apps.f]\nunprotected_workspaces = true\n",
    )
    .unwrap();
    // Even a manifest merged with the project file keeps it off.
    let merged = Manifest::load(&env, &project).unwrap().merged;
    assert!(!merged
        .apps
        .get("f")
        .is_some_and(|a| a.unprotected_workspaces));
    assert!(!unprotected_workspaces(&env, "f").unwrap());
    std::fs::write(
        cfg.join("config.toml"),
        "[apps.f]\nunprotected_workspaces = true\n",
    )
    .unwrap();
    assert!(unprotected_workspaces(&env, "f").unwrap());
    assert!(!unprotected_workspaces(&env, "other").unwrap());
}

#[test]
fn flatpak_gets_the_filtered_host_environment() {
    let t = tempfile::tempdir().unwrap();
    let sock = t.path().join("ctl.sock");
    let _l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    let vars: std::collections::BTreeMap<String, String> = [
        ("HOME", "/home/demo"),
        ("PATH", "/usr/bin"),
        ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
        ("XDG_RUNTIME_DIR", "/run/user/1000"),
        ("EDITOR", "nvim"),
        ("CLAUDE_CODE_MESSAGING_TOKEN", "x"),
        ("HYPRLAND_INSTANCE_SIGNATURE", "x"),
        ("SSH_AUTH_SOCK", "/run/user/1000/ssh"),
        ("AWS_SECRET_ACCESS_KEY", "x"),
        ("GITHUB_TOKEN", "x"),
        ("HIDDEN_ONE", "x"),
        ("ANY_CONTROL", sock.to_str().unwrap()),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let env = HostEnv::from_parts("/home/demo".into(), "demo".into(), 1000, 1000, vars);
    let profile: Profile = toml::from_str("name = \"f\"\n[app]\nflatpak = \"org.x\"\n").unwrap();
    let mut m = Manifest::default();
    m.env.hide.push("HIDDEN_ONE".into());
    let e = flatpak_env(&env, &m, &profile, true);
    for k in [
        "HOME",
        "PATH",
        "DBUS_SESSION_BUS_ADDRESS",
        "XDG_RUNTIME_DIR",
        "EDITOR",
    ] {
        assert!(e.contains_key(k), "{k}");
    }
    for k in [
        "CLAUDE_CODE_MESSAGING_TOKEN",
        "HYPRLAND_INSTANCE_SIGNATURE",
        "SSH_AUTH_SOCK",
        "AWS_SECRET_ACCESS_KEY",
        "GITHUB_TOKEN",
        "HIDDEN_ONE",
        "ANY_CONTROL",
    ] {
        assert!(!e.contains_key(k), "{k}");
    }
    m.env.pass.push("GITHUB_TOKEN".into());
    assert!(flatpak_env(&env, &m, &profile, true).contains_key("GITHUB_TOKEN"));
    let clean = flatpak_env(&env, &m, &profile, false);
    assert!(!clean.contains_key("EDITOR"));
    assert!(clean.contains_key("GITHUB_TOKEN") && clean.contains_key("HOME"));
}

/// The extra folders of a bwrap app get the git and secrets detectors,
/// and the policy refuses them without.
#[test]
fn bwrap_app_extra_folders_are_protected_like_the_first() {
    let t = tempfile::tempdir().unwrap();
    let env = test_env(t.path());
    std::fs::create_dir_all(&env.home).unwrap();
    let (a, b) = (t.path().join("a"), t.path().join("b"));
    repo(&a);
    repo(&b);
    std::fs::write(b.join(".env"), "TOKEN=x").unwrap();
    let mut bare = test_spec(&env, &a);
    bare.add_mount(Mount::same(&b, true, "app workspace folder"));
    assert!(crate::policy::enforce(&env, &bare).is_err());
    let mut spec = test_spec(&env, &a);
    add_roots(
        &env,
        &mut spec,
        &Manifest::default(),
        std::slice::from_ref(&b),
    )
    .unwrap();
    crate::policy::enforce(&env, &spec).unwrap();
    let kind = |p: PathBuf| spec.mounts.iter().find(|m| m.dst == p).map(|m| m.kind);
    assert_eq!(kind(b.join(".env")), Some(MountKind::MaskFile));
    assert_eq!(kind(b.join(".git/config")), Some(MountKind::Ro));
    assert_eq!(kind(b.join(".git/hooks")), Some(MountKind::Ro));
}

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

/// The profile slug of a bundle dropped on the drag target.
#[test]
fn slug_cases() {
    use crate::macvm::appcopy::slug;
    let none: Vec<String> = vec![];
    assert_eq!(slug("ChatGPT", &none), "chatgpt");
    assert_eq!(slug("Visual Studio Code", &none), "visual-studio-code");
    assert_eq!(slug("Claude", &none), "claude");
    // A collision takes the next number, and so does a second one.
    let taken = vec!["claude".to_string()];
    assert_eq!(slug("Claude", &taken), "claude-2");
    let taken = vec!["claude".to_string(), "claude-2".to_string()];
    assert_eq!(slug("Claude", &taken), "claude-3");
    // Only letters, digits and dashes survive, and no dash sits at an end.
    assert_eq!(slug("IINA+", &none), "iina");
    assert_eq!(slug("  Zoom.us  ", &none), "zoom-us");
    assert_eq!(slug("Day One 2", &none), "day-one-2");
    assert_eq!(slug("Café", &none), "caf");
    assert_eq!(slug("日本語", &none), "app");
    assert_eq!(slug("", &none), "app");
    let out = slug("Visual Studio Code", &none);
    assert!(
        out.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
        "{out}"
    );
    // A slug is a valid profile folder name.
    assert!(crate::macvm::host::valid_name(&slug(
        "Visual Studio Code",
        &none
    )));
}

/// The start lines of a session for a `Fresh`, a `Repair`, a
/// `Stale(GoldenChanged)` and a `Warm` profile, each with its seconds.
/// `macvm::start::tests` covers the other kinds and the predictor.
#[test]
fn start_lines_per_start_kind() {
    use crate::macvm::session::{Display, Reason, Start};
    use crate::macvm::start::{self, Plan};
    use crate::macvm::text::{Share, StartKind};
    let web = PathBuf::from("/home/demo/src/web");
    let dl = PathBuf::from("/d/downloads");
    let plan = |s: Start| Plan {
        app: "chatgpt-desktop",
        golden: "15.2 (24C101)",
        memory_mib: 4096,
        display: Display {
            w: 3024,
            h: 1964,
            scale: 2,
        },
        mixed_scale: false,
        shares: vec![Share {
            path: &web,
            writable: true,
        }],
        downloads: &dl,
        network: "ask",
        start: s,
        copy: Some(("ChatGPT", 20)),
    };
    let cases = [
        (Start::Fresh, 60, "the first start of this profile"),
        (Start::Repair, 60, "the profile was rebuilt"),
        (
            Start::Stale(Reason::GoldenChanged),
            60,
            "the guest image changed",
        ),
    ];
    for (kind, secs, why) in cases {
        assert_eq!(start::kind(kind), StartKind::Cold, "{kind:?}");
        assert_eq!(start::seconds(kind), secs, "{kind:?}");
        let out = start::lines(&plan(kind));
        let text = out.join("\n");
        assert!(
            text.contains(&format!("cold start, about {secs} s ({why})")),
            "{kind:?} start line:\n{text}"
        );
        // The whole block of step 5, in order.
        let heads: Vec<&str> = out
            .iter()
            .filter_map(|l| l.split_whitespace().next())
            .collect();
        assert_eq!(
            heads,
            [
                "backend",
                "memory",
                "display",
                "shares",
                "downloads",
                "network",
                "start",
                "copy",
                "the"
            ],
            "{kind:?}"
        );
        assert!(text.contains("about 20 s, once per version"), "{text}");
        assert!(
            text.contains("the session continues after this terminal closes"),
            "{text}"
        );
    }
    // Warm: six seconds and no reason.
    assert_eq!(start::kind(Start::Warm), StartKind::Warm);
    assert_eq!(start::seconds(Start::Warm), 6);
    let warm = start::lines(&plan(Start::Warm)).join("\n");
    assert!(warm.contains("start     warm start, about 6 s\n"), "{warm}");
}
