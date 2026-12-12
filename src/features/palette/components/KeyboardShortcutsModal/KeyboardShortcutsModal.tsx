import { X } from 'lucide-react';

import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';
import { boundReviewKeys, keycaps } from '@/features/git-review/model/keymap';

interface KeyboardShortcutsModalProps {
  isOpen: boolean;
  onClose: () => void;
}

interface Shortcut {
  keys: string[];
  /** Other ways to press the same thing, each shown after "or". */
  alternatives?: string[][];
  description: string;
}

interface ShortcutGroup {
  title: string;
  shortcuts: Shortcut[];
}

/**
 * KeyboardShortcutsModal — the reference sheet for every shortcut the app
 * actually binds. Keep this in sync with RootLayout, ChatView, and the
 * sidebars; a shortcut listed here that does nothing is a bug. Review's keys
 * are read from its keymap, which its own key listener reads too.
 */
export function KeyboardShortcutsModal({ isOpen, onClose }: KeyboardShortcutsModalProps) {
  const isMac = typeof navigator !== 'undefined' && navigator.platform.toUpperCase().includes('MAC');
  const cmd = isMac ? '⌘' : 'Ctrl';
  const shift = isMac ? '⇧' : 'Shift';

  const groups: ShortcutGroup[] = [
    {
      title: 'Everywhere',
      shortcuts: [
        { keys: [cmd, 'K'], description: 'Command palette' },
        { keys: [cmd, 'N'], description: 'New conversation or entry' },
        { keys: [cmd, shift, 'N'], description: 'Quick capture' },
        { keys: [cmd, ','], description: 'Settings' },
        { keys: ['Esc'], description: 'Close' },
      ],
    },
    {
      title: 'Go to',
      shortcuts: [
        { keys: [cmd, '0'], description: 'Home' },
        { keys: [cmd, '1'], description: 'Search' },
        { keys: [cmd, '2'], description: 'Library' },
        { keys: [cmd, '3'], description: 'Journal' },
        { keys: [cmd, '4'], description: 'Chat' },
        { keys: [cmd, '5'], description: 'References' },
        { keys: [cmd, '6'], description: 'Explorer' },
        { keys: [cmd, '7'], description: 'Studio' },
        { keys: [cmd, '8'], description: 'Review' },
        { keys: [cmd, 'I'], description: 'Import' },
      ],
    },
    {
      title: 'Chat',
      shortcuts: [
        { keys: ['Enter'], description: 'Send' },
        { keys: [shift, 'Enter'], description: 'New line' },
        { keys: [cmd, shift, 'K'], description: 'Find in conversations and references' },
        { keys: [cmd, '\\'], description: 'Hide or show the sidebar' },
      ],
    },
    {
      title: 'Explorer',
      shortcuts: [
        { keys: [cmd, 'F'], description: 'Find in the open file' },
        { keys: [cmd, '['], description: 'Back to the previous file' },
        { keys: [cmd, ']'], description: 'Forward to the next file' },
        { keys: [cmd, '\\'], description: 'Hide or show the folder tree' },
        { keys: [cmd, 'E'], description: 'Edit the open file, or go back to reading it' },
        { keys: [cmd, 'S'], description: 'Save the file you are editing' },
        { keys: ['T'], description: 'Ask a tangent about the lines you picked' },
      ],
    },
    {
      title: 'Review',
      shortcuts: boundReviewKeys().map(({ keys, label }) => ({
        keys: keycaps(keys[0], isMac),
        alternatives: keys.slice(1).map((alternative) => keycaps(alternative, isMac)),
        description: label,
      })),
    },
  ];

  return (
    <Dialog open={isOpen} onOpenChange={(open) => { if (!open) onClose(); }}>
      <DialogContent
        hideClose
        aria-describedby={undefined}
        overlayClassName="z-9998"
        className="z-9999 block max-h-[80vh] w-full max-w-lg overflow-y-auto rounded-2xl bg-surface-overlay p-0 shadow-lg"
      >
        <div className="flex items-center justify-between border-b border-border-subtle px-5 py-3.5">
          <DialogTitle asChild>
            <h2 className="font-sans text-base font-semibold tracking-[-0.02em] text-text-primary">
              Keyboard shortcuts
            </h2>
          </DialogTitle>
          <button
            type="button"
            onClick={onClose}
            aria-label="Close"
            className="inline-flex h-7 w-7 items-center justify-center rounded-md text-text-muted transition-colors duration-fast hover:bg-surface-raised hover:text-text-primary"
          >
            <X className="h-4 w-4" strokeWidth={1.75} />
          </button>
        </div>

        <div className="space-y-6 px-5 py-4">
          {groups.map((group) => (
            <section key={group.title}>
              <h3 className="pb-1 text-xxs font-semibold uppercase tracking-[0.08em] text-text-muted">{group.title}</h3>
              <div className="border-t border-border-subtle">
                {group.shortcuts.map((shortcut) => (
                  <div
                    key={shortcut.description}
                    className="flex items-center justify-between border-b border-border-subtle py-2"
                  >
                    <span className="text-sm text-text-secondary">{shortcut.description}</span>
                    <span className="flex items-center gap-1">
                      {[shortcut.keys, ...(shortcut.alternatives ?? [])].map((keys, position) => (
                        <span key={keys.join('+')} className="flex items-center gap-1">
                          {position > 0 && <span className="px-0.5 text-xs text-text-muted">or</span>}
                          {keys.map((key, at) => (
                            <kbd
                              key={`${at}:${key}`}
                              className="inline-flex min-w-[24px] items-center justify-center rounded-md border border-border-default bg-surface px-1.5 py-0.5 font-sans text-xs font-medium text-text-secondary shadow-control"
                            >
                              {key}
                            </kbd>
                          ))}
                        </span>
                      ))}
                    </span>
                  </div>
                ))}
              </div>
            </section>
          ))}
        </div>
      </DialogContent>
    </Dialog>
  );
}
