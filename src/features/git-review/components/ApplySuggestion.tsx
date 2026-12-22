import { type ReactNode } from 'react';

import { Replace } from 'lucide-react';

import { Button } from '@/components/ui/button';
import type * as Wire from '@/lib/bindings';

import { useApplySuggestion } from '../hooks/useApplySuggestion';

export interface ApplySuggestionProps {
  /** The repository's folder: the review's head is the files in it. */
  root: string;
  reviewId: string;
  discussion: Wire.DiscussionDto;
  /** A comment with a suggestion: the reader's, the model's or the model's draft. */
  comment: Wire.CommentDto;
  /** What else may be done here, on the same line. */
  children?: ReactNode;
}

/**
 * "Apply" under a suggestion (design §12.13): the lines it is on are replaced in
 * the file on disk, and a toast offers Undo. On the model's draft it accepts the
 * draft once the suggestion is in the file: an Apply that changes nothing (the
 * lines moved, the reader kept the disk's version) leaves the draft a draft.
 */
export function ApplySuggestion({ root, reviewId, discussion, comment, children }: ApplySuggestionProps) {
  const { apply, working } = useApplySuggestion({ root, reviewId, discussion, comment });
  return (
    <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
      <Button
        type="button"
        size="sm"
        variant="outline"
        disabled={working}
        title={
          comment.status === 'draft'
            ? 'Accept the draft and put its suggestion in the file'
            : 'Put the suggestion in the file on disk'
        }
        onClick={apply}
      >
        <Replace aria-hidden="true" />
        {working ? 'Applying…' : 'Apply'}
      </Button>
      {children}
    </div>
  );
}
