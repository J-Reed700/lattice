import { useLayoutEffect, useRef, type RefObject } from 'react';

import { findFieldForPath, readPointer } from './diffDocument';
import { rangeOf } from './offsets';
import { selectorForLines } from './sourceAim';

import type { EditorRequest } from './editorStore';
import type { TextSelector } from './types';
import type { SessionState } from './useStoredDraft';

function focusControlAtStart(element: HTMLElement): void {
  element.focus();
  if (
    element instanceof HTMLTextAreaElement
    || (element instanceof HTMLInputElement && ['text', 'search', 'url', 'tel', 'password'].includes(element.type))
  ) {
    element.setSelectionRange(0, 0);
  }
}

function focusFirstAvailableControl(container: HTMLFormElement | null): void {
  const first = container?.querySelector<HTMLElement>(
    'input:not([disabled]), textarea:not([disabled]), select:not([disabled])',
  );
  if (first) focusControlAtStart(first);
}

/**
 * Aims the editor on open: focuses the control at `targetPath` (including
 * list-member paths such as `/choices/1/text`), selects the requested line or
 * byte-range fragment when it still matches the text, and falls back to the
 * targeted control or first form input otherwise.
 */
export function useAim({
  session,
  targetPath,
  fragment,
  aim,
  formRef,
  controlRefs,
}: {
  session: SessionState | null;
  targetPath: string | null;
  fragment: TextSelector | null;
  aim: EditorRequest['options']['aim'];
  formRef: RefObject<HTMLFormElement | null>;
  controlRefs: RefObject<Map<string, HTMLElement>>;
}) {
  const aimAppliedRef = useRef(false);
  const appliedFragmentRef = useRef<TextSelector | null>(null);

  useLayoutEffect(() => {
    if (!session || session.conflict || aimAppliedRef.current) return;
    aimAppliedRef.current = true;

    const targetField = targetPath
      ? findFieldForPath(session.opened.form, targetPath)
      : undefined;
    const textField = targetField?.type === 'text' ? targetField : undefined;
    const openedValue = targetPath ? readPointer(session.opened.document, targetPath) : undefined;

    let selector: TextSelector | null = null;
    if (aim && textField && typeof openedValue === 'string') {
      selector = selectorForLines(openedValue, aim);
    } else if (fragment) {
      selector = fragment;
    }

    let applied: TextSelector | null = null;
    const targetControl = targetPath ? controlRefs.current.get(targetPath) : undefined;
    if (
      selector
      && textField
      && typeof openedValue === 'string'
      && !openedValue.includes('\r')
      && (targetControl instanceof HTMLTextAreaElement || targetControl instanceof HTMLInputElement)
    ) {
      const range = rangeOf(openedValue, selector);
      if (range) {
        targetControl.focus();
        targetControl.setSelectionRange(range[0], range[1]);
        targetControl.scrollIntoView?.({ block: 'center' });
        applied = selector;
      }
    }

    appliedFragmentRef.current = applied;
    if (!applied) {
      if (targetControl) {
        focusControlAtStart(targetControl);
        targetControl.scrollIntoView?.({ block: 'center' });
      } else {
        focusFirstAvailableControl(formRef.current);
      }
    }
  }, [aim, controlRefs, formRef, fragment, session, targetPath]);

  return appliedFragmentRef;
}
