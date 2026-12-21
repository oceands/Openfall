import React, { useEffect, useRef, useState } from "react";
import { AiCursor } from "./AiCursor";
import { ConfirmPill } from "./ConfirmPill";
import { GuideCanvas } from "./GuideCanvas";
import { useOpenfallStore } from "./useOpenfallStore";

export const OverlayWindow: React.FC = () => {
  const cursor = useOpenfallStore((s) => s.cursor);
  const status = useOpenfallStore((s) => s.status_state);
  const taskId = useOpenfallStore((s) => s.active_task_id);
  const telemetry = useOpenfallStore((s) => s.lastTelemetry);
  const error = useOpenfallStore((s) => s.lastError);
  const ready = useOpenfallStore((s) => s.connected && s.onboarding_completed);
  const [feedback, setFeedback] = useState<"done" | "error" | null>(null);
  const lastFeedbackRef = useRef<string | object | null>(null);
  const feedbackTimerRef = useRef<number>(0);
  const annotations = useOpenfallStore((s) => s.annotations);
  const confirmRequest = useOpenfallStore((s) => s.confirmRequest);
  const mode = useOpenfallStore((s) => s.mode);
  const perceptionScope = useOpenfallStore((s) => s.perception_scope);
  const a11yElements = useOpenfallStore((s) => s.a11y_elements ?? []);
  const triggerStop = useOpenfallStore((s) => s.triggerStop);
  const lastEscRef = useRef<number>(0);

  useEffect(() => {
    const result = error ? { key: error, state: "error" as const } :
      status === "idle" && taskId && telemetry?.task_id === taskId
        ? { key: telemetry.turn_id, state: "done" as const } : null;
    if (!result) {
      if (cursor.state === "thinking" || cursor.state === "listening") {
        window.clearTimeout(feedbackTimerRef.current);
        setFeedback(null);
      }
      return;
    }
    if (lastFeedbackRef.current === result.key) return;
    lastFeedbackRef.current = result.key;
    window.clearTimeout(feedbackTimerRef.current);
    setFeedback(result.state);
    feedbackTimerRef.current = window.setTimeout(() => setFeedback(null), 1600);
  }, [error, status, taskId, telemetry, cursor.state]);
  useEffect(() => () => window.clearTimeout(feedbackTimerRef.current), []);

  useEffect(() => {
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key !== "Escape") return;
      const now = Date.now();
      if (now - lastEscRef.current < 400) {
        lastEscRef.current = 0;
        void triggerStop("double_esc", true);
      } else {
        lastEscRef.current = now;
        void triggerStop("single_esc", false);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [triggerStop]);

  const showTagBadges =
    (mode === "guide" || perceptionScope === "private_app") &&
    a11yElements.length > 0;

  const annotatedTags = new Set(
    annotations
      .map((a) => a.target_tag)
      .filter((tag): tag is string => Boolean(tag))
  );

  const visibleTags = showTagBadges
    ? a11yElements
        .filter((el) => !el.is_password)
        .filter((el) =>
          mode === "guide" && annotatedTags.size > 0
            ? annotatedTags.has(el.tag)
            : true
        )
        .slice(0, 40)
    : [];

  return (
    <div className="overlay-root" aria-hidden={confirmRequest ? "false" : "true"}>
      <GuideCanvas annotations={annotations} a11yElements={a11yElements} />

      {visibleTags.map((el) => (
        <div
          key={el.tag}
          className="a11y-tag-badge"
          style={{
            left: `${Math.max(2, Math.round(el.bounds.x))}px`,
            top: `${Math.max(2, Math.round(el.bounds.y - 16))}px`,
          }}
        >
          {el.tag}
        </div>
      ))}

      <AiCursor cursor={cursor} feedback={feedback} showIdle={false} />

      {confirmRequest && <ConfirmPill request={confirmRequest} />}
    </div>
  );
};
