//! macOS has no parent-death signal. A single process-wide watcher process is
//! started lazily on the first bound spawn, outside any `pre_exec` hook, so
//! child spawns use `posix_spawn` directly without double-forking or running
//! per-spawn file-descriptor close loops.
//!
//! The parent registers each newly spawned, unreaped child PID with the watcher
//! over a Unix domain `socketpair` and waits for acknowledgment before
//! returning the `Child`. The watcher monitors both this process and every
//! registered child with a `kqueue` (`EVFILT_PROC` | `NOTE_EXIT` | `EV_ONESHOT`).
//! When a child exits, the watcher forgets its PID. When this process exits
//! (normally or via `SIGKILL`), the watcher first drains every pending child
//! `NOTE_EXIT` event so exited/recycled PIDs are never signalled, then sends
//! `SIGKILL` to every remaining live bound child and exits.
//!
//! The watcher is a process like any other and can be killed. This side keeps
//! the pids it bound, so the next bound spawn to find the watcher gone starts
//! another and binds the surviving children to it again.

use std::io;
use std::mem::{size_of, zeroed};
use std::ptr;
use std::sync::{Mutex, MutexGuard, PoisonError};

use tokio::process::{Child, Command};

/// Protocol bytes on the parent <-> watcher Unix domain socketpair.
const READY_BYTE: u8 = b'R';
const ACK_OK: u8 = b'O';
const ACK_ERR: u8 = b'E';

/// Fallback page size if `sysconf(_SC_PAGESIZE)` returns an unexpected value.
const FALLBACK_PAGE_SIZE: usize = 16_384;

// global-state: one process-wide watcher process tracks every bound child over
// a socketpair and terminates them if this process dies, avoiding fork() inside
// pre_exec (and per-spawn fd-closing loops) on every child spawn.
static BOUND_CHILDREN: Mutex<BoundChildren> = Mutex::new(BoundChildren {
    watcher: None,
    pids: Vec::new(),
});

fn bound_children() -> MutexGuard<'static, BoundChildren> {
    BOUND_CHILDREN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

pub(super) async fn spawn(mut command: Command) -> io::Result<Child> {
    // Before the spawn, so a child is never started that cannot be bound.
    bound_children().watcher()?;
    let mut child = command.spawn()?;
    if let Some(pid) = child.id().and_then(|id| libc::pid_t::try_from(id).ok()) {
        if let Err(error) = bound_children().bind(pid) {
            let _ = child.start_kill();
            return Err(error);
        }
    }
    Ok(child)
}

/// The children this process bound, and the watcher that ends them with it.
struct BoundChildren {
    watcher: Option<Watcher>,
    /// Pids bound so far, less those seen to have exited.
    pids: Vec<libc::pid_t>,
}

impl BoundChildren {
    /// The watcher, started and told of every child still running if there is
    /// none. A failed start is an error for this call only.
    fn watcher(&mut self) -> io::Result<&Watcher> {
        let watcher = match self.watcher.take() {
            Some(watcher) => watcher,
            None => {
                let watcher = Watcher::start()?;
                self.forget_exited();
                for pid in &self.pids {
                    match watcher.register(*pid) {
                        Ok(()) => {}
                        Err(Unbound::Refused) => {
                            tracing::error!(pid, "Could not bind a running child again");
                        }
                        Err(lost @ Unbound::WatcherLost) => return Err(lost.into()),
                    }
                }
                watcher
            }
        };
        Ok(self.watcher.insert(watcher))
    }

    fn bind(&mut self, pid: libc::pid_t) -> io::Result<()> {
        let mut bound = self.watcher()?.register(pid);
        if bound == Err(Unbound::WatcherLost) {
            tracing::warn!("The macOS process watcher is gone; starting another");
            self.watcher = None;
            bound = self.watcher()?.register(pid);
        }
        bound?;
        self.forget_exited();
        self.pids.push(pid);
        Ok(())
    }

    fn forget_exited(&mut self) {
        self.pids.retain(|pid| is_running_child(*pid));
    }
}

/// Whether `pid` is a child of this process that has not exited. False once it
/// is reaped, when the kernel may give its pid to a process that is not ours.
#[allow(unsafe_code)]
fn is_running_child(pid: libc::pid_t) -> bool {
    // SAFETY: `libc::siginfo_t` is a C POD struct whose all-zero representation
    // is valid, and `waitid` with `WNOWAIT` leaves the child for its owner to reap.
    unsafe {
        let mut info: libc::siginfo_t = zeroed();
        // With `WNOHANG` a running child leaves `info` untouched.
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        ) == 0
            && info.si_pid == 0
    }
}

