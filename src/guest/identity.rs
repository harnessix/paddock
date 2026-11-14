//! Who connects to the guest proxy: the process behind a loopback connection,
//! its executable, its code signature and the outermost app of its parent
//! chain.
//!
//! The pure parts have Linux tests: the parent chain walk, the cache, the
//! `netstat` line parser of the fallback. The macOS parts read
//! `net.inet.tcp.pcblist_n` (`so_e_pid` names the process of a loopback
//! connection; `so_last_pid` is 0 there), fall back to
//! the open files of each process of the agent's user (`proc_pidfdinfo`,
//! as `lsof`), then `netstat -anv`, read the path with `proc_pidpath`, and
//! ask the Security framework for the signature.

#[cfg(target_os = "macos")]
use crate::macvm::proto::Identity;
use crate::mark::ProcTable;
use std::collections::{HashMap, VecDeque};

/// The cache keeps this many entries, by `(pid, path)`. The oldest goes
/// first.
pub const CACHE_MAX: usize = 1024;
/// The parent chain is followed this far at most.
const CHAIN_MAX: usize = 64;

/// The signature of a process: its bundle identifier, its team and its
/// executable path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Signing {
    pub bundle: Option<String>,
    pub team: Option<String>,
    pub path: Option<String>,
}

/// The outermost app above `pid` in the process table: the bundle of the
/// highest ancestor that has one, so a helper (a Chromium network process,
/// a Go sidecar, a `curl` from an app's shell) is named after its app.
/// `None` when no ancestor has a bundle.
pub fn outer_app(
    pid: u32,
    table: &ProcTable,
    mut bundle_of: impl FnMut(u32) -> Option<String>,
) -> Option<String> {
    let mut outer = None;
    let mut cur = pid;
    for _ in 0..CHAIN_MAX {
        let Some(&parent) = table.get(&cur) else {
            break;
        };
        if parent == 0 || parent == 1 || parent == cur {
            break;
        }
        if let Some(b) = bundle_of(parent) {
            outer = Some(b);
        }
        cur = parent;
    }
    outer
}

/// Signatures by `(pid, path)`: a pid is reused after an exit, so the
/// path is part of the key.
#[derive(Default)]
pub struct Cache {
    map: HashMap<(u32, String), Signing>,
    order: VecDeque<(u32, String)>,
}

impl Cache {
    pub fn get(&self, pid: u32, path: &str) -> Option<&Signing> {
        self.map.get(&(pid, path.to_string()))
    }

