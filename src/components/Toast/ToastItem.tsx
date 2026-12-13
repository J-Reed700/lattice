/**
 * ToastItem - Individual toast notification card
 *
 * Purpose: Renders a single toast with:
 * - Type-specific icon and styling
 * - Title and optional message
 * - Close button (if dismissible)
 * - Optional action button
 * - Progress bar for auto-dismiss countdown
 * - Pause on hover support
 *
 * States: default, hover, exiting
 * Accessibility: WCAG AA, keyboard navigation, ARIA live regions
 */

import React, { useState, useEffect, useRef, useCallback } from 'react';

import { SuccessIcon, ErrorIcon, WarningIcon, InfoIcon, CloseIcon } from './ToastIcons';
import { useToastStore, type Toast } from '../../stores/toastStore';

interface ToastItemProps {
  toast: Toast;
  onDismiss: (id: string) => void;
  pauseOnHover: boolean;
  index: number;
}

export const ToastItem: React.FC<ToastItemProps> = ({
  toast,
  onDismiss,
  pauseOnHover,
  index,
}) => {
  const [isExiting, setIsExiting] = useState(false);
  const [isPaused, setIsPaused] = useState(false);
  const [progress, setProgress] = useState(100);
  const progressIntervalRef = useRef<ReturnType<typeof setInterval> | null>(null);
  const dismissTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const remainingTimeRef = useRef<number>(toast.duration || 0);
  const isPausedRef = useRef(false);
  isPausedRef.current = isPaused;

  const getTypeStyles = () => {
    switch (toast.type) {
      case 'success':
        return {
          bg: 'hsl(var(--success-muted))',
          border: 'hsl(var(--success-fg))',
          icon: <SuccessIcon className="text-[hsl(var(--success-fg))]" />,
          iconBg: 'hsl(var(--success-muted))',
        };
      case 'error':
        return {
          bg: 'hsl(var(--danger-muted))',
          border: 'hsl(var(--danger-fg))',
          icon: <ErrorIcon className="text-[hsl(var(--danger-fg))]" />,
          iconBg: 'hsl(var(--danger-muted))',
        };
      case 'warning':
        return {
          bg: 'hsl(var(--warning-muted))',
          border: 'hsl(var(--warning-fg))',
          icon: <WarningIcon className="text-[hsl(var(--warning-fg))]" />,
          iconBg: 'hsl(var(--warning-muted))',
        };
      case 'info':
        return {
          bg: 'hsl(var(--accent-muted))',
          border: 'hsl(var(--accent))',
          icon: <InfoIcon className="text-[hsl(var(--accent))]" />,
          iconBg: 'hsl(var(--accent-muted))',
        };
    }
  };

  const styles = getTypeStyles();

  const handleDismiss = useCallback(() => {
    if (dismissTimerRef.current !== null) return;
    if (progressIntervalRef.current !== null) {
      clearInterval(progressIntervalRef.current);
      progressIntervalRef.current = null;
    }
    useToastStore.getState().pauseToast?.(toast.id);
    setIsExiting(true);
    dismissTimerRef.current = setTimeout(() => {
      onDismiss(toast.id);
    }, 300); // Match animation duration
  }, [onDismiss, toast.id]);

  useEffect(() => () => {
    if (dismissTimerRef.current !== null) {
      clearTimeout(dismissTimerRef.current);
      dismissTimerRef.current = null;
      // Clear any paused entry left in `toastStore`'s `dismissTimers` if unmounted mid-exit.
      const store = useToastStore.getState();
      if (store.toasts.some((item) => item.id === toast.id)) {
        store.dismissToast(toast.id);
      }
    } else if (isPausedRef.current) {
      useToastStore.getState().resumeToast?.(toast.id);
    }
  }, [toast.id]);

  const handleAction = () => {
    if (toast.action) {
      toast.action.onClick();
      handleDismiss();
    }
  };

  // Progress bar animation (throttled to 40ms with an exact expiry timer)
  useEffect(() => {
    if (!toast.duration || isPaused || isExiting) return;
    const startedAt = Date.now();
    const initialRemaining = remainingTimeRef.current;

    const updateProgress = () => {
      const elapsed = Date.now() - startedAt;
      const remaining = Math.max(0, initialRemaining - elapsed);
      const duration = toast.duration ?? 4000;
      const progressValue = (remaining / duration) * 100;

      setProgress(progressValue);

      if (remaining <= 0) {
        handleDismiss();
      }
    };

    if (initialRemaining <= 0) {
      handleDismiss();
      return;
    }

    const interval = setInterval(updateProgress, 40);
    const expiryTimer = setTimeout(updateProgress, initialRemaining);
    progressIntervalRef.current = interval;

    return () => {
      clearInterval(interval);
      clearTimeout(expiryTimer);
      progressIntervalRef.current = null;
      remainingTimeRef.current = Math.max(0, initialRemaining - (Date.now() - startedAt));
    };
  }, [isPaused, isExiting, toast.duration, handleDismiss]);

  // Pause on hover
  const handleMouseEnter = () => {
    if (pauseOnHover) {
      setIsPaused(true);
      useToastStore.getState().pauseToast?.(toast.id);
    }
  };

  const handleMouseLeave = () => {
    if (pauseOnHover) {
      setIsPaused(false);
      useToastStore.getState().resumeToast?.(toast.id);
    }
  };

  return (
    <div
      role="status"
      aria-live="polite"
      aria-atomic="true"
      className={`
        relative w-full max-w-sm overflow-hidden
        rounded-xl border border-border-subtle bg-surface-overlay shadow-lg
        transition-opacity duration-base ease-out
        ${isExiting ? 'opacity-0' : 'opacity-100'}
        ${index > 0 ? 'mt-2' : ''}
      `}
      onMouseEnter={handleMouseEnter}
      onMouseLeave={handleMouseLeave}
    >
      <div className="flex items-start gap-3 px-3.5 py-3">
        <div className="mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center [&>svg]:h-4 [&>svg]:w-4">
          {toast.icon || styles.icon}
        </div>

        <div className="min-w-0 flex-1">
          <p className="text-ui font-medium text-text-primary">{toast.title}</p>
          {toast.message && (
            <p className="mt-0.5 text-xs text-text-secondary wrap-break-word">{toast.message}</p>
          )}
          {toast.action && (
            <button
              type="button"
              onClick={handleAction}
              className="mt-2 inline-flex h-6 items-center rounded-md px-2 -ml-2 text-xs font-medium text-accent transition-colors duration-fast hover:bg-accent-muted focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            >
              {toast.action.label}
            </button>
          )}
        </div>

        {toast.dismissible && (
          <button
            type="button"
            onClick={handleDismiss}
            className="-mr-1 -mt-0.5 inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-text-muted transition-colors duration-fast hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            aria-label="Dismiss notification"
          >
            <CloseIcon className="h-3.5 w-3.5" />
          </button>
        )}
      </div>

      {toast.duration && toast.duration > 0 && (
        <div
          className="absolute bottom-0 left-0 h-px transition-[width] duration-fast ease-linear"
          style={{ width: `${progress}%`, backgroundColor: styles.border }}
          role="progressbar"
          aria-valuenow={progress}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-label="Time remaining"
        />
      )}
    </div>
  );
};
