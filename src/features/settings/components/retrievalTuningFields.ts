import type { RetrievalTuningSettings as ApiRetrievalTuningSettings } from '@/types/api/settings';

import type { NumericSettingSpec } from './SettingControls';


/// Only the numeric knobs get a number input. `sufficiencyRetryEnabled` is a
/// switch, and letting it into this union would type its stored value as
/// `number | boolean` everywhere the rows are rendered.
export type NumericTuningKey = {
  [K in keyof ApiRetrievalTuningSettings]: ApiRetrievalTuningSettings[K] extends number ? K : never;
}[keyof ApiRetrievalTuningSettings];

export type NumericFieldConfig = NumericSettingSpec & {
  key: NumericTuningKey;
  label: string;
  min: number;
  step: number;
};

export type TuningGroup = {
  title: string;
  fields: NumericFieldConfig[];
};

const EXTERNAL_SOURCE_FIELDS: NumericFieldConfig[] = [
  { key: 'wikiSearchMaxResults', label: 'Wiki search max results', min: 1, step: 1 },
  { key: 'webSearchMaxResults', label: 'Web search max results', min: 1, step: 1 },
  {
    key: 'externalSearchMaxWikiTerms',
    label: 'External max wiki terms',
    min: 1,
    step: 1,
  },
  {
    key: 'externalSearchMaxWebTerms',
    label: 'External max web terms',
    min: 1,
    step: 1,
  },
  {
    key: 'externalSearchQueryMaxChars',
    label: 'External search query max chars',
    min: 1,
    step: 1,
  },
];

const DEEP_RESEARCH_FIELDS: NumericFieldConfig[] = [
  { key: 'deepResearchDepth', label: 'Deep research depth', min: 1, step: 1 },
  {
    key: 'deepResearchBranchQueries',
    label: 'Deep research branch queries',
    min: 1,
    step: 1,
  },
];

const RERANK_FIELDS: NumericFieldConfig[] = [
  { key: 'rerankMaxCandidates', label: 'Rerank max candidates', min: 1, step: 1 },
  { key: 'rerankQueryMaxChars', label: 'Rerank query max chars', min: 1, step: 1 },
];

const SUFFICIENCY_FIELDS: NumericFieldConfig[] = [
  {
    key: 'sufficiencyMinTopScore',
    label: 'Sufficiency min top score',
    min: 0,
    max: 1,
    step: 0.01,
    decimals: 2,
  },
  {
    key: 'sufficiencyMinTermCoverage',
    label: 'Sufficiency min term coverage',
    min: 0,
    max: 1,
    step: 0.01,
    decimals: 2,
  },
];

export const TUNING_GROUPS: TuningGroup[] = [
  { title: 'External sources', fields: EXTERNAL_SOURCE_FIELDS },
  { title: 'Deep research', fields: DEEP_RESEARCH_FIELDS },
  { title: 'Reranking', fields: RERANK_FIELDS },
  { title: 'Corrective retrieval', fields: SUFFICIENCY_FIELDS },
];
