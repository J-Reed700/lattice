import { cn } from '@/lib/utils';

export interface ProgressRingProps {
  /** Completion percentage (0-100). */
  percent: number;
  /** Inactive (e.g. draft) rings render at 0%. */
  active?: boolean;
  /** Pixel diameter of the SVG ring. */
  size?: number;
  /** Stroke width in px. */
  strokeWidth?: number;
  /** Accessible label when rendered as a standalone progressbar. */
  ariaLabel?: string;
  className?: string;
}

/** Circular progress indicator with tabular percentage readout. */
export function ProgressRing({
  percent,
  active = true,
  size = 44,
  strokeWidth = 3.25,
  ariaLabel,
  className,
}: ProgressRingProps) {
  const clamped = active ? Math.max(0, Math.min(100, percent)) : 0;
  const radius = (size - strokeWidth) / 2;
  const circumference = 2 * Math.PI * radius;
  const dashOffset = circumference * (1 - clamped / 100);
  const center = size / 2;

  return (
    <span
      role={ariaLabel ? 'progressbar' : undefined}
      aria-label={ariaLabel}
      aria-valuenow={ariaLabel ? clamped : undefined}
      aria-valuemin={ariaLabel ? 0 : undefined}
      aria-valuemax={ariaLabel ? 100 : undefined}
      aria-hidden={ariaLabel ? undefined : true}
      style={{ width: size, height: size }}
      className={cn('relative inline-grid shrink-0 place-items-center', className)}
    >
      <svg
        width={size}
        height={size}
        viewBox={`0 0 ${size} ${size}`}
        className="-rotate-90"
        aria-hidden="true"
      >
        <circle
          cx={center}
          cy={center}
          r={radius}
          fill="none"
          strokeWidth={strokeWidth}
          className="stroke-[hsl(var(--text-primary)/0.09)]"
        />
        {clamped > 0 && (
          <circle
            cx={center}
            cy={center}
            r={radius}
            fill="none"
            strokeWidth={strokeWidth}
            strokeLinecap="round"
            strokeDasharray={circumference}
            strokeDashoffset={dashOffset}
            className="stroke-accent transition-[stroke-dashoffset] duration-slow ease-out motion-reduce:transition-none"
          />
        )}
      </svg>
      <span
        aria-hidden="true"
        className="absolute font-sans text-[11px] font-semibold tabular-nums leading-none tracking-[-0.02em] text-text-primary"
      >
        {clamped}%
      </span>
    </span>
  );
}
