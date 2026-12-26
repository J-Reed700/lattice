import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
} from 'react';

import type { CitationHover } from '@/features/reading/components/CitationHoverCard';
import type { ClaimHover } from '@/features/reading/components/SentenceHoverCard';
import { useReaderStore } from '@/features/reading/stores/readerStore';
import type { LinesDto, RevisionTargetDto } from '@/lib/bindings';
import type { SourceWithMetadata } from '@/types/conversation';
import { createCitationMap } from '@/utils/citations';
import { revisionFromAttribute } from '@/utils/replyPieces';

interface CitationInteractionOptions {
  sources: SourceWithMetadata[];
  ownerKey: string;
  /** Originating conversation ID (tangent-aware) for web snapshot attribution. */
  conversationId?: string | null;
  /** Whether the text's numbers stand for these sources (chat: an assistant message with sources). */
  numbered: boolean;
  showCitations: boolean;
  /** Custom source opener when a surface uses a local preview modal instead of the docked reader pane. */
  onOpen?: (source: SourceWithMetadata, occurrence: number | null, excerptChunkId?: string) => void;
  /** The checked sentences, by the index the viewer's claim marks carry; only their cited numbers are read here. */
  claims: readonly { citationIds: readonly number[] }[];
  /** Line references that open files (Explorer threads); absent elsewhere. */
  codeRefs?: {
    reveal: (path: string, range: { startLine: number; endLine: number }) => void;
    open: (path: string) => void;
    /** A reference to one version of a file a review read; absent where a chip never names one. */
    revealRevision?: (target: RevisionTargetDto, lines: LinesDto | null) => void;
  };
}

function chipOccurrence(chip: HTMLElement): number | null {
  const raw = chip.dataset.citeAt;
  if (!raw) return null;
  const parsed = Number(raw);
  return Number.isInteger(parsed) ? parsed : null;
}

