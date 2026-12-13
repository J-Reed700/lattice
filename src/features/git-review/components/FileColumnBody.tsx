import type { ReactNode, Ref } from 'react';

import type * as Wire from '@/lib/bindings';
import { formatBytes } from '@/utils/formatters';

import { DiffView, type DiffViewHandle, type DiffViewMemory, type DiffViewProps } from './DiffView';
import { ProseDocumentView } from './ProseDocumentView';
import { ProseRedlineView } from './ProseRedlineView';

import type { ColumnViewMode, DiffMode, LineSelection } from '../stores/reviewViewStore';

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

export const NO_CHOICES: ColumnChoices = { extended: false, wholeFile: false, pointer: false, since: null };

const LINE_ENDINGS: Record<Wire.FileSideDto['lineEnding'], string> = { lf: 'LF', crlf: 'CRLF', mixed: 'mixed' };
const CARD_BUTTON =
  'h-7 rounded-md border border-border-default bg-surface px-3 text-ui text-text-primary transition-colors duration-fast hover:bg-surface-raised focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring';

const shortId = (id: string | null): string => (id ? id.slice(0, 10) : 'none');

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

/** Why a diff has no changes in it, when the file is listed as changed. */
function describeNoChanges(file: Wire.FileChangeDto, base: Wire.FileSideDto, head: Wire.FileSideDto): string {
  if (base.text !== head.text) return 'Only whitespace differs, which the whitespace setting ignores.';
  if (base.lineEnding !== head.lineEnding) {
    return `Only the line endings changed: ${LINE_ENDINGS[base.lineEnding]} → ${LINE_ENDINGS[head.lineEnding]}.`;
  }
  if (file.oldMode && file.newMode && file.oldMode !== file.newMode) return `File mode ${file.oldMode} → ${file.newMode}.`;
  return 'No changes to the text.';
}

export type InlineDiffProps = Pick<DiffViewProps, 'blocks' | 'onToggleBlock' | 'onAdd' | 'reveal' | 'onRevealed' | 'floating' | 'edit'>;

export interface FileColumnBodyProps {
  file: Wire.FileChangeDto;
  isPending: boolean;
  errorMessage: string | null;
  onRetry: () => void;
  data: Wire.FileDiffDto | undefined;
  mode: DiffMode;
  /** Resolved column presentation mode (document, redline, unified, or split). Defaults to `mode`. */
  viewMode?: ColumnViewMode;
  wrap: boolean;
  selection: LineSelection | null;
  onSelect: (selection: LineSelection | null) => void;
  memory?: DiffViewMemory | null;
  onMemory?: (memory: DiffViewMemory) => void;
  diffRef?: Ref<DiffViewHandle>;
  choices: ColumnChoices;
  memoryKey: string;
  onChoose: (choice: Partial<ColumnChoices>) => void;
  inline: InlineDiffProps;
}

/** Switches between submodule, loading, error, binary/large/LFS cards, and the CodeMirror `DiffView`. */
export function FileColumnBody({
  file,
  isPending,
  errorMessage,
  onRetry,
  data,
  mode,
  viewMode,
  wrap,
  selection,
  onSelect,
  memory,
  onMemory,
  diffRef,
  choices,
  memoryKey,
  onChoose,
  inline,
}: FileColumnBodyProps) {
  if (file.status === 'submodule') {
    return (
      <Card title="Submodule">
        <Detail>
          {shortId(file.oldBlob)} → {shortId(file.newBlob)}
        </Detail>
      </Card>
    );
  }
  if (isPending) {
    return <p className="px-4 py-3 text-xs text-text-muted">Loading…</p>;
  }
  if (errorMessage !== null) {
    return (
      <Card
        title="This file's changes could not be read"
        action={
          <button type="button" className={CARD_BUTTON} onClick={onRetry}>
            Try again
          </button>
        }
      >
        <p role="alert" className="text-xs text-danger-fg">
          {errorMessage}
        </p>
      </Card>
    );
  }
  if (!data) return null;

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

  const effectiveViewMode: ColumnViewMode = viewMode ?? mode;
  const editing = inline.edit !== null && inline.edit !== undefined;

  return (
    <div className="flex h-full min-h-0 flex-col">
      {notice && <p className="shrink-0 border-b border-border-subtle px-3 py-1.5 text-xs text-text-muted">{notice}</p>}
      <div className="min-h-0 flex-1">
        {!editing && effectiveViewMode === 'document' && choices.since === null && headText !== null ? (
          <ProseDocumentView
            ref={diffRef}
            path={file.path}
            text={headText}
            selection={selection}
            onSelect={onSelect}
            blocks={inline.blocks}
            onAdd={inline.onAdd}
            reveal={inline.reveal}
            onRevealed={inline.onRevealed}
            floating={inline.floating}
          />
        ) : !editing && effectiveViewMode === 'redline' ? (
          <ProseRedlineView
            ref={diffRef}
            path={file.path}
            base={baseText}
            head={headText}
            diff={data.diff}
            selection={selection}
            onSelect={onSelect}
            blocks={inline.blocks}
            onAdd={inline.onAdd}
            reveal={inline.reveal}
            onRevealed={inline.onRevealed}
            floating={inline.floating}
          />
        ) : (
          <DiffView
            mode={effectiveViewMode === 'split' ? 'split' : 'unified'}
            wrap={wrap}
            selection={selection}
            onSelect={onSelect}
            memory={memory}
            onMemory={onMemory}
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
        )}
      </div>
    </div>
  );
}
