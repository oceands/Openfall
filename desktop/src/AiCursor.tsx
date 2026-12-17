import React, { useEffect, useRef, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { cursorPosition, getCurrentWindow } from "@tauri-apps/api/window";
import type { CursorState, CursorStatePayload, Point } from "./useOpenfallStore";

export type CursorVisualState = CursorState | "done" | "error";

const STATE_LABELS: Record<CursorVisualState, string> = {
  idle: "",
  listening: "Listening",
  thinking: "Thinking",
  acting: "Working",
  guiding: "Guiding",
  waiting_confirm: "Needs approval",
  paused_human: "You're in control",
  done: "Done",
  error: "Needs attention",
};

export const CursorGlyph: React.FC<{ state: CursorVisualState }> = ({ state }) => (
  <svg className="cursor-glyph" width="40" height="40" viewBox="-4 -4 40 40" aria-hidden="true">
    {(state === "listening" || state === "acting" || state === "done") && (
      <g className="cursor-rings" fill="none" stroke="currentColor" strokeWidth="1.1">
        <circle className="cursor-ring" cx="3" cy="3" r="8" />
        <circle className="cursor-ring second" cx="3" cy="3" r="8" />
      </g>
    )}
    {state === "thinking" && <circle className="cursor-orbit" cx="3" cy="3" r="9" stroke="currentColor" fill="none" strokeWidth="1.3" strokeDasharray="21 36" strokeLinecap="round" />}
    {state === "guiding" && <path d="M-2 5V-2H5M9-2h7v7M-2 9v7h7" className="cursor-target" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />}
    <g className="cursor-body">
      <path d="M3 3 28 14 17 17 11 28Z" className="cursor-outline" fill="currentColor" stroke="#000F12" strokeWidth="1.15" strokeLinejoin="round" />
      <path d="M5.5 6 23 13.7 14 15 10.8 22Z" fill="#fff" opacity=".22" />
      {state === "done" && <g className="cursor-symbol"><circle cx="24" cy="24" r="7" fill="#000F12" stroke="currentColor" strokeWidth="1"/><path d="m20.7 24 2.2 2.2 4.3-4.8" stroke="currentColor" strokeWidth="1.4" fill="none" strokeLinecap="round" strokeLinejoin="round"/></g>}
      {(state === "paused_human" || state === "waiting_confirm") && <g className="cursor-symbol"><circle cx="24" cy="24" r="7" fill="#000F12" stroke="currentColor" strokeWidth="1"/><path d="M22 21v6m4-6v6" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round"/></g>}
      {state === "error" && <g className="cursor-symbol"><circle cx="24" cy="24" r="7" fill="#000F12" stroke="currentColor" strokeWidth="1"/><path d="M24 20.5v4m0 2.5v.2" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round"/></g>}
    </g>
  </svg>
);

interface AiCursorProps {
  cursor: CursorStatePayload;
  feedback?: "done" | "error" | null;
  showIdle?: boolean;
}

export const AiCursor: React.FC<AiCursorProps> = ({ cursor, feedback, showIdle = true }) => {
  const [pointer, setPointer] = useState<Point | null>(null);
  const lastTarget = useRef<Point | null>(null);
  const explicitTarget = cursor.x != null && cursor.y != null &&
    ["acting", "guiding", "waiting_confirm", "paused_human"].includes(cursor.state);
  if (explicitTarget) lastTarget.current = { x: cursor.x!, y: cursor.y! };
  else if (cursor.state === "listening" || cursor.state === "thinking") lastTarget.current = null;
  const state = feedback ?? cursor.state;
  const target = feedback && lastTarget.current ? lastTarget.current : explicitTarget ? lastTarget.current : null;
  const followsPointer = target === null && (state !== "idle" || showIdle);

  useEffect(() => {
    if (!followsPointer) return;
    let stopped = false;
    let timeout = 0;
    const update = (x: number, y: number) => setPointer((prev) => prev?.x === x && prev?.y === y ? prev : { x, y });
    if (!isTauri()) {
      const onMove = (event: MouseEvent) => update(event.clientX, event.clientY);
      window.addEventListener("mousemove", onMove);
      return () => window.removeEventListener("mousemove", onMove);
    }
    const win = getCurrentWindow();
    let origin: Point = { x: 0, y: 0 };
    let scale = 1;
    let geometryTime = 0;
    const sample = async () => {
      try {
        if (Date.now() - geometryTime >= 1000) {
          [origin, scale] = await Promise.all([win.innerPosition(), win.scaleFactor()]);
          geometryTime = Date.now();
        }
        const position = await cursorPosition();
        if (!stopped) update(Math.round((position.x - origin.x) / scale), Math.round((position.y - origin.y) / scale));
      } catch {
        if (!stopped) setPointer(null);
      } finally {
        if (!stopped) timeout = window.setTimeout(sample, 65);
      }
    };
    void sample();
    return () => { stopped = true; window.clearTimeout(timeout); };
  }, [followsPointer]);

  if (state === "idle" && !showIdle) return null;
  const position = target ?? pointer;
  if (!position || position.x < 0 || position.y < 0 || position.x >= window.innerWidth || position.y >= window.innerHeight) return null;
  const label = feedback ? STATE_LABELS[feedback] : cursor.label?.trim() || STATE_LABELS[state];
  const x = target ? position.x - 7 : Math.min(position.x + 15, window.innerWidth - 40);
  const y = target ? position.y - 7 : Math.min(position.y + 15, window.innerHeight - 40);
  const motionKey = state === "acting" ? `${state}-${target?.x}-${target?.y}-${label}` : state;
  return (
    <div className="ai-cursor-wrap" data-cursor-state={state} data-following={followsPointer}
      style={{ transform: `translate3d(${Math.round(x)}px, ${Math.round(y)}px, 0)` }}>
      <CursorGlyph key={motionKey} state={state} />
      {label && state !== "idle" && <div className="ai-cursor-label" style={position.x > window.innerWidth - 240 ? { position: "absolute", right: "100%", width: "max-content" } : undefined}>{label}</div>}
    </div>
  );
};
