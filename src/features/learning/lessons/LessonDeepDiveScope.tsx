import { createContext, useCallback, useContext, useMemo, useState, type ReactNode } from 'react';

import { useLessonDeepDive } from '@/features/learning/lessons/useLessonDeepDive';
import type { LearningDeepDiveDto } from '@/lib/bindings';

/**
 * One section's deep dive: the saved text and whether it is open, the focus the
 * learner is naming for the next one, and the request that writes it. Shared by
 * the actions in the section's footer and the panel above it.
 */
export interface SectionDeepDive {
  /** The section's saved deep dive, or null when it has none yet. */
  deepDive: LearningDeepDiveDto | null;
  /** Whether the lesson says the section can take a deep dive now. */
  deepenable: boolean;
  open: boolean;
  toggleOpen: () => void;
  askingFocus: boolean;
  toggleFocus: () => void;
  /** Whether a deep dive of the section is being written, wherever it was asked for. */
  isPending: boolean;
  error: Error | null;
  /** Writes and saves a deep dive of the section, centred on `focus` when there is one. Does nothing while one is being written. */
  deepen: (focus: string | null) => void;
}

const SectionDeepDiveContext = createContext<SectionDeepDive | null>(null);

/** The deep dive of the section it is used in. */
export function useSectionDeepDive(): SectionDeepDive {
  const deepDive = useContext(SectionDeepDiveContext);
  if (!deepDive) throw new Error('useSectionDeepDive must be used within a lesson deep dive scope.');
  return deepDive;
}

/**
 * Holds the deep dive of one section of a lesson, which the server owns and
 * saves on the section. A new section is a new scope. A section has a scope
 * whether or not it can take a deep dive, so what it can do never changes the
 * shape of the section beneath it.
 */
export function LessonDeepDiveScope({ programId, lessonId, sectionIndex, deepenable, deepDive, children }: {
  programId: string;
  lessonId: string;
  sectionIndex: number;
  deepenable: boolean;
  deepDive: LearningDeepDiveDto | null;
  children: ReactNode;
}) {
  const { deepen: request, isPending, error } = useLessonDeepDive(programId, lessonId, sectionIndex);
  const [open, setOpen] = useState(false);
  const [askingFocus, setAskingFocus] = useState(false);
  const toggleOpen = useCallback(() => setOpen((current) => !current), []);
  const toggleFocus = useCallback(() => setAskingFocus((current) => !current), []);
  const deepen = useCallback((focus: string | null) => {
    request(focus, () => { setOpen(true); setAskingFocus(false); });
  }, [request]);
  const value = useMemo<SectionDeepDive>(
    () => ({ deepDive, deepenable, open, toggleOpen, askingFocus, toggleFocus, isPending, error, deepen }),
    [deepDive, deepenable, open, toggleOpen, askingFocus, toggleFocus, isPending, error, deepen],
  );
  return <SectionDeepDiveContext.Provider value={value}>{children}</SectionDeepDiveContext.Provider>;
}
