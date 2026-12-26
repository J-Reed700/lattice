//! JavaScript in QuickJS. No shell, filesystem, network, app IPC, or
//! credential bindings are installed in the context.

use super::super::embedded_runtime::{cancelled, BuiltinLabExecutionSpec};
use super::super::lab_runtime::{LearningLabExecutionResult, LearningLabRunStatus};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::text::truncate_to_bytes;
use rquickjs::{function::Rest, Coerced, Context, Function, Module, Object, Runtime};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// Buffers `stdout` and `stderr` up to `maximum` independently during
/// execution so noisy `console.log` output cannot silence `console.error` or
/// thrown assertion/runtime exceptions. The combined cap is enforced in
/// `finalize` while preserving exception diagnostics.
#[derive(Default)]
struct CapturedOutput {
    stdout: String,
    stderr: String,
    truncated: bool,
}

impl CapturedOutput {
    fn append(&mut self, value: &str, stderr: bool, maximum: usize) {
        let target = if stderr {
            &mut self.stderr
        } else {
            &mut self.stdout
        };
        let remaining = maximum.saturating_sub(target.len());
        let mut keep = value.len().min(remaining);
        while !value.is_char_boundary(keep) {
            keep = keep.saturating_sub(1);
        }
        if let Some(text) = value.get(..keep) {
            target.push_str(text);
        }
        self.truncated |= keep < value.len();
    }

    fn fit_stderr_with_exception(
        stderr: &mut String,
        exception: Option<&str>,
        budget: usize,
    ) -> bool {
        let mut truncated = false;
        let Some(error) = exception else {
            return truncate_to_bytes(stderr, budget);
        };
        let mut error_kept = error.to_owned();
        truncated |= truncate_to_bytes(&mut error_kept, budget);
        let sep = if stderr.is_empty() || stderr.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        if stderr
            .len()
            .saturating_add(sep.len())
            .saturating_add(error_kept.len())
            > budget
        {
            let prefix_budget = budget.saturating_sub(error_kept.len().saturating_add(1));
            truncated |= truncate_to_bytes(stderr, prefix_budget);
            if !stderr.is_empty() && !stderr.ends_with('\n') {
                stderr.push('\n');
            }
            stderr.push_str(&error_kept);
            // Final safety clamp in case adding the newline pushed over budget by 1 byte.
            if stderr.len() > budget {
                *stderr = error_kept;
                truncated = true;
            }
        } else {
            stderr.push_str(sep);
            stderr.push_str(&error_kept);
        }
        truncated
    }

    fn finalize(
        &mut self,
        maximum: usize,
        evaluation_error: Option<&str>,
    ) -> (String, String, bool) {
        let mut stdout = self.stdout.clone();
        let mut stderr = self.stderr.clone();
        let mut truncated = self.truncated;

        // First append any evaluation exception into stderr within `maximum`,
        // then enforce the combined cap `stdout.len() + stderr.len() <= maximum`
        // without dropping exception diagnostics.
        let exception_len = evaluation_error.map_or(0, |error| error.len().min(maximum));
        let tentative_stderr_len = stderr
            .len()
            .saturating_add(if !stderr.is_empty() && evaluation_error.is_some() {
                1
            } else {
                0
            })
            .saturating_add(exception_len)
            .min(maximum);
        let stderr_budget =
            if stdout.len().saturating_add(tentative_stderr_len) <= maximum || stdout.is_empty() {
                maximum
            } else {
                tentative_stderr_len.min((maximum / 2).max(exception_len))
            };
        truncated |= Self::fit_stderr_with_exception(&mut stderr, evaluation_error, stderr_budget);
        let stdout_budget = maximum.saturating_sub(stderr.len());
        truncated |= truncate_to_bytes(&mut stdout, stdout_budget);
        (stdout, stderr, truncated)
    }
}

