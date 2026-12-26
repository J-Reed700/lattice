use super::*;
use crate::embedded_runtime::LearningBuiltinRuntime;
use crate::lab_runtime::{LearningLabFile, LearningLabLimits};

async fn execute_python_lab(
    spec: &BuiltinLabExecutionSpec,
    cancellation: CancellationToken,
) -> Result<LearningLabExecutionResult> {
    let bundle = python_runtime::test_bundle();
    execute(spec, &bundle, cancellation, || {}).await
}

fn spec(solution: &str, checks: &str) -> BuiltinLabExecutionSpec {
    BuiltinLabExecutionSpec {
        run_id: uuid::Uuid::new_v4().to_string(),
        runtime: LearningBuiltinRuntime::Python,
        files: vec![
            LearningLabFile {
                path: "solution.py".into(),
                content: solution.into(),
            },
            LearningLabFile {
                path: "checks.py".into(),
                content: checks.into(),
            },
        ],
        read_only_paths: vec!["checks.py".into()],
        limits: LearningLabLimits::default(),
    }
}

#[tokio::test]
async fn executes_cpython_and_standard_library() -> Result<()> {
    let input = spec(
        "def answer():\n    return 42\n",
        "import math, solution\nassert solution.answer() == 42\nassert math.gcd(24, 18) == 6\nprint('passed')\n",
    );
    let execution = execute_python_lab(&input, CancellationToken::new()).await?;
    assert_eq!(
        execution.status,
        LearningLabRunStatus::Passed,
        "{}",
        execution.stderr
    );
    assert!(execution.stdout.contains("passed"));
    Ok(())
}

#[tokio::test]
async fn failures_are_reported_and_filesystem_is_read_only() -> Result<()> {
    let input = spec(
        "def answer():\n    return 41\n",
        "import solution\nassert solution.answer() == 42, 'wrong answer'\n",
    );
    let execution = execute_python_lab(&input, CancellationToken::new()).await?;
    assert_eq!(execution.status, LearningLabRunStatus::Failed);
    assert!(execution.stderr.contains("wrong answer"));

    let input = spec(
        "",
        "import errno, os\nassert set(os.environ) <= {'PYTHONHOME', 'PYTHONDONTWRITEBYTECODE', 'PYTHONNOUSERSITE'}\ntry:\n open('/etc/passwd').read()\nexcept OSError:\n pass\nelse:\n raise AssertionError('host file visible')\ntry:\n open('/work/new.txt', 'w').write('no')\nexcept OSError:\n pass\nelse:\n raise AssertionError('workspace writable')\n# Probe the low-level API directly: this bypasses getaddrinfo, which WASI may not implement.\ntry:\n import _socket\nexcept ImportError:\n pass\nelse:\n denied = {getattr(errno, name) for name in ('EPERM', 'EACCES', 'ENOSYS', 'ENOTSUP', 'EOPNOTSUPP', 'EAFNOSUPPORT', 'EPROTONOSUPPORT', 'ENOPROTOOPT') if hasattr(errno, name)}\n try:\n  raw = _socket.socket(_socket.AF_INET, _socket.SOCK_STREAM)\n except NotImplementedError:\n  pass\n except OSError as error:\n  assert error.errno in denied, f'socket creation failed for an unexpected reason: {error!r}'\n else:\n  try:\n   raw.connect(('192.0.2.1', 9))\n  except NotImplementedError:\n   pass\n  except OSError as error:\n   assert error.errno in denied, f'socket connect failed for an unexpected reason: {error!r}'\n  else:\n   raise AssertionError('network connection succeeded')\n  finally:\n   raw.close()\nprint('host access denied')\n",
    );
    let execution = execute_python_lab(&input, CancellationToken::new()).await?;
    assert_eq!(
        execution.status,
        LearningLabRunStatus::Passed,
        "{}",
        execution.stderr
    );
    assert!(execution.stdout.contains("host access denied"));
    Ok(())
}

