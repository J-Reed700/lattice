import { useId, useState, type ReactNode } from 'react';

import { ChevronDown, Layers } from 'lucide-react';

import { PlainError } from '@/components/PlainError';
import { Button } from '@/components/ui/button';
import { useSectionDeepDive } from '@/features/learning/lessons/LessonDeepDiveScope';
import { SourceLine } from '@/features/learning/sources/SourceLine';
import { MarkdownViewer } from '@/features/reading/components/viewers/MarkdownViewer';
import { MAX_DEEP_DIVE_FOCUS_CHARS, type LearningDeepDiveDto, type LearningSourceDto } from '@/lib/bindings';

/** Asks for a deep dive centred on what the learner names. */
function FocusForm() {
  const { isPending, deepen } = useSectionDeepDive();
  const focusId = useId();
  const [focus, setFocus] = useState('');
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        const trimmed = focus.trim();
        if (!trimmed || isPending) return;
        deepen(trimmed);
      }}
      className="mt-2.5 flex flex-wrap items-center gap-2"
    >
      <label htmlFor={focusId} className="sr-only">Specific focus for deeper breakdown</label>
      <input
        id={focusId}
        type="text"
        // The form opens only when the learner asks to name a focus, below the
        // toggle they pressed, so the field takes focus as it appears.
        autoFocus
        maxLength={MAX_DEEP_DIVE_FOCUS_CHARS}
        value={focus}
        onChange={(event) => setFocus(event.target.value)}
        placeholder="e.g. why it works, a harder case, or where it stops applying…"
        className="min-w-0 flex-1 rounded-md border border-border-default bg-surface px-2.5 py-1.5 text-xs text-text-primary outline-hidden focus:border-accent"
      />
      <Button variant="default" size="sm" type="submit" disabled={isPending || !focus.trim()} className="px-3">
        {isPending ? 'Generating…' : 'Deepen'}
      </Button>
    </form>
  );
}

/** A saved deep dive, collapsed until the learner opens it. */
function SavedDeepDive({ deepDive, sectionTitle, sources, wrap }: {
  deepDive: LearningDeepDiveDto;
  sectionTitle: string;
  sources: LearningSourceDto[];
  wrap: (viewer: ReactNode) => ReactNode;
}) {
  const panelId = useId();
  const { open, toggleOpen } = useSectionDeepDive();
  const viewer = <MarkdownViewer content={deepDive.content} sourceLines />;
  return (
    <div className="mt-4 rounded-lg border border-border-subtle border-l-2 border-l-accent/60 bg-surface-sunken/45 px-3.5 py-2.5">
      <button
        type="button"
        aria-expanded={open}
        aria-controls={open ? panelId : undefined}
        aria-label={`Deep dive into “${sectionTitle}”`}
        onClick={toggleOpen}
        className="flex w-full items-center justify-between gap-2 text-left text-xs font-medium text-text-primary transition-colors hover:text-accent focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
      >
        <span className="inline-flex min-w-0 items-center gap-1.5">
          <Layers size={13} className="shrink-0 text-accent" aria-hidden="true" />
          <span className="shrink-0">Deep dive</span>
          <span className="truncate font-normal text-text-muted">· {sectionTitle}</span>
        </span>
        <ChevronDown
          size={14}
          aria-hidden="true"
          className={`shrink-0 text-text-muted transition-transform ${open ? 'rotate-180' : ''}`}
        />
      </button>
      {open && (
        <div id={panelId} className="mt-3 border-t border-border-subtle pt-3">
          <div className="studio-lesson-prose text-sm">{wrap(viewer)}</div>
          {deepDive.sourceIds.length > 0 && sources.length > 0 && (
            <SourceLine ids={deepDive.sourceIds} sources={sources} />
          )}
          <p className="mt-3 text-[11px] text-text-muted">
            {deepDive.sourceIds.length > 0
              ? 'AI deep dive · grounded in cited sources, not sentence-audited'
              : 'AI deep dive · not source-audited'}
          </p>
        </div>
      )}
    </div>
  );
}

/**
 * What a section shows of its deep dive: that one is being written, the saved
 * deep dive, the form that names a focus for the next one, and why a request
 * failed. It shows nothing for a section that has none and cannot take one.
 * The status line sits in a live region that is mounted from the start, so
 * assistive technology announces it; the saved text is not in the region, so
 * opening and closing it is not read out again. The actions that ask for a
 * deep dive sit in the section's footer.
 */
export function LessonDeepDive({ sectionTitle, sources, wrap }: {
  sectionTitle: string;
  /** The course's sources, which the saved deep dive cites. */
  sources: LearningSourceDto[];
  /** Wraps the deep dive's text, for example in tangent selection. */
  wrap: (viewer: ReactNode) => ReactNode;
}) {
  const { deepDive, deepenable, askingFocus, isPending, error } = useSectionDeepDive();
  if (!deepenable && !deepDive) return null;
  return (
    <>
      <div aria-live="polite">
        {isPending && (
          <p className="mt-3 flex items-center gap-2 text-xs text-text-secondary">
            <Layers size={14} className="animate-pulse text-accent" aria-hidden="true" />
            Writing a deep dive of “{sectionTitle}”…
          </p>
        )}
      </div>
      {deepDive && <SavedDeepDive deepDive={deepDive} sectionTitle={sectionTitle} sources={sources} wrap={wrap} />}
      {askingFocus && <FocusForm />}
      {error && (
        <div className="mt-2">
          <PlainError error={error} className="text-xs text-danger-fg" />
        </div>
      )}
    </>
  );
}

/**
 * The "Go deeper" and "Specific focus" pair for the section's footer, for a
 * section the lesson says can take a deep dive. Going deeper again takes a
 * saved deep dive further.
 */
export function DeepenActions() {
  const { deepDive, deepenable, isPending, askingFocus, deepen, toggleFocus } = useSectionDeepDive();
  if (!deepenable) return null;
  return (
    <div className="flex flex-wrap items-center gap-1">
      <Button
        type="button"
        variant="ghost"
        size="sm"
        disabled={isPending}
        onClick={() => deepen(null)}
        title="Write a deep dive saved to this section"
      >
        <Layers aria-hidden="true" className="text-accent" />
        {isPending ? 'Going deeper…' : deepDive ? 'Go even deeper' : 'Go deeper'}
      </Button>
      <Button
        type="button"
        variant="ghost"
        size="sm"
        aria-expanded={askingFocus}
        disabled={isPending}
        onClick={toggleFocus}
        className={askingFocus ? 'bg-accent-muted text-accent hover:bg-accent-muted hover:text-accent' : 'text-text-muted'}
      >
        {askingFocus ? 'Cancel focus' : 'Specific focus'}
      </Button>
    </div>
  );
}
