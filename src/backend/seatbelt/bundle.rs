//! The app bundle under Seatbelt: finding the bundle and its binary, the
//! App Sandbox check, Chromium and Electron details, and the data folder.

use super::*;

/// Why an App-Sandboxed app is refused.
pub fn app_sandbox_message(name: &str) -> String {
    format!(
        "{name} uses Apple's App Sandbox, which cannot run inside paddock's Seatbelt sandbox (it stops with forbidden-sandbox-reinit). Run it in paddock's macOS guest: paddock app run {name} --backend macvm"
    )
}

/// Whether an app uses Apple's App Sandbox, and where paddock learned it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppSandbox {
    pub on: bool,
    pub from: SandboxSource,
}

impl Default for AppSandbox {
    /// Nothing known: no App Sandbox, from the profile.
    fn default() -> Self {
        AppSandbox {
            on: false,
            from: SandboxSource::Profile {
                reason: "not read".into(),
            },
        }
    }
}

/// Where the App Sandbox answer comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxSource {
    /// The entitlements of the binary of this bundle.
    Bundle(PathBuf),
    /// `[app.macos] app_sandbox` of the profile, because the bundle could
    /// not be read for the reason.
    Profile { reason: String },
}

/// The App Sandbox answer of an app: the entitlements of the binary of
/// `bundle`, read with `read` (`codesign`, [`entitlements`] on a Mac).
/// When the bundle, its binary or the entitlements cannot be read, the
/// profile's `app_sandbox` flag answers instead. An unsigned binary has no
/// entitlements, so it does not use App Sandbox.
pub fn app_sandbox_of(
    bundle: Result<PathBuf>,
    profile_flag: bool,
    read: impl Fn(&Path) -> Result<String>,
) -> AppSandbox {
    let probe = bundle.and_then(|b| {
        let exe = bundle_exe(&b)?;
        let ent = read(&exe)?;
        Ok((b, app_sandboxed(&ent)))
    });
    match probe {
        Ok((b, on)) => AppSandbox {
            on,
            from: SandboxSource::Bundle(b),
        },
        Err(e) => AppSandbox {
            on: profile_flag,
            from: SandboxSource::Profile {
                reason: format!("{e:#}"),
            },
        },
    }
}

/// The variable with which Chromium on macOS finds its temporary folder.
/// Chromium ignores `TMPDIR` and uses the per-user folder of the system
/// (`getconf DARWIN_USER_TEMP_DIR`, under /var/folders), which Seatbelt
/// denies, so its single-instance lock fails and the app exits with 21.
pub const CHROMIUM_TMP_VAR: &str = "MAC_CHROMIUM_TMPDIR";

/// What Chromium adds to [`CHROMIUM_TMP_VAR`] for its single-instance
/// socket: `/.org.chromium.Chromium.XXXXXX/SingletonSocket` is 46 bytes,
/// and the rest is room for a longer vendor prefix.
pub const CHROMIUM_SOCKET_ROOM: usize = 52;

/// Chromium's temporary folder of a run: the folder `chromium` in the
/// run's private TMPDIR. Chromium puts its single-instance socket there,
/// and the TMPDIR in the private home is too long for the 104 byte limit
/// of a socket path. So the value of [`CHROMIUM_TMP_VAR`] is the short
/// link `ct` in a socket folder of the run that leaves
/// [`CHROMIUM_SOCKET_ROOM`] bytes, and the link goes when the run ends.
/// The policy also allows sockets under the link itself. The value, and
/// a warning when even the link leaves too little room for the socket.
pub fn chromium_tmp(
    env: &HostEnv,
    spec: &SandboxSpec,
    tmp: &Path,
    p: &mut Policy,
) -> Result<(PathBuf, Option<String>)> {
    let rel = tmp
        .strip_prefix(&spec.home_src)
        .with_context(|| format!("{} is not in the private home", tmp.display()))?
        .join("chromium");
    crate::safefs::Root::open(&spec.home_src)?.dir(&rel, true)?;
    let dir = spec.home_src.join(&rel);
    let link = crate::sockpath::host_socket_room(
        &env.paddock_run(),
        env.uid,
        &spec.id,
        "ct",
        CHROMIUM_SOCKET_ROOM,
    )?;
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(&dir, &link)
        .with_context(|| format!("cannot link {} to {}", link.display(), dir.display()))?;
    let at_link = match (link.parent(), link.file_name()) {
        (Some(parent), Some(n)) => real(parent).join(n),
        _ => link.clone(),
    };
    p.add(
        at_link,
        Access::Sockets,
        "Chromium's single-instance socket, through the short link of MAC_CHROMIUM_TMPDIR",
    );
    let warn = (link.as_os_str().len() + CHROMIUM_SOCKET_ROOM >= crate::sockpath::max_len())
        .then(|| {
            format!(
                "{CHROMIUM_TMP_VAR} is {} bytes long ({}): the single-instance socket of the app can pass the {} byte limit of a socket path, and the app can then exit at start",
                link.as_os_str().len(),
                link.display(),
                crate::sockpath::max_len()
            )
        });
    Ok((link, warn))
}

