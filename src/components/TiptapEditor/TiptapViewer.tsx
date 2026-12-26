import { memo, useEffect, useMemo, useRef, useState } from 'react';

import { useEditor, EditorContent, type Editor } from '@tiptap/react';
import { Markdown } from 'tiptap-markdown';

import { MediaLightbox } from '@/components/MediaLightbox';
import { hasUnclosedFence } from '@/utils/assistantMarkdown';
import { openExternalUrl } from '@/utils/openExternalUrl';
import { fileLabel, findReplyMarks, writeMarksAsNumbers, type FileTarget } from '@/utils/replyPieces';

import { createExtensions } from './extensions';
import { chatImagesKey, figureCredit, type ChatFigure, type ChatImageHost } from './extensions/chatImage';
import { CitationMarks, citationMarksKey } from './extensions/citationMarks';
import { ClaimMarks, claimMarksKey, type ClaimMark } from './extensions/claimMarks';
import { Diagrams, diagramsKey } from './extensions/codeBlockView';
import { CodeRefMarks, codeRefMarksKey } from './extensions/codeRefMarks';
import { ViewerMath } from './extensions/math';
import { SourceLines } from './extensions/sourceLines';
import { splitStreamingMarkdown } from './streamingMarkdownSplit';

import './tiptap.css';

export interface TiptapViewerProps {
  content: string;
  className?: string;
  onWikilinkClick?: (title: string) => void;
  /** Source numbers the answer has. A source reference to one of them renders as a citation chip. */
  citationNumbers?: readonly number[];
  /** The source number of each reference mark in `content` (see `drawReply`), by the index the mark carries. */
  marks?: readonly number[];
  /** Checked sentences of this answer. When given, each is drawn with its verdict. */
  claims?: readonly ClaimMark[];
  /** The host acts on a clicked claim, so each is drawn as a button (default false). Read when the viewer is created. */
  claimsActivatable?: boolean;
  /** Presentation-only clean reading mode. The markdown and evidence remain intact. */
  showEvidence?: boolean;
  /** Draw links into the folder as file chips (Explorer conversations). */
  codeRefs?: boolean;
  /** The file of each file mark in `content` (see `drawReply`), by the index the mark carries. */
  files?: readonly FileTarget[];
  /** The text is still arriving. A fence it has not closed yet is not drawn as a diagram. */
  streaming?: boolean;
  /** Draw ```mermaid fences as diagrams (default on). Read when the viewer is created. */
  diagrams?: boolean;
  /** Attach `data-source-lines` to rendered markdown blocks (default false). Read when the viewer is created. */
  sourceLines?: boolean;
  /**
   * A chat answer's pictures, for its `![caption](img-N)` refs. Given (even
   * empty), no other image address is loaded; absent, images render plainly.
   * Whether it is given is read when the viewer is created.
   */
  images?: readonly ChatFigure[];
}

const NO_CLAIMS: readonly ClaimMark[] = [];
const NO_MARKS: readonly number[] = [];
const NO_FILES: readonly FileTarget[] = [];
const NO_FIGURES: readonly ChatFigure[] = [];

interface TiptapViewerCoreProps extends TiptapViewerProps {
  onOpenFigure: (_figure: ChatFigure) => void;
}

function sameNumberList(a?: readonly number[], b?: readonly number[]): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