/// Why a child could not be bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unbound {
    /// The watcher is gone, and with it every binding it held.
    WatcherLost,
    /// The watcher runs and could not watch this pid.
    Refused,
}

impl From<Unbound> for io::Error {
    fn from(unbound: Unbound) -> Self {
        io::Error::other(match unbound {
            Unbound::WatcherLost => "macOS process watcher closed before binding child pid",
            Unbound::Refused => "macOS process watcher failed to bind child pid",
        })
    }
}

/// This process's end of a running watcher.
struct Watcher {
    pid: libc::pid_t,
    fd: libc::c_int,
}

impl Drop for Watcher {
    /// A watcher takes its socket closing for the end of this process and
    /// kills every child it tracks, so it is ended and reaped before that.
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: `pid` is our unreaped direct child and `fd` is open and owned here.
        unsafe {
            libc::kill(self.pid, libc::SIGKILL);
            waitpid_eintr(self.pid);
            libc::close(self.fd);
        }
    }
}

/// Computes an upper bound on file descriptors the watcher must close once at
/// startup by inspecting `/dev/fd` in the parent before `fork()`.
fn close_fd_limit(keep_fd: libc::c_int) -> libc::c_int {
    // SAFETY: `getdtablesize` takes no arguments and cannot fail.
    #[allow(unsafe_code)]
    let table_size = unsafe { libc::getdtablesize() }.max(0);
    let highest_open = std::fs::read_dir("/dev/fd").ok().and_then(|entries| {
        entries
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().to_str()?.parse::<libc::c_int>().ok())
            .max()
    });
    match highest_open {
        Some(max_fd) => max_fd
            .max(keep_fd)
            .saturating_add(1024)
            .min(table_size.max(keep_fd.saturating_add(1))),
        None => {
            // Fallback only if `/dev/fd` is unavailable: macOS allows raising
            // RLIMIT_NOFILE into the millions, so keep the one-time scan bounded.
            const FALLBACK_MAX_CLOSE_FDS: libc::c_int = 65_536;
            table_size.clamp(
                keep_fd.saturating_add(1),
                FALLBACK_MAX_CLOSE_FDS.max(keep_fd.saturating_add(1)),
            )
        }
    }
}

impl Watcher {
    #[allow(unsafe_code)]
    fn start() -> io::Result<Self> {
        let mut fds: [libc::c_int; 2] = [-1, -1];
        // SAFETY: `fds` is a valid 2-element array for `socketpair`.
        if unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, fds.as_mut_ptr()) } != 0 {
            return Err(last_error("socketpair"));
        }
        let [parent_fd, child_fd] = fds;

        // SAFETY: both descriptors were just opened by `socketpair`.
        let configured =
            unsafe { configure_socket(parent_fd).and_then(|()| configure_socket(child_fd)) };
        if let Err(error) = configured {
            // SAFETY: both descriptors are open and owned here.
            unsafe {
                libc::close(parent_fd);
                libc::close(child_fd);
            }
            return Err(error);
        }

        let lattice = std::process::id() as libc::pid_t;
        // SAFETY: `sysconf(_SC_PAGESIZE)` is a plain query with no side effects.
        let page_size = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) })
            .ok()
            .filter(|&size| size >= size_of::<libc::pid_t>())
            .unwrap_or(FALLBACK_PAGE_SIZE);
        let close_limit = close_fd_limit(child_fd);

        // SAFETY: called from a normal parent thread (never inside `pre_exec`). The
        // forked child executes only async-signal-safe syscalls in `watch` and exits
        // via `_exit` without touching the allocator, Objective-C, or Rust std I/O.
        let pid = unsafe { libc::fork() };
        if pid == 0 {
            // SAFETY: running in the forked watcher with owned `child_fd`.
            unsafe { watch(lattice, child_fd, close_limit, page_size) }
        }
        if pid < 0 {
            let error = last_error("fork");
            // SAFETY: both descriptors are open and owned here.
            unsafe {
                libc::close(parent_fd);
                libc::close(child_fd);
            }
            return Err(error);
        }
        // SAFETY: this process no longer needs the watcher's end of the socketpair.
        unsafe {
            libc::close(child_fd);
        }

        let watcher = Self { pid, fd: parent_fd };
        let mut ready = 0u8;
        // SAFETY: `fd` is open and `ready` is a 1-byte stack buffer.
        if unsafe { read_exact_raw(watcher.fd, &mut ready, 1) } && ready == READY_BYTE {
            Ok(watcher)
        } else {
            Err(io::Error::other(
                "macOS process watcher exited before becoming ready",
            ))
        }
    }

    #[allow(unsafe_code)]
    fn register(&self, pid: libc::pid_t) -> Result<(), Unbound> {
        let bytes = pid.to_ne_bytes();
        let mut reply = 0u8;
        // SAFETY: `self.fd` is the open parent end of the watcher socketpair, and
        // `bytes` / `reply` are valid stack buffers for the exact byte counts passed.
        let answered = unsafe {
            write_all_raw(self.fd, bytes.as_ptr(), bytes.len())
                && read_exact_raw(self.fd, &mut reply, 1)
        };
        match reply {
            _ if !answered => Err(Unbound::WatcherLost),
            ACK_OK => Ok(()),
            _ => Err(Unbound::Refused),
        }
    }
}

