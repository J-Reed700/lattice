import {
  createContext,
  useCallback,
  useContext,
  useMemo,
  useRef,
  useState,
  type ComponentPropsWithoutRef,
  type KeyboardEvent,
  type ReactElement,
  type ReactNode,
} from 'react';

import { cn } from '@/lib/utils';

import { Popover, PopoverContent, PopoverTrigger } from './popover';

const ENABLED_ITEM = '[role="menuitem"]:not(:disabled)';

const ITEM_CLASS =
  'flex h-8 w-full items-center gap-2 rounded-lg px-2.5 text-left text-ui text-text-primary transition-colors duration-fast hover:bg-surface-raised focus-visible:bg-surface-raised focus-visible:outline-hidden disabled:cursor-not-allowed disabled:opacity-45 [&>svg]:size-[13px] [&>svg]:shrink-0 [&>svg]:text-text-muted aria-[current=page]:bg-accent-muted aria-[current=page]:font-medium aria-[current=page]:text-accent';

const DESTRUCTIVE_ITEM_CLASS =
  'text-danger-fg hover:bg-danger-muted/60 focus-visible:bg-danger-muted/60 [&>svg]:text-danger-fg';

/** Closes the menu with focus back on its button. */
const MenuContext = createContext<{ close: () => void } | null>(null);

function enabledItems(menu: HTMLElement): HTMLElement[] {
  return Array.from(menu.querySelectorAll<HTMLElement>(ENABLED_ITEM));
}

/** The item a navigation key moves focus to, wrapping at either end; `null` for any other key. */
function navigationTarget(key: string, items: HTMLElement[]): HTMLElement | null {
  const current = items.findIndex((item) => item === document.activeElement);
  switch (key) {
    case 'ArrowDown':
      return items[current + 1] ?? items[0] ?? null;
    case 'ArrowUp':
      return (current > 0 ? items[current - 1] : items.at(-1)) ?? null;
    case 'Home':
      return items[0] ?? null;
    case 'End':
      return items.at(-1) ?? null;
    default:
      return null;
  }
}

export interface MenuProps {
  /** The menu's accessible name. */
  label: string;
  /** The button that opens the menu. It receives the menu's open state and ARIA wiring. */
  trigger: ReactElement;
  /** `MenuItem`s and `MenuSeparator`s. */
  children: ReactNode;
  /** Alignment relative to the trigger. Defaults to `'end'`. */
  align?: 'start' | 'center' | 'end';
  /** Preferred side of the trigger to open against. */
  side?: 'top' | 'right' | 'bottom' | 'left';
  /** Extra classes for the menu surface. */
  className?: string;
  /** Inherit a scoped theme palette while keeping the portal outside layout containment. */
  inheritThemeFrom?: HTMLElement | null;
}

/**
 * A menu of actions opened from a button.
 *
 * Focus moves to the first enabled item when it opens, or to the menu itself
 * when every item is disabled, and roves with Arrow, Home and End. Enter or
 * Space chooses the focused item. Choosing, Escape and Tab close the menu with
 * focus back on the button, before the chosen action runs, so focus the action
 * moves stays where it put it, and a dialog it opens returns focus to the
 * button. While the menu has focus, no key reaches the screen's own shortcuts.
 */
export function Menu({ label, trigger, children, align = 'end', side, className, inheritThemeFrom }: MenuProps) {
  const [open, setOpen] = useState(false);
  const content = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const close = useCallback(() => {
    button.current?.focus();
    setOpen(false);
  }, []);
  const context = useMemo(() => ({ close }), [close]);

  const handleKey = (event: KeyboardEvent<HTMLElement>) => {
    event.stopPropagation();
    if (event.key === 'Tab') {
      event.preventDefault();
      close();
      return;
    }
    const target = navigationTarget(event.key, enabledItems(event.currentTarget));
    if (!target) return;
    event.preventDefault();
    target.focus();
  };

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger ref={button} asChild aria-haspopup="menu">
        {trigger}
      </PopoverTrigger>
      <PopoverContent
        ref={content}
        role="menu"
        aria-label={label}
        align={align}
        side={side}
        inheritThemeFrom={inheritThemeFrom}
        className={cn('flex w-48 flex-col gap-0.5 p-1', className)}
        onOpenAutoFocus={(event) => {
          event.preventDefault();
          const menu = content.current;
          if (menu) (enabledItems(menu)[0] ?? menu).focus();
        }}
        // The menu returns focus itself, before it closes.
        onCloseAutoFocus={(event) => event.preventDefault()}
        onEscapeKeyDown={(event) => {
          event.preventDefault();
          event.stopPropagation();
          close();
        }}
        onKeyDown={handleKey}
      >
        <MenuContext.Provider value={context}>{children}</MenuContext.Provider>
      </PopoverContent>
    </Popover>
  );
}

export interface MenuItemProps extends Omit<ComponentPropsWithoutRef<'button'>, 'onClick' | 'onSelect' | 'className' | 'type' | 'role'> {
  /** Called when the item is chosen, once focus is back on the menu's button. */
  onSelect: () => void;
  /** Visual emphasis for destructive actions. Defaults to `'default'`. */
  variant?: 'default' | 'destructive';
}

/** One action in a `Menu`. Put an icon, if any, before the label in `children`. */
export function MenuItem({ onSelect, variant = 'default', ...props }: MenuItemProps) {
  const menu = useContext(MenuContext);
  if (!menu) throw new Error('MenuItem must be rendered inside a Menu.');
  return (
    <button
      {...props}
      type="button"
      role="menuitem"
      tabIndex={-1}
      className={cn(ITEM_CLASS, variant === 'destructive' && DESTRUCTIVE_ITEM_CLASS)}
      onClick={() => {
        menu.close();
        onSelect();
      }}
    />
  );
}

/** A rule between groups of items in a `Menu`. */
export function MenuSeparator() {
  return <div role="separator" className="my-0.5 h-px bg-border-subtle" />;
}