pub(super) fn execute(
    spec: &BuiltinLabExecutionSpec,
    token: CancellationToken,
) -> Result<LearningLabExecutionResult> {
    if token.is_cancelled() {
        return Ok(cancelled());
    }
    let started = Instant::now();
    let timeout = Duration::from_secs(spec.limits.timeout_seconds);
    let output = Arc::new(Mutex::new(CapturedOutput::default()));
    let runtime = Runtime::new().map_err(|error| AppError::InternalError(error.to_string()))?;
    runtime.set_memory_limit((u64::from(spec.limits.memory_megabytes) * 1024 * 1024) as usize);
    runtime.set_max_stack_size(512 * 1024);
    let timed_out = Arc::new(AtomicBool::new(false));
    let interrupt_token = token.clone();
    let interrupt_timed_out = timed_out.clone();
    runtime.set_interrupt_handler(Some(Box::new(move || {
        if interrupt_token.is_cancelled() {
            return true;
        }
        if started.elapsed() >= timeout {
            interrupt_timed_out.store(true, Ordering::Relaxed);
            return true;
        }
        false
    })));
    let context =
        Context::full(&runtime).map_err(|error| AppError::InternalError(error.to_string()))?;
    let maximum = spec.limits.output_bytes;
    let evaluation = context.with(|ctx| -> std::result::Result<(), String> {
        let execute = || -> rquickjs::Result<()> {
            let console = Object::new(ctx.clone())?;
            for (name, is_error) in [
                ("log", false),
                ("info", false),
                ("warn", true),
                ("error", true),
            ] {
                let captured = output.clone();
                let logger = Function::new(ctx.clone(), move |parts: Rest<Coerced<String>>| {
                    if let Ok(mut buffer) = captured.lock() {
                        for (index, part) in parts.0.iter().enumerate() {
                            if index > 0 {
                                buffer.append(" ", is_error, maximum);
                            }
                            buffer.append(&part.0, is_error, maximum);
                        }
                        buffer.append("\n", is_error, maximum);
                    }
                })?;
                console.set(name, logger)?;
            }
            ctx.globals().set("console", console)?;
            // Declare only supplied source modules. No module loader is
            // installed, so importing a host path or package cannot perform I/O.
            let mut entrypoint = None;
            for file in &spec.files {
                if file.path.ends_with(".js") || file.path.ends_with(".mjs") {
                    let module =
                        Module::declare(ctx.clone(), file.path.as_str(), file.content.as_bytes())?;
                    if file.path == spec.runtime.entrypoint() {
                        entrypoint = Some(module);
                    }
                }
            }
            let entrypoint =
                entrypoint.ok_or_else(|| rquickjs::Error::new_loading("checks.mjs"))?;
            let (_, promise) = entrypoint.eval()?;
            promise.finish::<()>()?;
            Ok(())
        };
        execute().map_err(|error| rquickjs::CaughtError::from_error(&ctx, error).to_string())
    });
    let status = classify_status(
        token.is_cancelled(),
        timed_out.load(Ordering::Relaxed),
        evaluation.is_ok(),
    );
    let mut captured = output
        .lock()
        .map_err(|_| AppError::InternalError("Learning output capture failed.".into()))?;
    let (stdout, stderr, output_truncated) =
        captured.finalize(maximum, evaluation.as_ref().err().map(String::as_str));
    Ok(LearningLabExecutionResult {
        exit_code: match status {
            LearningLabRunStatus::Passed => Some(0),
            LearningLabRunStatus::Failed => Some(1),
            _ => None,
        },
        status,
        stdout,
        stderr,
        output_truncated,
        duration_ms: started.elapsed().as_millis().min(i64::MAX as u128) as i64,
    })
}

