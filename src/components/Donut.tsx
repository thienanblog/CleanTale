// Donut chart drawn as SVG strokes: no chart library. Hovering a slice (or a list row, through
// `hovered`) highlights it and the center shows its name and size.
import type { ReactNode } from "react";

export interface Slice {
  id: string;
  label: string;
  bytes: number;
  color: string;
}

const SIZE = 200;
const R = 80;
const STROKE = 22;
const CIRC = 2 * Math.PI * R;
const GAP = 3;

export function Donut(props: {
  slices: Slice[];
  hovered: string | null;
  onHover: (id: string | null) => void;
  onPick?: (id: string) => void;
  center: { top: string; big: string; sub: string };
  label: string;
  className?: string;
}) {
  const total = props.slices.reduce((s, x) => s + x.bytes, 0);
  const single = props.slices.length === 1;
  let start = 0;
  const arcs = props.slices.map((slice) => {
    const frac = total > 0 ? slice.bytes / total : 0;
    const dash = Math.max(frac * CIRC - (single ? 0 : GAP), 0.5);
    const arc = { slice, dash, offset: start * CIRC };
    start += frac;
    return arc;
  });

  return (
    <div className={`relative mx-auto aspect-square w-full max-w-[220px] ${props.className ?? ""}`}>
      <svg viewBox={`0 0 ${SIZE} ${SIZE}`} className="size-full" role="img" aria-label={props.label} onMouseLeave={() => props.onHover(null)}>
        <circle cx={SIZE / 2} cy={SIZE / 2} r={R} fill="none" strokeWidth={STROKE} className="stroke-track" />
        <g transform={`rotate(-90 ${SIZE / 2} ${SIZE / 2})`}>
          {arcs.map(({ slice, dash, offset }) => {
            const on = props.hovered === slice.id;
            const dim = props.hovered !== null && !on;
            return (
              <circle
                key={slice.id}
                cx={SIZE / 2}
                cy={SIZE / 2}
                r={R}
                fill="none"
                stroke={slice.color}
                strokeWidth={on ? STROKE + 8 : STROKE}
                strokeDasharray={`${dash} ${CIRC}`}
                strokeDashoffset={-offset}
                opacity={dim ? 0.3 : 1}
                className="cursor-pointer transition-all duration-150"
                onMouseEnter={() => props.onHover(slice.id)}
                onClick={() => props.onPick?.(slice.id)}
              />
            );
          })}
        </g>
      </svg>
      <div className="pointer-events-none absolute inset-0 flex flex-col items-center justify-center gap-0.5 px-10 text-center">
        <span className="line-clamp-2 text-xs text-ink-3">{props.center.top}</span>
        <span className="text-2xl font-bold tabular-nums">{props.center.big}</span>
        <span className="text-xs text-ink-3">{props.center.sub}</span>
      </div>
    </div>
  );
}

/**
 * Progress ring shown while a scan runs: filled to `fraction` once the engine reports progress,
 * a spinning arc before that.
 */
export function ScanRing({ fraction, children }: { fraction: number | null; children: ReactNode }) {
  const determinate = fraction !== null;
  return (
    <div className="relative mx-auto size-[260px]">
      <svg viewBox={`0 0 ${SIZE} ${SIZE}`} className="size-full" aria-hidden>
        <circle cx={SIZE / 2} cy={SIZE / 2} r={R} fill="none" strokeWidth={14} className="stroke-track" />
        <circle
          cx={SIZE / 2}
          cy={SIZE / 2}
          r={R}
          fill="none"
          strokeWidth={14}
          strokeLinecap="round"
          strokeDasharray={`${CIRC * (determinate ? Math.max(0.01, Math.min(1, fraction)) : 0.28)} ${CIRC}`}
          className="stroke-accent transition-[stroke-dasharray] duration-200"
          style={
            determinate
              ? { transform: "rotate(-90deg)", transformOrigin: "50% 50%" }
              : { transformOrigin: "50% 50%", animation: "ct-spin 1.1s linear infinite" }
          }
        />
      </svg>
      <div className="absolute inset-0 flex flex-col items-center justify-center gap-1 text-center">{children}</div>
    </div>
  );
}