/** Owns citation navigation and the text's delegated interactions. */
export function useCitationInteractions({
  sources, ownerKey, conversationId = null, numbered, showCitations, onOpen, claims, codeRefs,
}: CitationInteractionOptions) {
  const openReader = useReaderStore((state) => state.open);
  const readerSession = useReaderStore((state) => state.session);
  const citationMap = useMemo(() => createCitationMap(sources), [sources]);
  // The ordered list behind the citation numbers — what `[` / `]` travel over.
  const citationSources = useMemo(
    () =>
      Array.from(citationMap.entries())
        .sort(([a], [b]) => a - b)
        .map(([, source]) => source),
    [citationMap]
  );

  const openCitation = useCallback(
    (index: number, occurrence: number | null = null, excerptChunkId: string | null = null) => {
      if (index < 0 || !ownerKey) return;
      const target = citationSources[index];
      const resolvedConversationId = target?.conversationId ?? conversationId;
      const options = {
        ...(excerptChunkId ? { excerptChunkId } : {}),
        ...(resolvedConversationId ? { conversationId: resolvedConversationId } : {}),
      };
      if (Object.keys(options).length > 0) {
        openReader(ownerKey, citationSources, index, occurrence, options);
      } else {
        openReader(ownerKey, citationSources, index, occurrence);
      }
    },
    [ownerKey, openReader, citationSources, conversationId]
  );

  /**
   * Open the reader on a source by identity, whatever its position.
   *
   * `occurrence` is the mark that was clicked, when one was: the answer cites a
   * source from several sentences and the reader opens on the one that was meant.
   * `excerptChunkId` identifies a specific excerpt within a multi-excerpt source.
   */
  const openSource = useCallback(
    (source: SourceWithMetadata, occurrence: number | null = null, excerptChunkId?: string) => {
      if (onOpen) {
        onOpen(source, occurrence, excerptChunkId);
        return;
      }
      const index = citationSources.findIndex((candidate) => candidate.chunkId === source.chunkId);
      const target = index >= 0 ? citationSources[index] : undefined;
      const resolvedConversationId = source.conversationId ?? target?.conversationId ?? conversationId;
      const needsStandaloneSource =
        index < 0 ||
        Boolean(
          excerptChunkId &&
          target &&
          excerptChunkId !== target.chunkId &&
          !target.chunkExcerpts?.some((chunk) => chunk.chunkId === excerptChunkId) &&
          source.chunkExcerpts?.some((chunk) => chunk.chunkId === excerptChunkId)
        );
      // A passage the answer never numbered — two chunks that share a citation
      // id keep one of them out of the map — still opens, on its own.
      if (needsStandaloneSource) {
        if (ownerKey) {
          const options = {
            ...(excerptChunkId ? { excerptChunkId } : {}),
            ...(resolvedConversationId ? { conversationId: resolvedConversationId } : {}),
          };
          if (Object.keys(options).length > 0) {
            openReader(ownerKey, [source], 0, occurrence, options);
          } else {
            openReader(ownerKey, [source], 0, occurrence);
          }
        }
        return;
      }
      openCitation(index, occurrence, excerptChunkId ?? null);
    },
    [citationSources, conversationId, onOpen, openCitation, openReader, ownerKey]
  );

  // Inline `[n]` chips live inside the rendered answer, so they are handled by
  // delegation: one listener on the body, the chip found by its data attribute.
  const [citationHover, setCitationHover] = useState<CitationHover | null>(null);
  const citationNumbers = useMemo(
    () => (numbered ? Array.from(citationMap.keys()) : []),
    [numbered, citationMap]
  );

  const chipFromEvent = (event: ReactMouseEvent<HTMLElement>): HTMLElement | null =>
    event.target instanceof Element ? event.target.closest<HTMLElement>('[data-cite]') : null;

  const articleRef = useRef<HTMLElement>(null);
  const [claimHover, setClaimHover] = useState<ClaimHover | null>(null);
  const claimTimerRef = useRef<number | null>(null);
  const cancelPendingClaim = () => {
    if (claimTimerRef.current !== null) window.clearTimeout(claimTimerRef.current);
    claimTimerRef.current = null;
  };
  useEffect(() => cancelPendingClaim, []);
  useEffect(() => {
    if (showCitations) return;
    cancelPendingClaim();
    setCitationHover(null);
    setClaimHover(null);
    setClaimActions(null);
  }, [showCitations]);

  /** True where the thread is wide enough that the evidence sits beside the answer. */
  const hasEvidenceMargin = () =>
    Boolean(articleRef.current?.querySelector<HTMLElement>('.evidence-margin')?.offsetParent);

  /**
   * The citation the reader is showing, if it is showing one of ours.
   *
   * Only the answer the reader was opened from lights up: the same number in
   * the answer above means a different passage.
   */
  const readerCitationNumber = useMemo(() => {
    if (!readerSession || !ownerKey || readerSession.ownerKey !== ownerKey) return null;
    const shown = readerSession.citations[readerSession.index];
    if (!shown) return null;
    for (const [number, source] of citationMap) {
      if (source.chunkId === shown.chunkId) return number;
    }
    return null;
  }, [readerSession, ownerKey, citationMap]);

  /** What stays lit when nothing is under the pointer. */
  const restingLitRef = useRef<string | null>(null);

  /** Light every piece of one citation or one sentence; decorations split at each mark. */
  const setLit = useCallback((selector: string | null) => {
    const article = articleRef.current;
    if (!article) return;
    // Nothing hovered falls back to what the reader is showing, so moving the
    // pointer away does not put the open citation out.
    const next = selector ?? restingLitRef.current;
    article.querySelectorAll('.is-lit').forEach((element) => element.classList.remove('is-lit'));
    if (next) article.querySelectorAll(next).forEach((element) => element.classList.add('is-lit'));
  }, []);

  // The open citation is lit in the text as long as the reader shows it: the
  // one mark that was clicked, since the same number further down stands for a
  // different passage — or every mark of the source, when it was opened whole.
  const readerOccurrence = readerSession?.occurrence ?? null;
  useEffect(() => {
    if (readerCitationNumber === null) restingLitRef.current = null;
    else if (readerOccurrence === null) restingLitRef.current = `[data-cite="${readerCitationNumber}"]`;
    else {
      restingLitRef.current = `[data-cite="${readerCitationNumber}"][data-cite-at="${readerOccurrence}"]`;
    }
    setLit(null);
  }, [readerCitationNumber, readerOccurrence, setLit]);

  // Resting on a sentence says why it is trusted; clicking it is how the
  // sentence leaves the chat.
  const [claimActions, setClaimActions] = useState<{ index: number; rect: DOMRect; maxRight: number } | null>(null);

  const activateBodyTarget = (
    target: EventTarget | null,
    currentTarget: HTMLElement,
    clientY: number | null,
    preventDefault: () => void,
  ): boolean => {
    const chip =
      showCitations && target instanceof Element ? target.closest<HTMLElement>('[data-cite]') : null;
    if (chip) {
      const source = citationMap.get(Number(chip.dataset.cite));
      if (!source) return false;
      preventDefault();
      setCitationHover(null);
      openSource(source, chipOccurrence(chip));
      return true;
    }

    const codeRef =
      codeRefs && target instanceof Element ? target.closest<HTMLElement>('[data-code-ref]') : null;
    if (codeRefs && codeRef) {
      const path = codeRef.dataset.codeRef;
      if (!path) return false;
      // A chip may sit inside a link whose address is the file; never follow it.
      preventDefault();
      const startLine = Number(codeRef.dataset.codeRefStart);
      const endLine = Number(codeRef.dataset.codeRefEnd);
      const named = Boolean(codeRef.dataset.codeRefStart) && Number.isInteger(startLine) && Number.isInteger(endLine);
      const revision = revisionFromAttribute(codeRef.dataset.codeRefRevision);
      if (revision && codeRefs.revealRevision) {
        codeRefs.revealRevision(revision, named ? { first: startLine, last: endLine } : null);
      } else if (named) {
        codeRefs.reveal(path, { startLine, endLine });
      } else {
        codeRefs.open(path);
      }
      return true;
    }

    // A click that ends a text selection is a selection, not a request.
    if (!showCitations || (clientY !== null && window.getSelection()?.toString())) return false;
    const claim =
      target instanceof Element ? target.closest<HTMLElement>('[data-claim]') : null;
    if (!claim) return false;
    const index = Number(claim.dataset.claim);
    if (!claims[index]) return false;
    if (clientY === null) preventDefault();
    cancelPendingClaim();
    setClaimHover(null);
    const lines = Array.from(claim.getClientRects());
    const rect =
      (clientY !== null && clientY > 0
        ? lines.find((line) => clientY >= line.top && clientY <= line.bottom)
        : lines[0]) ??
      claim.getBoundingClientRect();
    setClaimActions({ index, rect, maxRight: currentTarget.getBoundingClientRect().right });
    return true;
  };

  const handleBodyClick = (event: ReactMouseEvent<HTMLElement>) => {
    activateBodyTarget(event.target, event.currentTarget, event.clientY, () => event.preventDefault());
  };

  const handleBodyKeyDown = (event: ReactKeyboardEvent<HTMLElement>) => {
    if (
      event.defaultPrevented ||
      event.repeat ||
      event.altKey ||
      event.ctrlKey ||
      event.metaKey ||
      event.nativeEvent.isComposing ||
      (event.key !== 'Enter' && event.key !== ' ')
    ) {
      return;
    }
    activateBodyTarget(event.target, event.currentTarget, null, () => event.preventDefault());
  };

  const handleBodyMouseOver = (event: ReactMouseEvent<HTMLElement>) => {
    const chip = chipFromEvent(event);
    if (chip) {
      cancelPendingClaim();
      if (claimHover) setClaimHover(null);
      setLit(null);
      const number = Number(chip.dataset.cite);
      const occurrence = chipOccurrence(chip);
      if (citationHover?.number === number && citationHover.occurrence === occurrence) return;
      setCitationHover({ number, occurrence, rect: chip.getBoundingClientRect() });
      return;
    }
    if (citationHover) setCitationHover(null);

    const claim =
      event.target instanceof Element ? event.target.closest<HTMLElement>('[data-claim]') : null;
    if (!claim) {
      cancelPendingClaim();
      if (claimHover) setClaimHover(null);
      setLit(null);
      return;
    }
    const index = Number(claim.dataset.claim);
    if (claimHover?.index === index) return;
    setLit(`[data-claim="${index}"]`);
    // The line under the pointer, not the box around a sentence that wraps.
    const lines = Array.from(claim.getClientRects());
    const rect =
      lines.find((line) => event.clientY >= line.top && event.clientY <= line.bottom) ??
      claim.getBoundingClientRect();
    const next: ClaimHover = { index, rect, maxRight: event.currentTarget.getBoundingClientRect().right };
    cancelPendingClaim();
    // Sweeping the pointer across a paragraph should not flash a card per
    // sentence; once one is open, the next opens at once.
    if (claimHover) {
      setClaimHover(next);
      return;
    }
    claimTimerRef.current = window.setTimeout(() => setClaimHover(next), 280);
  };

  const handleBodyMouseLeave = () => {
    cancelPendingClaim();
    setCitationHover(null);
    setClaimHover(null);
    setLit(null);
  };

  const hoveredSource = citationHover ? citationMap.get(citationHover.number) ?? null : null;
  const hoveredClaim = claimHover ? claims[claimHover.index] ?? null : null;
  // What the margin lights: the citation under the pointer, or every citation
  // of the sentence under it.
  const activeEvidence = useMemo(
    () => (citationHover ? [citationHover.number] : hoveredClaim?.citationIds ?? []),
    [citationHover, hoveredClaim]
  );

  return {
    citationMap, citationNumbers, openCitation, openSource,
    articleRef, citationHover, claimHover, claimActions, setClaimActions,
    handleBodyClick, handleBodyKeyDown, handleBodyMouseOver, handleBodyMouseLeave,
    hoveredSource, activeEvidence, hasEvidenceMargin, setLit,
  };
}
