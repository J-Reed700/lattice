import { useId } from 'react';

import { Button } from '@/components/ui/button';
import { useLessonAnswerText } from '@/features/learning/lessons/active/LessonAnswer';
import { MAX_LEARNER_RESPONSE_CHARS } from '@/lib/bindings';

/**
 * Explaining the lesson from memory (learning science lessons §3.4): the
 * learner writes the ideas in their own words, as if teaching someone new,
 * before the key takeaways are shown. Retrieval, not rereading, is what
 * strengthens memory, and the gaps they find are the ones worth revisiting.
 * What they write, and whether they have compared it with the takeaways,
 * belong to the lesson answer the field is shown in.
 */
export function LessonFromMemory() {
  const id = useId();
  const { text, setText, compared, compare } = useLessonAnswerText();
  return (
    <div className="mt-5 rounded-lg border border-accent/30 bg-accent/5 p-4">
      <label htmlFor={id} className="block text-sm font-medium text-text-primary">Explain it from memory</label>
      <p className="mt-1 text-xs leading-5 text-text-secondary">Without scrolling back up. Then compare with the key takeaways: what you could not recall is what to revisit.</p>
      <textarea
        id={id}
        value={text}
        onChange={(event) => setText(event.target.value)}
        rows={6}
        maxLength={MAX_LEARNER_RESPONSE_CHARS}
        placeholder="The ideas, why they work, when they don’t apply, and how they connect…"
        className="mt-3 block w-full min-w-0 rounded-lg border border-border-default bg-surface px-3 py-2 text-sm leading-6 text-text-primary outline-hidden focus:border-accent"
      />
      {!compared && (
        <div className="mt-3 flex flex-wrap items-center gap-3">
          <Button variant="outline" type="button" disabled={!text.trim()} onClick={compare} className="studio-button studio-button-primary disabled:opacity-50">
            Compare with the key takeaways
          </Button>
          <button type="button" onClick={compare} className="text-xs text-text-secondary underline underline-offset-2 hover:text-text-primary">
            Show the takeaways now
          </button>
        </div>
      )}
    </div>
  );
}
