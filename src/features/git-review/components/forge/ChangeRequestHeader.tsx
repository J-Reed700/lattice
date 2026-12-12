import { ArrowRight, ExternalLink } from 'lucide-react';

import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { ForgeAvatar } from './ForgeAvatar';
import {
  describeChecks,
  describeState,
  displayName,
  verdictTone,
  type Reviewer,
  type Tone,
} from '../../model/forge';
import { lineStats, plural } from '../../model/format';

import type { ForgeLabels } from '../../model/forgeLabels';

const TONE_TEXT: Record<Tone, string> = {
  success: 'text-success-fg',
  danger: 'text-danger-fg',
  warning: 'text-warning-fg',
  accent: 'text-accent',
  neutral: 'text-text-secondary',
};

const TONE_BADGE: Record<Tone, string> = {
  success: 'bg-success-muted text-success-fg',
  danger: 'bg-danger-muted text-danger-fg',
  warning: 'bg-warning-muted text-warning-fg',
  accent: 'bg-accent-muted text-accent',
  neutral: 'bg-surface-sunken text-text-secondary',
};

const LINK =
  'inline-flex items-center gap-1 rounded-sm underline-offset-4 hover:text-text-primary hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring';

export interface ChangeRequestHeaderProps {
  changeRequest: Wire.ChangeRequestDto;
  labels: ForgeLabels;
  /** The review's own totals: what the round changes, as the columns count it. */
  totals: Pick<Wire.GitReviewDto, 'added' | 'removed' | 'filesChanged' | 'statsComplete'>;
}

function ChecksRow({ checks, labels }: { checks: NonNullable<Wire.ChangeRequestDto['checks']>; labels: ForgeLabels }) {
  const { tone, text } = describeChecks(checks);
  return (
    <p className="flex items-center gap-1.5 text-xs">
      <span aria-hidden="true" className={cn('h-2 w-2 shrink-0 rounded-full bg-current', TONE_TEXT[tone])} />
      <span className="text-text-secondary">
        {labels.checks}: <span className={TONE_TEXT[tone]}>{text}</span>
      </span>
      {checks.webUrl && (
        <a
          href={checks.webUrl}
          target="_blank"
          rel="noopener noreferrer"
          className={cn(LINK, 'text-text-muted')}
          aria-label={`Open ${labels.checks.toLowerCase()} on ${labels.host}`}
        >
          Open
          <ExternalLink aria-hidden="true" className="h-3 w-3" />
        </a>
      )}
    </p>
  );
}

function Reviewers({ reviewers, labels }: { reviewers: readonly Reviewer[]; labels: ForgeLabels }) {
  if (reviewers.length === 0) return null;
  return (
    <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs">
      <span className="text-text-muted">Reviewers</span>
      <ul className="flex flex-wrap gap-x-3 gap-y-1">
        {reviewers.map((reviewer) => (
          <li key={reviewer.user.login} className="flex items-center gap-1">
            <ForgeAvatar user={reviewer.user} className="h-4 w-4 text-[8px]" />
            <span className="text-text-primary">{displayName(reviewer.user)}</span>
            <span className={TONE_TEXT[verdictTone(reviewer.verdict)]}>{labels.reviewerVerdicts[reviewer.verdict]}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}

/**
 * The top of the Overview (design §12.11): what the change request is, where
 * it stands, who wrote it and between which branches, how big it is, whether
 * its checks pass, who has reviewed it, and a way to open it on its host. All
 * of it is what the backend last read; nothing here asks the host.
 */
export function ChangeRequestHeader({ changeRequest, labels, totals }: ChangeRequestHeaderProps) {
  const state = describeState(changeRequest.state);
  return (
    <header className="flex flex-col gap-2 border-b border-border-subtle px-3 py-3">
      <p className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-text-secondary">
        <labels.Icon aria-hidden="true" className="h-3.5 w-3.5" />
        <span>
          {labels.nounTitle} {changeRequest.reference}
        </span>
        <span className={cn('rounded-[4px] px-1.5 text-[10px] font-semibold uppercase leading-4', TONE_BADGE[state.tone])}>
          {state.label}
        </span>
        <span className="flex-1" />
        <a href={changeRequest.webUrl} target="_blank" rel="noopener noreferrer" className={cn(LINK, 'text-text-secondary')}>
          Open on {labels.host}
          <ExternalLink aria-hidden="true" className="h-3 w-3" />
        </a>
      </p>
      <h2 className="text-[15px] font-semibold leading-snug tracking-[-0.01em] text-text-primary wrap-break-word">
        {changeRequest.title}
      </h2>
      <p className="flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1 text-xs text-text-secondary">
        <ForgeAvatar user={changeRequest.author} className="h-4 w-4 text-[8px]" />
        <span className="font-medium text-text-primary">{displayName(changeRequest.author)}</span>
        <span>wants</span>
        <code className="max-w-[160px] truncate rounded-sm bg-surface-sunken px-1 font-mono text-[11px]">{changeRequest.sourceBranch}</code>
        <ArrowRight aria-hidden="true" className="h-3 w-3 text-text-muted" />
        <code className="max-w-[160px] truncate rounded-sm bg-surface-sunken px-1 font-mono text-[11px]">{changeRequest.targetBranch}</code>
      </p>
      <p className="flex flex-wrap items-center gap-x-1.5 text-xs tabular-nums text-text-secondary">
        <span>{plural(changeRequest.commits, 'commit', 'commits')}</span>
        <span aria-hidden="true">·</span>
        <span>{lineStats(totals.added, totals.removed, totals.statsComplete)}</span>
        <span aria-hidden="true">·</span>
        <span>{plural(totals.filesChanged, 'file', 'files')}</span>
      </p>
      {changeRequest.checks && <ChecksRow checks={changeRequest.checks} labels={labels} />}
      <Reviewers reviewers={changeRequest.reviewers} labels={labels} />
      {changeRequest.labels.length > 0 && (
        <ul aria-label="Labels" className="flex flex-wrap gap-1">
          {changeRequest.labels.map((label) => (
            <li key={label} className="rounded-full border border-border-subtle px-2 text-[11px] leading-5 text-text-secondary">
              {label}
            </li>
          ))}
        </ul>
      )}
    </header>
  );
}
