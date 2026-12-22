import { cn } from '@/lib/utils';

import { initialsOf, type ForgeUser } from '../../model/forge';

/**
 * A person on the code host: their picture, or their initials. The picture
 * is a data URL the backend fetched (design §13); anything else is not drawn,
 * so the page can't be made to ask an outside host for an image.
 */
export function ForgeAvatar({ user, className }: { user: ForgeUser; className?: string }) {
  const picture = user.avatar?.startsWith('data:image/') ? user.avatar : null;
  return picture ? (
    <img src={picture} alt="" aria-hidden="true" className={cn('h-5 w-5 shrink-0 rounded-full bg-surface-sunken', className)} />
  ) : (
    <span
      aria-hidden="true"
      className={cn(
        'inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-full bg-surface-sunken text-xxs font-semibold leading-none tracking-tighter text-text-secondary ring-1 ring-inset ring-border-subtle',
        className,
      )}
    >
      {initialsOf(user)}
    </span>
  );
}
