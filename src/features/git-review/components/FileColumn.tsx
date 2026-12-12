import { useMemo, useRef, useState, type KeyboardEvent, type PointerEvent, type ReactNode, type Ref } from 'react';

import { ChevronsLeftRight, Copy, FolderOpen, GitBranch, History, MessageSquare, MoreHorizontal, Save, UnfoldVertical } from 'lucide-react';
import { useNavigate } from 'react-router';

import { IconButton } from '@/components/ui/IconButton';
import { Menu, MenuItem, MenuSeparator } from '@/components/ui/Menu';
import { AskTangentPopover, type CodeTangent } from '@/features/code-tangents';
import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';
import { toast } from '@/stores/toastStore';
import { formatBytes } from '@/utils/formatters';

import { DiffView, type DiffViewHandle, type DiffViewMemory, type DiffViewProps } from './DiffView';
import { OutdatedBand } from './OutdatedBand';
import { SelectionBar } from './SelectionBar';
import { StatusBadge } from './StatusBadge';
import { useInterdiff } from '../api/discussions';
import { useFileDiff } from '../api/queries';
import { useColumnDiscussions } from '../hooks/useColumnDiscussions';
import { useColumnEdit } from '../hooks/useColumnEdit';
import { useColumnTangents } from '../hooks/useColumnTangents';
import { sameSelection } from '../model/anchors';
import { clampWidth, isComparing, WIDTH_STEP_PX } from '../model/columns';
import { columnEditBlock } from '../model/editability';
import { statusLabel } from '../model/filter';
import { lineStats, plural } from '../model/format';
import { availableActions, codeAnchorFor, explorerPath, type SelectionAction } from '../model/selectionActions';
import { useDiscussionViewStore } from '../stores/discussionViewStore';
import { useEditViewStore } from '../stores/editViewStore';
import { MAX_COLUMN_PX, MIN_COLUMN_PX, type DiffMode, type LineSelection } from '../stores/reviewViewStore';

import type { RoundRevisions } from '../model/tangents';

/**
 * What the reader chose in one column, which scrolling it out of the strip and
 * back must not undo: reading past the size limit, showing the whole file,
 * showing an LFS file's pointer text, and the round it is compared with.
 */
export interface ColumnChoices {
  extended: boolean;
  wholeFile: boolean;
  pointer: boolean;
  /** The round whose version of the file the column's changes are counted from, instead of the base's; `null` for this round's own. */
  since: number | null;
}

const NO_CHOICES: ColumnChoices = { extended: false, wholeFile: false, pointer: false, since: null };
const NO_DISCUSSIONS: readonly Wire.DiscussionDto[] = [];
const NO_INLINE: BodyProps['inline'] = {};
const IGNORE = (): void => undefined;

export interface FileColumnProps {
  file: Wire.FileChangeDto;
  reviewId: string;
  snapshotId: string;
  /** The repository's folder, for opening it in Explorer and for the tangents asked about its files. */
  root: string | null;
  /** The round's two commits: the version of a file a tangent is about. */
  round: RoundRevisions;
  /** Focus reads the file whole, with its runs of unchanged lines open. */
  openUnchanged?: boolean;
  /** One of the actions on the picked lines was chosen from the bar that floats against them. */
  onAction?: (action: SelectionAction) => void;
  /** The column's own width, in pixels. */
  width: number;
  collapsed: boolean;
  focused: boolean;
  mode: DiffMode;
  wrap: boolean;
  options: Wire.DiffOptionsDto;
  selection: LineSelection | null;
  memory?: DiffViewMemory | null;
  onMemory?: (memory: DiffViewMemory) => void;
  /** The strip is at rest, so this column may read its diff; while it moves, a column it passes does not. */
  load?: boolean;
  /** What the reader chose here before, if this column was mounted before. */
  choices?: ColumnChoices;
  onChoices?: (choices: ColumnChoices) => void;
  /** The discussions on this file, in reading order. */
  discussions?: readonly Wire.DiscussionDto[];
  /** The latest round's number, when the file can be compared with an earlier round of the review (more than one round, whatever the heads). */
  latestRound?: number;
  onSelect: (selection: LineSelection | null) => void;
  onToggleViewed: () => void;
  onToggleCollapse: () => void;
  /** The width while the edge is dragged, and once more with `commit` when it is let go. */
  onResize: (px: number, commit: boolean) => void;
  /** The reader worked in this column. */
  onFocus: () => void;
  diffRef?: Ref<DiffViewHandle>;
}

