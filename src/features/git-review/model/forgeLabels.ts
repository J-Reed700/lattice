/**
 * The one place that names a forge (design §5.5 rule 7, §11.1).
 *
 * Every word that differs between code hosts is here, keyed by forge kind:
 * what each calls a change request, the prefix of its reference, its verdict
 * labels, what its token needs. Components read a `ForgeLabels` and the
 * host's capabilities; none of them asks which forge it is on, and a lint
 * rule (`eslint.config.js`) refuses forge names and forge nouns anywhere else
 * under `src/features/git-review/`. A third forge is one new entry here and a
 * new adapter in the backend.
 *
 * `forgeLabels(null)` is the neutral set, for a review whose host isn't known
 * yet (its list is still loading) or has since been removed.
 */

import { GitMerge, GitPullRequest, type LucideIcon } from 'lucide-react';

import type * as Wire from '@/lib/bindings';

/** What a person says when they submit a review. */
export type SubmitVerdict = Wire.ReviewVerdictDto;

/** How to make the token a host needs, in the words that host uses. */
export interface TokenGuide {
  /** What the token is called there. */
  name: string;
  /** Where to make one. */
  where: string;
  /** What it must be allowed to do, one line each. */
  scopes: readonly string[];
  /** What a token that can only read does to the page. */
  readOnly: string;
}

export interface ForgeLabels {
  /** The forge's name, as its own people write it; neutral: "the code host". */
  host: string;
  /** A change request, as the forge calls it, in lower case: "pull request". */
  noun: string;
  /** The same, to begin a sentence: "Pull request". */
  nounTitle: string;
  nounPlural: string;
  /** Before a change request's number: `#12`. */
  prefix: string;
  Icon: LucideIcon;
  /** The row that says whether the code passed. */
  checks: string;
  /** What the person picks when they submit a review. */
  verdicts: Record<SubmitVerdict, string>;
  /**
   * The host keeps every comment of a review to itself, as private drafts, until the whole review is sent. Where it
   * doesn't, replies and comments on files go public one by one before the rest of the review, and a review that
   * stops half way has published those.
   */
  privateUntilSent: boolean;
  /** What a reviewer's standing is called. */
  reviewerVerdicts: Record<Wire.ReviewerVerdictDto, string>;
  token: TokenGuide | null;
}

const GITHUB: ForgeLabels = {
  host: 'GitHub',
  noun: 'pull request',
  nounTitle: 'Pull request',
  nounPlural: 'pull requests',
  prefix: '#',
  Icon: GitPullRequest,
  checks: 'Checks',
  verdicts: { comment: 'Comment', approve: 'Approve', requestChanges: 'Request changes' },
  privateUntilSent: false,
  reviewerVerdicts: {
    approved: 'Approved',
    changesRequested: 'Requested changes',
    commented: 'Commented',
    requested: 'Review requested',
  },
  token: {
    name: 'fine-grained personal access token',
    where: 'Settings, Developer settings, Personal access tokens, Fine-grained tokens',
    scopes: ['Pull requests: read and write', 'Contents: read', 'Metadata: read'],
    readOnly: 'With Pull requests set to read only, Lattice reads and never offers to publish.',
  },
};

const GITLAB: ForgeLabels = {
  host: 'GitLab',
  noun: 'merge request',
  nounTitle: 'Merge request',
  nounPlural: 'merge requests',
  prefix: '!',
  Icon: GitMerge,
  checks: 'Pipeline',
  verdicts: { comment: 'Comment', approve: 'Approve', requestChanges: 'Request changes' },
  privateUntilSent: true,
  reviewerVerdicts: {
    approved: 'Approved',
    changesRequested: 'Requested changes',
    commented: 'Commented',
    requested: 'Review requested',
  },
  token: {
    name: 'personal access token',
    where: 'Preferences, Access tokens',
    scopes: ['api (read and write)'],
    readOnly: 'With read_api only, Lattice reads and never offers to publish.',
  },
};

const NEUTRAL: ForgeLabels = {
  host: 'the code host',
  noun: 'change request',
  nounTitle: 'Change request',
  nounPlural: 'change requests',
  prefix: '#',
  Icon: GitPullRequest,
  checks: 'Checks',
  verdicts: { comment: 'Comment', approve: 'Approve', requestChanges: 'Request changes' },
  privateUntilSent: false,
  reviewerVerdicts: {
    approved: 'Approved',
    changesRequested: 'Requested changes',
    commented: 'Commented',
    requested: 'Review requested',
  },
  token: null,
};

const BY_KIND: Record<Wire.ForgeKindDto, ForgeLabels> = { github: GITHUB, gitlab: GITLAB };

/** The words for a forge kind; the neutral set when the kind isn't known. */
export function forgeLabels(kind: Wire.ForgeKindDto | null | undefined): ForgeLabels {
  return (kind ? BY_KIND[kind] : undefined) ?? NEUTRAL;
}

/** Every forge's name for a change request, for text about hosts in general: "pull requests and merge requests". */
export const EVERY_NOUN_PLURAL: string = Object.values(BY_KIND)
  .map((labels) => labels.nounPlural)
  .join(' and ');

/** Every forge's name, for text about hosts in general: "GitHub or GitLab". */
export const EVERY_HOST_NAME: string = Object.values(BY_KIND)
  .map((labels) => labels.host)
  .join(' or ');

/** The hosts listed ready to connect before anyone adds them (design §11.8). */
export const WELL_KNOWN_HOSTS: ReadonlyArray<{ host: string; kind: Wire.ForgeKindDto }> = [
  { host: 'github.com', kind: 'github' },
  { host: 'gitlab.com', kind: 'gitlab' },
];

/** What the "Add host" form offers for a host of your own. */
export const SELF_HOSTED_KINDS: ReadonlyArray<{ kind: Wire.ForgeKindDto; label: string }> = [
  { kind: 'github', label: 'GitHub Enterprise' },
  { kind: 'gitlab', label: 'GitLab, self-managed' },
];

/** The kind the "Add host" form starts on. */
export const DEFAULT_SELF_HOSTED_KIND: Wire.ForgeKindDto = 'github';

/** The verdicts a host lets a person give, in the order the picker lists them; Comment is always there. */
export function allowedVerdicts(capabilities: Pick<Wire.ForgeCapabilitiesDto, 'approve' | 'requestChanges'>): SubmitVerdict[] {
  return [
    'comment',
    ...(capabilities.approve ? (['approve'] as const) : []),
    ...(capabilities.requestChanges ? (['requestChanges'] as const) : []),
  ];
}
