import { useCallback, useMemo, useState } from 'react';

export function usePreparationSelection(validLessonIds: ReadonlySet<string>, visibleIds: readonly string[]) {
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => new Set());

  const activeSelectedIds = useMemo(() => {
    const next = new Set<string>();
    for (const id of selectedIds) {
      if (validLessonIds.has(id)) next.add(id);
    }
    return next;
  }, [selectedIds, validLessonIds]);

  const visibleSelectedCount = visibleIds.filter((id) => activeSelectedIds.has(id)).length;
  const allVisibleSelected = visibleIds.length > 0 && visibleSelectedCount === visibleIds.length;
  const someVisibleSelected = visibleSelectedCount > 0 && visibleSelectedCount < visibleIds.length;

  const toggleSelectAllVisible = useCallback(() => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (allVisibleSelected) {
        for (const id of visibleIds) next.delete(id);
      } else {
        for (const id of visibleIds) next.add(id);
      }
      return next;
    });
  }, [allVisibleSelected, visibleIds]);

  const toggleModuleSelection = useCallback(
    (lessonIds: string[]) => {
      const allSelected = lessonIds.length > 0 && lessonIds.every((id) => activeSelectedIds.has(id));
      setSelectedIds((prev) => {
        const next = new Set(prev);
        if (allSelected) {
          for (const id of lessonIds) next.delete(id);
        } else {
          for (const id of lessonIds) next.add(id);
        }
        return next;
      });
    },
    [activeSelectedIds],
  );

  const toggleLessonSelection = useCallback((lessonId: string) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(lessonId)) next.delete(lessonId);
      else next.add(lessonId);
      return next;
    });
  }, []);

  const clearSelection = useCallback(() => {
    setSelectedIds(new Set());
  }, []);

  const deselectIds = useCallback((lessonIds: readonly string[]) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      for (const id of lessonIds) next.delete(id);
      return next;
    });
  }, []);

  return {
    activeSelectedIds,
    allVisibleSelected,
    someVisibleSelected,
    toggleSelectAllVisible,
    toggleModuleSelection,
    toggleLessonSelection,
    clearSelection,
    deselectIds,
  };
}
