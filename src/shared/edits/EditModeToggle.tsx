import type { ReactNode } from 'react';

import { Pencil } from 'lucide-react';

import { buttonVariants } from '@/components/ui/button';
import { cn } from '@/lib/utils';

import { useEditMode } from './editMode';

export function EditModeToggle({ size = 'default', className }: { size?: 'default' | 'sm'; className?: string } = {}): ReactNode {
  const on = useEditMode((state) => state.on);
  const toggle = useEditMode((state) => state.toggle);

  return (
    <button
      type="button"
      aria-pressed={on}
      onClick={toggle}
      className={cn(
        buttonVariants({ variant: 'outline', size }),
        on && 'border-accent/35 bg-accent-muted text-accent hover:bg-accent-muted/80 hover:text-accent',
        className,
      )}
    >
      <Pencil aria-hidden="true" />
      Edit mode
    </button>
  );
}
