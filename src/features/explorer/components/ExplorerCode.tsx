import { useCallback, useEffect, useMemo, useState } from 'react';

import { EditorView } from '@codemirror/view';

import {
  anchorProblem,
  AskTangentPopover,
  CodeTangentCard,
  endLine,
  linesOf,
  locateAnchor,
  useCodeTangents,
  type CodeAnchor,
} from '@/features/code-tangents';
import { useExplorerStore, type ExplorerLineRange } from '@/features/explorer/stores/explorerStore';
import { toEditorText } from '@/features/file-edit';
import type { GutterMark } from '@/lib/code/gutterMarks';
import type { InlineBlock } from '@/lib/code/inlineBlocks';
import { activeTextSelection } from '@/lib/code/textPicking';
import { toast } from '@/stores/toastStore';
import { describeLineRange } from '@/utils/codeRange';

import { CodeContextMenu } from './CodeContextMenu';
import { CodeViewer, type CodeContextMenuInfo } from './CodeViewer';
import { SelectionActions } from './SelectionActions';
import { useExplorerEdit } from '../hooks/useExplorerEdit';
import { baseName } from '../model/describeLines';

/** Whether a key press belongs to something else: a field being typed in, a menu, or a dialog. */
const ownedElsewhere = (target: EventTarget | null) =>
  target instanceof Element &&
  Boolean(target.closest('input, textarea, select, [contenteditable="true"], [role="dialog"], [role="alertdialog"], [role="menu"]'));

/** The lines picked, as a range of the file's code to ask about. */
function anchorOf(root: string, path: string, lines: readonly string[], picked: ExplorerLineRange): CodeAnchor {
  const last = Math.min(picked.endLine, lines.length);
  return {
    root,
    path,
    startLine: picked.startLine,
    lineCount: Math.max(1, last - picked.startLine + 1),
    revision: null,
    excerpt: lines.slice(picked.startLine - 1, last).join('\n'),
    surface: 'explorer',
    reviewId: null,
  };
}

export interface ExplorerCodeProps {
  root: string;
  path: string;
  text: string;
  language: string | null;
  /** Edit mode is on for this file: the viewer becomes an editor, once the file has been read afresh to start from. */
  editing?: boolean;
  /** Edit mode was asked for, and the fresh read found the file cannot be edited. */
  onCannotEdit?: (_reason: string) => void;
  /** Puts the cursor in the folder's chat. Absent where there is none. */
  onAskInChat?: () => void;
  /** Wrap long lines to the viewer's width instead of scrolling horizontally. */
  wrap?: boolean;
}

/**
 * The open file as code: the viewer, with what Explorer does on top of it. The
 * lines picked in the gutter can be asked about in a tangent, which then sits
 * under them as a card and leaves a mark in the gutter; the file's other
 * tangents are marked too, and a mark opens or puts away its card. One file at
 * a time: opening another starts it afresh.
 *
 * In Edit mode the same view takes the editor's extension in place, so the
 * marks, the cards and the picked lines stay where they are; the lines they are
 * anchored to are those of what has been typed, so they follow the edits.
 */
