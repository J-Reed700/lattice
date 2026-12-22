import { type ReactNode, useEffect, useRef, useState } from 'react';

import { format } from 'date-fns';

import { EntryAutosaveIndicator } from '@/features/journal/components/EntryAutosaveIndicator';

interface EntryHeaderProps {
  date: Date;
  journalName: string;
  /** The page's own title, when it has one beyond this journal's default. */
  pageTitle?: string | null;
  /** Identity of the page, so a draft title never leaks onto the next page. */
  pageId: string;
  /** Put the caret in the title: a page that was just made wants a name. */
  autoFocusTitle?: boolean;
  onRename: (title: string) => void;
  wordCount: number;
  lastEditedAt: string;
  hasPendingChanges: boolean;
  isSaving: boolean;
  saveError: string | null;
  onRetrySave: () => void;
  /** Inline editor formatting pill centered in the top bar. */
  toolbar?: ReactNode;
  /** Controls that belong to the page as a whole, e.g. the side-panel toggle. */
  actions?: ReactNode;
}

function formatRelativeEdit(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return 'edited just now';
  const now = Date.now();
  const diffMs = now - date.getTime();
  const diffMin = Math.floor(diffMs / 60000);
  if (diffMin < 1) return 'edited just now';
  if (diffMin < 60) return `edited ${diffMin}m ago`;
  const diffHours = Math.floor(diffMin / 60);
  if (diffHours < 24) return `edited ${diffHours}h ago`;
  const diffDays = Math.floor(diffHours / 24);
  if (diffDays < 7) return `edited ${diffDays}d ago`;
  return `edited ${format(date, 'MMM d')}`;
}

/**
 * Page header: one quiet line of facts, then the title — which is the page's
 * name and is edited right here. Every page is the same kind of thing, so every
 * page gets the same header; an unnamed one simply reads "Untitled page".
 * Spec §5.2.
 */
export function EntryHeader({
  date,
  journalName,
  pageTitle = null,
  pageId,
  autoFocusTitle = false,
  onRename,
  wordCount,
  lastEditedAt,
  hasPendingChanges,
  isSaving,
  saveError,
  onRetrySave,
  toolbar,
  actions,
}: EntryHeaderProps) {
  const named = pageTitle?.trim() ?? '';
  // The journal's name already heads the index beside this page.
  const subline = format(date, 'EEEE, MMM d, yyyy');
  const formattedWordCount = new Intl.NumberFormat().format(wordCount);

  const [draft, setDraft] = useState(named);
  const titleRef = useRef<HTMLTextAreaElement | null>(null);
  const cancellingRename = useRef(false);

  // Another page, or a rename made elsewhere (the list): take its title.
  const [seen, setSeen] = useState({ pageId, named });
  if (seen.pageId !== pageId || seen.named !== named) {
    setSeen({ pageId, named });
    setDraft(named);
  }

  // A title can run to two or three lines; the field grows to hold it.
  useEffect(() => {
    const field = titleRef.current;
    if (!field) return;
    field.style.height = 'auto';
    field.style.height = `${field.scrollHeight}px`;
  }, [draft, pageId]);

  useEffect(() => {
    if (!autoFocusTitle) return;
    titleRef.current?.focus();
    titleRef.current?.select();
  }, [autoFocusTitle, pageId]);

  const commit = () => {
    if (cancellingRename.current) return;
    const next = draft.trim();
    if (next === named) return;
    if (!next) {
      setDraft(named);
      return;
    }
    onRename(next);
  };

  return (
    <header className="journal-page-header mb-7">
      {/* Top workspace bar: date on the left, formatting pill centered, save & context on the right.
          A tighter sheet gives up the exact centring; a narrow one puts the pill on its own line. */}
      <div className="sticky top-0 z-10 grid min-h-12 grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] items-center gap-x-3 gap-y-2 @max-[52rem]:grid-cols-[minmax(0,1fr)_auto_auto] @max-[42rem]:grid-cols-[minmax(0,1fr)_auto] border-b border-border-subtle bg-bg px-6 py-2 text-xs text-text-muted lg:px-8">
        <span className="min-w-0 truncate" title={journalName}>{subline}</span>
        {/* Equal sides keep the toolbar over the writing column, whatever the status beside it says. */}
        <div className="flex min-w-0 items-center justify-center @max-[42rem]:order-last @max-[42rem]:col-span-2 @max-[42rem]:justify-start">{toolbar}</div>
        <div className="flex min-w-0 items-center justify-end gap-2 whitespace-nowrap" title={formatRelativeEdit(lastEditedAt)}>
          <span className="journal-word-count tabular-nums">
            {formattedWordCount} word{wordCount === 1 ? '' : 's'}
          </span>
          <span className="journal-word-count" aria-hidden="true">·</span>
          <EntryAutosaveIndicator
            hasPendingChanges={hasPendingChanges}
            isSaving={isSaving}
            saveError={saveError}
            onRetry={onRetrySave}
          />
          {actions ? <span className="ml-1 flex items-center">{actions}</span> : null}
        </div>
      </div>
      <div className="mx-auto w-full max-w-[740px] px-8 pt-9 lg:px-14">
        <h1 className="m-0">
          <textarea
            ref={titleRef}
            rows={1}
            value={draft}
            onChange={(event) => setDraft(event.target.value.replace(/\n/g, ' '))}
            onBlur={commit}
            onKeyDown={(event) => {
              if (event.key === 'Enter') {
                event.preventDefault();
                event.currentTarget.blur();
              } else if (event.key === 'Escape') {
                event.preventDefault();
                cancellingRename.current = true;
                setDraft(named);
                event.currentTarget.blur();
                cancellingRename.current = false;
              }
            }}
            placeholder="Untitled page"
            aria-label="Page title"
            spellCheck={false}
            className="-mx-1.5 block w-[calc(100%+12px)] resize-none overflow-hidden rounded-md bg-transparent px-1.5 font-serif text-[clamp(30px,3vw,40px)] font-normal leading-[1.12] tracking-[-0.03em] text-[hsl(var(--text-primary))] outline-hidden transition-colors duration-fast placeholder:text-[hsl(var(--text-disabled))] hover:bg-[hsl(var(--text-primary)/0.035)] focus:bg-[hsl(var(--text-primary)/0.035)]"
          />
        </h1>
      </div>
    </header>
  );
}
