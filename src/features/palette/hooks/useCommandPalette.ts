import { useState, useEffect, useCallback, useRef } from 'react'

import { OPEN_PALETTE_EVENT } from '@/shared/commands/openPaletteEvent'

export interface RecentItem {
  id: string
  label: string
  timestamp: number
}

export interface CommandPaletteState {
  isOpen: boolean
  recentSearches: RecentItem[]
  recentDocuments: RecentItem[]
}

const MAX_RECENT_ITEMS = 5
const STORAGE_KEY = 'lattice-command-palette'

function loadStoredCommandPaletteState(): CommandPaletteState {
  try {
    const stored = localStorage.getItem(STORAGE_KEY)
    if (stored) {
      const data: unknown = JSON.parse(stored)
      if (data && typeof data === 'object') {
        const record = data as { recentSearches?: unknown; recentDocuments?: unknown }
        return {
          isOpen: false,
          recentSearches: Array.isArray(record.recentSearches) ? (record.recentSearches as RecentItem[]) : [],
          recentDocuments: Array.isArray(record.recentDocuments) ? (record.recentDocuments as RecentItem[]) : [],
        }
      }
    }
  } catch (error) {
    console.error('Failed to load command palette state:', error)
  }
  return {
    isOpen: false,
    recentSearches: [],
    recentDocuments: [],
  }
}

/**
 * useCommandPalette
 *
 * Purpose: Manages command palette state, keyboard shortcuts, and recent items
 *
 * Features:
 * - Cmd+K / Ctrl+K global keyboard shortcut
 * - Recent searches and documents tracking
 * - Local storage persistence
 */
export function useCommandPalette() {
  const [state, setState] = useState<CommandPaletteState>(loadStoredCommandPaletteState)
  const hasMountedRef = useRef(false)

  useEffect(() => {
    if (!hasMountedRef.current) {
      hasMountedRef.current = true
      return
    }
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify({
        recentSearches: state.recentSearches,
        recentDocuments: state.recentDocuments,
      }))
    } catch (error) {
      console.error('Failed to save command palette state:', error)
    }
  }, [state.recentSearches, state.recentDocuments])

  // Keyboard shortcut handler
  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      // Cmd+K (Mac) or Ctrl+K (Windows/Linux)
      if ((event.metaKey || event.ctrlKey) && !event.shiftKey && !event.altKey && event.key.toLowerCase() === 'k') {
        event.preventDefault()
        setState(prev => ({ ...prev, isOpen: !prev.isOpen }))
      }

      // Escape to close
      if (event.key === 'Escape' && state.isOpen) {
        event.preventDefault()
        setState(prev => ({ ...prev, isOpen: false }))
      }
    }

    const handleOpenRequest = () => setState(prev => ({ ...prev, isOpen: true }))

    window.addEventListener('keydown', handleKeyDown)
    window.addEventListener(OPEN_PALETTE_EVENT, handleOpenRequest)
    return () => {
      window.removeEventListener('keydown', handleKeyDown)
      window.removeEventListener(OPEN_PALETTE_EVENT, handleOpenRequest)
    }
  }, [state.isOpen])

  const open = useCallback(() => {
    setState(prev => ({ ...prev, isOpen: true }))
  }, [])

  const close = useCallback(() => {
    setState(prev => ({ ...prev, isOpen: false }))
  }, [])

  const toggle = useCallback(() => {
    setState(prev => ({ ...prev, isOpen: !prev.isOpen }))
  }, [])

  const addRecentSearch = useCallback((search: string) => {
    setState(prev => {
      const newItem: RecentItem = {
        id: `search-${Date.now()}`,
        label: search,
        timestamp: Date.now(),
      }

      const filtered = prev.recentSearches.filter(item => item.label !== search)
      const updated = [newItem, ...filtered].slice(0, MAX_RECENT_ITEMS)

      return { ...prev, recentSearches: updated }
    })
  }, [])

  const addRecentDocument = useCallback((docId: string, docName: string) => {
    setState(prev => {
      const newItem: RecentItem = {
        id: docId,
        label: docName,
        timestamp: Date.now(),
      }

      const filtered = prev.recentDocuments.filter(item => item.id !== docId)
      const updated = [newItem, ...filtered].slice(0, MAX_RECENT_ITEMS)

      return { ...prev, recentDocuments: updated }
    })
  }, [])

  const clearRecentSearches = useCallback(() => {
    setState(prev => ({ ...prev, recentSearches: [] }))
  }, [])

  const clearRecentDocuments = useCallback(() => {
    setState(prev => ({ ...prev, recentDocuments: [] }))
  }, [])

  return {
    isOpen: state.isOpen,
    recentSearches: state.recentSearches,
    recentDocuments: state.recentDocuments,
    open,
    close,
    toggle,
    addRecentSearch,
    addRecentDocument,
    clearRecentSearches,
    clearRecentDocuments,
  }
}