export function ExplorerCode({ root, path, text, language, editing = false, onCannotEdit, onAskInChat, wrap = false }: ExplorerCodeProps) {
  const selection = useExplorerStore((state) => state.selection);
  const highlight = useExplorerStore((state) => state.highlight);
  const setSelection = useExplorerStore((state) => state.setSelection);
  const { tangents } = useCodeTangents(root, path);
  const edit = useExplorerEdit(root, path, editing);
  const { phase, reason } = edit;
  useEffect(() => {
    if (phase === 'unavailable') onCannotEdit?.(reason ?? 'It cannot be edited.');
  }, [onCannotEdit, phase, reason]);
  // The editor holds the text with `\n` breaks, so the read view does too: entering Edit mode then keeps the
  // view (its scroll and folds) when the file on disk is what is already shown.
  const readText = useMemo(() => toEditorText(text), [text]);
  const shownText = edit.startText ?? readText;
  const lines = useMemo(() => linesOf(edit.liveText ?? readText), [edit.liveText, readText]);
  const [open, setOpen] = useState<ReadonlySet<string>>(() => new Set());
  /** The card just made, which takes the cursor. */
  const [fresh, setFresh] = useState<string | null>(null);
  const [asking, setAsking] = useState<CodeAnchor | null>(null);
  const [contextMenu, setContextMenu] = useState<CodeContextMenuInfo | null>(null);
  const closeContextMenu = useCallback(() => setContextMenu(null), []);

  // Where each tangent's lines are now: the file may have moved under them, or lost them.
  const placed = useMemo(
    () => tangents.map((tangent) => ({ tangent, at: locateAnchor(lines, tangent.anchor) })),
    [lines, tangents],
  );

  const marks = useMemo<GutterMark[]>(
    () => placed.map(({ tangent, at }) => ({
      id: tangent.id,
      line: at?.startLine ?? tangent.anchor.startLine,
      label: at ? `Tangent: ${tangent.title}` : `Tangent: ${tangent.title}. The file has changed since it was asked.`,
      muted: at === null,
      pressed: open.has(tangent.id),
    })),
    [open, placed],
  );
  const blocks = useMemo<InlineBlock[]>(
    () => placed.filter(({ tangent }) => open.has(tangent.id)).map(({ tangent, at }) => ({
      id: tangent.id,
      afterLine: (at?.startLine ?? tangent.anchor.startLine) + tangent.anchor.lineCount - 1,
    })),
    [open, placed],
  );

  const toggle = useCallback((id: string) => {
    setFresh(null);
    setOpen((current) => {
      const next = new Set(current);
      if (!next.delete(id)) next.add(id);
      return next;
    });
  }, []);
  const close = useCallback((id: string) => {
    setOpen((current) => {
      if (!current.has(id)) return current;
      const next = new Set(current);
      next.delete(id);
      return next;
    });
  }, []);

  const picked = useMemo(() => (selection ? anchorOf(root, path, lines, selection) : null), [lines, path, root, selection]);
  const problem = picked ? anchorProblem(picked) : null;
  const menuAnchor = useMemo(
    () => (contextMenu ? anchorOf(root, path, lines, contextMenu.range) : null),
    [contextMenu, lines, path, root],
  );
  const menuProblem = menuAnchor ? anchorProblem(menuAnchor) : null;
  // The question box belongs to the lines it was opened on: pick others and it goes.
  const questionFor =
    asking && asking.startLine === selection?.startLine && endLine(asking) === selection.endLine ? asking : null;

  /** Opens the question box on the lines picked; false when there are none to ask about. */
  const startAsking = useCallback((): boolean => {
    if (!picked || anchorProblem(picked) !== null) return false;
    setAsking(picked);
    return true;
  }, [picked]);

  // T asks a tangent about the lines picked (or currently highlighted text in the code view),
  // from anywhere in the file view or with nothing focused.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
      if (event.key.toLowerCase() !== 't' || ownedElsewhere(event.target)) return;
      const target = event.target;
      const inFile =
        target === document.body ||
        (target instanceof Element && target.closest('main[aria-label="File"], [data-explorer-code]') !== null);
      if (!inFile) return;
      if (startAsking()) {
        event.preventDefault();
        return;
      }
      if (!picked && target instanceof Element) {
        const cmEditor = target.closest<HTMLElement>('.cm-editor');
        const view = cmEditor ? EditorView.findFromDOM(cmEditor) : null;
        const active = view ? activeTextSelection(view) : null;
        if (!active) return;
        const anchor = anchorOf(root, path, lines, active.range);
        setSelection(active.range);
        if (anchorProblem(anchor) === null) {
          setAsking(anchor);
          event.preventDefault();
        }
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [lines, path, picked, root, setSelection, startAsking]);

  const actions = picked && selection && (
    questionFor ? (
      <AskTangentPopover
        anchor={questionFor}
        onCancel={() => setAsking(null)}
        onAsked={(tangent) => {
          setAsking(null);
          setSelection(null);
          setFresh(tangent.id);
          setOpen((current) => new Set(current).add(tangent.id));
        }}
      />
    ) : !editing && contextMenu ? null : (
      <SelectionActions
        label={`${describeLineRange(picked.startLine, picked.lineCount)} of ${baseName(path)}`}
        problem={problem}
        onAskTangent={startAsking}
        onAskInChat={onAskInChat}
      />
    )
  );

  return (
    <>
      <CodeViewer
        path={path}
        text={shownText}
        editing={edit.extension}
        wrap={wrap}
        language={language}
        selection={selection}
        highlight={highlight?.path === path ? highlight.range : null}
        highlightNonce={highlight?.path === path ? highlight.nonce : null}
        onSelectLines={setSelection}
        onCodeContextMenu={setContextMenu}
        selectionActions={actions}
        marks={marks}
        onPressMark={toggle}
        inlines={blocks}
        renderInline={(id) => {
          const found = tangents.find((tangent) => tangent.id === id);
          return found ? <CodeTangentCard tangent={found} autoFocus={id === fresh} onClose={() => close(id)} /> : null;
        }}
      />
      {!editing && contextMenu && menuAnchor && (
        <CodeContextMenu
          x={contextMenu.x}
          y={contextMenu.y}
          label={`${describeLineRange(menuAnchor.startLine, menuAnchor.lineCount)} of ${baseName(path)}`}
          problem={menuProblem}
          onAskTangent={() => {
            if (menuProblem !== null) return;
            setContextMenu(null);
            setSelection(contextMenu.range);
            setAsking(menuAnchor);
          }}
          onAskInChat={
            onAskInChat
              ? () => {
                  setSelection(contextMenu.range);
                  setContextMenu(null);
                  onAskInChat();
                }
              : undefined
          }
          onCopy={() => {
            const textToCopy = contextMenu.selectedText;
            setContextMenu(null);
            const clipboard = navigator.clipboard;
            if (clipboard) {
              void clipboard.writeText(textToCopy).catch(() => {
                toast.error("Couldn't copy code");
              });
            }
          }}
          onClose={closeContextMenu}
        />
      )}
    </>
  );
}
