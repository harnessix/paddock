use super::*;
use crate::macvm::diskimage::{Attached, Fsck};
use rusqlite::{params, Connection};

const SCHEMA: &str = "CREATE TABLE access (service TEXT NOT NULL, client TEXT NOT NULL, \
    client_type INTEGER NOT NULL, auth_value INTEGER NOT NULL, auth_reason INTEGER NOT NULL, \
    auth_version INTEGER NOT NULL, csreq BLOB, flags INTEGER, \
    indirect_object_identifier TEXT NOT NULL DEFAULT 'UNUSED', \
    PRIMARY KEY (service, client, client_type, indirect_object_identifier))";

/// The requirement that macOS wrote for the ad-hoc agent of one build.
const CDHASH: &[u8] = b"\xfa\xde\x0c\x00\x00\x00\x00\x28\x00\x00\x00\x01\x00\x00\x00\x08\x00\x00\x00\x14cdhash-of-one-build!";

/// A disk tool whose attach gives the Data folder of the image: the
/// folder `<image>.data`.
#[derive(Default)]
struct Folders {
    attached: Vec<PathBuf>,
    detached: usize,
}

impl DiskTool for Folders {
    fn attach(&mut self, image: &Path, _root: &Path) -> anyhow::Result<Attached> {
        self.attached.push(image.to_path_buf());
        Ok(Attached {
            disk: "/dev/disk9".into(),
            data: data_of(image),
        })
    }
    fn detach(&mut self, _a: &Attached) -> anyhow::Result<()> {
        self.detached += 1;
        Ok(())
    }
    fn fsck(&mut self, _image: &Path) -> anyhow::Result<Fsck> {
        Ok(Fsck::Clean)
    }
    fn clone_file(&mut self, _f: &Path, _t: &Path) -> anyhow::Result<()> {
        Ok(())
    }
}

fn data_of(image: &Path) -> PathBuf {
    let mut s = image.as_os_str().to_os_string();
    s.push(".data");
    PathBuf::from(s)
}

/// A system disk with the TCC rows of an agent of one build.
fn disk_with_pinned_rows(image: &Path) -> PathBuf {
    std::fs::write(image, b"disk").unwrap();
    let db = data_of(image).join(tcc::DB);
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    let c = Connection::open(&db).unwrap();
    c.execute_batch(SCHEMA).unwrap();
    for s in tcc::SERVICES {
        c.execute(
            "INSERT INTO access (service, client, client_type, auth_value, auth_reason, auth_version, csreq, flags) VALUES (?1, ?2, 1, 2, 3, 1, ?3, 0)",
            params![s, tcc::CLIENT, CDHASH],
        )
        .unwrap();
    }
    db
}

fn csreqs(db: &Path) -> Vec<Vec<u8>> {
    let c = Connection::open(db).unwrap();
    let mut st = c
        .prepare("SELECT csreq FROM access WHERE client = ?1 ORDER BY service")
        .unwrap();
    st.query_map(params![tcc::CLIENT], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

/// The field case of 0.2.4: the golden and the profile carry rows pinned
/// to the agent of one build. The repair pins both to the identifier, the
/// profile loses its saved state (a cold boot reads the rows), and the
/// data disk is not touched.
#[test]
fn the_repair_pins_the_golden_and_a_stopped_profile() {
    let t = tempfile::tempdir().unwrap();
    let layout = Layout::at(t.path().join("macvm"));
    std::fs::create_dir_all(&layout.golden.dir).unwrap();
    let golden_db = disk_with_pinned_rows(&layout.golden.disk);
    seal_file(&layout.golden.disk).unwrap();
    let profile = layout.profile("chatgpt-desktop", "default");
    std::fs::create_dir_all(&profile.dir).unwrap();
    let profile_db = disk_with_pinned_rows(&profile.system());
    std::fs::write(profile.state(), b"saved state").unwrap();
    std::fs::write(profile.data(), b"the home").unwrap();
    write(
        &profile,
        &Permissions {
            accessibility: false,
            screen_recording: false,
            t: 1,
        },
    )
    .unwrap();
    let all = targets(&layout, None);
    assert_eq!(all.len(), 2);
    assert_eq!(targets(&layout, Some("chatgpt-desktop")).len(), 1);
    assert!(targets(&layout, Some("other")).is_empty());
    let mut tool = Folders::default();
    let done = repair(&all, &mut tool, &t.path().join("mnt"));
    assert!(done.iter().all(|d| d.ok), "{done:?}");
    assert_eq!(done[0].label, "golden");
    assert_eq!(done[1].label, "chatgpt-desktop/default");
    assert!(done[1].line.contains("cold boot"), "{}", done[1].line);
    assert_eq!(tool.detached, 2);
    let id = tcc::identifier_requirement(tcc::IDENTIFIER);
    for db in [&golden_db, &profile_db] {
        assert_eq!(csreqs(db), vec![id.clone(); tcc::SERVICES.len()]);
    }
    assert!(!profile.state().exists(), "a cold boot reads the rows");
    assert_eq!(std::fs::read(profile.data()).unwrap(), b"the home");
    assert!(read(&profile).is_none(), "the next session reports again");
    assert!(
        crate::macvm::manage::sealed_ok(&layout.golden.disk),
        "the golden is sealed again"
    );
    // A second run finds nothing to change.
    let again = repair(&all, &mut tool, &t.path().join("mnt"));
    assert!(again.iter().all(|d| d.ok && !d.line.contains("again")));
}

#[test]
fn a_running_profile_is_skipped_with_its_line() {
    let t = tempfile::tempdir().unwrap();
    let layout = Layout::at(t.path().join("macvm"));
    let profile = layout.profile("chatgpt-desktop", "default");
    std::fs::create_dir_all(&profile.dir).unwrap();
    let db = disk_with_pinned_rows(&profile.system());
    let _running = ProfileLock::take(&profile).unwrap();
    let mut tool = Folders::default();
    let done = repair(&targets(&layout, None), &mut tool, &t.path().join("mnt"));
    assert_eq!(done.len(), 1);
    assert!(!done[0].ok);
    assert!(
        done[0].line.contains("its session runs"),
        "{}",
        done[0].line
    );
    assert!(
        tool.attached.is_empty(),
        "the disk of a running VM stays shut"
    );
    assert_eq!(csreqs(&db), vec![CDHASH.to_vec(); tcc::SERVICES.len()]);
}

#[test]
fn the_report_of_a_session_is_kept_when_it_changes() {
    let t = tempfile::tempdir().unwrap();
    let profile = Profile::new(t.path());
    assert!(read(&profile).is_none());
    let none = Permissions::default();
    assert_eq!(none.missing(), vec!["Accessibility", "Screen Recording"]);
    assert!(!none.complete());
    let all = Permissions {
        accessibility: true,
        screen_recording: true,
        t: 5,
    };
    assert!(all.missing().is_empty() && all.complete());
    assert_eq!(changed(None, all), Some(all));
    assert_eq!(changed(Some(all), Permissions { t: 9, ..all }), None);
    assert_eq!(changed(Some(all), none), Some(none));
    write(&profile, &all).unwrap();
    assert_eq!(read(&profile), Some(all));
}
