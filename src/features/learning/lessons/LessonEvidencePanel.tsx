import { useMemo, useState } from 'react';

import { ExternalLink, FileSearch } from 'lucide-react';

import { useLearningLessonEvidence, type LessonEvidenceQuery } from '@/features/learning/api/evidenceQueries';
import { useLessonCitationSources } from '@/features/learning/lessons/useLessonCitationSources';
import { checkWords, citationNumbers, citationsByNumber, partOpening, partsOfKind, passageKey, resolutionText, UNSTATED_PARTS, type PartOpening } from '@/features/learning/model/evidencePresentation';
import { TrustLevelChip } from '@/features/learning/sources/trust/TrustBadge';
import { sufficiencyNote, verifiedByLevel } from '@/features/learning/sources/trust/trustPresentation';
import { relationLabel } from '@/features/reading/citations';
import { useReaderClosesWithOwner } from '@/features/reading/hooks/useReaderClosesWithOwner';
import { useReaderStore } from '@/features/reading/stores/readerStore';
import type {
  LearningCitationDto,
  LearningClaimEvidenceDto,
  LearningEvidencePassageDto,
  LearningLessonEvidenceDto,
} from '@/lib/bindings';

function safeUrl(value: string | null) {
  try {
    const url = new URL(value ?? '');
    return ['https:', 'http:'].includes(url.protocol) ? url.href : undefined;
  } catch {
    return undefined;
  }
}

/** One compared passage; opens in the source reader. */
export function Passage({
  passage,
  number,
  onOpenPassage,
  provenance,
  defaultOpen = false,
  readerAlways = false,
}: {
  passage: LearningEvidencePassageDto;
  number: number;
  onOpenPassage?: (passage: LearningEvidencePassageDto, number: number) => void;
  /** "Added by you", "Found by research"…; who brought the source in. */
  provenance?: string | null;
  defaultOpen?: boolean;
  /** Offer the reader for passages with no web page too (pasted text, documents). */
  readerAlways?: boolean;
}) {
  const url = safeUrl(passage.url);
  return (
    <details className="rounded-lg bg-bg p-3" open={defaultOpen}>
      <summary className="cursor-pointer text-xs font-medium text-text-secondary">
        <span className="mr-2 inline-grid h-5 min-w-5 place-items-center rounded bg-accent/10 px-1 text-[10px] font-semibold text-accent">
          {number}
        </span>
        {passage.title}
        {provenance && <span className="ml-2 rounded-full border border-border px-2 py-0.5 text-[10px] font-medium text-text-secondary">{provenance}</span>}
        {passage.trust && <span className="ml-2"><TrustLevelChip trust={passage.trust} /></span>}
      </summary>
      {passage.trust && passage.trust.reasons.length > 0 && (
        <ul aria-label="Why this level" className="mt-2 list-disc space-y-0.5 pl-4 text-[10px] leading-4 text-text-muted">
          {passage.trust.reasons.map((reason, index) => <li key={`${reason.code}-${index}`}>{reason.text}</li>)}
        </ul>
      )}
      <p className="mt-2 break-all text-[10px] text-text-muted">
        Saved version {passage.sourceVersionId} · bytes {passage.startByte}–{passage.endByte} · {passage.retrievalKind.replace(/_/g, ' ')}
      </p>
      <blockquote className="mt-2 whitespace-pre-wrap wrap-anywhere border-l-2 border-accent/40 pl-3 font-serif text-sm leading-6 text-text-primary">
        {passage.text}
      </blockquote>
      {(url || readerAlways) && onOpenPassage && (
        <button
          type="button"
          onClick={() => onOpenPassage(passage, number)}
          className="mt-2 inline-flex items-center gap-1 text-xs text-accent underline"
        >
          {url ? 'Open original page' : 'Open in reader'} <ExternalLink size={12} />
        </button>
      )}
    </details>
  );
}

