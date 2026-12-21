//! macOS has no parent-death signal. Between fork and exec the child forks a
//! watcher that waits on a kqueue for this process and for the child to exit.
//! If this process goes first the watcher kills the child; if the child goes
//! first the watcher just ends. The watcher closes every fd, so it holds
//! neither the exec error pipe nor the child's stdio pipes open.

use std::io;

use tokio::process::{Child, Command};

pub(super) async fn spawn(mut command: Command) -> io::Result<Child> {
    bind(&mut command, std::process::id() as libc::pid_t);
    command.spawn()
}

#[allow(unsafe_code)]
fn bind(command: &mut Command, lattice: libc::pid_t) {
    // SAFETY: the closure runs between fork and exec and forks the watcher, which uses only
    // async-signal-safe calls and never returns.
    unsafe {
        command.pre_exec(move || fork_watcher(lattice));
    }
}

#[allow(unsafe_code)]
fn fork_watcher(lattice: libc::pid_t) -> io::Result<()> {
    // Capture the spawned child's PID *before* forking the watcher so that if the
    // child exits before the watcher starts, `watch` never observes a reparented
    // `getppid() == 1` (`launchd`) and attempts to signal PID 1.
    // SAFETY: `getpid` and `fork` are async-signal-safe in this post-fork pre_exec hook.
    let child = unsafe { libc::getpid() };
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        watch(lattice, child)
    } else if pid < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Runs in the forked watcher: no allocation, no std I/O, no panics. A setup failure kills the
/// child, so a child is never left running unbound.
#[allow(unsafe_code)]
fn watch(lattice: libc::pid_t, child: libc::pid_t) -> ! {
    // SAFETY: only async-signal-safe libc calls, on values owned by this process.
    unsafe {
        // Bound the post-fork close loop to 65,536 descriptors: when a parent
        // raises RLIMIT_NOFILE into the millions on macOS, iterating up to
        // `getdtablesize()` spends hundreds of milliseconds per child spawn
        // closing unused fds. The watcher never calls `exec`, so `O_CLOEXEC`
        // never fires and any fd >= 65,536 stays open until the watcher exits.
        // The cap is safe because the pipes `spawn` creates for this child
        // (including the exec-error pipe, which would block `spawn()` if left
        // open) receive the lowest free fd numbers just before `fork` and sit
        // well below 65,536 unless the app already holds 65,536 open fds.
        const MAX_CLOSE_FDS: libc::c_int = 65_536;
        let limit = libc::getdtablesize().clamp(0, MAX_CLOSE_FDS);
        let mut fd = 0;
        while fd < limit {
            libc::close(fd);
            fd += 1;
        }
        let kq = libc::kqueue();
        if kq < 0 {
            end(child, true);
        }
        if register(kq, lattice).is_err() {
            end(child, true);
        }
        if let Err(errno) = register(kq, child) {
            end(child, errno != libc::ESRCH);
        }
        // Close the race window if `child` exited before `EVFILT_PROC` was registered and
        // we were already reparented away from `child`.
        if libc::getppid() != child {
            end(child, false);
        }
        let mut events: [libc::kevent; 2] = std::mem::zeroed();
        loop {
            let ready = libc::kevent(
                kq,
                std::ptr::null(),
                0,
                events.as_mut_ptr(),
                events.len() as libc::c_int,
                std::ptr::null(),
            );
            if ready < 0 {
                if *libc::__error() == libc::EINTR {
                    continue;
                }
                end(child, true);
            }
            let mut lattice_gone = false;
            for event in events.iter().take(ready as usize) {
                if event.ident == child as libc::uintptr_t {
                    end(child, false);
                }
                if event.ident == lattice as libc::uintptr_t {
                    lattice_gone = true;
                }
            }
            if lattice_gone {
                end(child, true);
            }
        }
    }
}

/// Registers an exit notification for `pid`; the error is errno (`ESRCH` when `pid` is gone).
///
/// # Safety
/// Must be called from the post-fork watcher with a valid kqueue file descriptor `kq`.
/// Uses only async-signal-safe libc calls (`kevent`, `__error`) and zeroed POD `kevent`.
#[allow(unsafe_code)]
unsafe fn register(kq: libc::c_int, pid: libc::pid_t) -> Result<(), libc::c_int> {
    // SAFETY: `libc::kevent` is a C POD struct whose all-zero representation is valid.
    let mut change: libc::kevent = std::mem::zeroed();
    change.ident = pid as libc::uintptr_t;
    change.filter = libc::EVFILT_PROC;
    change.flags = libc::EV_ADD;
    change.fflags = libc::NOTE_EXIT;
    // SAFETY: `kq` is valid per caller contract; `change` points to 1 initialized `kevent`.
    if libc::kevent(kq, &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) < 0 {
        Err(*libc::__error())
    } else {
        Ok(())
    }
}

/// Terminates the watched child (if requested) and exits the watcher immediately.
///
/// # Safety
/// Must be called only from the post-fork watcher process; invokes async-signal-safe
/// `kill` and `_exit`, terminating the current process without running destructors.
#[allow(unsafe_code)]
unsafe fn end(child: libc::pid_t, kill_child: bool) -> ! {
    // Guard against signalling PID 0/1/negative process groups under any race.
    if kill_child && child > 1 {
        // SAFETY: `child > 1` guarantees a single positive non-init PID; `kill` is async-signal-safe.
        libc::kill(child, libc::SIGKILL);
    }
    // SAFETY: `_exit` is async-signal-safe and never returns.
    libc::_exit(0)
}
