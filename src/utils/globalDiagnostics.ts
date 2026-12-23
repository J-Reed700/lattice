import { diagnostics } from './diagnostics';
import { isStructuredLogLine } from './logger';
import { redact, sanitizeErrorMessage } from './redact';
import { toast } from '../stores/toastStore';

export const BOOT_FAILURE_STORAGE_KEY = 'lattice:boot-last-failure';

const RESIZE_LOOP_NOTICE = /^ResizeObserver loop (?:completed with undelivered notifications|limit exceeded)\.?$/;
let installed = false;

function consumeBootRecoveryFailure() {
  try {
    const raw = sessionStorage.getItem(BOOT_FAILURE_STORAGE_KEY);
    if (!raw) return;
    sessionStorage.removeItem(BOOT_FAILURE_STORAGE_KEY);
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object') return;
    const record = parsed as Record<string, unknown>;
    const detail = typeof record.detail === 'string' && record.detail.trim() !== ''
      ? record.detail.trim()
      : 'Recovered from pre-mount startup failure';
    diagnostics.record('warn', detail, 'Boot Supervisor', {
      kind: typeof record.kind === 'string' ? record.kind : 'unknown',
      url: typeof record.url === 'string' ? record.url : undefined,
      occurredAt: typeof record.occurredAt === 'string' ? record.occurredAt : undefined,
    });
    diagnostics.flush();
  } catch {
    // Corrupted or unavailable sessionStorage must never disrupt startup.
  }
}

export function installGlobalDiagnostics(): () => void {
  if (installed) return () => {};
  installed = true;
  consumeBootRecoveryFailure();
  let lastNotice = 0;
  const report = (error: unknown, source: string) => {
    diagnostics.capture(error, source);
    if (Date.now() - lastNotice < 5000) return;
    lastNotice = Date.now();
    const latest = diagnostics.getSnapshot()[0];
    toast.error('An unexpected error occurred', {
      message: sanitizeErrorMessage(latest?.message).trim() || 'Open Settings → System → Logs for details.',
      duration: 8000,
    });
  };
  const onError = (event: ErrorEvent) => {
    if (event.error == null && RESIZE_LOOP_NOTICE.test(event.message)) {
      diagnostics.record('warn', event.message, 'Browser');
      return;
    }
    report(event.error ?? event.message, 'Uncaught exception');
  };
  const onRejection = (event: PromiseRejectionEvent) => report(event.reason, 'Unhandled promise');
  const onHide = () => diagnostics.flush();
  const originalError = console.error;
  const originalWarn = console.warn;
  const wrap = (level: 'error' | 'warn', original: typeof console.error) => (...args: unknown[]) => {
    // The structured logger already records its own output.
    if (!isStructuredLogLine(args[0])) {
      const message = args.map(arg => {
        try { return arg instanceof Error ? arg.message : typeof arg === 'string' ? arg : JSON.stringify(arg); }
        catch { return '[Unserializable value]'; }
      }).join(' ');
      diagnostics.record(level, redact(message), 'Console', args);
    }
    original.apply(console, args);
  };
  console.error = wrap('error', originalError);
  console.warn = wrap('warn', originalWarn);
  window.addEventListener('error', onError);
  window.addEventListener('unhandledrejection', onRejection);
  window.addEventListener('pagehide', onHide);
  return () => {
    installed = false;
    console.error = originalError;
    console.warn = originalWarn;
    window.removeEventListener('error', onError);
    window.removeEventListener('unhandledrejection', onRejection);
    window.removeEventListener('pagehide', onHide);
    diagnostics.flush();
  };
}