/** How the claim was settled, in words (§5.6): confirmed never reads as verified. */
function ResolutionChip({ claim }: { claim: LearningClaimEvidenceDto }) {
  const text = resolutionText(claim);
  if (claim.resolution === 'not_verified' || claim.resolution === 'source_removed') {
    return <span className="rounded-full border border-warning/40 bg-warning-muted/40 px-2 py-1 text-[10px] font-medium text-text-primary">{text}</span>;
  }
  if (claim.resolution === 'confirmed_by_you') {
    return <span className="rounded-full border border-border bg-bg px-2 py-1 text-[10px] font-medium text-text-secondary">{text}</span>;
  }
  if (claim.class === 'common') {
    return <span className="rounded-full border border-border px-2 py-1 text-[10px] font-medium text-text-secondary">{text}</span>;
  }
  return <span className="rounded-full bg-emerald-700/10 px-2 py-1 text-[9px] font-semibold uppercase tracking-wider text-emerald-800 dark:text-emerald-300">{text}</span>;
}

/** What a statement was checked as and passed by: its class, when it has one and the user has not settled it. */
function passedAs(claim: LearningClaimEvidenceDto, checked: 'reasoning' | 'common') {
  return claim.class === checked && claim.resolution === 'verified';
}

/** "12 claims verified against sources · 4 consistent with their sources · 6 common knowledge · 3 confirmed by you" (§5.6). */
export function evidenceSummary(report: LearningLessonEvidenceDto): string {
  const notVerified = unverifiedCount(report);
  const consistent = report.teachingClaims.filter((claim) => passedAs(claim, 'reasoning')).length;
  const common = report.teachingClaims.filter((claim) => passedAs(claim, 'common')).length;
  const verified = Math.max(0, report.claimCount - report.confirmedCount - consistent - common - notVerified - sourceRemovedCount(report));
  const byLevel = verifiedByLevel(report.teachingClaims.filter((claim) => !passedAs(claim, 'reasoning') && !passedAs(claim, 'common')));
  const against = byLevel.length ? byLevel : verified > 0 || consistent + common === 0 ? [`${verified} ${verified === 1 ? 'statement' : 'statements'} verified against sources`] : [];
  return [
    ...against,
    consistent > 0 ? `${consistent} consistent with their sources` : null,
    common > 0 ? `${common} common knowledge, not checked against a source` : null,
    report.confirmedCount > 0 ? `${report.confirmedCount} confirmed by you` : null,
    notVerified > 0 ? `${notVerified} not verified` : null,
  ].filter(Boolean).join(' · ');
}

export function unverifiedCount(report: LearningLessonEvidenceDto | null | undefined): number {
  return report?.teachingClaims.filter((claim) => claim.resolution === 'not_verified').length ?? 0;
}

export function sourceRemovedCount(report: LearningLessonEvidenceDto | null | undefined): number {
  return report?.teachingClaims.filter((claim) => claim.resolution === 'source_removed').length ?? 0;
}

