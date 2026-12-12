import { useLayoutEffect, useRef } from 'react';

import { MergeView } from '@codemirror/merge';
import { EditorView } from '@codemirror/view';

import { codeHighlighting } from '@/lib/code/highlight';
import { resolveLanguage } from '@/lib/code/languages';
import { fillLanguageSlot, languageSlot } from '@/lib/code/languageSlot';
import { viewerTheme } from '@/lib/code/viewerTheme';

import { editingExtension, readOnlyExtension } from '../editor/editingExtension';
import { toEditorText } from '../model/lineText';

export interface MergeCompareProps {
  path: string;
  /** The file as it is on disk now: shown on the left, as it is. */
  disk: string;
  /** The text being saved: on the right, to edit into what to keep. */
  mine: string;
  /** What the right side reads now. */
  onChange: (text: string) => void;
  /** ⌘S in the right side. */
  onSave: () => void;
}

/**
 * The two versions of a file side by side, changes marked and each named
 * above its side: the disk's on the left, the person's on the right, and the
 * right side is theirs to edit into what they want saved.
 */
export function MergeCompare({ path, disk, mine, onChange, onSave }: MergeCompareProps) {
  const hostRef = useRef<HTMLDivElement>(null);
  // The editor reads the latest callbacks without being rebuilt.
  const onChangeRef = useRef(onChange);
  const onSaveRef = useRef(onSave);
  useLayoutEffect(() => {
    onChangeRef.current = onChange;
    onSaveRef.current = onSave;
  });

  useLayoutEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    const language = resolveLanguage(path, null);
    const common = [codeHighlighting, viewerTheme, languageSlot(language)];
    const merge = new MergeView({
      parent: host,
      a: {
        doc: toEditorText(disk),
        extensions: [
          common,
          readOnlyExtension,
          EditorView.contentAttributes.of({ 'aria-label': `${path} on disk`, tabindex: '0' }),
        ],
      },
      b: {
        doc: mine,
        extensions: [
          common,
          editingExtension({ onSave: () => onSaveRef.current(), onChange: (text) => onChangeRef.current(text) }),
          EditorView.contentAttributes.of({ 'aria-label': `${path}, your version` }),
        ],
      },
      highlightChanges: true,
      gutter: true,
    });
    let alive = true;
    fillLanguageSlot(merge.a, language, () => alive);
    fillLanguageSlot(merge.b, language, () => alive);
    return () => {
      alive = false;
      merge.destroy();
    };
  }, [disk, mine, path]);

  return (
    <div className="flex flex-col gap-1.5">
      <div className="grid grid-cols-2 gap-2 px-1 text-xs font-medium text-text-muted">
        <span>On disk</span>
        <span>Your version</span>
      </div>
      <div ref={hostRef} className="h-[52vh] overflow-auto rounded-md border border-border-subtle bg-[var(--code-bg)]" />
    </div>
  );
}
