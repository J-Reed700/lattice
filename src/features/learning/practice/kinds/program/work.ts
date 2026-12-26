import { z } from 'zod';

import type * as Wire from '@/lib/bindings';

const CaseStatusSchema = z.enum(['passed', 'failed', 'error', 'ran', 'timed_out', 'not_run']);
const CaseVisibilitySchema = z.enum(['example', 'hidden']);
const ExampleVerdictSchema = z.enum(['right', 'wrong', 'invalid']);
const CodingRunScopeSchema = z.enum(['shown', 'all', 'input']);
const LearningPracticalRunStatusSchema = z.enum([
  'pending',
  'running',
  'passed',
  'failed',
  'timed_out',
  'cancelled',
  'interrupted',
  'runtime_unavailable',
]);
const ProblemDifficultySchema = z.enum(['easy', 'medium', 'hard']);

const CaseViewSchema = z.object({
  caseId: z.string(),
  category: z.string(),
  visibility: CaseVisibilitySchema,
  mine: z.boolean(),
  scale: z.boolean(),
  status: CaseStatusSchema,
  args: z.array(z.string()).nullable(),
  expected: z.string().nullable(),
  actual: z.string().nullable(),
  printed: z.string().nullable(),
  error: z.string().nullable(),
  elapsedMs: z.number().nullable(),
}) satisfies z.ZodType<Wire.CaseViewDto>;

const SignatureParamSchema = z.object({
  name: z.string(),
  annotation: z.string(),
}) satisfies z.ZodType<Wire.SignatureParam>;

const ProblemSignatureSchema = z.object({
  function: z.string(),
  params: z.array(SignatureParamSchema),
  returns: z.string(),
}) satisfies z.ZodType<Wire.ProblemSignature>;

const PublicProblemSchema = z.object({
  title: z.string(),
  statement: z.string(),
  signature: ProblemSignatureSchema,
  constraints: z.array(z.string()),
  difficulty: ProblemDifficultySchema,
  language: z.string(),
  examples: z.array(CaseViewSchema),
  starter: z.string(),
}) satisfies z.ZodType<Wire.PublicProblemDto>;

const LearningLabFileSchema = z.object({
  path: z.string(),
  content: z.string(),
}) satisfies z.ZodType<Wire.LearningLabFile>;

const CodingExampleSchema = z.object({
  ordinal: z.number(),
  args: z.array(z.string()),
  expected: z.string(),
  verdict: ExampleVerdictSchema,
  expects: z.string().nullable(),
  whyInvalid: z.string().nullable(),
}) satisfies z.ZodType<Wire.CodingExampleDto>;

const ProgramRunSchema = z.object({
  runId: z.string(),
  scope: CodingRunScopeSchema,
  status: LearningPracticalRunStatusSchema,
  cases: z.array(CaseViewSchema),
  stdout: z.string(),
  stderr: z.string(),
  durationMs: z.number().nullable(),
  referenceActual: z.string().nullable(),
  createdAt: z.number(),
}) satisfies z.ZodType<Wire.ProgramRunDto>;

const ProgramHintMarkSchema = z.object({
  ordinal: z.number(),
  path: z.string().nullable(),
  lines: z.array(z.number()),
}) satisfies z.ZodType<Wire.ProgramHintMarkDto>;

const ProgramWorkSchema = z.object({
  problem: PublicProblemSchema,
  draft: z.array(LearningLabFileSchema),
  examples: z.array(CodingExampleSchema),
  runs: z.array(ProgramRunSchema),
  hintMarks: z.array(ProgramHintMarkSchema),
  workedSolution: z.string().nullable(),
}) satisfies z.ZodType<Wire.ProgramWorkDto>;

const StrongAnswerSchema = z.object({
  approach: z.string(),
  complexity: z.string(),
  reference: z.string(),
}) satisfies z.ZodType<Wire.StrongAnswerDto>;

const ProgramDebriefWorkSchema = z.object({
  strongAnswer: StrongAnswerSchema,
  cases: z.array(CaseViewSchema),
}) satisfies z.ZodType<Wire.ProgramDebriefWorkDto>;

const validatedWorkCache = new WeakMap<object, Wire.ProgramWorkDto>();
const validatedDebriefCache = new WeakMap<object, Wire.ProgramDebriefWorkDto>();

/** What the wire's opaque `work` holds for the program kind. */
export function programWork(session: Wire.PracticeSessionDto): Wire.ProgramWorkDto {
  const raw = session.work;
  if (raw !== null && typeof raw === 'object') {
    const cached = validatedWorkCache.get(raw);
    if (cached) return cached;
  }
  const parsed = ProgramWorkSchema.safeParse(raw);
  if (!parsed.success) {
    throw new Error(`Invalid program practice work payload: ${parsed.error.message}`);
  }
  if (raw !== null && typeof raw === 'object') {
    validatedWorkCache.set(raw, parsed.data);
  }
  return parsed.data;
}

/** What the debrief's opaque `work` holds for the program kind. */
export function programDebriefWork(debrief: Wire.PracticeDebriefDto): Wire.ProgramDebriefWorkDto {
  const raw = debrief.work;
  if (raw !== null && typeof raw === 'object') {
    const cached = validatedDebriefCache.get(raw);
    if (cached) return cached;
  }
  const parsed = ProgramDebriefWorkSchema.safeParse(raw);
  if (!parsed.success) {
    throw new Error(`Invalid program debrief work payload: ${parsed.error.message}`);
  }
  if (raw !== null && typeof raw === 'object') {
    validatedDebriefCache.set(raw, parsed.data);
  }
  return parsed.data;
}
