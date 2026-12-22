import { useCallback, useEffect, useRef } from 'react';

import { useEditor, EditorContent } from '@tiptap/react';
import { Markdown } from 'tiptap-markdown';

import { findNoteMarks } from '@/utils/noteCitations';

import { createExtensions } from './extensions';
import { CitationMarks, citationMarksKey } from './extensions/citationMarks';
import { getMarkdownFromEditor } from './markdownStorage';
import { BubbleMenuBar, type SelectionAction } from './menus/BubbleMenuBar';
import { SlashMenu, type SlashHandlers } from './menus/SlashMenu';

import type { Editor } from '@tiptap/react';

import './tiptap.css';

export interface TiptapEditorProps {
  value: string;
  onChange: (markdown: string) => void;
  placeholder?: string;
  className?: string;
  /** Accessible name for the editable surface. */
  ariaLabel?: string;
  onWikilinkClick?: (title: string) => void;
  autofocus?: boolean;
  /** Extra verbs for the selection toolbar, after the formatting marks. */
  selectionActions?: SelectionAction[];
  /** Source numbers that should turn `[n]` text into clickable citation chips. */
  citationNumbers?: readonly number[];
  onCitationClick?: (number: number, occurrence: number) => void;
  onCitationHover?: (number: number, occurrence: number, rect: DOMRect) => void;
  onCitationLeave?: () => void;
  /** Called with the live TipTap editor when mounted, and `null` on unmount/destroy. */
  onEditorReady?: (editor: Editor | null) => void;
}

/**
 * Editable Tiptap editor with markdown I/O.
 * Maintains the same value/onChange contract as the old textarea-based MarkdownEditor.
 */
export function TiptapEditor({
  value,
  onChange,
  placeholder,
  className = '',
  ariaLabel,
  onWikilinkClick,
  autofocus = false,
  selectionActions,
  citationNumbers = [],
  onCitationClick,
  onCitationHover,
  onCitationLeave,
  onEditorReady,
}: TiptapEditorProps) {
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;
  const onEditorReadyRef = useRef(onEditorReady);
  onEditorReadyRef.current = onEditorReady;
  const citationNumbersRef = useRef<readonly number[]>(citationNumbers);
  citationNumbersRef.current = citationNumbers;
  const onWikilinkClickRef = useRef(onWikilinkClick);
  onWikilinkClickRef.current = onWikilinkClick;
  const onCitationClickRef = useRef(onCitationClick);
  onCitationClickRef.current = onCitationClick;
  const onCitationHoverRef = useRef(onCitationHover);
  onCitationHoverRef.current = onCitationHover;
  const onCitationLeaveRef = useRef(onCitationLeave);
  onCitationLeaveRef.current = onCitationLeave;
  const citationSignature = citationNumbers.join(',');

  // The slash extension needs its callbacks at `createExtensions` time, and
  // `useEditor` must not be re-created on every keystroke — so the plugin talks
  // to a stable ref that `SlashMenu` fills in.
  const slashHandlers = useRef<SlashHandlers>({
    onStateChange: () => {},
    onKeyDown: () => false,
  });
  const lastEmittedMarkdownRef = useRef<string>(value);
  const lastEditorRef = useRef<Editor | null>(null);

  const handleUpdate = useCallback(({ editor }: { editor: Editor }) => {
    const markdown = getMarkdownFromEditor(editor);
    lastEmittedMarkdownRef.current = markdown;
    onChangeRef.current(markdown);
  }, []);

  const editor = useEditor({
    extensions: [
      ...createExtensions({
        placeholder,
        // The plugin keeps the handler it is built with, so it gets one that
        // reads the latest. Without any, links are not made clickable.
        onWikilinkClick: onWikilinkClick ? (title) => onWikilinkClickRef.current?.(title) : undefined,
        slashMenu: {
          onStateChange: (state) => slashHandlers.current.onStateChange(state),
          onKeyDown: (key) => slashHandlers.current.onKeyDown(key),
        },
      }),
      CitationMarks.configure({
        isCitation: (number) => citationNumbersRef.current.includes(number),
        findMarks: findNoteMarks,
        onCitationClick: (number, occurrence) => onCitationClickRef.current?.(number, occurrence),
        onCitationHover: (number, occurrence, rect) => onCitationHoverRef.current?.(number, occurrence, rect),
        onCitationLeave: () => onCitationLeaveRef.current?.(),
      }),
      Markdown.configure({
        html: false,
        transformPastedText: true,
        transformCopiedText: true,
      }),
    ],
    content: value,
    editable: true,
    autofocus: autofocus ? 'end' : false,
    onUpdate: handleUpdate,
    editorProps: {
      attributes: {
        class: `tiptap-editor focus:outline-hidden ${className}`,
        role: 'textbox',
        'aria-multiline': 'true',
        ...(ariaLabel ? { 'aria-label': ariaLabel } : {}),
      },
    },
  });

  useEffect(() => {
    // useEditor can replace an instance after this render captured it. Wait
    // for the replacement render before syncing the latest external value.
    if (!editor || editor.isDestroyed) return;
    const isNewEditor = lastEditorRef.current !== editor;
    lastEditorRef.current = editor;
    if (!isNewEditor && value === lastEmittedMarkdownRef.current) return;
    const currentMd = getMarkdownFromEditor(editor);
    if (currentMd !== value) {
      // Loading content is not an edit; suppress updates on this transaction.
      editor.commands.setContent(value, { emitUpdate: false });
    }
    lastEmittedMarkdownRef.current = value;
  }, [editor, value]);

  useEffect(() => {
    if (!editor || editor.isDestroyed) return;
    editor.view.dispatch(editor.state.tr.setMeta(citationMarksKey, citationSignature));
  }, [editor, citationSignature]);

  useEffect(() => {
    onEditorReadyRef.current?.(editor && !editor.isDestroyed ? editor : null);
    return () => {
      onEditorReadyRef.current?.(null);
    };
  }, [editor]);

  if (!editor) return null;

  return (
    <>
      <EditorContent editor={editor} />
      <BubbleMenuBar editor={editor} selectionActions={selectionActions} />
      <SlashMenu editor={editor} handlersRef={slashHandlers} />
    </>
  );
}

TiptapEditor.displayName = 'TiptapEditor';