/// The error the last failed `call` left in errno.
fn last_error(call: &str) -> io::Error {
    let error = io::Error::last_os_error();
    io::Error::new(
        error.kind(),
        format!("{call} for macOS process watcher failed: {error}"),
    )
}

#[allow(unsafe_code)]
unsafe fn configure_socket(fd: libc::c_int) -> io::Result<()> {
    // SAFETY: `fd` is an open socket descriptor owned by the caller.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
        return Err(last_error("fcntl(FD_CLOEXEC)"));
    }
    let one: libc::c_int = 1;
    // SAFETY: `fd` is an open socket and `&one` points to a valid `c_int`.
    let set = unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_NOSIGPIPE,
            (&one as *const libc::c_int).cast::<libc::c_void>(),
            size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
    if set != 0 {
        return Err(last_error("setsockopt(SO_NOSIGPIPE)"));
    }
    Ok(())
}

#[allow(unsafe_code)]
unsafe fn waitpid_eintr(pid: libc::pid_t) {
    let mut status: libc::c_int = 0;
    loop {
        // SAFETY: `pid` is a direct child and `&mut status` is valid stack storage.
        if unsafe { libc::waitpid(pid, &mut status, 0) } >= 0 {
            return;
        }
        // SAFETY: `__error` returns a valid thread-local pointer to `errno`.
        if unsafe { *libc::__error() } != libc::EINTR {
            return;
        }
    }
}

