//! The repair of the agent's permissions in a TCC database: every row of
//! the agent gets the code requirement `identifier "dev.paddock.guest"`
//! and the value allowed. `allow` keeps the requirement that macOS wrote
//! for the agent that asked first; with an ad-hoc signature that is the
//! hash of one build (`cdhash H"…"`), and every update of the agent then
//! lost the permissions. A pinned row stays valid for every agent that
//! paddock signs (`agent_sign.rs`).

use super::*;

/// What the repair did to the rows of the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pinned {
    /// Rows whose requirement named something else, now the identifier.
    pub repinned: usize,
    /// What `allow` did then: the first service.
    pub allowed: Patched,
}

/// Pin the agent's rows of `services` in `db` to the identifier
/// requirement, and allow them; a missing row is inserted.
pub fn pin(db: &Path, services: &[&str]) -> Result<Pinned> {
    let req = identifier_requirement(IDENTIFIER);
    guarded(db, || {
        let repinned = repin_open(db, services, &req)?;
        let allowed = allow_open(db, services, || Ok(req.clone()))?;
        Ok(Pinned { repinned, allowed })
    })
}

fn repin_open(db: &Path, services: &[&str], req: &[u8]) -> Result<usize> {
    let mut c = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| text::cannot_open(db))?;
    c.busy_timeout(std::time::Duration::from_secs(5))?;
    let columns = columns(&c)?;
    if let Some(missing) = NEEDED
        .iter()
        .find(|n| !columns.iter().any(|(c, _)| c == *n))
    {
        return Err(anyhow!(text::tcc_schema_unknown(db, missing)));
    }
    let tx = c.transaction()?;
    let mut n = 0;
    for service in services {
        n += tx.execute(
            "UPDATE access SET csreq = ?1 WHERE service = ?2 AND client = ?3 AND client_type = ?4 \
             AND (csreq IS NULL OR csreq != ?1)",
            params![req, service, CLIENT, CLIENT_TYPE_PATH],
        )?;
    }
    tx.commit()?;
    c.close().map_err(|(_, e)| e)?;
    Ok(n)
}

/// The repair of a stopped system disk: attach, pin the system rows (and
/// the user's rows when the user's database is on this disk), detach. The
/// detach runs whatever the repair did.
pub fn pin_disk(tool: &mut dyn DiskTool, disk: &Path, mnt: &Path) -> Result<Pinned> {
    tool.detach_stale(mnt);
    let a: Attached = tool.attach(disk, mnt)?;
    let r = pin(&a.data.join(DB), SERVICES).and_then(|p| {
        let user = a.data.join(USER_DB);
        if user.is_file() {
            pin(&user, USER_SERVICES)?;
        }
        Ok(p)
    });
    let d = tool.detach(&a);
    crate::macvm::diskimage::remove_mount_root(mnt);
    let pinned = r?;
    d?;
    Ok(pinned)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{db_with, service_csreq, CDHASH_REQ_PUB};
    use super::*;

    /// The field case: macOS wrote the rows for the ad-hoc agent of one
    /// build, with its hash as the requirement. `allow` keeps it, so the
    /// updated agent had no permission. The repair pins the identifier.
    #[test]
    fn a_row_pinned_to_one_build_gets_the_identifier() {
        let t = tempfile::tempdir().unwrap();
        let p = db_with(t.path(), ACCESSIBILITY, 2, Some(CDHASH_REQ_PUB));
        let id = identifier_requirement(IDENTIFIER);
        let got = pin(&p, SERVICES).unwrap();
        assert_eq!(got.repinned, 1);
        for s in SERVICES {
            let (value, csreq) = service_csreq(&p, s).unwrap();
            assert_eq!(value, ALLOWED, "{s}");
            assert_eq!(csreq.as_deref(), Some(id.as_slice()), "{s}");
        }
        // A second repair changes nothing.
        let again = pin(&p, SERVICES).unwrap();
        assert_eq!(again.repinned, 0);
        assert_eq!(again.allowed, Patched::Already);
        for s in side_files(&p) {
            assert!(!s.exists(), "{} stayed", s.display());
        }
    }

    #[test]
    fn a_denied_row_and_missing_rows_are_allowed_with_the_identifier() {
        let t = tempfile::tempdir().unwrap();
        let p = db_with(t.path(), SCREEN_CAPTURE, 0, None);
        pin(&p, SERVICES).unwrap();
        let id = identifier_requirement(IDENTIFIER);
        for s in SERVICES {
            assert_eq!(
                service_csreq(&p, s).unwrap(),
                (ALLOWED, Some(id.clone())),
                "{s}"
            );
        }
        assert!(pin(&t.path().join("none.db"), SERVICES).is_err());
    }
}