/// The first bundle of the profile that exists.
pub fn find_bundle(env: &HostEnv, name: &str, mac: &MacApp) -> Result<PathBuf> {
    for b in &mac.bundles {
        let p = env.expand(b, &env.home);
        if p.join("Contents").is_dir() {
            return Ok(p);
        }
    }
    if mac.bundles.is_empty() {
        bail!("the {name} profile names no app bundle for macOS ([app.macos] bundles)");
    }
    bail!(
        "{name} is not installed: no app bundle at {}",
        mac.bundles.join(", ")
    )
}

/// The binary inside a bundle: `CFBundleExecutable` of `Contents/Info.plist`,
/// else the only file in `Contents/MacOS`.
pub fn bundle_exe(bundle: &Path) -> Result<PathBuf> {
    let macos = bundle.join("Contents/MacOS");
    let info = bundle.join("Contents/Info.plist");
    let name = std::fs::read(&info)
        .ok()
        .and_then(|b| plist_xml(&b))
        .and_then(|x| plist_string(&x, "CFBundleExecutable"));
    if let Some(n) = name.filter(|n| !n.contains('/') && n != ".." && !n.is_empty()) {
        let p = macos.join(n);
        if p.is_file() {
            return Ok(p);
        }
    }
    let files: Vec<PathBuf> = std::fs::read_dir(&macos)
        .with_context(|| format!("{} is not an app bundle", bundle.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    match files.as_slice() {
        [one] => Ok(one.clone()),
        _ => bail!(
            "cannot tell the binary of {}: Info.plist names none and Contents/MacOS has {} files",
            bundle.display(),
            files.len()
        ),
    }
}

/// An Electron or other Chromium app: a framework in its bundle holds
/// Chromium's ICU data. The framework of Electron is `Electron
/// Framework.framework`, but a vendor can rename it (ChatGPT has `Codex
/// Framework.framework`), and such an app needs the same arguments.
pub fn is_electron(bundle: &Path) -> bool {
    let frameworks = bundle.join("Contents/Frameworks");
    if frameworks.join("Electron Framework.framework").is_dir() {
        return true;
    }
    std::fs::read_dir(&frameworks)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "framework"))
        .any(|p| p.join("Resources/icudtl.dat").is_file())
}

/// The entitlements of a signed binary, from its code signature.
#[cfg(target_os = "macos")]
pub fn entitlements(exe: &Path) -> Result<String> {
    let out = std::process::Command::new("/usr/bin/codesign")
        .args(["-d", "--entitlements", ":-"])
        .arg(exe)
        .stderr(std::process::Stdio::null())
        .output()
        .context("cannot run codesign")?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The process that holds Chromium's single-instance lock of a data folder:
/// `SingletonLock` is a symlink to `HOSTNAME-PID`. None when no lock exists
/// or its process is gone.
pub fn singleton_owner(data_dir: &Path) -> Option<u32> {
    let target = std::fs::read_link(data_dir.join("SingletonLock")).ok()?;
    let t = target.to_string_lossy();
    let pid: u32 = t.rsplit_once('-')?.1.parse().ok()?;
    (pid > 0 && crate::state::alive(pid)).then_some(pid)
}

/// The app's data folder in the private home.
pub fn data_dir(spec: &SandboxSpec, profile: &Profile, mac: &MacApp) -> PathBuf {
    let rel = mac.user_data.clone().unwrap_or_else(|| {
        let n = profile
            .app
            .as_ref()
            .map(|a| a.display_name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| profile.name.clone());
        format!("Library/Application Support/{n}")
    });
    spec.home_src.join(rel)
}

/// A short path to the data folder, for `--user-data-dir`. Electron apps
/// put Unix sockets in that folder (VS Code: `<version>-main.sock`), and
/// the folder in the private home is too long for the 104 byte limit. The
/// link lives in the run's socket folder and goes when the run ends.
pub fn short_data_link(env: &HostEnv, spec: &SandboxSpec, data: &Path) -> Result<PathBuf> {
    let link = crate::sockpath::host_socket(&env.paddock_run(), env.uid, &spec.id, "ud")?;
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(data, &link)
        .with_context(|| format!("cannot link {} to {}", link.display(), data.display()))?;
    Ok(link)
}

/// The arguments for an Electron app, after its binary.
pub fn electron_args(data_dir: &Path, proxy: Option<u16>) -> Vec<String> {
    let mut v = vec![
        // Chromium's own sandbox cannot start inside Seatbelt.
        "--no-sandbox".to_string(),
        // Logins stay in the private home, never in the user's Keychain.
        "--use-mock-keychain".to_string(),
        format!("--user-data-dir={}", data_dir.display()),
    ];
    if let Some(port) = proxy {
        v.push(format!("--proxy-server=http://127.0.0.1:{port}"));
    }
    v
}