/// Runs in the forked watcher: no heap allocation, no std I/O, no panics, and
/// no Objective-C / CoreFoundation / libdispatch calls.
///
/// # Safety
/// Must be called only in the forked watcher child with an open `sock_fd`.
#[allow(unsafe_code)]
unsafe fn watch(
    lattice: libc::pid_t,
    sock_fd: libc::c_int,
    close_limit: libc::c_int,
    page_size: usize,
) -> ! {
    // Close every inherited descriptor except `sock_fd` once at watcher startup
    // so we hold neither parent pipes nor stdio open.
    let mut fd: libc::c_int = 0;
    while fd < close_limit {
        if fd != sock_fd {
            // SAFETY: closing inherited descriptors in the post-fork watcher child.
            unsafe {
                libc::close(fd);
            }
        }
        fd += 1;
    }

    // SAFETY: all syscalls and helpers below uphold `watch`'s post-fork contract.
    let kq = unsafe { libc::kqueue() };
    if kq < 0 {
        unsafe {
            libc::_exit(1);
        }
    }
    if unsafe { register_proc(kq, lattice) }.is_err() {
        unsafe {
            libc::_exit(1);
        }
    }
    // Close the race window if `lattice` exited before `EVFILT_PROC` was
    // registered and we were already reparented away from `lattice`.
    if unsafe { libc::getppid() } != lattice {
        unsafe {
            libc::_exit(1);
        }
    }
    if unsafe { register_read(kq, sock_fd) }.is_err() {
        unsafe {
            libc::_exit(1);
        }
    }

    let ready_byte = READY_BYTE;
    if !unsafe { write_all_raw(sock_fd, &ready_byte, 1) } {
        unsafe {
            libc::_exit(1);
        }
    }

    let mut pids = PidTable::new(page_size);
    // SAFETY: `libc::kevent` is a C POD struct valid when all-zeroed.
    let mut events: [libc::kevent; 64] = unsafe { zeroed() };
    loop {
        let ready = unsafe {
            libc::kevent(
                kq,
                ptr::null(),
                0,
                events.as_mut_ptr(),
                events.len() as libc::c_int,
                ptr::null(),
            )
        };
        if ready < 0 {
            if unsafe { *libc::__error() } == libc::EINTR {
                continue;
            }
            // Only kill tracked children if our parent actually exited; never
            // kill live children on an unexpected error while `lattice` runs.
            if unsafe { libc::getppid() } != lattice {
                unsafe {
                    drain_and_kill(kq, sock_fd, lattice, &mut pids);
                }
            }
            unsafe {
                libc::_exit(1);
            }
        }

        let mut lattice_gone = false;
        let mut cmd_ready = false;
        let mut cmd_eof_empty = false;

        for event in events.iter().take(ready as usize) {
            if event.filter == libc::EVFILT_PROC {
                if event.ident == lattice as libc::uintptr_t {
                    lattice_gone = true;
                } else {
                    unsafe {
                        pids.remove(event.ident as libc::pid_t);
                    }
                }
            } else if event.filter == libc::EVFILT_READ && event.ident == sock_fd as libc::uintptr_t
            {
                if event.data > 0 {
                    cmd_ready = true;
                } else if (event.flags & libc::EV_EOF) != 0 {
                    cmd_eof_empty = true;
                }
            }
        }

        if cmd_eof_empty {
            lattice_gone = true;
        }

        if !lattice_gone && cmd_ready {
            let mut buf = [0u8; size_of::<libc::pid_t>()];
            if !unsafe { read_exact_raw(sock_fd, buf.as_mut_ptr(), buf.len()) } {
                lattice_gone = true;
            } else {
                let child_pid = libc::pid_t::from_ne_bytes(buf);
                let ack = if child_pid <= 1 {
                    ACK_ERR
                } else {
                    match unsafe { register_proc(kq, child_pid) } {
                        Ok(()) => {
                            if unsafe { pids.insert(child_pid) } {
                                ACK_OK
                            } else {
                                ACK_ERR
                            }
                        }
                        // Child already exited before registration; nothing to watch.
                        Err(libc::ESRCH) => ACK_OK,
                        Err(_) => ACK_ERR,
                    }
                };
                if !unsafe { write_all_raw(sock_fd, &ack, 1) } {
                    lattice_gone = true;
                }
            }
        }

        if lattice_gone {
            unsafe {
                drain_and_kill(kq, sock_fd, lattice, &mut pids);
                libc::_exit(0);
            }
        }
    }
}

/// Removes every already-exited child whose `NOTE_EXIT` is pending in `kq`,
/// then sends `SIGKILL` to every remaining live bound child.
///
/// # Safety
/// Must be called only from the watcher process with valid `kq` and `sock_fd`.
#[allow(unsafe_code)]
unsafe fn drain_and_kill(
    kq: libc::c_int,
    sock_fd: libc::c_int,
    lattice: libc::pid_t,
    pids: &mut PidTable,
) {
    // Closing `sock_fd` removes its `EVFILT_READ` knote so the non-blocking
    // drain loop below only sees `EV_ONESHOT` `EVFILT_PROC` events and always
    // terminates.
    // SAFETY: `kq` and `sock_fd` are valid watcher descriptors; `kevent` is POD.
    unsafe {
        libc::close(sock_fd);
    }
    let zero = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let mut events: [libc::kevent; 64] = unsafe { zeroed() };
    loop {
        let ready = unsafe {
            libc::kevent(
                kq,
                ptr::null(),
                0,
                events.as_mut_ptr(),
                events.len() as libc::c_int,
                &zero,
            )
        };
        if ready < 0 {
            if unsafe { *libc::__error() } == libc::EINTR {
                continue;
            }
            break;
        }
        if ready == 0 {
            break;
        }
        for event in events.iter().take(ready as usize) {
            if event.filter == libc::EVFILT_PROC && event.ident != lattice as libc::uintptr_t {
                unsafe {
                    pids.remove(event.ident as libc::pid_t);
                }
            }
        }
    }
    unsafe {
        pids.kill_all();
    }
}