function ClaimEvidence({
  claim,
  passageNumbers,
  citations,
  onOpenPassage,
  onOpenPart,
}: {
  claim: LearningClaimEvidenceDto;
  passageNumbers: Map<string, number>;
  citations: ReadonlyMap<number, LearningCitationDto>;
  onOpenPassage?: (passage: LearningEvidencePassageDto, number: number) => void;
  onOpenPart?: (opening: PartOpening) => void;
}) {
  const anchoredParts = (claim.parts ?? []).flatMap((part) => {
    const opening = partOpening(claim, part, citations);
    return opening ? [{ part, opening }] : [];
  });
  const how = checkWords(claim, citations) ?? (claim.sufficiency ? sufficiencyNote(claim.sufficiency) : null);
  return (
    <article className="wrap-anywhere rounded-lg border border-border p-3">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <p className="text-sm font-medium leading-6 text-text-primary">{claim.claim}</p>
        <span className="flex flex-wrap items-center gap-2">
          {claim.relation && <span className="text-[10px] font-medium uppercase tracking-wider text-text-muted">{relationLabel(claim.relation)}</span>}
          <ResolutionChip claim={claim} />
        </span>
      </div>
      {claim.resolution === 'confirmed_by_you' && claim.note && (
        <p className="mt-2 text-xs leading-5 text-text-secondary"><span className="font-medium text-text-primary">Your note: </span>{claim.note}</p>
      )}
      {claim.resolution === 'source_removed' && (
        <p className="mt-2 text-xs leading-5 text-text-secondary">The source that supported this statement was deleted. The lesson stays readable; use Review to attach another source or confirm it.</p>
      )}
      {claim.contentQuote && (
        <blockquote className="mt-2 border-l-2 border-border pl-3 text-xs leading-5 text-text-muted">
          <span className="font-medium text-text-secondary">In the lesson: </span>
          {claim.contentQuote}
        </blockquote>
      )}
      {how && <p className="mt-2 text-xs leading-5 text-text-primary">{how}</p>}
      {UNSTATED_PARTS.map(({ kind, label }) => {
        const parts = partsOfKind(claim, kind);
        return parts.length > 0 && (
          <p key={kind} className="mt-2 text-xs leading-5 text-text-secondary"><span className="font-medium text-text-primary">{label}</span>{parts.join('; ')}</p>
        );
      })}
      {onOpenPart && anchoredParts.length > 0 && (
        <ul aria-label="Where the source says each part" className="mt-2 space-y-1">
          {anchoredParts.map(({ part, opening }) => (
            <li key={`${part.kind}:${part.part}`} className="flex flex-wrap items-center gap-2 text-xs leading-5 text-text-secondary">
              <span>{part.part}</span>
              <button type="button" aria-label={`Show in the source: ${part.part}`} onClick={() => onOpenPart(opening)} className="text-accent underline">Show in source</button>
            </li>
          ))}
        </ul>
      )}
      <p className="mt-2 text-xs leading-5 text-text-secondary">{claim.reason}</p>
      {claim.supportingQuote && (
        <blockquote className="mt-2 border-l-2 border-accent pl-3 text-xs leading-5 text-text-primary">
          <span className="font-medium">Supporting passage: </span>
          {claim.supportingQuote}
        </blockquote>
      )}
      <div className="mt-3 space-y-2">
        {claim.passages.map((passage) => (
          <Passage
            key={passageKey(passage)}
            passage={passage}
            number={passageNumbers.get(passageKey(passage)) ?? 0}
            onOpenPassage={onOpenPassage}
          />
        ))}
      </div>
    </article>
  );
}

