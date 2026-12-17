import React, { useEffect, useState } from "react";
import type { CursorState, CursorStatePayload } from "./useOpenfallStore";

export interface AiCursorProps {
  cursor: CursorStatePayload;
}

const STATE_CONFIG: Record<
  CursorState,
  { color: string; glow: string; badgeText: string; show: boolean }
> = {
  idle: {
    color: "#94a3b8",
    glow: "rgba(148, 163, 184, 0.25)",
    badgeText: "",
    show: false,
  },
  listening: {
    color: "#38bdf8",
    glow: "rgba(56, 189, 248, 0.45)",
    badgeText: "Listening",
    show: true,
  },
  thinking: {
    color: "#818cf8",
    glow: "rgba(129, 140, 248, 0.5)",
    badgeText: "Thinking",
    show: true,
  },
  acting: {
    color: "#34d399",
    glow: "rgba(52, 211, 153, 0.5)",
    badgeText: "Acting",
    show: true,
  },
  guiding: {
    color: "#facc15",
    glow: "rgba(250, 204, 21, 0.5)",
    badgeText: "Guiding",
    show: true,
  },
  waiting_confirm: {
    color: "#fbbf24",
    glow: "rgba(251, 191, 36, 0.55)",
    badgeText: "Confirm Required",
    show: true,
  },
  paused_human: {
    color: "#fb923c",
    glow: "rgba(251, 146, 60, 0.55)",
    badgeText: "Human Takeover",
    show: true,
  },
};

export const AiCursor: React.FC<AiCursorProps> = ({ cursor }) => {
  const [lingerCursor, setLingerCursor] = useState<CursorStatePayload | null>(null);

  useEffect(() => {
    if (cursor.state !== "idle") {
      setLingerCursor(cursor);
      return;
    }
    const timer = window.setTimeout(() => {
      setLingerCursor(null);
    }, 2500);
    return () => window.clearTimeout(timer);
  }, [cursor]);

  const activeCursor =
    cursor.state !== "idle"
      ? cursor
      : lingerCursor
      ? {
          ...lingerCursor,
          state: "idle" as CursorState,
          x: cursor.x ?? lingerCursor.x,
          y: cursor.y ?? lingerCursor.y,
          label: cursor.label ?? lingerCursor.label,
        }
      : cursor;

  const cfg = STATE_CONFIG[activeCursor.state] ?? STATE_CONFIG.idle;
  const x = activeCursor.x ?? 0;
  const y = activeCursor.y ?? 0;

  // Hide cursor cleanly when idle with no lingering coordinates/label
  if (!cfg.show && !activeCursor.label && x === 0 && y === 0) {
    return null;
  }

  const displayLabel = activeCursor.label?.trim() || cfg.badgeText;

  return (
    <div
      className="ai-cursor-wrap"
      data-cursor-state={activeCursor.state}
      style={{
        transform: `translate3d(${Math.round(x)}px, ${Math.round(y)}px, 0)`,
        opacity: activeCursor.state === "idle" ? 0.72 : 1,
      }}
    >
      <svg
        width="36"
        height="36"
        viewBox="0 0 36 36"
        style={{ overflow: "visible", display: "block" }}
      >
        {(activeCursor.state === "listening" ||
          activeCursor.state === "acting" ||
          activeCursor.state === "waiting_confirm") && (
          <circle
            cx="10"
            cy="10"
            r="11"
            fill="none"
            stroke={cfg.color}
            strokeWidth="1.75"
            className="cursor-pulse"
          />
        )}

        {activeCursor.state === "thinking" && (
          <g className="cursor-spin" style={{ transformOrigin: "10px 10px" }}>
            <circle
              cx="10"
              cy="10"
              r="11"
              fill="none"
              stroke={cfg.color}
              strokeWidth="2"
              strokeDasharray="16 14"
              strokeLinecap="round"
            />
          </g>
        )}

        {activeCursor.state === "paused_human" && (
          <circle
            cx="10"
            cy="10"
            r="10"
            fill="rgba(251, 146, 60, 0.16)"
            stroke={cfg.color}
            strokeWidth="2"
            strokeDasharray="4 3"
          />
        )}

        {/* Crisp pointer glyph anchored at (4, 4) */}
        <path
          d="M4 3 L4 22 L9.5 17 L14 25 L16.8 23.6 L12.3 15.6 L19 15.2 Z"
          fill={cfg.color}
          stroke="#0f172a"
          strokeWidth="1.6"
          strokeLinejoin="round"
          style={{
            filter: `drop-shadow(0 2px 6px ${cfg.glow})`,
          }}
        />
      </svg>

      {displayLabel && (
        <div
          className="ai-cursor-label"
          style={{
            borderColor: cfg.color,
            color: "#f8fafc",
          }}
        >
          {displayLabel}
        </div>
      )}
    </div>
  );
};