/// Registers a one-shot exit notification for `pid`; returns errno (`ESRCH` when `pid` is gone).
///
/// # Safety
/// Must be called with a valid kqueue descriptor `kq`.
#[allow(unsafe_code)]
unsafe fn register_proc(kq: libc::c_int, pid: libc::pid_t) -> Result<(), libc::c_int> {
    // SAFETY: `libc::kevent` is a C POD struct whose all-zero representation is valid.
    let mut change: libc::kevent = unsafe { zeroed() };
    change.ident = pid as libc::uintptr_t;
    change.filter = libc::EVFILT_PROC;
    change.flags = libc::EV_ADD | libc::EV_ONESHOT;
    change.fflags = libc::NOTE_EXIT;
    // SAFETY: `kq` is valid per caller contract and `&change` points to one event.
    if unsafe { libc::kevent(kq, &change, 1, ptr::null_mut(), 0, ptr::null()) } < 0 {
        Err(unsafe { *libc::__error() })
    } else {
        Ok(())
    }
}

/// Registers read-readiness notification for `fd`.
///
/// # Safety
/// Must be called with valid `kq` and `fd`.
#[allow(unsafe_code)]
unsafe fn register_read(kq: libc::c_int, fd: libc::c_int) -> Result<(), libc::c_int> {
    // SAFETY: `libc::kevent` is a C POD struct whose all-zero representation is valid.
    let mut change: libc::kevent = unsafe { zeroed() };
    change.ident = fd as libc::uintptr_t;
    change.filter = libc::EVFILT_READ;
    change.flags = libc::EV_ADD;
    // SAFETY: `kq` and `fd` are valid per caller contract and `&change` points to one event.
    if unsafe { libc::kevent(kq, &change, 1, ptr::null_mut(), 0, ptr::null()) } < 0 {
        Err(unsafe { *libc::__error() })
    } else {
        Ok(())
    }
}

#[allow(unsafe_code)]
unsafe fn write_all_raw(fd: libc::c_int, mut ptr: *const u8, mut remaining: usize) -> bool {
    while remaining > 0 {
        // SAFETY: caller guarantees `ptr` is valid for `remaining` readable bytes.
        let written = unsafe { libc::write(fd, ptr.cast::<libc::c_void>(), remaining) };
        if written < 0 {
            if unsafe { *libc::__error() } == libc::EINTR {
                continue;
            }
            return false;
        }
        if written == 0 {
            return false;
        }
        let n = written as usize;
        // SAFETY: `0 < n <= remaining`, so `ptr.add(n)` stays within the caller's buffer.
        ptr = unsafe { ptr.add(n) };
        remaining -= n;
    }
    true
}

#[allow(unsafe_code)]
unsafe fn read_exact_raw(fd: libc::c_int, mut ptr: *mut u8, mut remaining: usize) -> bool {
    while remaining > 0 {
        // SAFETY: caller guarantees `ptr` is valid for `remaining` writable bytes.
        let read = unsafe { libc::read(fd, ptr.cast::<libc::c_void>(), remaining) };
        if read < 0 {
            if unsafe { *libc::__error() } == libc::EINTR {
                continue;
            }
            return false;
        }
        if read == 0 {
            return false;
        }
        let n = read as usize;
        // SAFETY: `0 < n <= remaining`, so `ptr.add(n)` stays within the caller's buffer.
        ptr = unsafe { ptr.add(n) };
        remaining -= n;
    }
    true
}

/// Growable PID table backed directly by anonymous `mmap` pages so the
/// post-fork watcher never touches the parent's heap allocator and imposes no
/// fixed ceiling on concurrent bound children.
struct PidTable {
    ptr: *mut libc::pid_t,
    len: usize,
    cap_bytes: usize,
    page_size: usize,
}

impl PidTable {
    fn new(page_size: usize) -> Self {
        Self {
            ptr: ptr::null_mut(),
            len: 0,
            cap_bytes: 0,
            page_size: page_size.max(size_of::<libc::pid_t>()),
        }
    }

    fn capacity(&self) -> usize {
        self.cap_bytes / size_of::<libc::pid_t>()
    }

    #[allow(unsafe_code)]
    unsafe fn contains(&self, pid: libc::pid_t) -> bool {
        let mut i = 0;
        while i < self.len {
            // SAFETY: `i < self.len <= self.capacity()`, so `self.ptr.add(i)` is initialized.
            if unsafe { *self.ptr.add(i) } == pid {
                return true;
            }
            i += 1;
        }
        false
    }

