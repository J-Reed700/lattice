import { useCallback, useState } from 'react';

function readDraft(storageKey: string): string {
  try { return globalThis.localStorage?.getItem(storageKey) ?? ''; } catch { return ''; }
}

/**
 * What the learner typed into one part of a lesson (a check's answer, their
 * explanation from memory), kept on this device so leaving the lesson and
 * coming back does not erase their thinking. It is theirs, not a submission.
 */
export function useLessonDraft(key: string): [string, (next: string) => void] {
  const storageKey = `lattice.lesson-draft.${key}`;
  const [boundKey, setBoundKey] = useState(storageKey);
  const [value, setValue] = useState(() => readDraft(storageKey));

  let currentValue = value;
  if (boundKey !== storageKey) {
    currentValue = readDraft(storageKey);
    setBoundKey(storageKey);
    setValue(currentValue);
  }

  const update = useCallback((next: string) => {
    setBoundKey(storageKey);
    setValue(next);
    try {
      if (next) globalThis.localStorage?.setItem(storageKey, next);
      else globalThis.localStorage?.removeItem(storageKey);
    } catch { /* Storage full or unavailable: the text stays on screen. */ }
  }, [storageKey]);
  return [currentValue, update];
}

const SET = '1';

/**
 * A yes or no the learner sets once (they revealed a check, they compared their
 * recall), kept on this device the same way as a draft so it survives leaving
 * the lesson.
 */
export function useLessonFlag(key: string): [boolean, () => void] {
  const [value, setValue] = useLessonDraft(key);
  const set = useCallback(() => setValue(SET), [setValue]);
  return [value === SET, set];
}
