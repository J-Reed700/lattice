import { useState } from 'react';

import { ArrowUpRight, Check, Copy, Quote, Trash2 } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { ReferenceAnnotationStrip } from '@/features/references/components/ReferenceAnnotationStrip';
import { passageTitle } from '@/features/references/model/inboxItems';
import type { PassageReferenceDto } from '@/types/api/references';

interface PassageReaderProps {
  passage: PassageReferenceDto;
  onSaveAnnotations: (next: {
    title: string | null;
    note: string | null;
  }) => Promise<boolean>;
  onOpenSource: () => void;
  onCopy: () => Promise<boolean>;
  onDelete: () => void;
}

function formatDate(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return '';
  return date.toLocaleDateString(undefined, {
    month: 'short',
    day: 'numeric',
    year: 'numeric',
  });
}

/**
 * Reader pane for a saved passage: editorial eyebrow, serif heading,
 * framed passage quotation, inline annotation card, and unified action rail.
 */
export function PassageReader({
  passage,
  onSaveAnnotations,
  onOpenSource,
  onCopy,
  onDelete,
}: PassageReaderProps) {
  const [copiedTick, setCopiedTick] = useState(false);

  const handleCopy = async () => {
    const ok = await onCopy();
    if (!ok) return;
    setCopiedTick(true);
    window.setTimeout(() => setCopiedTick(false), 1300);
  };

  const displayTitle = passageTitle(passage);
  const locator = passage.locator?.trim();
  const place = [locator, formatDate(passage.createdAt)].filter(Boolean).join(' · ');

  return (
    <main className="relative flex min-h-0 flex-1 flex-col overflow-y-auto bg-bg">
      <div className="mx-auto flex w-full max-w-[740px] flex-1 flex-col px-8 pt-8 pb-16">
        <header>
          <span className="inline-flex items-center gap-1.5 rounded-md bg-accent-muted px-2 py-0.5 text-xxs font-semibold text-accent ring-1 ring-inset ring-accent/12">
            <Quote className="h-3 w-3" strokeWidth={1.75} aria-hidden="true" />
            Saved passage
          </span>
          <h1 className="mt-3 font-sans text-2xl font-semibold tracking-[-0.02em] text-text-primary">
            {displayTitle}
          </h1>
          <p className="mt-1.5 text-sm text-text-tertiary">
            {/* An untitled passage is headed by its file's name already. */}
            {displayTitle === passage.fileName ? null : (
              <>
                From{' '}
                <button
                  type="button"
                  onClick={onOpenSource}
                  className="font-medium text-text-secondary underline-offset-2 transition-colors duration-fast hover:text-accent hover:underline"
                >
                  {passage.fileName}
                </button>
                {place ? ' · ' : null}
              </>
            )}
            {place}
          </p>
        </header>

        <blockquote className="mt-6 whitespace-pre-wrap border-l-2 border-accent py-1 pl-5 font-serif text-base leading-[1.7] text-text-primary">
          {passage.text}
        </blockquote>

        <ReferenceAnnotationStrip
          id={passage.id}
          title={passage.title}
          note={passage.note}
          onSave={onSaveAnnotations}
        />

        <p className="mt-6 text-xs text-text-muted">
          Lattice uses your saved references in future answers.
        </p>

        <div className="mt-5 flex flex-wrap items-center justify-between gap-2 border-t border-border-subtle pt-4">
          <div className="-ml-2.5 flex items-center gap-1">
            <Button
              type="button"
              variant="ghost"
              onClick={onOpenSource}
              title="Open the source document"
              className="px-2.5 text-text-secondary hover:text-text-primary"
            >
              <ArrowUpRight className="h-3.5 w-3.5" strokeWidth={1.75} aria-hidden="true" />
              Open source
            </Button>
            <Button
              type="button"
              variant="ghost"
              onClick={() => void handleCopy()}
              title="Copy the saved passage"
              className="px-2.5 text-text-secondary hover:text-text-primary"
            >
              {copiedTick ? (
                <Check className="h-3.5 w-3.5 text-accent" strokeWidth={2} aria-hidden="true" />
              ) : (
                <Copy className="h-3.5 w-3.5" strokeWidth={1.75} aria-hidden="true" />
              )}
              Copy
            </Button>
          </div>
          <Button
            type="button"
            variant="ghost"
            onClick={onDelete}
            title="Delete reference"
            className="-mr-2.5 ml-auto px-2.5 text-text-muted hover:bg-danger-muted hover:text-danger-fg"
          >
            <Trash2 className="h-3.5 w-3.5" strokeWidth={1.75} aria-hidden="true" />
            Delete
          </Button>
        </div>
      </div>
    </main>
  );
}
