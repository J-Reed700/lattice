import { X } from 'lucide-react';

import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';
import { useShortcutSheetStore, type SheetGroup } from '@/shared/commands/shortcutSheetStore';

interface KeyboardShortcutsModalProps {
  isOpen: boolean;
  onClose: () => void;
}

/**
 * KeyboardShortcutsModal — the reference sheet for every shortcut the app
 * actually binds. Keep this in sync with RootLayout, ChatView, and the
 * sidebars; a shortcut listed here that does nothing is a bug. A surface whose
 * keys work only on its own page (Review) adds its group while it is mounted.
 */
export function KeyboardShortcutsModal({ isOpen, onClose }: KeyboardShortcutsModalProps) {
  const isMac = typeof navigator !== 'undefined' && navigator.platform.toUpperCase().includes('MAC');
  const cmd = isMac ? '⌘' : 'Ctrl';
  const shift = isMac ? '⇧' : 'Shift';
  const registered = useShortcutSheetStore((state) => state.groups);

  const groups: Array<Omit<SheetGroup, 'id'>> = [
    {
      title: 'Everywhere',
      shortcuts: [
        { keys: [cmd, 'K'], description: 'Command palette' },
        { keys: [cmd, 'N'], description: 'New conversation or entry' },
        { keys: [cmd, shift, 'N'], description: 'Quick capture' },
        { keys: [cmd, shift, 'E'], description: 'Edit mode' },
        { keys: [cmd, ','], description: 'Settings' },
        { keys: ['?'], description: 'Keyboard shortcuts' },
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
        { keys: [cmd, '9'], description: 'Memory' },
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
        { keys: ['T'], description: 'Ask a tangent about highlighted code or picked lines' },
      ],
    },
    ...registered.values(),
  ];

  return (
    <Dialog open={isOpen} onOpenChange={(open) => { if (!open) onClose(); }}>
      <DialogContent
        hideClose
        aria-describedby={undefined}
        overlayClassName="z-9998"
        className="z-9999 block max-h-[80vh] w-full max-w-lg overflow-y-auto rounded-2xl border border-border-default bg-surface-overlay p-0 shadow-lg"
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
            className="inline-flex h-7 w-7 items-center justify-center rounded-md text-text-muted transition-colors duration-fast hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          >
            <X className="h-4 w-4" strokeWidth={1.75} />
          </button>
        </div>

        <div className="space-y-6 px-5 py-4">
          {groups.map((group) => (
            <section key={group.title}>
              <h3 className="pb-1.5 text-xxs font-semibold uppercase tracking-[0.08em] text-text-muted">{group.title}</h3>
              <div className="divide-y divide-border-subtle border-t border-border-subtle">
                {group.shortcuts.map((shortcut) => (
                  <div
                    key={shortcut.description}
                    className="flex items-center justify-between py-2"
                  >
                    <span className="text-sm text-text-secondary">{shortcut.description}</span>
                    <span className="flex items-center gap-1">
                      {[shortcut.keys, ...(shortcut.alternatives ?? [])].map((keys, position) => (
                        <span key={keys.join('+')} className="flex items-center gap-1">
                          {position > 0 && <span className="px-0.5 text-xs text-text-muted">or</span>}
                          {keys.map((key, at) => (
                            <kbd
                              key={`${at}:${key}`}
                              className="kbd min-w-[22px] px-1.5"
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