    #[allow(unsafe_code)]
    unsafe fn insert(&mut self, pid: libc::pid_t) -> bool {
        // SAFETY: `self` maintains valid `mmap`-backed storage for `self.len` entries.
        if unsafe { self.contains(pid) } {
            return true;
        }
        if self.len == self.capacity() {
            let Some(new_cap_bytes) = (if self.cap_bytes == 0 {
                Some(self.page_size)
            } else {
                self.cap_bytes.checked_mul(2)
            }) else {
                return false;
            };
            // SAFETY: requesting anonymous private read/write memory of size `new_cap_bytes`.
            let new_ptr = unsafe {
                libc::mmap(
                    ptr::null_mut(),
                    new_cap_bytes,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANON,
                    -1,
                    0,
                )
            };
            if new_ptr == libc::MAP_FAILED {
                return false;
            }
            let typed_ptr = new_ptr.cast::<libc::pid_t>();
            if !self.ptr.is_null() {
                // SAFETY: `self.ptr` and `typed_ptr` are distinct valid
                // mappings covering `self.len` entries.
                unsafe {
                    ptr::copy_nonoverlapping(self.ptr, typed_ptr, self.len);
                    libc::munmap(self.ptr.cast::<libc::c_void>(), self.cap_bytes);
                }
            }
            self.ptr = typed_ptr;
            self.cap_bytes = new_cap_bytes;
        }
        // SAFETY: `self.len < self.capacity()` after the growth check above.
        unsafe {
            *self.ptr.add(self.len) = pid;
        }
        self.len += 1;
        true
    }

    #[allow(unsafe_code)]
    unsafe fn remove(&mut self, pid: libc::pid_t) {
        let mut i = 0;
        while i < self.len {
            // SAFETY: `i < self.len <= self.capacity()`, so slot `i` is initialized.
            if unsafe { *self.ptr.add(i) } == pid {
                self.len -= 1;
                if i < self.len {
                    // SAFETY: both `i` and `self.len` are within the initialized table range.
                    unsafe {
                        *self.ptr.add(i) = *self.ptr.add(self.len);
                    }
                }
                return;
            }
            i += 1;
        }
    }

    #[allow(unsafe_code)]
    unsafe fn kill_all(&self) {
        let mut i = 0;
        while i < self.len {
            // SAFETY: `i < self.len <= self.capacity()`, so slot `i` is initialized.
            let pid = unsafe { *self.ptr.add(i) };
            // Guard against signalling PID 0/1/negative process groups.
            if pid > 1 {
                // SAFETY: `pid > 1` is a live child tracked by this watcher.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
            i += 1;
        }
    }
}

/// Kills the watcher as anything outside this process could, and returns once
/// it is dead. It is left for the next bound spawn to find and reap.
#[cfg(test)]
#[allow(unsafe_code)]
pub(super) fn kill_watcher() {
    let children = bound_children();
    let watcher = children.watcher.as_ref().unwrap();
    // SAFETY: `pid` is our unreaped direct child, `siginfo_t` is a C POD struct
    // valid when zeroed, and `WNOWAIT` leaves the child unreaped.
    unsafe {
        libc::kill(watcher.pid, libc::SIGKILL);
        let mut info: libc::siginfo_t = zeroed();
        assert_eq!(
            libc::waitid(
                libc::P_PID,
                watcher.pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT,
            ),
            0
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Drop for PidTable {
        #[allow(unsafe_code)]
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                // SAFETY: `self.ptr` was allocated with `mmap` of size `self.cap_bytes`.
                unsafe {
                    libc::munmap(self.ptr.cast::<libc::c_void>(), self.cap_bytes);
                }
            }
        }
    }

    #[test]
    #[allow(unsafe_code)]
    fn pid_table_grows_deduplicates_and_removes_without_heap() {
        let mut table = PidTable::new(4096);
        // Exceed a single 4 KiB page (> 1,024 pid_t entries) to verify mmap growth.
        for pid in 100..2200 {
            assert!(unsafe { table.insert(pid) });
        }
        assert_eq!(table.len, 2100);
        // Duplicate insert is a no-op.
        assert!(unsafe { table.insert(500) });
        assert_eq!(table.len, 2100);

        unsafe {
            table.remove(500);
            table.remove(100);
            table.remove(2199);
            assert!(!table.contains(500));
            assert!(!table.contains(100));
            assert!(!table.contains(2199));
            assert!(table.contains(501));
        }
        assert_eq!(table.len, 2097);
    }
}