    pub fn put(&mut self, pid: u32, path: &str, s: Signing) {
        let key = (pid, path.to_string());
        if self.map.insert(key.clone(), s).is_none() {
            self.order.push_back(key);
        }
        while self.map.len() > CACHE_MAX {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// The pid column of `netstat -anv -p tcp` for the TCP socket whose local
/// port is `port`. The columns on macOS: proto, recv-q, send-q, local
/// address (`127.0.0.1.3128`), foreign address, state, rhiwat, shiwat,
/// pid, epid, and more. The `epid` names the process of a loopback
/// connection when `pid` is 0, as `so_e_pid` does.
pub fn parse_netstat(output: &str, port: u16) -> Option<u32> {
    let suffix = format!(".{port}");
    for line in output.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 10 || !f[0].starts_with("tcp") || !f[3].ends_with(&suffix) {
            continue;
        }
        // macOS 26 and later: a `process:pid` column after the byte counts.
        if let Some(pid) = f[6..].iter().find_map(|t| {
            let (name, pid) = t.rsplit_once(':')?;
            (!name.is_empty()).then_some(())?;
            pid.parse::<u32>().ok()
        }) {
            return (pid != 0).then_some(pid);
        }
        // Earlier releases: the `pid` and `epid` columns.
        let pid: u32 = f[8].parse().ok()?;
        let epid: u32 = f[9].parse().unwrap_or(0);
        return Some(if pid != 0 { pid } else { epid }).filter(|p| *p != 0);
    }
    None
}

/// `so_last_pid` in `xsocket_n`, after `so_uid` at 64.
pub const SO_LAST_PID: usize = 68;
/// `so_e_pid` in `xsocket_n`: the process a daemon acts for.
pub const SO_E_PID: usize = 72;

/// The search over the buffer of `net.inet.tcp.pcblist_n`, apart from the
/// sysctl: a header of `xig_len` bytes, then records of `xi_len`,
/// `xi_kind` and the structure, each starting on an 8-byte boundary.
/// Kind 0x10 is `xinpcb_n` with the foreign port at 16 and the local port
/// at 18 (network order). Kind 0x01 is `xsocket_n` (pids at
/// [`SO_LAST_PID`] and [`SO_E_PID`]). The inpcb record comes before its
/// socket. Measured on macOS 27.2: a record of 204 bytes is followed by
/// padding, and without the rounding the walk stops after a few records.
pub fn pcblist_find(buf: &[u8], port: u16) -> Option<u32> {
    let u32_at = |o: usize| {
        buf.get(o..o + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let i32_at = |o: usize| u32_at(o).map(|v| v as i32);
    let u16_be = |o: usize| buf.get(o..o + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let mut off = u32_at(0)? as usize;
    let mut lport: Option<u16> = None;
    while off + 8 <= buf.len() {
        let rlen = u32_at(off)? as usize;
        let kind = u32_at(off + 4)?;
        if rlen < 8 || off + rlen > buf.len() {
            break;
        }
        match kind {
            0x10 => lport = u16_be(off + 18),
            0x01 if lport.take() == Some(port) => {
                let e_pid = i32_at(off + SO_E_PID)?;
                let last = i32_at(off + SO_LAST_PID)?;
                let pid = if e_pid > 0 { e_pid } else { last };
                return (pid > 0).then_some(pid as u32);
            }
            0x01 => lport = None,
            _ => {}
        }
        off += rlen.next_multiple_of(8);
    }
    None
}

/// `struct socket_fdinfo` of `<sys/proc_info.h>`, as `proc_pidfdinfo`
/// with `PROC_PIDFDSOCKETINFO` fills it: a `proc_fileinfo` of 24 bytes,
/// then `socket_info` with `vinfo_stat` (136 bytes), two handles, type,
/// protocol and family (`soi_family` at 24 + 160), the shorts, the two
/// `sockbuf_info` of 24 bytes, `soi_kind` (24 + 232) and the union of
/// `in_sockinfo` at 24 + 240: `insi_fport`, then `insi_lport`, each an
/// `int` that holds the port in network order. `lsof` reads the same.
pub const FDINFO_FAMILY: usize = 24 + 160;
pub const FDINFO_KIND: usize = 24 + 232;
pub const FDINFO_FPORT: usize = 24 + 240;
pub const FDINFO_LPORT: usize = 24 + 244;
/// The buffer for one `socket_fdinfo`: larger than the structure.
pub const FDINFO_BUF: usize = 2048;
/// `AF_INET` and `AF_INET6` of macOS.
const AF_INET: i32 = 2;
const AF_INET6: i32 = 30;
/// `SOCKINFO_IN` and `SOCKINFO_TCP`.
const SOCKINFO_IN: i32 = 1;
const SOCKINFO_TCP: i32 = 2;

/// The local and the foreign port of an Internet socket in a
/// `socket_fdinfo` buffer, or `None` for another kind of socket or a
/// short buffer.
pub fn fdinfo_ports(buf: &[u8]) -> Option<(u16, u16)> {
    let i32_at = |o: usize| {
        buf.get(o..o + 4)
            .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let port_at = |o: usize| buf.get(o..o + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let family = i32_at(FDINFO_FAMILY)?;
    let kind = i32_at(FDINFO_KIND)?;
    if !matches!(family, AF_INET | AF_INET6) || !matches!(kind, SOCKINFO_IN | SOCKINFO_TCP) {
        return None;
    }
    Some((port_at(FDINFO_LPORT)?, port_at(FDINFO_FPORT)?))
}

/// The process that holds the client side of a loopback connection, by
/// the open files of each process, as `lsof` finds it: the socket whose
/// local port is `local` and whose foreign port is `remote` (the proxy
/// port). `fds` gives the socket descriptors of a pid, `info` the
/// `socket_fdinfo` of one. The kernel gives the files of the processes of
/// the agent's own user, so this finds the app and its helpers, also when
/// the socket list of the system names no process.
pub fn find_by_fds(
    pids: impl IntoIterator<Item = u32>,
    mut fds: impl FnMut(u32) -> Vec<i32>,
    mut info: impl FnMut(u32, i32) -> Option<Vec<u8>>,
    local: u16,
    remote: u16,
) -> Option<u32> {
    for pid in pids {
        if pid == 0 {
            continue;
        }
        for fd in fds(pid) {
            let Some(buf) = info(pid, fd) else {
                continue;
            };
            if fdinfo_ports(&buf) == Some((local, remote)) {
                return Some(pid);
            }
        }
    }
    None
}

/// Which way the lookup named the process, or why it could not: for the
/// one line of the guest log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    Pcblist(u32),
    Files(u32),
    Netstat(u32),
    /// No way named it: the socket list of the system gave no pid, no
    /// process of the agent's user holds the socket, and `netstat` named
    /// none either. A process of another user (a daemon of the system)
    /// stays unknown.
    Nothing,
}

impl Found {
    pub fn pid(self) -> Option<u32> {
        match self {
            Found::Pcblist(p) | Found::Files(p) | Found::Netstat(p) => Some(p),
            Found::Nothing => None,
        }
    }
}

/// The ways in order, each tried only when the one before found nothing.
pub fn first_found(
    pcblist: impl FnOnce() -> Option<u32>,
    files: impl FnOnce() -> Option<u32>,
    netstat: impl FnOnce() -> Option<u32>,
) -> Found {
    if let Some(p) = pcblist() {
        return Found::Pcblist(p);
    }
    if let Some(p) = files() {
        return Found::Files(p);
    }
    netstat().map(Found::Netstat).unwrap_or(Found::Nothing)
}

/// The identity of the process behind a loopback connection from
/// `local_port` of the client side.
#[cfg(target_os = "macos")]
pub fn lookup(local_port: u16) -> Identity {
    use std::sync::Mutex;
    static CACHE: Mutex<Option<Cache>> = Mutex::new(None);
    let Some(pid) = peer_pid(local_port) else {
        return Identity::default();
    };
    let path = macos::path_of(pid);
    let key_path = path.clone().unwrap_or_default();
    let signing = {
        let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let cache = guard.get_or_insert_with(Cache::default);
        match cache.get(pid, &key_path) {
            Some(s) => s.clone(),
            None => {
                let s = macos::signing(pid, path.clone());
                cache.put(pid, &key_path, s.clone());
                s
            }
        }
    };
    let table = crate::mark::procs::proc_table();
    let parent_app = outer_app(pid, &table, |p| macos::signing(p, macos::path_of(p)).bundle);
    Identity {
        pid: Some(pid),
        app: signing.bundle,
        team: signing.team,
        path: signing.path,
        parent_app,
    }
}

/// The pid behind the local port of a TCP connection to the proxy:
/// `pcblist_n` first, the open files of the processes second, `netstat`
/// third. The first miss of a session and each way that worked after a
/// miss go to the guest log once.
#[cfg(target_os = "macos")]
pub fn peer_pid(local_port: u16) -> Option<u32> {
    use std::sync::atomic::{AtomicU8, Ordering};
    static SAID: AtomicU8 = AtomicU8::new(0);
    let found = first_found(
        || macos::pcblist_pid(local_port),
        || macos::files_pid(local_port, super::proxy::PORT),
        || {
            let out = std::process::Command::new("/usr/sbin/netstat")
                .args(["-anv", "-p", "tcp"])
                .output()
                .ok()?;
            parse_netstat(&String::from_utf8_lossy(&out.stdout), local_port)
        },
    );
    let bit = match found {
        Found::Pcblist(_) => 0,
        Found::Files(_) => 1,
        Found::Netstat(_) => 2,
        Found::Nothing => 4,
    };
    if bit != 0 && SAID.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        match found {
            Found::Nothing => log::warn!(
                "proxy: no process for the connection from port {local_port}: the socket list gave no pid, no process of this user holds the socket, and netstat named none"
            ),
            other => log::info!("proxy: the socket list gave no pid; found {other:?}"),
        }
    }
    found.pid()
}

#[cfg(target_os = "macos")]
mod macos {
    use super::Signing;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSDictionary, NSNumber, NSString};
    use std::ffi::{c_void, CString};

    /// The sysctl buffer: see [`super::pcblist_find`].
    pub fn pcblist_pid(port: u16) -> Option<u32> {
        let name = CString::new("net.inet.tcp.pcblist_n").ok()?;
        let mut len: libc::size_t = 0;
        // SAFETY: a size query with a null buffer.
        if unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                std::ptr::null_mut(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        } != 0
        {
            return None;
        }
        let mut buf = vec![0u8; len + 4096];
        let mut len2: libc::size_t = buf.len();
        // SAFETY: the buffer is as long as len2 says.
        if unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                buf.as_mut_ptr().cast(),
                &mut len2,
                std::ptr::null_mut(),
                0,
            )
        } != 0
        {
            return None;
        }
        buf.truncate(len2);
        super::pcblist_find(&buf, port)
    }

    /// `PROC_PIDFDSOCKETINFO` of `<sys/proc_info.h>`.
    const PROC_PIDFDSOCKETINFO: i32 = 3;

    /// The pid that holds the socket from `local` to `remote`, by the open
    /// files of every process: see [`super::find_by_fds`]. The pid of the
    /// last match is tried first.
    pub fn files_pid(local: u16, remote: u16) -> Option<u32> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static LAST: AtomicU32 = AtomicU32::new(0);
        let mut pids = vec![0i32; 8192];
        // SAFETY: the buffer is as long as the size says.
        let n = unsafe {
            libc::proc_listallpids(
                pids.as_mut_ptr().cast(),
                (pids.len() * std::mem::size_of::<i32>()) as i32,
            )
        };
        if n <= 0 {
            return None;
        }
        pids.truncate((n as usize).min(pids.len()));
        let last = LAST.load(Ordering::Relaxed);
        let order = std::iter::once(last).filter(|p| *p != 0).chain(
            pids.iter()
                .filter(|p| **p > 0)
                .map(|p| *p as u32)
                .filter(|p| *p != last),
        );
        let found = super::find_by_fds(order, socket_fds, socket_info, local, remote)?;
        LAST.store(found, Ordering::Relaxed);
        Some(found)
    }

    /// The socket descriptors of a process: empty for a process of
    /// another user, which the kernel does not show.
    fn socket_fds(pid: u32) -> Vec<i32> {
        let size = std::mem::size_of::<libc::proc_fdinfo>();
        let mut fds: Vec<libc::proc_fdinfo> = Vec::with_capacity(1024);
        // SAFETY: the buffer holds 1024 entries, the size says so.
        let n = unsafe {
            libc::proc_pidinfo(
                pid as i32,
                libc::PROC_PIDLISTFDS,
                0,
                fds.as_mut_ptr().cast(),
                (fds.capacity() * size) as i32,
            )
        };
        if n <= 0 {
            return Vec::new();
        }
        // SAFETY: the kernel wrote `n` bytes of whole entries.
        unsafe { fds.set_len((n as usize / size).min(fds.capacity())) };
        fds.iter()
            .filter(|f| f.proc_fdtype == libc::PROX_FDTYPE_SOCKET as u32)
            .map(|f| f.proc_fd)
            .collect()
    }

    /// The `socket_fdinfo` of one descriptor.
    fn socket_info(pid: u32, fd: i32) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; super::FDINFO_BUF];
        // SAFETY: the buffer is as long as the size says.
        let n = unsafe {
            libc::proc_pidfdinfo(
                pid as i32,
                fd,
                PROC_PIDFDSOCKETINFO,
                buf.as_mut_ptr().cast(),
                buf.len() as i32,
            )
        };
        if n <= 0 {
            return None;
        }
        buf.truncate(n as usize);
        Some(buf)
    }

    /// The executable path of a process.
    pub fn path_of(pid: u32) -> Option<String> {
        let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        // SAFETY: the buffer is as long as the size says.
        let n =
            unsafe { libc::proc_pidpath(pid as i32, buf.as_mut_ptr().cast(), buf.len() as u32) };
        if n <= 0 {
            return None;
        }
        buf.truncate(n as usize);
        String::from_utf8(buf).ok()
    }

    #[link(name = "Security", kind = "framework")]
    extern "C" {
        static kSecGuestAttributePid: *const NSString;
        static kSecCodeInfoIdentifier: *const NSString;
        static kSecCodeInfoTeamIdentifier: *const NSString;
        fn SecCodeCopyGuestWithAttributes(
            host: *const c_void,
            attributes: *const NSDictionary<NSString, NSNumber>,
            flags: u32,
            guest: *mut *const c_void,
        ) -> i32;
        fn SecCodeCopySigningInformation(
            code: *const c_void,
            flags: u32,
            information: *mut *const NSDictionary<NSString, AnyObject>,
        ) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    /// `kSecCSSigningInformation`.
    const SIGNING_INFORMATION: u32 = 1 << 1;

    /// The bundle identifier and team of the running code of `pid`, from
    /// its signature. A process with no signature, or one that the
    /// framework will not name, gets `None` for both.
    pub fn signing(pid: u32, path: Option<String>) -> Signing {
        let mut out = Signing {
            bundle: None,
            team: None,
            path,
        };
        // SAFETY: the Security constants are CFStrings, toll-free NSString.
        let pid_key: &NSString = unsafe { &*kSecGuestAttributePid };
        let attrs =
            NSDictionary::from_retained_objects(&[pid_key], &[NSNumber::new_i32(pid as i32)]);
        let mut code: *const c_void = std::ptr::null();
        // SAFETY: a null host means the system, the dictionary lives for the call.
        let status = unsafe {
            SecCodeCopyGuestWithAttributes(
                std::ptr::null(),
                &*attrs as *const NSDictionary<NSString, NSNumber>,
                0,
                &mut code,
            )
        };
        if status != 0 || code.is_null() {
            return out;
        }
        let mut info: *const NSDictionary<NSString, AnyObject> = std::ptr::null();
        // SAFETY: code is a valid SecCodeRef that we own.
        let status = unsafe { SecCodeCopySigningInformation(code, SIGNING_INFORMATION, &mut info) };
        // SAFETY: the Copy rule: we own `code`.
        unsafe { CFRelease(code) };
        if status != 0 || info.is_null() {
            return out;
        }
        // SAFETY: the Copy rule: we own `info`, and it is a CFDictionary,
        // toll-free NSDictionary.
        let info: Retained<NSDictionary<NSString, AnyObject>> =
            unsafe { Retained::from_raw(info as *mut _) }.expect("a dictionary");
        let text = |key: *const NSString| -> Option<String> {
            // SAFETY: the Security constants are CFStrings.
            let key: &NSString = unsafe { &*key };
            let value = info.objectForKey(key)?;
            let s: Retained<NSString> = value.downcast::<NSString>().ok()?;
            let s = s.to_string();
            (!s.is_empty()).then_some(s)
        };
        // SAFETY: the constants of Security.framework.
        out.bundle = text(unsafe { kSecCodeInfoIdentifier });
        out.team = text(unsafe { kSecCodeInfoTeamIdentifier });
        out
    }
}

#[cfg(test)]
#[path = "identity_tests.rs"]
mod tests;
