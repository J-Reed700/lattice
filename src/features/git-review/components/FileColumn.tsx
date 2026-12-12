import { useRef, useState, type KeyboardEvent, type PointerEvent, type ReactNode, type Ref } from 'react';

import { ChevronsLeftRight, Copy, FolderOpen, MoreHorizontal, UnfoldVertical } from 'lucide-react';
import { useNavigate } from 'react-router';

import { IconButton } from '@/components/ui/IconButton';
import { Menu, MenuItem, MenuSeparator } from '@/components/ui/Menu';
import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';
import { toast } from '@/stores/toastStore';
import { formatBytes } from '@/utils/formatters';

import { DiffView, type DiffViewHandle, type DiffViewMemory } from './DiffView';
import { StatusBadge } from './StatusBadge';
import { useFileDiff } from '../api/queries';
import { clampWidth, WIDTH_STEP_PX } from '../model/columns';
import { statusLabel } from '../model/filter';
import { lineStats } from '../model/format';
import { MAX_COLUMN_PX, MIN_COLUMN_PX, type DiffMode, type LineSelection } from '../stores/reviewViewStore';

/**
 * What the reader chose in one column, which scrolling it out of the strip and
 * back must not undo: reading past the size limit, showing the whole file, and
 * showing an LFS file's pointer text.
 */
export interface ColumnChoices {
  extended: boolean;
  wholeFile: boolean;
  pointer: boolean;
}

const NO_CHOICES: ColumnChoices = { extended: false, wholeFile: false, pointer: false };

export interface FileColumnProps {
  file: Wire.FileChangeDto;
  reviewId: string;
  snapshotId: string;
  /** The repository's folder, for opening it in Explorer. */
  root: string | null;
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
export function explorerLink(root: string, file: Wire.FileChangeDto): string {
  const params = new URLSearchParams({ root });
  if (file.status !== 'deleted') params.set('path', file.path);
  return `/explorer?${params.toString()}`;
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
function Loaded({ data, file, choices, memoryKey, onChoose, diffRef, ...view }: BodyProps) {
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

  const notice = data.diff.changes.length === 0 && base && head ? describeNoChanges(file, base, head) : null;

  return (
    <div className="flex h-full min-h-0 flex-col">
      {notice && <p className="shrink-0 border-b border-border-subtle px-3 py-1.5 text-xs text-text-muted">{notice}</p>}
      <div className="min-h-0 flex-1">
        <DiffView
          {...view}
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
 */
export function FileColumn({
  file,
  reviewId,
  snapshotId,
  root,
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
  const { extended, wholeFile } = choices;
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
        </button>
      </div>
    );
  }

  const data = query.data;
  const added = data?.diff.added ?? file.added;
  const removed = data?.diff.removed ?? file.removed;
  const sides = [data?.base, data?.head];
  const flags: Array<{ text: string; title: string }> = [];
  if (file.generated) flags.push({ text: 'Generated', title: `A generated file: ${file.generated}` });
  if (file.binary || sides.some((side) => side?.binary)) flags.push({ text: 'Binary', title: 'A binary file' });
  if (sides.some((side) => side?.lfs)) flags.push({ text: 'LFS', title: 'Stored with Git LFS; the text is its pointer file' });
  if (sides.some((side) => side?.lossy)) flags.push({ text: 'Lossy', title: 'Not valid UTF-8; shown with replacement characters' });
  if (file.viewed === 'changedSince') flags.push({ text: 'Changed since viewed', title: 'You viewed this file before it changed' });
  if (file.oldMode && file.newMode && file.oldMode !== file.newMode) {
    flags.push({ text: `Mode ${file.newMode}`, title: `File mode ${file.oldMode} → ${file.newMode}` });
  }

  const oneSided = file.status === 'added' ? 'New file' : file.status === 'deleted' ? 'Deleted file' : null;
  const memoryKey = [snapshotId, mode, options.whitespace, options.eol, extended, wholeFile].join('|');
  const hasText = typeof data?.base?.text === 'string' || typeof data?.head?.text === 'string';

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
  } else if (query.isPending) {
    body = <p className="px-4 py-3 text-xs text-text-muted">Loading…</p>;
  } else if (query.isError) {
    body = (
      <Card
        title="This file's changes could not be read"
        action={
          <button type="button" className={CARD_BUTTON} onClick={() => void query.refetch()}>
            Try again
          </button>
        }
      >
        <p role="alert" className="text-xs text-danger-fg">
          {query.error.message}
        </p>
      </Card>
    );
  } else {
    body = (
      <Loaded
        data={query.data}
        file={file}
        mode={mode}
        wrap={wrap}
        selection={selection}
        onSelect={onSelect}
        memory={memory}
        onMemory={onMemory}
        diffRef={diffRef}
        choices={choices}
        memoryKey={memoryKey}
        onChoose={choose}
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
        <StatusBadge status={file.status} />
        {file.similarity !== null && <span className="review-column__stat">{file.similarity}%</span>}
        {added !== null && removed !== null && <span className="review-column__stat">{lineStats(added, removed)}</span>}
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
      <div className="review-column__body">{body}</div>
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