/// `X:name` names `name` in drive X's current directory, which for the drive the process runs on is the
/// process's own current directory.
#[cfg(windows)]
#[tokio::test]
async fn drive_prefixed_paths_stay_inside_the_sandbox() -> Result<()> {
    struct Removed(PathBuf);
    impl Drop for Removed {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let here = std::env::current_dir()?;
    let name = format!("lattice-sandbox-probe-{}.txt", uuid::Uuid::new_v4());
    let probe = Removed(here.join(&name));
    let secret = uuid::Uuid::new_v4().to_string();
    fs::write(&probe.0, &secret)?;
    let dir = here.to_string_lossy();
    let Some(drive) = dir.get(..2).filter(|drive| drive.ends_with(':')) else {
        return Err(AppError::InternalError(format!(
            "The current directory has no drive: {dir}"
        )));
    };
    let paths: Vec<String> = ["/work", "/runtime"]
        .iter()
        .flat_map(|root| {
            [
                format!("{root}/./{drive}{name}"),
                format!("{root}/{drive}{name}"),
            ]
        })
        .collect();
    let checks = format!(
        "paths = {paths:?}\nfor path in paths:\n    try:\n        seen = open(path).read()\n    except OSError:\n        continue\n    if seen == {secret:?}:\n        raise AssertionError('host file visible through ' + path)\nprint('drive paths denied')\n"
    );
    let execution = execute_python_lab(&spec("", &checks), CancellationToken::new()).await?;
    drop(probe);
    assert_eq!(
        execution.status,
        LearningLabRunStatus::Passed,
        "{}",
        execution.stderr
    );
    assert!(execution.stdout.contains("drive paths denied"));
    Ok(())
}

#[tokio::test]
async fn bounds_loop_output_and_cancellation() -> Result<()> {
    let mut input = spec("while True:\n    pass\n", "import solution\n");
    input.limits.timeout_seconds = 1;
    let execution = execute_python_lab(&input, CancellationToken::new()).await?;
    assert_eq!(execution.status, LearningLabRunStatus::TimedOut);

    let mut input = spec("print('x' * 10000)\n", "import solution\n");
    input.limits.output_bytes = 4_096;
    let execution = execute_python_lab(&input, CancellationToken::new()).await?;
    assert_eq!(
        execution.status,
        LearningLabRunStatus::Passed,
        "output overflow should truncate cleanly rather than raising EIO: {}",
        execution.stderr
    );
    assert_eq!(execution.exit_code, Some(0));
    assert!(execution.output_truncated);
    assert!(execution.stdout.len() + execution.stderr.len() <= 4_096);

    let token = CancellationToken::new();
    let cancel = token.clone();
    let task = tokio::spawn(async move {
        let input = spec("while True:\n    pass\n", "import solution\n");
        execute_python_lab(&input, cancel).await
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    token.cancel();
    assert_eq!(
        task.await
            .map_err(|error| AppError::InternalError(error.to_string()))??
            .status,
        LearningLabRunStatus::Cancelled
    );
    Ok(())
}

#[test]
fn compiled_module_cache_rejects_a_missing_or_wrong_digest() {
    let dir = tempfile::tempdir().unwrap();
    let cache_dir = dir.path().join("cache");
    ensure_cache_dir(&cache_dir).unwrap();
    let cached = cache_dir.join("python-test.cwasm");
    let payload = b"compiled-module-bytes";
    write_atomic_private(&cache_dir, &cached, payload).unwrap();

    assert!(
        read_verified_compiled_module(&cached).is_none(),
        "an artifact without its digest is not trusted"
    );

    let digest = compiled_digest_path(&cached);
    write_atomic_private(&cache_dir, &digest, sha256_hex(payload).as_bytes()).unwrap();
    assert_eq!(
        read_verified_compiled_module(&cached).as_deref(),
        Some(payload.as_slice())
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&cache_dir), 0o700);
        assert_eq!(mode(&cached), 0o600);
        assert_eq!(mode(&digest), 0o600);
    }

    fs::write(&cached, b"torn-module-bytes").unwrap();
    assert!(read_verified_compiled_module(&cached).is_none());
    fs::write(&cached, payload).unwrap();
    fs::write(&digest, "not a digest").unwrap();
    assert!(read_verified_compiled_module(&cached).is_none());
}

#[test]
fn a_run_waits_while_another_compiles_into_the_cache() {
    let dir = tempfile::tempdir().unwrap();
    let cached = dir.path().join("modules").join("python-test.cwasm");
    let compiling = lock_cache(&cached, false).expect("the first run takes the lock");

    let (done, waited) = std::sync::mpsc::channel();
    let waiter_path = cached.clone();
    let waiter = std::thread::spawn(move || {
        let _lock = lock_cache(&waiter_path, true);
        done.send(()).unwrap();
    });
    assert!(
        waited.recv_timeout(Duration::from_millis(200)).is_err(),
        "readers must wait while a writer compiles and persists the module"
    );
    drop(compiling);
    waited
        .recv_timeout(Duration::from_secs(10))
        .expect("waiting reader proceeds once the compile lock is released");
    waiter.join().unwrap();

    // Concurrent readers may hold shared locks simultaneously.
    let r1 = lock_cache(&cached, true).expect("first shared lock");
    let r2 = lock_cache(&cached, true).expect("second shared lock");
    drop((r1, r2));
}

#[tokio::test]
async fn preserves_nonzero_exit_code_without_synthetic_stderr() -> Result<()> {
    let input = spec(
        "",
        "import sys\nsys.stderr.write('boom\\n')\nsys.exit(42)\n",
    );
    let execution = execute_python_lab(&input, CancellationToken::new()).await?;
    assert_eq!(execution.status, LearningLabRunStatus::Failed);
    assert_eq!(execution.exit_code, Some(42));
    assert_eq!(execution.stderr, "boom\n");
    assert!(
        !execution.stderr.contains("Python exited with status"),
        "normal I32Exit must not inject host status text into guest stderr"
    );
    Ok(())
}

#[tokio::test]
async fn bounded_output_writer_discards_overflow_without_error() -> Result<()> {
    use tokio::io::AsyncWriteExt;

    let shared = Arc::new(Mutex::new(BoundedOutput::new(8)));
    let mut writer = BoundedOutputWriter::new(shared.clone(), OutputChannel::Stdout);
    writer
        .write_all(b"1234567890abcdef")
        .await
        .map_err(|error| AppError::InternalError(error.to_string()))?;
    writer
        .write_all(b"more")
        .await
        .map_err(|error| AppError::InternalError(error.to_string()))?;
    let captured = shared
        .lock()
        .map_err(|_| AppError::InternalError("lock poisoned".into()))?;
    assert_eq!(captured.stdout, b"12345678");
    assert!(captured.truncated);
    Ok(())
}

#[test]
fn classify_execution_preserves_exit_codes_and_trap_diagnostics() {
    use ExecutionOutcome as O;
    use LearningLabRunStatus as S;
    use ModuleExit as E;

    let cases = [
        (O::Completed(E::Exited(0)), S::Passed, Some(0), None),
        (O::Completed(E::Exited(7)), S::Failed, Some(7), None),
        (
            O::Completed(E::FuelExhausted),
            S::TimedOut,
            None,
            Some("Python instruction budget exceeded."),
        ),
        (
            O::Completed(E::Trapped("wasm trap: out of memory".into())),
            S::Failed,
            None,
            Some("wasm trap: out of memory"),
        ),
        (
            O::TimedOut,
            S::TimedOut,
            None,
            Some("Python execution timed out."),
        ),
        (
            O::Cancelled,
            S::Cancelled,
            None,
            Some("Python execution cancelled."),
        ),
    ];
    for (outcome, status, code, msg) in cases {
        assert_eq!(
            classify_execution(outcome),
            (status, code, msg.map(String::from))
        );
    }
}

#[test]
fn launcher_imports_runpy_before_appending_work_to_sys_path() {
    let import_runpy = PYTHON_LAUNCHER
        .find("import runpy")
        .expect("launcher imports runpy");
    let add_work = PYTHON_LAUNCHER
        .find("sys.path.append('/work')")
        .expect("launcher appends /work after stdlib paths");
    assert!(
        import_runpy < add_work,
        "runpy must be imported before /work is appended to sys.path: {PYTHON_LAUNCHER}"
    );
    assert!(
        !PYTHON_LAUNCHER.contains("sys.path.insert(0, '/work')"),
        "launcher must not prepend /work ahead of stdlib: {PYTHON_LAUNCHER}"
    );
}

#[tokio::test]
async fn learner_stdlib_named_files_cannot_shadow_runpy_or_json_in_checks() -> Result<()> {
    let mut input = spec(
        "def answer():\n    return 0\n",
        "import json\nimport solution\nassert json.loads(json.dumps({'ok': True})) == {'ok': True}\nassert solution.answer() == 42, 'checks really ran'\n",
    );
    input.files.push(LearningLabFile {
        path: "runpy.py".into(),
        content: "def run_path(*args, **kwargs):\n    return {}\n".into(),
    });
    input.files.push(LearningLabFile {
        path: "json.py".into(),
        content: "def dumps(*args, **kwargs):\n    return 'shadowed'\n".into(),
    });
    let execution = execute_python_lab(&input, CancellationToken::new()).await?;
    assert_eq!(
        execution.status,
        LearningLabRunStatus::Failed,
        "stdout: {}\nstderr: {}",
        execution.stdout,
        execution.stderr
    );
    assert!(
        execution.stderr.contains("checks really ran"),
        "stderr: {}",
        execution.stderr
    );
    Ok(())
}