/** Audit-level metadata for the whole prepared lesson. Collapsed by default. */
export function LessonEvidencePanel({
  programId,
  lessonId,
  programRevision = 0,
  report: suppliedReport,
}: {
  programId: string;
  lessonId: string;
  programRevision?: number;
  report?: LessonEvidenceQuery;
}) {
  const [open, setOpen] = useState(false);
  const ownedReport = useLearningLessonEvidence(programId, lessonId, programRevision, !suppliedReport && open);
  const report = suppliedReport ?? ownedReport;
  const data = report.data;
  const passageNumbers = useMemo(() => citationNumbers(data), [data]);
  const citations = useMemo(() => citationsByNumber(data), [data]);
  const sources = useLessonCitationSources(programId, data, open);
  const openReader = useReaderStore((state) => state.open);
  const ownerKey = `lesson:${lessonId}:evidence`;
  useReaderClosesWithOwner(ownerKey);

  const handleOpenPassage = (_passage: LearningEvidencePassageDto, number: number) => {
    const index = data?.citations.findIndex((citation) => citation.number === number) ?? -1;
    if (index >= 0) openReader(ownerKey, sources, index);
  };

  const handleOpenPart = ({ number, anchoredBy }: PartOpening) => {
    const index = data?.citations.findIndex((citation) => citation.number === number) ?? -1;
    if (index >= 0) openReader(ownerKey, sources.map((source, at) => (at === index ? { ...source, anchoredBy } : source)), index, 0);
  };

  return (
    <section
      className={
        open
          ? 'w-full rounded-xl border border-border-subtle bg-surface p-4 shadow-sm'
          : 'inline-flex items-center gap-1.5 rounded-lg border border-border-subtle bg-surface px-2.5 py-1 shadow-2xs transition-colors hover:border-border-default'
      }
      aria-label="Lesson evidence"
    >
      <div className={open ? 'flex w-full items-center justify-between gap-2' : 'inline-flex items-center gap-1.5'}>
        <button
          type="button"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
          className="inline-flex items-center gap-1.5 text-left text-xs font-medium text-accent hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
        >
          <FileSearch size={13} aria-hidden="true" />
          <span>{open ? 'Hide lesson evidence' : 'View lesson evidence'}</span>
        </button>
        {data && (
          <>
            {!open && <span aria-hidden="true" className="text-text-muted">·</span>}
            <span className="text-xs font-normal text-text-muted">
              {data.teachingClaims.length} teaching {data.teachingClaims.length === 1 ? 'statement' : 'statements'}
            </span>
          </>
        )}
      </div>
      {open && (
        <div className="mt-3 space-y-4">
          {report.isFetching && <p role="status" className="text-sm text-text-muted">Loading the saved verification report…</p>}
          {report.error && (
            <div role="alert" className="text-sm text-rose-700">
              <p>{report.error.message}</p>
              <button type="button" onClick={() => void report.refetch()} className="mt-2 underline">Retry evidence</button>
            </div>
          )}
          {report.isSuccess && !data && <p className="text-sm text-text-secondary">This lesson has no saved verification report. New lessons prepared with references record their evidence here.</p>}
          {data && (
            <>
              <p className="text-sm leading-6 text-text-secondary">
                {evidenceSummary(data)} · {data.executedExamples} examples executed. These checks reduce errors; they do not guarantee that a lesson is correct or complete.
              </p>
              {sourceRemovedCount(data) > 0 && <p role="status" className="rounded-lg border border-warning/30 bg-warning-muted/35 p-3 text-sm text-text-primary">{sourceRemovedCount(data)} {sourceRemovedCount(data) === 1 ? 'statement lost its source' : 'statements lost their source'} — use Review to look at {sourceRemovedCount(data) === 1 ? 'it' : 'them'}.</p>}
              <p className="text-xs leading-5 text-text-muted">
                {data.retrievalMode === 'hybrid' ? 'Semantic and keyword retrieval' : data.retrievalMode === 'lexical' ? 'Keyword retrieval — references were not searched by meaning' : data.retrievalMode === 'partial' ? 'Semantic and keyword retrieval over the embedded references; keyword retrieval for the rest — embedding was not finished' : 'Earlier verification method'} · Checked {new Date(data.checkedAt).toLocaleString()} · {data.checkerModel}
              </p>
              {data.unexecutedLanguages.length > 0 && <p className="rounded-lg border border-border-subtle bg-surface-sunken/70 p-3 text-sm text-text-secondary">Examples in {data.unexecutedLanguages.join(', ')} were checked against references but were not compiled or executed.</p>}
              {!data.sourcesCurrent && <p role="status" className="rounded-lg border border-border-subtle bg-surface-sunken/70 p-3 text-sm text-text-secondary">The reference collection has changed since this check. The citations below still open the exact source versions used for this saved lesson.</p>}
              <details>
                <summary className="cursor-pointer text-xs text-text-muted">Verification details</summary>
                <dl className="mt-2 space-y-1 break-all text-xs text-text-secondary">
                  <div><dt className="inline font-medium">Policy: </dt><dd className="inline">{data.policy}</dd></div>
                  <div><dt className="inline font-medium">Lesson fingerprint: </dt><dd className="inline">{data.contentSha256}</dd></div>
                  {data.embeddingModel && <div><dt className="inline font-medium">Embedding model: </dt><dd className="inline">{data.embeddingModel}</dd></div>}
                </dl>
              </details>
              <div className="space-y-2">
                {data.teachingClaims.map((claim, index) => (
                  <ClaimEvidence
                    key={`${claim.sectionIndex}:${claim.claim}:${index}`}
                    claim={claim}
                    passageNumbers={passageNumbers}
                    citations={citations}
                    onOpenPassage={handleOpenPassage}
                    onOpenPart={handleOpenPart}
                  />
                ))}
              </div>
            </>
          )}
        </div>
      )}
    </section>
  );
}
