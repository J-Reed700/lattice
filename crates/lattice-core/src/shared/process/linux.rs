//! The child gets `PR_SET_PDEATHSIG`. The kernel sends it when the *thread*
//! that forked the child exits, so every spawn runs on one thread that lives
//! as long as the process.

use std::io;
use std::sync::{mpsc, Mutex, PoisonError};

use tokio::process::{Child, Command};
use tokio::runtime::Handle;
use tokio::sync::oneshot;

struct Job {
    command: Command,
    runtime: Handle,
    reply: oneshot::Sender<io::Result<Child>>,
}

struct SpawnerState {
    generation: u64,
    sender: Option<mpsc::Sender<Job>>,
}

// global-state: PDEATHSIG fires when the forking thread ends, so every spawn forks on one
// thread that lives as long as the process. Stored in a generation-tagged Mutex<SpawnerState>
// rather than OnceLock<Result<_, _>> so transient thread-spawn failures recover and concurrent
// callers observing a dead sender cannot drop a newer live spawner thread.
static SPAWNER: Mutex<SpawnerState> = Mutex::new(SpawnerState {
    generation: 0,
    sender: None,
});

fn start_spawner() -> Result<mpsc::Sender<Job>, String> {
    let (sender, jobs) = mpsc::channel::<Job>();
    std::thread::Builder::new()
        .name("bound-process-spawner".to_string())
        .spawn(move || {
            for job in jobs {
                let _runtime = job.runtime.enter();
                let mut command = job.command;
                let _ = job.reply.send(command.spawn());
            }
        })
        .map_err(|e| format!("could not start the process spawner thread: {e}"))?;
    Ok(sender)
}

fn get_or_start_spawner<F>(
    slot: &Mutex<SpawnerState>,
    start: F,
) -> io::Result<(u64, mpsc::Sender<Job>)>
where
    F: FnOnce() -> Result<mpsc::Sender<Job>, String>,
{
    let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(sender) = guard.sender.as_ref() {
        return Ok((guard.generation, sender.clone()));
    }
    let sender = start().map_err(io::Error::other)?;
    guard.generation = guard.generation.wrapping_add(1);
    let generation = guard.generation;
    guard.sender = Some(sender.clone());
    Ok((generation, sender))
}

fn clear_spawner_if_generation(slot: &Mutex<SpawnerState>, generation: u64) {
    let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if guard.generation == generation {
        guard.sender = None;
    }
}

pub(super) async fn spawn(mut command: Command) -> io::Result<Child> {
    let (generation, sender) = get_or_start_spawner(&SPAWNER, start_spawner)?;
    let runtime = Handle::try_current().map_err(io::Error::other)?;
    bind(&mut command, std::process::id() as libc::pid_t);
    let (reply, result) = oneshot::channel();
    if sender
        .send(Job {
            command,
            runtime,
            reply,
        })
        .is_err()
    {
        clear_spawner_if_generation(&SPAWNER, generation);
        return Err(io::Error::other("the process spawner thread ended"));
    }
    match result.await {
        Ok(spawned) => spawned,
        Err(_) => {
            clear_spawner_if_generation(&SPAWNER, generation);
            Err(io::Error::other("the process spawner thread ended"))
        }
    }
}

#[allow(unsafe_code)]
fn bind(command: &mut Command, parent: libc::pid_t) {
    // SAFETY: the closure runs between fork and exec and calls only prctl and getppid.
    unsafe {
        command.pre_exec(move || die_with_parent(parent));
    }
}

/// Runs in the forked child. If the parent already died, `getppid` no longer matches.
#[allow(unsafe_code)]
fn die_with_parent(parent: libc::pid_t) -> io::Result<()> {
    // SAFETY: prctl with these arguments only sets a signal on the calling process.
    let set = unsafe {
        libc::prctl(
            libc::PR_SET_PDEATHSIG,
            libc::SIGKILL as libc::c_ulong,
            0,
            0,
            0,
        )
    };
    if set != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: getppid takes no arguments and cannot fail.
    if unsafe { libc::getppid() } != parent {
        return Err(io::Error::from_raw_os_error(libc::ESRCH));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawner_recovers_after_transient_start_failure_and_preserves_newer_generation() {
        let slot = Mutex::new(SpawnerState {
            generation: 0,
            sender: None,
        });

        let first = get_or_start_spawner(&slot, || Err("transient EAGAIN".to_string()));
        assert!(first.is_err());

        let (tx1, _rx1) = mpsc::channel();
        let second = get_or_start_spawner(&slot, move || Ok(tx1));
        assert!(second.is_ok());
        let Ok((gen1, _)) = second else {
            return;
        };
        assert_eq!(gen1, 1);

        // Matching generation clears the slot.
        clear_spawner_if_generation(&slot, gen1);
        assert!(slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .sender
            .is_none());

        // A newer spawner gets a new generation; stale clear must not drop it.
        let (tx2, _rx2) = mpsc::channel();
        let third = get_or_start_spawner(&slot, move || Ok(tx2));
        assert!(third.is_ok());
        let Ok((gen2, _)) = third else {
            return;
        };
        assert_eq!(gen2, 2);

        clear_spawner_if_generation(&slot, gen1);
        assert!(slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .sender
            .is_some());
    }
}
