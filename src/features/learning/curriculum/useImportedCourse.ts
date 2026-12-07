import { useCallback, useEffect, useRef } from 'react';

import { usePortabilityRunStore } from '@/features/learning/portability/portabilityRunStore';

/**
 * What a finished course import does to the workspace of `programId`: another
 * course is opened, and the same course, now replaced, is told to discard what
 * it had open. Returns the handler the import panel calls itself while it is
 * mounted; once it is unmounted (the learner left it), the finished import
 * is handled here.
 */
export function useImportedCourse({ programId, onOpenProgram, onReplaced }: {
  programId: string;
  /** Opens another course, e.g. the copy an import just created. */
  onOpenProgram: (programId: string) => void;
  /** The import replaced this course's content. */
  onReplaced: () => void;
}) {
  const handleImported = useCallback((importedProgramId: string) => {
    // A copy or another course: land on it, which resumes at its current lesson.
    if (importedProgramId !== programId) { onOpenProgram(importedProgramId); return; }
    onReplaced();
  }, [onOpenProgram, onReplaced, programId]);
  const importSeq = usePortabilityRunStore((state) => state.importFlow.importSeq);
  const lastImported = usePortabilityRunStore((state) => state.importFlow.lastImported);
  const handledImportSeqRef = useRef(importSeq);
  useEffect(() => {
    if (importSeq <= handledImportSeqRef.current || !lastImported) return;
    handledImportSeqRef.current = importSeq;
    if (usePortabilityRunStore.getState().importFlow.mountedCount === 0) {
      handleImported(lastImported.programId);
    }
  }, [handleImported, importSeq, lastImported]);
  return handleImported;
}
