use anyhow::Result;
use paddock::app;
use paddock::env::HostEnv;
use paddock::profile::HarnessFactory;

pub(super) fn list(env: &HostEnv, json: bool) -> Result<i32> {
    if json {
        println!("{}", profiles_json(env));
        return Ok(0);
    }
    for line in paddock::macvm::host::list_lines(env) {
        println!("{line}");
    }
    let f = HarnessFactory::new(env)?;
    for name in f.names() {
        let Some(p) = f.profile(&name) else { continue };
        if p.app.is_none() {
            continue;
        }
        let found = match p.app.as_ref().and_then(|a| a.flatpak.clone()) {
            Some(id) => format!("flatpak {id}"),
            None => f
                .create(&name)
                .map(|h| h.exe.display().to_string())
                .unwrap_or_else(|_| "not installed".into()),
        };
        let launcher = if app::desktop_file(env, &name).exists() {
            "launcher entry"
        } else {
            "no launcher entry"
        };
        let roots = app::roots(env, &name, &[])
            .map(|r| {
                r.iter()
                    .map(|x| x.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_else(|_| "no folders".into());
        println!(
            "{name:<16} {found}\n{:<16} {launcher}; folders: {roots}",
            ""
        );
        if app::unprotected_workspaces(env, &name).unwrap_or(false) {
            let what = if p.app.as_ref().is_some_and(|a| a.flatpak.is_some()) {
                "secret files in its folders are visible to it"
            } else {
                "has no effect: it applies only to flatpak apps"
            };
            println!("{:<16} warning: unprotected_workspaces is on: {what}", "");
        }
    }
    Ok(0)
}

/// `paddock app list --json`: every app profile of the macOS guest. A
/// profile is listed when it has a folder (it ran once), an `[apps.NAME]
/// bundle` of `paddock app add`, or a built-in `[app.macos]` bundle that
/// is installed on this Mac. Each has the status of `paddock app status
/// --json` (state, sizes, next start) for the default home.
///
/// `backend`, `backend_saved` and `routes` are the routes of the app
/// (app/macroute.rs): the route of the next start, whether the user chose
/// it, and both routes with `available`, `default`, `reason` and `issue`.
fn profiles_json(env: &HostEnv) -> serde_json::Value {
    profiles_json_at(
        env,
        std::path::Path::new(paddock::macvm::host_app::SYSTEM_ROOT),
        &app::system_reader,
        cfg!(target_os = "macos"),
    )
}

/// `seatbelt`: the status of an app on the Seatbelt route comes from its
/// Seatbelt runs (app/sbxstate.rs). Only macOS has them.
fn profiles_json_at(
    env: &HostEnv,
    app_root: &std::path::Path,
    read: &dyn Fn(&std::path::Path) -> Result<String>,
    seatbelt: bool,
) -> serde_json::Value {
    use paddock::macvm::{golden, host, host_app, layout::Layout, status};
    use std::collections::BTreeMap;
    let layout = Layout::new(env);
    // (name, home) -> the profile folder, when there is one.
    let mut all: BTreeMap<(String, String), Option<std::path::PathBuf>> = BTreeMap::new();
    for (name, home, dir) in layout.profile_dirs() {
        all.insert((name, home), Some(dir));
    }
    let manifest =
        paddock::manifest::Manifest::load(env, &env.home.join(".paddock-no-project")).ok();
    let cfg_of = |name: &str| {
        manifest
            .as_ref()
            .and_then(|m| m.merged.apps.get(name).cloned())
    };
    let factory = HarnessFactory::new(env).ok();
    let mut names: Vec<String> = manifest
        .as_ref()
        .map(|m| {
            m.merged
                .apps
                .iter()
                .filter(|(_, c)| c.bundle.is_some())
                .map(|(n, _)| n.clone())
                .collect()
        })
        .unwrap_or_default();
    if let Some(f) = &factory {
        names.extend(f.names());
    }
    let mut bundles = BTreeMap::new();
    // Why an added app cannot start: its bundle is gone or refused.
    let mut blocked = BTreeMap::new();
    for name in names {
        let profile = factory.as_ref().and_then(|f| f.profile(&name));
        let cfg = cfg_of(&name);
        let added = cfg.as_ref().is_some_and(|c| c.bundle.is_some());
        let found = host_app::optional_bundle(app_root, env, &name, profile, cfg.as_ref());
        if let (true, Err(e)) = (added, &found) {
            all.entry((name.clone(), host::DEFAULT_HOME.to_string()))
                .or_insert(None);
            blocked.insert(name.clone(), format!("{e:#}"));
        }
        if let Ok(Some(b)) = found {
            all.entry((name.clone(), host::DEFAULT_HOME.to_string()))
                .or_insert(None);
            bundles.insert(name, b);
        }
    }
    let runs = paddock::state::Running::list(env);
    let profiles: Vec<_> = all
        .into_iter()
        .map(|((name, home), dir)| {
            let status = (home == host::DEFAULT_HOME)
                .then(|| {
                    status::read(env, &name, paddock::macvm::instance::FIRST)
                        .map(|i| status::build(&i))
                })
                .flatten();
            let b = bundles.get(&name);
            let cfg = cfg_of(&name);
            let profile = app::mac_profile(env, &name, cfg.as_ref()).ok();
            let label = profile
                .as_ref()
                .map(app::app_label)
                .unwrap_or_else(|| name.clone());
            let facts = app::facts_of(app_root, env, &name, profile.as_ref(), cfg.as_ref(), read);
            let routes = app::routes(&label, &facts);
            let guest_live = status.as_ref().is_some_and(|s| {
                matches!(s.state, status::State::Running | status::State::Suspended)
            });
            let sbx = app::sbxstate::runs_of(&runs, &name, &paddock::state::alive);
            let status = if seatbelt
                && home == host::DEFAULT_HOME
                && app::sbxstate::shows_seatbelt(routes.backend, sbx.len(), guest_live)
            {
                serde_json::to_value(app::sbxstate::status(&name, &sbx, paddock::state::now()))
                    .unwrap_or_default()
            } else {
                serde_json::to_value(&status).unwrap_or_default()
            };
            let launcher = b.is_some_and(|b| {
                paddock::launchers::macapp::launcher_path(env, &b.display_name).exists()
            });
            serde_json::json!({
                "name": name,
                "home": home,
                "bytes": dir.as_deref().map_or(0, golden::used_bytes_in),
                "added": cfg_of(&name).is_some_and(|c| c.bundle.is_some()),
                "bundle": b.map(|b| &b.path),
                "display_name": b.map(|b| &b.display_name),
                "version": b.map(|b| &b.version),
                "icon": b.and_then(|b| b.icon.as_ref()),
                "launcher": launcher,
                "blocked": blocked.get(&name),
                "backend": routes.backend,
                "backend_saved": routes.backend_saved,
                "routes": routes.routes,
                "status": status,
            })
        })
        .collect();
    serde_json::json!({"v": 1, "profiles": profiles})
}
#[cfg(test)]
mod tests {
    use anyhow::Result;
    use std::path::Path;

    fn no_codesign(_: &Path) -> Result<String> {
        anyhow::bail!("no codesign in this test")
    }
    #[test]
    fn empty_list_is_versioned_json() {
        let t = tempfile::tempdir().unwrap();
        let env = paddock::env::HostEnv::from_parts(
            t.path().into(),
            "test".into(),
            1,
            1,
            Default::default(),
        );
        let encoded = super::profiles_json_at(&env, t.path(), &no_codesign, false).to_string();
        let value: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(value["v"], 1);
        assert_eq!(value["profiles"], serde_json::json!([]));
    }

    #[test]
    fn an_added_bundle_and_a_profile_folder_are_listed() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path();
        let env = paddock::env::HostEnv::from_parts(
            p.join("home"),
            "test".into(),
            1,
            1,
            [
                (
                    "XDG_DATA_HOME".to_string(),
                    p.join("data").display().to_string(),
                ),
                (
                    "XDG_CONFIG_HOME".to_string(),
                    p.join("config").display().to_string(),
                ),
            ]
            .into_iter()
            .collect(),
        );
        let app = p.join("Notes.app/Contents");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(
            app.join("Info.plist"),
            "<plist><dict><key>CFBundleName</key><string>Notes</string><key>CFBundleShortVersionString</key><string>2.0</string></dict></plist>",
        )
        .unwrap();
        std::fs::create_dir_all(p.join("config/paddock")).unwrap();
        std::fs::write(
            p.join("config/paddock/config.toml"),
            format!(
                "[apps.notes]\nbundle = \"{}\"\n",
                p.join("Notes.app").display()
            ),
        )
        .unwrap();
        let layout = paddock::macvm::layout::Layout::new(&env);
        let other = layout.profile("old-app", "work");
        std::fs::create_dir_all(&other.dir).unwrap();
        let v: serde_json::Value = serde_json::from_str(
            &super::profiles_json_at(&env, t.path(), &no_codesign, false).to_string(),
        )
        .unwrap();
        assert_eq!(v["v"], 1);
        let all = v["profiles"].as_array().unwrap();
        let notes = all
            .iter()
            .find(|x| x["name"] == "notes")
            .expect("the added app");
        assert_eq!(notes["home"], "default");
        assert_eq!(notes["added"], true);
        assert_eq!(notes["display_name"], "Notes");
        assert_eq!(notes["version"], "2.0");
        assert_eq!(notes["launcher"], false);
        assert_eq!(notes["bytes"], 0);
        assert_eq!(notes["status"]["state"], "never_started");
        assert!(notes["status"]["next_start"]
            .as_str()
            .unwrap()
            .starts_with("cold"));
        let old = all
            .iter()
            .find(|x| x["name"] == "old-app")
            .expect("a folder");
        assert_eq!(old["home"], "work");
        assert_eq!(old["status"], serde_json::Value::Null);
        assert_eq!(old["bundle"], serde_json::Value::Null);
        assert_eq!(notes["blocked"], serde_json::Value::Null);
        // An added app runs under Seatbelt too. Its bundle has no binary
        // here, so the profile flag answers: no App Sandbox.
        assert_eq!(notes["backend"], "seatbelt");
        assert_eq!(notes["backend_saved"], false);
        let routes = notes["routes"].as_array().unwrap();
        assert_eq!(routes.len(), 2);
        assert_eq!(routes[0]["backend"], "seatbelt");
        assert_eq!(routes[0]["available"], true);
        assert_eq!(routes[0]["default"], true);
        assert_eq!(routes[0]["reason"], serde_json::Value::Null);
        assert_eq!(routes[1]["backend"], "macvm");
        assert_eq!(routes[1]["available"], true);
        assert_eq!(routes[1]["default"], false);
        assert_eq!(routes[1]["issue"], serde_json::Value::Null);
        // The bundle goes: the app stays listed, blocked with the line.
        std::fs::remove_dir_all(p.join("Notes.app")).unwrap();
        let v = super::profiles_json_at(&env, t.path(), &no_codesign, false);
        let notes = v["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["name"] == "notes")
            .unwrap()
            .clone();
        assert!(
            notes["blocked"].as_str().unwrap().contains("Notes.app"),
            "{notes}"
        );
    }

    /// The routes follow the entitlements of the installed bundle, the
    /// lock of the ChatGPT profile and the choice of the user.
    #[test]
    fn the_routes_follow_the_bundle_the_lock_and_the_choice() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path();
        let env = paddock::env::HostEnv::from_parts(
            p.join("home"),
            "demo".into(),
            1,
            1,
            [
                (
                    "XDG_DATA_HOME".to_string(),
                    p.join("data").display().to_string(),
                ),
                (
                    "XDG_CONFIG_HOME".to_string(),
                    p.join("config").display().to_string(),
                ),
            ]
            .into_iter()
            .collect(),
        );
        let app = p.join("Applications/ChatGPT.app/Contents");
        std::fs::create_dir_all(app.join("MacOS")).unwrap();
        std::fs::write(
            app.join("Info.plist"),
            "<plist><dict><key>CFBundleExecutable</key><string>ChatGPT</string><key>CFBundleName</key><string>ChatGPT</string><key>CFBundleShortVersionString</key><string>1.0</string></dict></plist>",
        )
        .unwrap();
        // The fake binary holds the entitlements that the fake codesign reads.
        let codesign = |exe: &Path| -> Result<String> { Ok(std::fs::read_to_string(exe)?) };
        let chatgpt = |read: &dyn Fn(&Path) -> Result<String>| {
            let v = super::profiles_json_at(&env, p, read, false);
            v["profiles"]
                .as_array()
                .unwrap()
                .iter()
                .find(|x| x["name"] == "chatgpt-desktop")
                .expect("the installed ChatGPT")
                .clone()
        };
        let entitled = |flag: &str| {
            std::fs::write(
                app.join("MacOS/ChatGPT"),
                format!(
                    "<plist><dict><key>com.apple.security.app-sandbox</key>{flag}</dict></plist>"
                ),
            )
            .unwrap();
        };

        // This build: no App Sandbox. Seatbelt is the default, and the
        // guest is locked with the DeviceCheck reason and the issue.
        entitled("<false/>");
        let c = chatgpt(&codesign);
        assert_eq!(c["backend"], "seatbelt", "{c}");
        assert_eq!(c["backend_saved"], false);
        let r = c["routes"].as_array().unwrap();
        assert_eq!(r[0]["backend"], "seatbelt");
        assert_eq!(r[0]["available"], true);
        assert_eq!(r[0]["default"], true);
        assert_eq!(r[1]["backend"], "macvm");
        assert_eq!(r[1]["available"], false);
        assert_eq!(r[1]["default"], false);
        assert!(r[1]["reason"].as_str().unwrap().contains("DeviceCheck"));
        assert!(r[1]["issue"].as_str().unwrap().starts_with("https://"));

        // A build with App Sandbox: Seatbelt cannot run it and the guest is
        // locked, so no route is available.
        entitled("<true/>");
        let c = chatgpt(&codesign);
        let r = c["routes"].as_array().unwrap();
        assert_eq!(r[0]["available"], false);
        assert!(r[0]["reason"].as_str().unwrap().contains("App Sandbox"));
        assert_eq!(r[1]["available"], false);
        assert_eq!(c["backend"], "macvm");
        // No codesign: the profile flag of chatgpt-desktop answers the same.
        assert_eq!(chatgpt(&no_codesign)["routes"], c["routes"]);

        // The choice of the user, when its route is available.
        entitled("<false/>");
        std::fs::create_dir_all(p.join("config/paddock")).unwrap();
        let cfg = p.join("config/paddock/config.toml");
        std::fs::write(&cfg, "[apps.chatgpt-desktop]\nbackend = \"seatbelt\"\n").unwrap();
        let c = chatgpt(&codesign);
        assert_eq!(c["backend"], "seatbelt");
        assert_eq!(c["backend_saved"], true);
        // A saved route that is locked does not count.
        std::fs::write(&cfg, "[apps.chatgpt-desktop]\nbackend = \"macvm\"\n").unwrap();
        let c = chatgpt(&codesign);
        assert_eq!(c["backend"], "seatbelt");
        assert_eq!(c["backend_saved"], false);
    }

    /// The output has the shape of the fixture of the launcher.
    #[test]
    fn the_routes_have_the_shape_of_the_fixture() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/launcher/json/app-routes.json"
        ))
        .unwrap();
        let r = paddock::app::routes(
            "Notes",
            &paddock::app::RouteFacts {
                profile: true,
                ..Default::default()
            },
        );
        let got = serde_json::to_value(&r).unwrap();
        let keys = |v: &serde_json::Value| {
            let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
            k.sort();
            k
        };
        assert_eq!(keys(&fixture), keys(&got));
        assert_eq!(keys(&fixture["routes"][0]), keys(&got["routes"][0]));
    }

    /// An app on the Seatbelt route shows the state of its Seatbelt runs
    /// in the list: running with two runs, stopped when the record of a
    /// run names a process that is gone. The facts of the guest are null.
    #[test]
    fn a_seatbelt_app_shows_its_runs_in_the_list() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path();
        let env = paddock::env::HostEnv::from_parts(
            p.join("home"),
            "test".into(),
            1,
            1,
            [
                (
                    "XDG_DATA_HOME".to_string(),
                    p.join("data").display().to_string(),
                ),
                (
                    "XDG_CONFIG_HOME".to_string(),
                    p.join("config").display().to_string(),
                ),
            ]
            .into_iter()
            .collect(),
        );
        let app = p.join("Notes.app/Contents");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(
            app.join("Info.plist"),
            "<plist><dict><key>CFBundleName</key><string>Notes</string><key>CFBundleShortVersionString</key><string>2.0</string></dict></plist>",
        )
        .unwrap();
        std::fs::create_dir_all(p.join("config/paddock")).unwrap();
        std::fs::write(
            p.join("config/paddock/config.toml"),
            format!(
                "[apps.notes]\nbundle = \"{}\"\n",
                p.join("Notes.app").display()
            ),
        )
        .unwrap();
        let run = |id: &str, pid: u32, started: u64| {
            let r: paddock::state::Running = serde_json::from_value(serde_json::json!({
                "id": id, "harness": "notes", "project": "/Users/demo/src/demo",
                "backend": "seatbelt", "network": "localhost", "gui": "app",
                "pid": pid, "started": started, "host_pid": pid,
            }))
            .unwrap();
            r.register(&env).unwrap();
        };
        let notes = |v: serde_json::Value| {
            v["profiles"]
                .as_array()
                .unwrap()
                .iter()
                .find(|x| x["name"] == "notes")
                .cloned()
                .expect("the added app")
        };
        let me = std::process::id();
        // No run: stopped, with no guest facts.
        let n = notes(super::profiles_json_at(&env, p, &no_codesign, true));
        assert_eq!(n["backend"], "seatbelt");
        assert_eq!(n["status"]["state"], "stopped");
        for k in ["pid", "next_start", "golden", "host", "data"] {
            assert_eq!(n["status"][k], serde_json::Value::Null, "{k}");
        }
        // Two runs: running, with the pid and the start of the older one.
        run("demo-b", me, 200);
        run("demo-a", me, 100);
        let n = notes(super::profiles_json_at(&env, p, &no_codesign, true));
        assert_eq!(n["status"]["state"], "running");
        assert_eq!(n["status"]["pid"], me);
        assert_eq!(n["status"]["started"], 100);
        assert_eq!(n["status"]["runs"].as_array().unwrap().len(), 2);
        assert_eq!(n["status"]["next_start"], serde_json::Value::Null);
        // The same list without Seatbelt (not macOS) keeps the guest status.
        let n = notes(super::profiles_json_at(&env, p, &no_codesign, false));
        assert_eq!(n["status"]["state"], "never_started");
        // Both runs ended without their cleanup: their records stay, their
        // processes are gone.
        for id in ["demo-a", "demo-b"] {
            std::fs::remove_dir_all(env.paddock_run().join(id)).unwrap();
        }
        run("demo-c", 0x3fff_fff0, 300);
        let n = notes(super::profiles_json_at(&env, p, &no_codesign, true));
        assert_eq!(n["status"]["state"], "stopped");
        assert_eq!(n["status"]["runs"], serde_json::json!([]));
    }
}