const shortId = (id: string | null): string => (id ? id.slice(0, 10) : 'none');

/** Explorer at the repository, showing the file unless this change deleted it (then there is no file to show). */
export function explorerLink(root: string, file: Wire.FileChangeDto, line: number | null = null): string {
  return explorerPath(root, file.status === 'deleted' ? null : file.path, line);
}

const LINE_ENDINGS: Record<Wire.FileSideDto['lineEnding'], string> = { lf: 'LF', crlf: 'CRLF', mixed: 'mixed' };

/** A path with its directory shortened from the right and its name kept whole. */
function PathLabel({ path, className }: { path: string; className?: string }) {
  const cut = path.lastIndexOf('/');
  return (
    <span className={cn('review-path', className)} title={path}>
      {cut >= 0 && <span className="review-path__directory">{path.slice(0, cut + 1)}</span>}
      <span className="review-path__name">{path.slice(cut + 1)}</span>
    </span>
  );
}

function Card({ title, children, action }: { title: string; children?: ReactNode; action?: ReactNode }) {
  return (
    <div className="flex h-full flex-col items-center justify-center gap-2 px-6 text-center">
      <p className="text-sm text-text-secondary">{title}</p>
      {children}
      {action}
    </div>
  );
}

const Detail = ({ children }: { children: ReactNode }) => <p className="font-mono text-xs text-text-muted">{children}</p>;

const CARD_BUTTON =
  'h-7 rounded-md border border-border-default bg-surface px-3 text-ui text-text-primary transition-colors duration-fast hover:bg-surface-raised focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring';

/** What a side's two versions weigh and which blobs they are, for the cards that show no text. */
function Versions({ file, base, head }: { file: Wire.FileChangeDto; base: Wire.FileSideDto | null; head: Wire.FileSideDto | null }) {
  return (
    <>
      {base && (
        <Detail>
          Old: {formatBytes(base.size)} · {shortId(file.oldBlob)}
        </Detail>
      )}
      {head && (
        <Detail>
          New: {formatBytes(head.size)} · {shortId(file.newBlob)}
        </Detail>
      )}
    </>
  );
}

interface BodyProps extends Pick<FileColumnProps, 'file' | 'mode' | 'wrap' | 'selection' | 'onSelect' | 'memory' | 'onMemory' | 'diffRef'> {
  data: Wire.FileDiffDto;
  choices: ColumnChoices;
  memoryKey: string;
  onChoose: (choice: Partial<ColumnChoices>) => void;
  /** What the diff draws between its lines: the discussions, and the composer. */
  inline: Pick<DiffViewProps, 'blocks' | 'onToggleBlock' | 'onAdd' | 'reveal' | 'onRevealed' | 'floating' | 'edit'>;
}

/** Why a diff has no changes in it, when the file is listed as changed. */
function describeNoChanges(file: Wire.FileChangeDto, base: Wire.FileSideDto, head: Wire.FileSideDto): string {
  if (base.text !== head.text) return 'Only whitespace differs, which the whitespace setting ignores.';
  if (base.lineEnding !== head.lineEnding) {
    return `Only the line endings changed: ${LINE_ENDINGS[base.lineEnding]} → ${LINE_ENDINGS[head.lineEnding]}.`;
  }
  if (file.oldMode && file.newMode && file.oldMode !== file.newMode) return `File mode ${file.oldMode} → ${file.newMode}.`;
  return 'No changes to the text.';
}

