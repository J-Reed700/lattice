import { lazy, Suspense, useCallback, useEffect, useState } from 'react';

import { ChevronLeft, ChevronRight, FileQuestion, GitBranch, WrapText, X } from 'lucide-react';

import { ContextualHint } from '@/components/Discoverability/ContextualHint';
import { useExplorerFileQuery, useExplorerLocateQuery } from '@/features/explorer/api/queries';
import { useExplorerStore } from '@/features/explorer/stores/explorerStore';
import { EditToggle, whyNotEditable } from '@/features/file-edit';
import { resolveLanguage } from '@/lib/code/languages';
import { cn } from '@/lib/utils';
import { useDiscoverabilityHint } from '@/shared/discoverability/hints';
import { toast } from '@/stores/toastStore';
import { formatBytes } from '@/utils/formatters';

import { ExplorerCode } from './ExplorerCode';
import { useExplorerEditMode } from '../hooks/useExplorerEditMode';
import { describeLines } from '../model/describeLines';
import { binaryPreviewKind, joinExplorerPath, textPreviewKind } from '../model/previewKind';

const ExplorerDocumentPreview = lazy(() =>
  import('./ExplorerDocumentPreview').then((module) => ({
    default: module.ExplorerDocumentPreview,
  })),
);

/**
 * The open path named no file. Answers often cite a file by its name alone
 * (`effect_api.hpp:12`) or by an abbreviated path. The resolver returns only
 * the strongest matches that respect its named folders: one opens at the same
 * lines, several are offered, and none says so.
 */
function MissingFile({ root, path, message }: { root: string; path: string; message: string }) {
  const retarget = useExplorerStore((state) => state.retarget);
  const located = useExplorerLocateQuery(root, path);
  const matches = located.data?.matches ?? [];
  const only = matches.length === 1 ? matches[0] : null;

  useEffect(() => {
    if (only) retarget(path, only);
  }, [only, path, retarget]);

  if (located.isPending || only) {
    return <p className="px-4 py-3 text-xs text-text-muted">Looking for {path} in this folder…</p>;
  }
  if (matches.length > 1) {
    return (
      <div className="h-full overflow-y-auto px-4 py-3">
        <p className="text-xs text-text-secondary">
          More than one file matches <code className="font-mono">{path}</code>. Choose one:
        </p>
        <ul className="mt-2 flex flex-col gap-0.5">
          {matches.map((match) => (
            <li key={match}>
              <button
                type="button"
                onClick={() => retarget(path, match)}
                className="w-full truncate rounded-sm px-2 py-1 text-left font-mono text-xs text-text-primary hover:bg-[hsl(var(--text-primary)/0.06)]"
                title={match}
              >
                {match}
              </button>
            </li>
          ))}
        </ul>
      </div>
    );
  }
  return (
    <p role="alert" className="px-4 py-3 text-xs text-danger-fg">
      {located.error?.message ?? message}
      {located.data && !located.data.exists && ' No file in this folder matches that path.'}
    </p>
  );
}


const isMac = typeof navigator !== 'undefined' && navigator.platform.toUpperCase().includes('MAC');
const MOD = isMac ? '⌘' : 'Ctrl+';
const WRAP_SHORTCUT = isMac ? '⌥Z' : 'Alt+Z';

/** A field outside CodeMirror's own text surface (or an open dialog), where global file shortcuts yield. */
const ownedOutsideEditor = (target: EventTarget | null) => {
  const own =
    target instanceof Element
      ? target.closest('input, textarea, select, [contenteditable="true"], [role="dialog"], [role="alertdialog"]')
      : null;
  return own !== null && !own.matches('.cm-content');
};

const NAV_BUTTON =
  'inline-flex h-6 w-6 items-center justify-center rounded-sm text-text-tertiary transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.08)] hover:text-text-primary disabled:pointer-events-none disabled:opacity-35';

/**
 * The middle column: the open file, read-only until Edit mode (⌘E) turns it into an editor.
 * `onAskInChat` puts the cursor in the folder's chat.
 */
