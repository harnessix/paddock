//! The signature of the guest agent in the share of a session. macOS in
//! the guest gives the Accessibility, Full Disk Access and Screen
//! Recording permissions to the agent by its code requirement
//! `identifier "dev.paddock.guest"` (`tcc.rs`). An agent with another
//! signature, such as the plain ad-hoc signature of an older Homebrew
//! formula, gets no permission after it replaces the agent of the golden.
//! So the host signs the copy in the share with that identifier when the
//! install's binary lacks it, before the guest updates itself from it.
//!
//! Pure over a command runner, with Linux tests. On a Mac the runner is
//! `diskimage::run`.

use super::tcc::{designated, is_agent_identifier, IDENTIFIER};
use super::text;
use anyhow::{bail, Result};
use std::path::Path;

/// `codesign -d -r- PATH`: the designated requirement of a binary.
pub fn show_argv(path: &Path) -> Vec<String> {
    vec![
        "/usr/bin/codesign".into(),
        "-d".into(),
        "-r-".into(),
        path.display().to_string(),
    ]
}

/// The ad-hoc signature with the identifier and its requirement, as
/// `packaging/macos/build-guest.sh` makes it.
pub fn sign_argv(path: &Path) -> Vec<String> {
    vec![
        "/usr/bin/codesign".into(),
        "--force".into(),
        "--sign".into(),
        "-".into(),
        "--identifier".into(),
        IDENTIFIER.into(),
        format!("-r=designated => identifier \"{IDENTIFIER}\""), // not user text
        path.display().to_string(),
    ]
}

/// True when the output of `codesign -d -r-` names the agent's
/// requirement. `codesign` prints it on stderr on older releases.
pub fn has_identifier(out: &str, err: &str) -> bool {
    designated(out)
        .or_else(|| designated(err))
        .is_some_and(|r| is_agent_identifier(&r))
}

/// Sign `path` with the agent's identifier when its signature has
/// another requirement. `Ok(true)` when it signed, `Ok(false)` when the
/// signature was right already. A failed signature is an error, so the
/// session shows it instead of an agent without permissions.
pub fn ensure_identifier(
    path: &Path,
    mut run: impl FnMut(&[String]) -> Result<(bool, String, String)>,
) -> Result<bool> {
    let (_, out, err) = run(&show_argv(path))?;
    if has_identifier(&out, &err) {
        return Ok(false);
    }
    let argv = sign_argv(path);
    let (ok, out, err) = run(&argv)?;
    if !ok {
        bail!(text::agent_sign_failed(path, out.trim(), err.trim()));
    }
    let (_, out, err) = run(&show_argv(path))?;
    if !has_identifier(&out, &err) {
        bail!(text::agent_sign_failed(path, out.trim(), err.trim()));
    }
    Ok(true)
}

/// Whether a `health` of the agent makes the notice of the missing
/// Accessibility permission: the agent has none, no update of the agent
/// runs (the new agent can have it), and the session did not say it yet.
/// Marks it said.
pub fn should_say_no_accessibility(
    granted: bool,
    updating: bool,
    said: &std::sync::atomic::AtomicBool,
) -> bool {
    !granted && !updating && !said.swap(true, std::sync::atomic::Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const ADHOC: &str = "Executable=/opt/homebrew/bin/paddock-guest\ndesignated => cdhash H\"0123456789abcdef0123456789abcdef01234567\"\n";
    const RIGHT: &str = "Executable=/x\ndesignated => identifier \"dev.paddock.guest\"\n";

    #[test]
    fn a_plain_adhoc_agent_gets_the_identifier() {
        let p = Path::new("/Users/demo/agent/paddock-guest");
        let calls = RefCell::new(Vec::new());
        let signed = RefCell::new(false);
        let r = ensure_identifier(p, |argv| {
            calls.borrow_mut().push(argv.to_vec());
            if argv.contains(&"--force".to_string()) {
                *signed.borrow_mut() = true;
                return Ok((true, String::new(), String::new()));
            }
            // codesign prints the requirement on stderr.
            let text = if *signed.borrow() { RIGHT } else { ADHOC };
            Ok((true, String::new(), text.into()))
        })
        .unwrap();
        assert!(r);
        let calls = calls.into_inner();
        assert_eq!(calls.len(), 3);
        assert_eq!(
            calls[1],
            vec![
                "/usr/bin/codesign",
                "--force",
                "--sign",
                "-",
                "--identifier",
                "dev.paddock.guest",
                "-r=designated => identifier \"dev.paddock.guest\"",
                "/Users/demo/agent/paddock-guest",
            ]
        );
    }

    #[test]
    fn a_right_agent_stays_as_it_is() {
        let p = Path::new("/x");
        let mut n = 0;
        let r = ensure_identifier(p, |_| {
            n += 1;
            Ok((true, RIGHT.into(), String::new()))
        })
        .unwrap();
        assert!(!r);
        assert_eq!(n, 1, "only the look");
    }

    #[test]
    fn a_failed_signature_is_an_error() {
        let p = Path::new("/x");
        let e = ensure_identifier(p, |argv| {
            if argv.contains(&"--force".to_string()) {
                Ok((false, String::new(), "codesign: no space".into()))
            } else {
                Ok((true, String::new(), ADHOC.into()))
            }
        })
        .unwrap_err();
        assert!(format!("{e:#}").contains("no space"), "{e:#}");
        // A signature that still lacks the identifier is one too.
        let e = ensure_identifier(p, |_| Ok((true, String::new(), ADHOC.into()))).unwrap_err();
        assert!(format!("{e:#}").contains("dev.paddock.guest"), "{e:#}");
    }

    #[test]
    fn the_missing_permission_is_said_once_and_not_during_an_update() {
        let said = std::sync::atomic::AtomicBool::new(false);
        assert!(!should_say_no_accessibility(true, false, &said));
        assert!(
            !should_say_no_accessibility(false, true, &said),
            "an update runs"
        );
        assert!(should_say_no_accessibility(false, false, &said));
        assert!(!should_say_no_accessibility(false, false, &said), "once");
        let line = text::agent_no_accessibility("chatgpt-desktop");
        for part in [
            "no Accessibility permission",
            "chatgpt-desktop",
            "paddock macvm permissions --repair chatgpt-desktop",
        ] {
            assert!(line.contains(part), "{part}: {line}");
        }
    }

    /// The formula of Homebrew signs the agent with the identifier and its
    /// requirement, as `build-guest.sh` does. A plain `--sign -` gave the
    /// agent of paddock 0.2.4 a signature that the TCC rows of the guest
    /// do not take, so the agent had no Accessibility permission.
    #[test]
    fn the_formula_signs_the_agent_with_its_identifier() {
        let formula = include_str!("../../packaging/homebrew/paddock.rb");
        let line = formula
            .lines()
            .skip_while(|l| !l.contains("paddock-guest is the agent"))
            .find(|l| l.contains("system \"codesign\""))
            .expect("the codesign line of paddock-guest");
        let call: String = formula
            .lines()
            .skip_while(|l| *l != line)
            .take_while(|l| !l.trim().is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            call.contains("\"--identifier\", \"dev.paddock.guest\""),
            "{call}"
        );
        assert!(
            call.contains(r#"-r=designated => identifier \"dev.paddock.guest\""#),
            "{call}"
        );
        assert!(call.contains("bin/\"paddock-guest\""), "{call}");
        let script = include_str!("../../packaging/macos/build-guest.sh");
        assert!(script.contains("--identifier dev.paddock.guest"));
    }
}