/** A diff that has loaded: the text, or a card where there is none to show. */
function Loaded({ data, file, choices, memoryKey, onChoose, diffRef, inline, ...view }: BodyProps) {
  const { base, head } = data;
  const sides = [base, head];

  if (sides.some((side) => side?.binary)) {
    return (
      <Card title="Binary file">
        <Versions file={file} base={base} head={head} />
      </Card>
    );
  }
  if (sides.some((side) => side?.tooLarge)) {
    return (
      <Card
        title="Too large to diff"
        action={
          choices.extended ? null : (
            <button type="button" className={CARD_BUTTON} onClick={() => onChoose({ extended: true })}>
              Load anyway
            </button>
          )
        }
      >
        <Versions file={file} base={base} head={head} />
        {choices.extended && <Detail>Too large even to load in full.</Detail>}
      </Card>
    );
  }
  if (sides.some((side) => side?.lfs) && !choices.pointer) {
    return (
      <Card
        title="Stored with Git LFS"
        action={
          <button type="button" className={CARD_BUTTON} onClick={() => onChoose({ pointer: true })}>
            Show the pointer text
          </button>
        }
      >
        <Versions file={file} base={base} head={head} />
      </Card>
    );
  }

  const baseText = base?.text ?? null;
  const headText = head?.text ?? null;
  if (baseText === null && headText === null) return <Card title="There is no text to show." />;

  const notice =
    data.diff.changes.length === 0 && base && head
      ? choices.since === null
        ? describeNoChanges(file, base, head)
        : `This file has not changed since round ${choices.since}.`
      : null;

  return (
    <div className="flex h-full min-h-0 flex-col">
      {notice && <p className="shrink-0 border-b border-border-subtle px-3 py-1.5 text-xs text-text-muted">{notice}</p>}
      <div className="min-h-0 flex-1">
        <DiffView
          {...view}
          {...inline}
          ref={diffRef}
          path={file.path}
          language={file.language}
          base={baseText}
          head={headText}
          diff={data.diff}
          counts={{ base: base?.lineCount ?? 0, head: head?.lineCount ?? 0 }}
          wholeFile={choices.wholeFile}
          memoryKey={memoryKey}
        />
      </div>
    </div>
  );
}

/**
 * One changed file as a column (design §12.2): a header that stays put, and
 * under it the diff, or a card where there is no text to diff. A collapsed
 * column is a 36 px tab with the file's name down it.
 *
 * In Edit mode (design §12.13) a column whose file can be edited gives the diff
 * something to type in, shows a dot (and a Save button) while the file has text
 * that is not saved, and says "Read only", with the reason, when it cannot be edited.
 */