function TiptapViewerCore({
  content,
  className = '',
  onWikilinkClick,
  citationNumbers,
  marks,
  claims,
  claimsActivatable = false,
  showEvidence = true,
  codeRefs = false,
  files,
  streaming = false,
  diagrams = true,
  sourceLines = false,
  images,
  onOpenFigure,
}: TiptapViewerCoreProps) {
  // Read through a ref so sources that arrive after the text still light up.
  const citationNumbersRef = useRef<readonly number[]>(citationNumbers ?? []);
  const marksRef = useRef<readonly number[]>(marks ?? NO_MARKS);
  const evidenceVisibleRef = useRef(showEvidence);
  const citationSignature = `${showEvidence ? 'visible' : 'hidden'}:${(citationNumbers ?? []).join(',')}`;
  const marksSignature = (marks ?? NO_MARKS).join(',');
  const filesSignature = (files ?? NO_FILES).map(fileLabel).join('|');
  const decorationSignature = `${citationSignature};${marksSignature};${filesSignature}`;
  const claimsRef = useRef<readonly ClaimMark[]>(showEvidence ? claims ?? NO_CLAIMS : NO_CLAIMS);
  const codeRefsRef = useRef(codeRefs);
  const filesRef = useRef<readonly FileTarget[]>(files ?? NO_FILES);
  const lastAppliedContentRef = useRef<string | null>(null);
  const lastContentEditorRef = useRef<Editor | null>(null);
  const lastDecorationRef = useRef<{ editor: Editor; signature: string } | null>(null);
  const suspendLastBlock = streaming && hasUnclosedFence(content);
  const suspendLastBlockRef = useRef(suspendLastBlock);
  const figuresRef = useRef<readonly ChatFigure[]>(images ?? NO_FIGURES);
  const streamingRef = useRef(streaming);
  const onOpenFigureRef = useRef(onOpenFigure);
  onOpenFigureRef.current = onOpenFigure;
  const [chatImages] = useState<ChatImageHost | undefined>(() => images === undefined ? undefined : {
    figures: () => figuresRef.current,
    pending: () => streamingRef.current,
    citationsVisible: () => evidenceVisibleRef.current,
    onOpen: (figure) => onOpenFigureRef.current(figure),
  });

  const editor = useEditor({
    extensions: [
      ...createExtensions({ onWikilinkClick, diagrams, chatImages, fileLinks: () => codeRefsRef.current }),
      Diagrams.configure({ suspendLastBlock: () => suspendLastBlockRef.current }),
      // Viewer only: the note editor keeps a typed `$` as text (extensions/math.ts).
      ...ViewerMath,
      CitationMarks.configure({
        isCitation: (number) => citationNumbersRef.current.includes(number),
        findMarks: (text) => findReplyMarks(text, marksRef.current),
        copyText: (text) => writeMarksAsNumbers(text, marksRef.current),
        isVisible: () => evidenceVisibleRef.current,
      }),
      ClaimMarks.configure({ getClaims: () => claimsRef.current, activatable: claimsActivatable }),
      CodeRefMarks.configure({ isEnabled: () => codeRefsRef.current, getFiles: () => filesRef.current }),
      ...(sourceLines ? [SourceLines] : []),
      Markdown.configure({
        html: false,
        transformPastedText: false,
        transformCopiedText: false,
      }),
    ],
    content,
    editable: false,
    editorProps: {
      attributes: {
        class: `tiptap-viewer ${className}`,
      },
    },
  });

  // Before the content effect below: a chunk that opens a fence must arrive
  // already marked unfinished, or its partial source would start a drawing.
  useEffect(() => {
    if (suspendLastBlockRef.current === suspendLastBlock) return;
    suspendLastBlockRef.current = suspendLastBlock;
    if (!editor || editor.isDestroyed) return;
    editor.view.dispatch(editor.state.tr.setMeta(diagramsKey, suspendLastBlock));
  }, [editor, suspendLastBlock]);

  // Also before the content effect: text naming `img-2` must find it.
  useEffect(() => {
    const figures = images ?? NO_FIGURES;
    if (figuresRef.current === figures && streamingRef.current === streaming) return;
    figuresRef.current = figures;
    streamingRef.current = streaming;
    if (!chatImages || !editor || editor.isDestroyed) return;
    editor.view.dispatch(editor.state.tr.setMeta(chatImagesKey, true));
  }, [editor, chatImages, images, streaming]);

  useEffect(() => {
    // useEditor can replace an instance after this render captured it. Its
    // destroyed instance has no command manager; wait for the replacement
    // render, which reruns this effect with the latest content.
    if (!editor || editor.isDestroyed) return;
    if (lastContentEditorRef.current !== editor) {
      lastContentEditorRef.current = editor;
      if (lastAppliedContentRef.current === null) {
        lastAppliedContentRef.current = content;
        return;
      }
    }
    if (lastAppliedContentRef.current === content) return;
    lastAppliedContentRef.current = content;
    editor.commands.setContent(content);
  }, [editor, content]);

  useEffect(() => {
    citationNumbersRef.current = citationNumbers ?? [];
    marksRef.current = marks ?? NO_MARKS;
    filesRef.current = files ?? NO_FILES;
    evidenceVisibleRef.current = showEvidence;
    if (!editor || editor.isDestroyed) return;
    if (
      lastDecorationRef.current?.editor === editor &&
      lastDecorationRef.current.signature === decorationSignature
    ) {
      return;
    }
    const isInitialMount = lastDecorationRef.current === null;
    lastDecorationRef.current = { editor, signature: decorationSignature };
    if (isInitialMount) return;
    // An empty transaction: nothing changes but the decorations are redrawn.
    // Pictures' caption chips follow the same switch.
    const tr = editor.state.tr.setMeta(citationMarksKey, citationSignature);
    editor.view.dispatch(chatImages ? tr.setMeta(chatImagesKey, true) : tr);
    // `citationNumbers`, `marks`, `files`, and `showEvidence` are captured by `decorationSignature`.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [editor, chatImages, citationSignature, decorationSignature]);

  useEffect(() => {
    const previous = claimsRef.current;
    claimsRef.current = showEvidence ? claims ?? NO_CLAIMS : NO_CLAIMS;
    if (!editor || editor.isDestroyed) return;
    // Most messages have no verdicts and never will; they need no redraw.
    if (previous.length === 0 && claimsRef.current.length === 0) return;
    editor.view.dispatch(editor.state.tr.setMeta(claimMarksKey, true));
  }, [editor, claims, showEvidence]);

  useEffect(() => {
    if (codeRefsRef.current === codeRefs) return;
    codeRefsRef.current = codeRefs;
    if (!editor || editor.isDestroyed) return;
    editor.view.dispatch(editor.state.tr.setMeta(codeRefMarksKey, codeRefs));
  }, [editor, codeRefs]);

  useEffect(() => {
    if (!editor || editor.isDestroyed) return;
    editor.view.dom.classList.toggle('tiptap-viewer-mid-top', className.includes('tiptap-viewer-mid-top'));
    editor.view.dom.classList.toggle('tiptap-viewer-mid-bottom', className.includes('tiptap-viewer-mid-bottom'));
  }, [editor, className]);

  if (!editor) return null;

  return <EditorContent editor={editor} />;
}

/**
 * Memoized viewer for a completed top-level Markdown block during streaming.
 * Once a block has settled, new marks/files appended to later blocks do not
 * change indices inside this block, so skipping re-renders avoids O(N^2)
 * ProseMirror/highlight.js/KaTeX re-parsing on every streamed chunk.
 */
const SettledTiptapBlock = memo(TiptapViewerCore, (prev, next) => (
  prev.content === next.content &&
  prev.className === next.className &&
  prev.claimsActivatable === next.claimsActivatable &&
  prev.showEvidence === next.showEvidence &&
  prev.codeRefs === next.codeRefs &&
  prev.streaming === next.streaming &&
  prev.diagrams === next.diagrams &&
  prev.images === next.images &&
  prev.onWikilinkClick === next.onWikilinkClick &&
  sameNumberList(prev.citationNumbers, next.citationNumbers)
));

/**
 * Read-only Tiptap renderer for displaying markdown content.
 * html is disabled — Tiptap's ProseMirror schema only renders known node types,
 * and tiptap-markdown with html:false strips raw HTML from input.
 */
export function TiptapViewer(props: TiptapViewerProps) {
  const {
    content,
    className = '',
    onWikilinkClick,
    citationNumbers,
    marks,
    claims,
    claimsActivatable = false,
    showEvidence = true,
    codeRefs = false,
    files,
    streaming = false,
    diagrams = true,
    sourceLines = false,
    images,
  } = props;
  const [openFigure, setOpenFigure] = useState<ChatFigure | null>(null);
  const streamingBlocks = useMemo(
    () => (streaming && !sourceLines ? splitStreamingMarkdown(content) : null),
    [content, sourceLines, streaming],
  );
  const useSplitStreaming = Boolean(streamingBlocks && streamingBlocks.settled.length > 0);

  return (
    <>
      {useSplitStreaming && streamingBlocks ? (
        <div className="tiptap-viewer-stream">
          {streamingBlocks.settled.map((block, index) => {
            const hasTail = Boolean(streamingBlocks.tail);
            const isFirst = index === 0;
            const isLast = !hasTail && index === streamingBlocks.settled.length - 1;
            const blockClassName = [
              className,
              !isFirst && 'tiptap-viewer-mid-top',
              !isLast && 'tiptap-viewer-mid-bottom',
            ].filter(Boolean).join(' ');
            return (
              <SettledTiptapBlock
                key={index}
                content={block}
                className={blockClassName}
                onWikilinkClick={onWikilinkClick}
                citationNumbers={citationNumbers}
                marks={marks}
                claimsActivatable={claimsActivatable}
                showEvidence={showEvidence}
                codeRefs={codeRefs}
                files={files}
                streaming={streaming}
                diagrams={diagrams}
                images={images}
                onOpenFigure={setOpenFigure}
              />
            );
          })}
          {streamingBlocks.tail && (
            <TiptapViewerCore
              content={streamingBlocks.tail}
              className={[className, 'tiptap-viewer-mid-top'].filter(Boolean).join(' ')}
              onWikilinkClick={onWikilinkClick}
              citationNumbers={citationNumbers}
              marks={marks}
              claims={claims}
              claimsActivatable={claimsActivatable}
              showEvidence={showEvidence}
              codeRefs={codeRefs}
              files={files}
              streaming
              diagrams={diagrams}
              images={images}
              onOpenFigure={setOpenFigure}
            />
          )}
        </div>
      ) : (
        <TiptapViewerCore
          content={content}
          className={className}
          onWikilinkClick={onWikilinkClick}
          citationNumbers={citationNumbers}
          marks={marks}
          claims={claims}
          claimsActivatable={claimsActivatable}
          showEvidence={showEvidence}
          codeRefs={codeRefs}
          files={files}
          streaming={streaming}
          diagrams={diagrams}
          sourceLines={sourceLines}
          images={images}
          onOpenFigure={setOpenFigure}
        />
      )}
      {openFigure && (
        <MediaLightbox
          open
          onOpenChange={(open) => { if (!open) setOpenFigure(null); }}
          title={openFigure.sourceTitle ?? 'Picture'}
          caption={(
            <>
              {openFigure.caption}
              {figureCredit(openFigure) && <span className="media-lightbox-credit">{figureCredit(openFigure)}</span>}
            </>
          )}
          actions={openFigure.sourceUrl && /^https?:\/\//i.test(openFigure.sourceUrl) ? (
            <a
              href={openFigure.sourceUrl}
              target="_blank"
              rel="noopener noreferrer"
              className="media-lightbox-action"
              onClick={(e) => {
                e.preventDefault();
                void openExternalUrl(openFigure.sourceUrl!);
              }}
              onAuxClick={(e) => {
                if (e.button === 1) {
                  e.preventDefault();
                  void openExternalUrl(openFigure.sourceUrl!);
                }
              }}
            >
              Open source page
            </a>
          ) : undefined}
        >
          <img
            className="media-lightbox-image"
            src={openFigure.url}
            alt={openFigure.caption}
            width={openFigure.width}
            height={openFigure.height}
          />
        </MediaLightbox>
      )}
    </>
  );
}

TiptapViewer.displayName = 'TiptapViewer';
