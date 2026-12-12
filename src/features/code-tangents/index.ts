// Tangents on code: a side conversation about a range of lines, asked from Explorer or Review.
// Both screens use this folder through this file only (see eslint.config.js); it reaches Chat through Chat's index.
export { AskTangentPopover } from './components/AskTangentPopover';
export { CodeTangentCard } from './components/CodeTangentCard';
export { useAskCodeTangent, useCodeTangents, useCodeTangentSummaries } from './api/queries';
export {
  anchorProblem,
  describeAnchor,
  endLine,
  linesOf,
  locateAnchor,
  MAX_ANCHOR_BYTES,
  MAX_ANCHOR_LINES,
  type CodeAnchor,
  type CodeTangent,
  type CodeTangentSummary,
} from './model/anchor';
export { useCodeTangentSurface, type CodeTangentSurface } from './model/surfaces';
