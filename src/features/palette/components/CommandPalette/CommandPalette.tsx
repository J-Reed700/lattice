import { lazy, Suspense, useEffect, useState } from 'react'

import { useCommandPalette } from '@/features/palette/hooks/useCommandPalette'
import type { ResolvedReaderTarget } from '@/features/reading/model/sourceAdapter'

const CommandPaletteDialog = lazy(async () => ({
  default: (await import('./CommandPaletteDialog')).CommandPaletteDialog,
}))

const KeyboardShortcutsModal = lazy(async () => ({
  default: (await import('../KeyboardShortcutsModal')).KeyboardShortcutsModal,
}))

const FilePreviewModal = lazy(async () => ({
  default: (await import('@/features/reading/components/FilePreviewModal')).FilePreviewModal,
}))

/**
 * CommandPalette — ⌘K. Keeps only the global shortcut listener in the initial
 * route bundle; the palette UI, cmdk, and shortcuts sheet load on first open.
 */
export function CommandPalette() {
  const palette = useCommandPalette()
  const [hasOpened, setHasOpened] = useState(false)
  const [showShortcuts, setShowShortcuts] = useState(false)
  const [previewTarget, setPreviewTarget] = useState<ResolvedReaderTarget | null>(null)

  useEffect(() => {
    if (palette.isOpen) setHasOpened(true)
  }, [palette.isOpen])

  return (
    <>
      {hasOpened && (
        <Suspense fallback={null}>
          <CommandPaletteDialog
            isOpen={palette.isOpen}
            recentSearches={palette.recentSearches}
            recentDocuments={palette.recentDocuments}
            close={palette.close}
            addRecentSearch={palette.addRecentSearch}
            addRecentDocument={palette.addRecentDocument}
            clearRecentSearches={palette.clearRecentSearches}
            onShowShortcuts={() => setShowShortcuts(true)}
            onPreviewTarget={setPreviewTarget}
          />
        </Suspense>
      )}

      {showShortcuts && (
        <Suspense fallback={null}>
          <KeyboardShortcutsModal isOpen={showShortcuts} onClose={() => setShowShortcuts(false)} />
        </Suspense>
      )}

      {previewTarget && (
        <Suspense fallback={null}>
          <FilePreviewModal
            isOpen
            onClose={() => setPreviewTarget(null)}
            source={previewTarget.source}
            initialLocator={previewTarget.locator}
          />
        </Suspense>
      )}
    </>
  )
}