/// `timed_out` means the deadline stopped code that was still running, so it
/// outranks a module that settled first and left a job spinning. A run that
/// merely ended after the deadline is not a timeout.
fn classify_status(cancelled: bool, timed_out: bool, succeeded: bool) -> LearningLabRunStatus {
    if cancelled {
        LearningLabRunStatus::Cancelled
    } else if timed_out {
        LearningLabRunStatus::TimedOut
    } else if succeeded {
        LearningLabRunStatus::Passed
    } else {
        LearningLabRunStatus::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embedded_runtime::LearningBuiltinRuntime;
    use crate::lab_runtime::{LearningLabFile, LearningLabLimits};

    async fn execute_builtin_lab(
        spec: BuiltinLabExecutionSpec,
        token: CancellationToken,
    ) -> Result<LearningLabExecutionResult> {
        super::super::execute(spec, None, token, tokio::sync::oneshot::channel().0).await
    }

    fn spec(solution: &str, checks: &str) -> BuiltinLabExecutionSpec {
        BuiltinLabExecutionSpec {
            run_id: uuid::Uuid::new_v4().to_string(),
            runtime: LearningBuiltinRuntime::Javascript,
            files: vec![
                LearningLabFile {
                    path: "solution.mjs".into(),
                    content: solution.into(),
                },
                LearningLabFile {
                    path: "checks.mjs".into(),
                    content: checks.into(),
                },
            ],
            read_only_paths: vec!["checks.mjs".into()],
            limits: LearningLabLimits {
                timeout_seconds: 1,
                ..Default::default()
            },
        }
    }
    #[tokio::test]
    async fn executes_real_modules_and_assertion_failures() -> Result<()> {
        let checks = "import {add} from './solution.mjs'; if (add(2,3)!==5) throw new Error('expected five'); console.log('passed');";
        let result = execute_builtin_lab(
            spec("export const add=(a,b)=>a+b", checks),
            CancellationToken::new(),
        )
        .await?;
        assert_eq!(result.status, LearningLabRunStatus::Passed);
        assert!(result.stdout.contains("passed"));
        let result = execute_builtin_lab(
            spec("export const add=(a,b)=>a-b", checks),
            CancellationToken::new(),
        )
        .await?;
        assert_eq!(result.status, LearningLabRunStatus::Failed);
        assert!(result.stderr.contains("expected five"));
        Ok(())
    }
    #[tokio::test]
    async fn bounds_loops_output_and_cancellation() -> Result<()> {
        let result = execute_builtin_lab(
            spec("while(true){}", "import './solution.mjs'"),
            CancellationToken::new(),
        )
        .await?;
        assert_eq!(result.status, LearningLabRunStatus::TimedOut);
        let mut input = spec("console.log('€'.repeat(20000))", "import './solution.mjs'");
        input.limits.output_bytes = 4096;
        let result = execute_builtin_lab(input, CancellationToken::new()).await?;
        assert!(result.output_truncated);
        assert!(result.stdout.len() + result.stderr.len() <= 4096);
        let token = CancellationToken::new();
        token.cancel();
        assert_eq!(
            execute_builtin_lab(spec("", ""), token).await?.status,
            LearningLabRunStatus::Cancelled
        );
        Ok(())
    }
    #[tokio::test]
    async fn cancellation_interrupts_an_active_javascript_loop() -> Result<()> {
        let mut input = spec("while(true){}", "import './solution.mjs'");
        input.limits.timeout_seconds = 10;
        let token = CancellationToken::new();
        let cancel = token.clone();
        let running = tokio::task::spawn_blocking(move || execute(&input, token));
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel.cancel();
        let result = tokio::time::timeout(Duration::from_secs(2), running)
            .await
            .map_err(|_| {
                AppError::InternalError("JavaScript cancellation did not finish promptly.".into())
            })?
            .map_err(|error| AppError::InternalError(error.to_string()))??;
        assert_eq!(result.status, LearningLabRunStatus::Cancelled);
        Ok(())
    }
    #[tokio::test]
    async fn javascript_heap_exhaustion_fails_without_exceeding_guest_memory_cap() -> Result<()> {
        let mut input = spec(
            "const allocations=[]; while(true) allocations.push(new Uint8Array(1024*1024));",
            "import './solution.mjs'",
        );
        input.limits.timeout_seconds = 10;
        input.limits.memory_megabytes = 64;
        let result = execute_builtin_lab(input, CancellationToken::new()).await?;
        assert_eq!(result.status, LearningLabRunStatus::Failed);
        assert!(
            result.stderr.to_ascii_lowercase().contains("memory")
                || result.stderr.to_ascii_lowercase().contains("allocation")
        );
        Ok(())
    }
    #[tokio::test]
    async fn does_not_expose_host_capabilities_or_import_files() -> Result<()> {
        let code="for (const name of ['process','require','fetch','XMLHttpRequest','WebSocket','__TAURI_INTERNALS__']) { if (typeof globalThis[name] !== 'undefined') throw Error(name); }";
        assert_eq!(
            execute_builtin_lab(
                spec(code, "import './solution.mjs'"),
                CancellationToken::new()
            )
            .await?
            .status,
            LearningLabRunStatus::Passed
        );
        for import in ["node:fs", "/etc/passwd", "https://example.com/module.js"] {
            let code = format!("import {:?}", import);
            assert_eq!(
                execute_builtin_lab(
                    spec(&code, "import './solution.mjs'"),
                    CancellationToken::new()
                )
                .await?
                .status,
                LearningLabRunStatus::Failed
            );
        }
        Ok(())
    }

    #[test]
    fn only_an_interrupted_run_is_classified_as_timed_out() {
        assert_eq!(
            classify_status(false, false, true),
            LearningLabRunStatus::Passed
        );
        assert_eq!(
            classify_status(false, true, true),
            LearningLabRunStatus::TimedOut
        );
        assert_eq!(
            classify_status(false, true, false),
            LearningLabRunStatus::TimedOut
        );
        assert_eq!(
            classify_status(false, false, false),
            LearningLabRunStatus::Failed
        );
        assert_eq!(
            classify_status(true, true, false),
            LearningLabRunStatus::Cancelled
        );
    }

    #[tokio::test]
    async fn stdout_and_stderr_spam_cannot_drop_thrown_exception_diagnostics() -> Result<()> {
        let mut stdout_spam = spec(
            "console.log('a'.repeat(10000)); throw new Error('expected sentinel 42');",
            "import './solution.mjs'",
        );
        stdout_spam.limits.output_bytes = 4096;
        let result = execute_builtin_lab(stdout_spam, CancellationToken::new()).await?;
        assert_eq!(result.status, LearningLabRunStatus::Failed);
        assert!(result.output_truncated);
        assert!(result.stdout.len() + result.stderr.len() <= 4096);
        assert!(
            result.stderr.contains("expected sentinel 42"),
            "stderr lost exception after stdout spam: {:?}",
            result.stderr
        );

        let mut stderr_spam = spec(
            "console.error('e'.repeat(10000)); throw new Error('second sentinel 99');",
            "import './solution.mjs'",
        );
        stderr_spam.limits.output_bytes = 4096;
        let result = execute_builtin_lab(stderr_spam, CancellationToken::new()).await?;
        assert_eq!(result.status, LearningLabRunStatus::Failed);
        assert!(result.output_truncated);
        assert!(result.stdout.len() + result.stderr.len() <= 4096);
        assert!(
            result.stderr.contains("second sentinel 99"),
            "stderr lost exception after console.error spam: {:?}",
            result.stderr
        );
        Ok(())
    }
}
