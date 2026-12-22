import type { ReactNode } from 'react';

import { Pencil } from 'lucide-react';

import { buttonVariants } from '@/components/ui/button';
import { cn } from '@/lib/utils';

import { useEditMode } from './editMode';

export function EditModeToggle({ size = 'default', compact = false, className }: {
  size?: 'default' | 'sm';
  /** Shows only the icon; the name stays for assistive tech and in the tooltip. */
  compact?: boolean;
  className?: string;
} = {}): ReactNode {
  const on = useEditMode((state) => state.on);
  const toggle = useEditMode((state) => state.toggle);

  return (
    <button
      type="button"
      aria-pressed={on}
      title={compact ? 'Edit mode' : undefined}
      onClick={toggle}
      className={cn(
        buttonVariants({ variant: 'outline', size }),
        on && 'border-accent/35 bg-accent-muted text-accent hover:bg-accent-muted/80 hover:text-accent',
        className,
      )}
    >
      <Pencil aria-hidden="true" />
      <span className={compact ? 'sr-only' : undefined}>Edit mode</span>
    </button>
  );
}
