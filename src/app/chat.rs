//! A chat app (a profile with `folders_optional`) starts without a project
//! folder. It gets an empty private folder of its own, which paddock makes.

use crate::env::HostEnv;
use anyhow::{bail, Context as _, Result};
use std::path::PathBuf;

/// The folder of an app started with no folder: its own empty folder under
/// paddock's data, or the refusal of an app that needs a project folder.
/// The folder guard of the runs does not apply: paddock made this folder,
/// and a symlink in its place is refused.
pub fn folder(env: &HostEnv, name: &str) -> Result<PathBuf> {
    let optional = super::app_profile(env, name)
        .ok()
        .and_then(|p| p.app)
        .is_some_and(|a| a.folders_optional);
    if !optional {
        bail!(
            "no workspace folders for {name}. Name them: paddock app run {name} ~/src/project, \
             or save them: paddock app install {name} ~/src/project"
        );
    }
    let dir = env.paddock_data().join("app-folders").join(name);
    if std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
        bail!("{} is a symlink; remove it and start again", dir.display());
    }
    crate::privfs::dir(&dir).with_context(|| format!("cannot make {}", dir.display()))?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::super::roots;
    use super::super::tests::test_env;

    #[test]
    fn a_chat_app_starts_with_an_empty_private_folder_and_an_editor_needs_one() {
        let t = tempfile::tempdir().unwrap();
        let env = test_env(t.path());
        std::fs::create_dir_all(&env.home).unwrap();
        // chatgpt-desktop says folders_optional: no refusal, its own empty folder.
        let chat = roots(&env, "chatgpt-desktop", &[]).unwrap();
        assert_eq!(chat.len(), 1);
        assert!(chat[0].ends_with("app-folders/chatgpt-desktop"), "{chat:?}");
        assert!(chat[0].is_dir());
        assert_eq!(std::fs::read_dir(&chat[0]).unwrap().count(), 0);
        // The folder guard of the start lets it through.
        crate::folder_check::enforce(&env, &chat[0], false, true).unwrap();
        // vscode needs a folder: the refusal stays.
        let e = roots(&env, "vscode", &[]).unwrap_err().to_string();
        assert!(e.contains("no workspace folders for vscode"), "{e}");
    }
}