export function ExplorerFileView({ root, onAskInChat }: { root: string; onAskInChat?: () => void }) {
  const openPath = useExplorerStore((state) => state.openPath);
  const selection = useExplorerStore((state) => state.selection);
  const highlight = useExplorerStore((state) => state.highlight);
  const setSelection = useExplorerStore((state) => state.setSelection);
  const wrap = useExplorerStore((state) => state.wrap);
  const toggleWrap = useExplorerStore((state) => state.toggleWrap);
  const canGoBack = useExplorerStore((state) => state.back.length > 0);
  const canGoForward = useExplorerStore((state) => state.forward.length > 0);
  const goBack = useExplorerStore((state) => state.goBack);
  const goForward = useExplorerStore((state) => state.goForward);
  const codeTangentHint = useDiscoverabilityHint('explorer.codeTangent');
  const [previewFor, setPreviewFor] = useState<string | null>(null);

  // ⌘[ and ⌘] step through the files opened, as in a browser or an editor. Pressed in a dialog that is open, they
  // are not a request to leave the file.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const mod = isMac ? event.metaKey : event.ctrlKey;
      if (!mod || event.altKey || event.shiftKey) return;
      if (event.key !== '[' && event.key !== ']') return;
      if (event.target instanceof Element && event.target.closest('[role="dialog"], [role="alertdialog"]')) return;
      event.preventDefault();
      if (event.key === '[') goBack();
      else goForward();
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [goBack, goForward]);

  // ⌥Z (Alt+Z) toggles line wrapping in the open file, including while editing in CodeMirror.
  useEffect(() => {
    if (!openPath) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || !event.altKey || event.metaKey || event.ctrlKey || event.shiftKey) return;
      if (event.code !== 'KeyZ' && event.key.toLowerCase() !== 'z') return;
      if (ownedOutsideEditor(event.target)) return;
      event.preventDefault();
      toggleWrap();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [openPath, toggleWrap]);

  const file = useExplorerFileQuery(root, openPath);
  const data = file.data;
  // Why Edit mode cannot be turned on for this file: what the read says, until it has.
  const notEditable = file.isPending ? 'Opening…' : file.isError ? "This file couldn't be read." : data ? whyNotEditable(data) : null;
  const { editing, toggle, dirty } = useExplorerEditMode(root, openPath, notEditable);
  const cannotEdit = useCallback((reason: string) => {
    toast.warning("This file can't be edited", { message: reason });
    useExplorerStore.getState().setEditing(false);
  }, []);

  const highlightNonce = openPath && highlight?.path === openPath ? highlight.nonce : null;
  useEffect(() => {
    if (highlightNonce !== null) setPreviewFor(null);
  }, [highlightNonce]);

  useEffect(() => {
    if (editing) setPreviewFor(null);
  }, [editing]);

  if (!openPath) {
    return (
      <div className="flex h-full items-center justify-center px-6 text-center">
        <p className="max-w-xs text-sm text-text-muted">Open a file from the tree to read, preview, or edit it. Click line numbers to pick lines for chat or a tangent; references in answers light up here.</p>
      </div>
    );
  }

  const fileKey = `${root}\n${openPath}`;
  const text = data && !data.binary && !data.tooLarge ? data.text : null;
  const textPreview = text !== null ? textPreviewKind(openPath) : null;
  const showingTextPreview = Boolean(textPreview && !editing && previewFor === fileKey);
  const richPreview = data && text === null ? binaryPreviewKind(openPath) : null;
  const languageLabel = data ? resolveLanguage(openPath, data.language)?.label ?? data.language : null;
  const segments = openPath.split('/');
  const fileName = segments[segments.length - 1] ?? openPath;

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="@container flex h-9 shrink-0 items-center gap-2 border-b border-border-subtle bg-surface/40 px-3">
        <div className="-ml-1.5 flex shrink-0 items-center">
          <button type="button" aria-label="Back" title={`Back (${MOD}[)`} disabled={!canGoBack} onClick={goBack} className={NAV_BUTTON}>
            <ChevronLeft className="h-4 w-4" strokeWidth={1.75} />
          </button>
          <button type="button" aria-label="Forward" title={`Forward (${MOD}])`} disabled={!canGoForward} onClick={goForward} className={NAV_BUTTON}>
            <ChevronRight className="h-4 w-4" strokeWidth={1.75} />
          </button>
        </div>
        <p className="flex min-w-0 flex-1 items-baseline gap-1 overflow-hidden text-ui text-text-secondary" title={openPath}>
          {segments.length > 1 && (
            <>
              <span className="hidden min-w-0 shrink-[999] truncate text-text-muted @sm:inline">{segments.slice(0, -1).join(' / ')}</span>
              <span aria-hidden="true" className="hidden shrink-0 text-text-muted @sm:inline">/</span>
            </>
          )}
          <span className="min-w-0 truncate font-medium text-text-primary">{fileName}</span>
        </p>
        {selection && (
          <span className="inline-flex h-5 shrink-0 items-center gap-1 rounded-sm bg-[hsl(var(--text-primary)/0.06)] pl-1.5 pr-0.5 text-xxs tabular-nums text-text-secondary">
            {describeLines(selection)}
            <button
              type="button"
              aria-label="Clear line selection"
              onClick={() => setSelection(null)}
              className="inline-flex h-4 w-4 items-center justify-center rounded-sm text-text-tertiary hover:bg-[hsl(var(--text-primary)/0.08)] hover:text-text-primary"
            >
              <X className="h-3 w-3" strokeWidth={2} />
            </button>
          </span>
        )}
        {data && !data.binary && !data.tooLarge && (
          <span className="hidden shrink-0 text-xxs tabular-nums text-text-muted @sm:inline">
            {data.lineCount.toLocaleString()} {data.lineCount === 1 ? 'line' : 'lines'}{languageLabel ? ` · ${languageLabel}` : ''}
          </span>
        )}
        {data && richPreview && (
          <span className="hidden shrink-0 text-xxs tabular-nums text-text-muted @sm:inline">
            {formatBytes(data.sizeBytes)}
          </span>
        )}
        <div className="flex shrink-0 items-center gap-1">
          {text !== null && textPreview && !editing && (
            <div
              role="group"
              aria-label="View mode"
              className="inline-flex h-7 shrink-0 items-center rounded-md border border-border-subtle bg-surface-sunken/70 p-0.5 text-xs"
            >
              <button
                type="button"
                aria-pressed={!showingTextPreview}
                onClick={() => setPreviewFor(null)}
                className={cn(
                  'inline-flex h-6 items-center rounded-[5px] px-2 font-medium transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
                  !showingTextPreview
                    ? 'bg-surface text-text-primary shadow-xs'
                    : 'text-text-tertiary hover:text-text-primary',
                )}
              >
                Source
              </button>
              <button
                type="button"
                aria-pressed={showingTextPreview}
                onClick={() => setPreviewFor(fileKey)}
                className={cn(
                  'inline-flex h-6 items-center rounded-[5px] px-2 font-medium transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
                  showingTextPreview
                    ? 'bg-surface text-text-primary shadow-xs'
                    : 'text-text-tertiary hover:text-text-primary',
                )}
              >
                Preview
              </button>
            </div>
          )}
          {!showingTextPreview && !richPreview && (
            <button
              type="button"
              aria-label="Wrap lines"
              aria-pressed={wrap}
              title={`Wrap lines (${WRAP_SHORTCUT})`}
              onClick={toggleWrap}
              className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-text-tertiary transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.07)] hover:text-text-primary aria-pressed:bg-accent-muted aria-pressed:text-accent focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            >
              <WrapText className="h-[15px] w-[15px]" strokeWidth={1.75} aria-hidden="true" />
            </button>
          )}
          <EditToggle editing={editing} onToggle={toggle} disabledReason={notEditable} dirty={dirty} />
        </div>
      </div>
      {!file.isPending && !file.isError && text !== null && !showingTextPreview && !selection && !editing && codeTangentHint.visible && (
        <ContextualHint
          onDismiss={codeTangentHint.dismiss}
          icon={GitBranch}
          className="shrink-0 border-b border-border-subtle bg-surface/25 px-3 py-1.5"
        >
          Tip: highlight code or click line numbers, then press T or right-click to start a Code Tangent.
        </ContextualHint>
      )}
      <div className="min-h-0 flex-1">
        {file.isPending ? (
          <p className="px-4 py-3 text-xs text-text-muted">Opening…</p>
        ) : file.isError ? (
          <MissingFile root={root} path={openPath} message={file.error.message} />
        ) : text !== null && showingTextPreview && textPreview ? (
          <Suspense fallback={<p className="px-4 py-3 text-xs text-text-muted">Loading preview…</p>}>
            <ExplorerDocumentPreview key={fileKey} kind={textPreview} fileName={fileName} text={text} />
          </Suspense>
        ) : text !== null ? (
          <ExplorerCode
            key={fileKey}
            root={root}
            path={openPath}
            text={text}
            language={data?.language ?? null}
            editing={editing}
            wrap={wrap}
            onCannotEdit={cannotEdit}
            onAskInChat={onAskInChat}
          />
        ) : data && richPreview ? (
          <Suspense fallback={<p className="px-4 py-3 text-xs text-text-muted">Loading preview…</p>}>
            <ExplorerDocumentPreview
              key={fileKey}
              kind={richPreview}
              root={root}
              relativePath={openPath}
              filePath={joinExplorerPath(root, openPath)}
              fileName={fileName}
              sizeBytes={data.sizeBytes}
            />
          </Suspense>
        ) : data ? (
          <div className="flex h-full flex-col items-center justify-center gap-2 px-6 text-center">
            <FileQuestion className="h-5 w-5 text-text-muted" strokeWidth={1.5} aria-hidden="true" />
            <p className="text-sm text-text-secondary">
              {data.binary ? 'This is a binary file.' : 'This file is too large to show.'}
            </p>
            <p className="text-xs text-text-muted">{formatBytes(data.sizeBytes)}</p>
          </div>
        ) : null}
      </div>
    </div>
  );
}