export function FileColumn({
  file,
  reviewId,
  snapshotId,
  root,
  round,
  openUnchanged = false,
  onAction,
  width,
  collapsed,
  focused,
  mode,
  wrap,
  options,
  selection,
  load = true,
  choices: remembered,
  onChoices,
  discussions = NO_DISCUSSIONS,
  latestRound,
  memory,
  onMemory,
  onSelect,
  onToggleViewed,
  onToggleCollapse,
  onResize,
  onFocus,
  diffRef,
}: FileColumnProps) {
  const navigate = useNavigate();
  // "Load anyway" reads past the usual limit, once; "Show whole file" opens the folded runs. They are about
  // one round's text: a column that outlives a refresh starts the new round with what the strip kept for it.
  const [held, setHeld] = useState({ snapshotId, choices: remembered ?? NO_CHOICES });
  const choices = held.snapshotId === snapshotId ? held.choices : (remembered ?? NO_CHOICES);
  const { extended, wholeFile, since } = choices;
  const choose = (choice: Partial<ColumnChoices>) => {
    const next = { ...choices, ...choice };
    setHeld({ snapshotId, choices: next });
    onChoices?.(next);
  };
  const drag = useRef<{ x: number; width: number; moved: boolean } | null>(null);
  const query = useFileDiff({
    reviewId,
    snapshotId,
    path: file.path,
    options,
    extended,
    enabled: load && !collapsed && file.status !== 'submodule',
  });
  // The rounds before the latest, which this file can be compared with (design §12.2).
  const earlierRounds = Array.from({ length: Math.max(0, (latestRound ?? 1) - 1) }, (_unused, index) => index + 1);
  const comparing = isComparing(since, latestRound);
  const interdiff = useInterdiff({
    reviewId,
    path: file.path,
    fromSequence: since ?? 0,
    latestSequence: latestRound ?? 0,
    options,
    extended,
    enabled: comparing && load && !collapsed,
  });
  // What the body shows: the round's own diff, or the file's change since another round.
  const view = comparing ? interdiff : query;
  const editing = useEditViewStore((state) => state.editing);
  // A suggestion is put in the file on disk, which is the review's head when it is of the working tree; not while a
  // file is being typed in, where what is on disk is not what the editor holds.
  const applyRoot = !editing && round.headKind === 'worktree' ? root : null;
  const column = useColumnDiscussions({
    path: file.path,
    oldPath: file.oldPath,
    status: file.status,
    reviewId,
    snapshotId,
    discussions,
    baseText: query.data?.base?.text ?? null,
    headText: query.data?.head?.text ?? null,
    enabled: !comparing,
    applyRoot,
  });
  const baseText = query.data?.base?.text ?? null;
  const headText = query.data?.head?.text ?? null;
  const columnEdit = useColumnEdit({
    root,
    path: file.path,
    editing,
    // A folded column is not read for editing; what was typed in it waits in the buffer.
    loaded: query.data !== undefined && !collapsed,
    blocked: comparing
      ? `This column shows the changes since round ${since}; go back to this round to edit it`
      : query.data
        ? columnEditBlock(file, query.data.base, query.data.head)
        : null,
    headText,
  });
  const tangents = useColumnTangents({ root, path: file.path, oldPath: file.oldPath, round, baseText, headText, enabled: !comparing });
  const blocks = useMemo(() => [...column.blocks, ...tangents], [column.blocks, tangents]);
  // The lines picked here, the question being asked about them and the comment being written on them decide what floats.
  const asking = useDiscussionViewStore((state) => state.asking);
  const askDraft = useDiscussionViewStore((state) => state.askDraft);
  const setAskDraft = useDiscussionViewStore((state) => state.setAskDraft);
  const composer = useDiscussionViewStore((state) => state.composer);
  const revealKey = useDiscussionViewStore((state) => state.reveal);
  const closeAsk = useDiscussionViewStore((state) => state.closeAsk);
  const setFold = useDiscussionViewStore((state) => state.setFold);
  const setFocusedTangent = useDiscussionViewStore((state) => state.setFocusedTangent);
  const requestReveal = useDiscussionViewStore((state) => state.requestReveal);

  const name = file.path.slice(file.path.lastIndexOf('/') + 1);
  const label = `${file.path}, ${statusLabel(file.status).toLowerCase()}`;

  if (collapsed) {
    return (
      <div
        role="group"
        aria-label={label}
        data-path={file.path}
        data-focused={focused || undefined}
        className="review-column review-column--collapsed"
        style={{ width }}
        onPointerDownCapture={onFocus}
        onFocusCapture={onFocus}
      >
        <button
          type="button"
          className="review-column__tab"
          aria-label={`Expand ${file.path}`}
          aria-expanded={false}
          title={file.path}
          onClick={onToggleCollapse}
        >
          <span className="review-column__tab-name">{name}</span>
          {columnEdit.dirty && (
            <span role="img" aria-label="Unsaved changes" title="Unsaved changes" className="pointer-events-none absolute left-1/2 top-0.5 h-2 w-2 -translate-x-1/2 rounded-full bg-accent" />
          )}
        </button>
      </div>
    );
  }

  const data = query.data;
  const counted = comparing ? interdiff.data : data;
  const added = counted?.diff.added ?? file.added;
  const removed = counted?.diff.removed ?? file.removed;
  const sides = [data?.base, data?.head];
  const flags: Array<{ text: string; title: string }> = [];
  if (file.generated) flags.push({ text: 'Generated', title: `A generated file: ${file.generated}` });
  if (file.binary || sides.some((side) => side?.binary)) flags.push({ text: 'Binary', title: 'A binary file' });
  if (sides.some((side) => side?.lfs)) flags.push({ text: 'LFS', title: 'Stored with Git LFS; the text is its pointer file' });
  if (sides.some((side) => side?.lossy)) flags.push({ text: 'Lossy', title: 'Not valid UTF-8; shown with replacement characters' });
  if (columnEdit.reason !== null) flags.push({ text: 'Read only', title: columnEdit.reason });
  if (file.viewed === 'changedSince') flags.push({ text: 'Changed since viewed', title: 'You viewed this file before it changed' });
  if (file.oldMode && file.newMode && file.oldMode !== file.newMode) {
    flags.push({ text: `Mode ${file.newMode}`, title: `File mode ${file.oldMode} → ${file.newMode}` });
  }

  const oneSided = file.status === 'added' ? 'New file' : file.status === 'deleted' ? 'Deleted file' : null;
  const whole = wholeFile || openUnchanged;
  // Whether the unchanged lines are open is not part of it: that is changed in the editors in place, which keep their place.
  const memoryKey = [snapshotId, mode, options.whitespace, options.eol, extended, comparing ? since : ''].join('|');
  const tangentReveal = revealKey !== null && tangents.some((block) => block.key === revealKey) ? revealKey : null;

  // What floats against the lines picked here: the question box once Ask was chosen, else the bar of actions.
  const picked = !comparing && selection?.path === file.path ? selection : null;
  // The box asks about the lines it was opened on, which must be the lines that are picked: it floats against the pick.
  const questioned = !comparing && asking?.path === file.path && sameSelection(selection, asking) ? asking : null;
  let floating: DiffViewProps['floating'] = null;
  if (questioned && root !== null) {
    const asked = (tangent: CodeTangent) => {
      closeAsk();
      // The answer arrives under the lines, open, and the next thing typed goes to it.
      setFold(tangent.id, true);
      setFocusedTangent(tangent.id);
      requestReveal(tangent.id);
      onSelect(null);
    };
    const anchor = codeAnchorFor({
      root,
      reviewId,
      round,
      selection: questioned,
      oldPath: file.oldPath,
      text: questioned.side === 'base' ? baseText : headText,
    });
    floating = {
      room: 190,
      node: <AskTangentPopover anchor={anchor} onAsked={asked} onCancel={closeAsk} draft={askDraft} onDraftChange={setAskDraft} />,
    };
  } else if (picked && composer?.path !== file.path && onAction) {
    floating = {
      room: 40,
      node: (
        <SelectionBar
          selection={picked}
          state={availableActions({ side: picked.side, status: file.status, root, round })}
          onAction={onAction}
        />
      ),
    };
  }
  const shown = view.data;
  const hasText = typeof shown?.base?.text === 'string' || typeof shown?.head?.text === 'string';

  const startDrag = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture?.(event.pointerId);
    drag.current = { x: event.clientX, width, moved: false };
  };
  const moveDrag = (event: PointerEvent<HTMLDivElement>) => {
    const dragging = drag.current;
    if (!dragging) return;
    if (event.clientX !== dragging.x) dragging.moved = true;
    if (dragging.moved) onResize(clampWidth(dragging.width + event.clientX - dragging.x), false);
  };
  // A press on the edge that never moved is a click, and a click does not pin the width.
  const endDrag = (event: PointerEvent<HTMLDivElement>) => {
    const dragging = drag.current;
    drag.current = null;
    if (dragging?.moved) onResize(clampWidth(dragging.width + event.clientX - dragging.x), true);
  };
  const keyResize = (event: KeyboardEvent<HTMLDivElement>) => {
    const step = event.key === 'ArrowRight' ? WIDTH_STEP_PX : event.key === 'ArrowLeft' ? -WIDTH_STEP_PX : 0;
    if (step === 0) return;
    event.preventDefault();
    onResize(clampWidth(width + step), true);
  };

  let body: ReactNode;
  if (file.status === 'submodule') {
    body = (
      <Card title="Submodule">
        <Detail>
          {shortId(file.oldBlob)} → {shortId(file.newBlob)}
        </Detail>
      </Card>
    );
  } else if (view.isPending) {
    body = <p className="px-4 py-3 text-xs text-text-muted">Loading…</p>;
  } else if (view.isError) {
    body = (
      <Card
        title="This file's changes could not be read"
        action={
          <button type="button" className={CARD_BUTTON} onClick={() => void view.refetch()}>
            Try again
          </button>
        }
      >
        <p role="alert" className="text-xs text-danger-fg">
          {view.error.message}
        </p>
      </Card>
    );
  } else {
    body = (
      <Loaded
        data={view.data}
        file={file}
        mode={mode}
        wrap={wrap}
        // A pick is lines of the round, which a comparison's lines are not.
        selection={comparing ? null : selection}
        onSelect={comparing ? IGNORE : onSelect}
        memory={memory}
        onMemory={onMemory}
        diffRef={diffRef}
        choices={{ ...choices, wholeFile: whole, since: comparing ? choices.since : null }}
        memoryKey={memoryKey}
        onChoose={choose}
        inline={
          comparing
            ? NO_INLINE
            : {
                blocks,
                onToggleBlock: column.onToggleBlock,
                onAdd: column.onAdd,
                reveal: column.reveal ?? tangentReveal,
                onRevealed: column.onRevealed,
                floating,
                edit: columnEdit.edit,
              }
        }
      />
    );
  }

  return (
    <div
      role="group"
      aria-label={label}
      data-path={file.path}
      data-focused={focused || undefined}
      className="review-column"
      style={{ width }}
      onPointerDownCapture={onFocus}
      onFocusCapture={onFocus}
    >
      <header className="review-column__header">
        <input
          type="checkbox"
          className="review-column__viewed"
          checked={file.viewed === 'yes'}
          onChange={onToggleViewed}
          aria-label={`Viewed: ${file.path}`}
          title="Viewed (v)"
        />
        <div className="review-column__title" title={file.oldPath ? `${file.oldPath} → ${file.path}` : file.path}>
          {file.oldPath && (
            <>
              <PathLabel path={file.oldPath} className="review-path--old" />
              <span aria-hidden="true" className="shrink-0 text-text-muted">
                →
              </span>
            </>
          )}
          <PathLabel path={file.path} />
        </div>
        {columnEdit.dirty && (
          <span
            role="img"
            aria-label="Unsaved changes"
            title="Unsaved changes"
            className="h-2 w-2 shrink-0 rounded-full bg-accent"
          />
        )}
        <StatusBadge status={file.status} />
        {file.similarity !== null && <span className="review-column__stat">{file.similarity}%</span>}
        {added !== null && removed !== null && <span className="review-column__stat">{lineStats(added, removed)}</span>}
        {file.openDiscussions > 0 && (
          <span
            className="review-column__stat inline-flex items-center gap-0.5"
            title={plural(file.openDiscussions, 'open discussion', 'open discussions')}
            role="img"
            aria-label={plural(file.openDiscussions, 'open discussion', 'open discussions')}
          >
            <MessageSquare aria-hidden="true" className="h-3 w-3" />
            {file.openDiscussions}
          </span>
        )}
        {tangents.length > 0 && (
          <span
            className="review-column__stat inline-flex items-center gap-0.5"
            title={plural(tangents.length, 'tangent', 'tangents')}
            role="img"
            aria-label={plural(tangents.length, 'tangent', 'tangents')}
          >
            <GitBranch aria-hidden="true" className="h-3 w-3" />
            {tangents.length}
          </span>
        )}
        {columnEdit.dirty && (
          <IconButton label={`Save ${file.path}`} shortcut="⌘S" disabled={columnEdit.saving} onClick={columnEdit.save}>
            <Save aria-hidden="true" />
          </IconButton>
        )}
        <Menu
          label={`Actions for ${file.path}`}
          trigger={
            <IconButton label={`Actions for ${file.path}`}>
              <MoreHorizontal aria-hidden="true" />
            </IconButton>
          }
        >
          <MenuItem
            onSelect={() => void navigator.clipboard?.writeText(file.path).catch(() => toast.error("Couldn't copy the path"))}
          >
            <Copy aria-hidden="true" />
            Copy path
          </MenuItem>
          <MenuItem disabled={root === null} onSelect={() => void navigate(explorerLink(root ?? '', file))}>
            <FolderOpen aria-hidden="true" />
            Open in Explorer
          </MenuItem>
          <MenuSeparator />
          <MenuItem onSelect={onToggleCollapse}>
            <ChevronsLeftRight aria-hidden="true" />
            Collapse column
          </MenuItem>
          <MenuItem disabled={!hasText || oneSided !== null} onSelect={() => choose({ wholeFile: !wholeFile })}>
            <UnfoldVertical aria-hidden="true" />
            {wholeFile ? 'Fold unchanged lines' : 'Show whole file'}
          </MenuItem>
          {earlierRounds.length > 0 && (
            <>
              <MenuSeparator />
              {earlierRounds.map((round) => (
                <MenuItem key={round} onSelect={() => choose({ since: round })}>
                  <History aria-hidden="true" />
                  Compare with round {round}
                </MenuItem>
              ))}
              {comparing && <MenuItem onSelect={() => choose({ since: null })}>Back to this round</MenuItem>}
            </>
          )}
        </Menu>
        {(oneSided || flags.length > 0) && (
          <div className="review-column__flags">
            {oneSided && (
              <span className="review-column__flag" title={file.status === 'added' ? 'Only the new version is shown' : 'Only the old version is shown'}>
                {oneSided}
              </span>
            )}
            {flags.map((flag) => (
              <span key={flag.text} className="review-column__flag" title={flag.title}>
                {flag.text}
              </span>
            ))}
          </div>
        )}
      </header>
      <div className="review-column__body flex flex-col">
        {comparing ? (
          <div className="flex shrink-0 items-center gap-2 border-b border-border-subtle bg-accent-muted/40 px-3 py-1 text-xs text-text-primary">
            <History aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-accent" />
            <span className="min-w-0 truncate">Changes since round {since}</span>
            <button
              type="button"
              className="ml-auto shrink-0 rounded-sm underline-offset-4 hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
              onClick={() => choose({ since: null })}
            >
              Back to this round
            </button>
          </div>
        ) : (
          <OutdatedBand
            reviewId={reviewId}
            discussions={column.outdated}
            open={column.bandOpen}
            onToggle={column.onToggleBand}
          />
        )}
        {columnEdit.moved && (
          <p role="status" className="shrink-0 border-b border-border-subtle bg-warning-muted/40 px-3 py-1 text-xs text-text-primary">
            This file changed on disk after the round was read. Refresh to read it again, so the comments follow its new lines.
          </p>
        )}
        <div className="relative min-h-0 flex-1">{body}</div>
      </div>
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label={`Width of ${file.path}`}
        aria-valuenow={width}
        aria-valuemin={MIN_COLUMN_PX}
        aria-valuemax={MAX_COLUMN_PX}
        tabIndex={0}
        className="review-column__resize"
        onPointerDown={startDrag}
        onPointerMove={moveDrag}
        onPointerUp={endDrag}
        onPointerCancel={endDrag}
        onKeyDown={keyResize}
      />
    </div>
  );
}
