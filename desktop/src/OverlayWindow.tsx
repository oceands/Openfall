import React, { useEffect, useRef } from "react";
import { AiCursor } from "./AiCursor";
import { ConfirmPill } from "./ConfirmPill";
import { GuideCanvas } from "./GuideCanvas";
import { useOpenfallStore } from "./useOpenfallStore";

export const OverlayWindow: React.FC = () => {
  const cursor = useOpenfallStore((s) => s.cursor);
  const annotations = useOpenfallStore((s) => s.annotations);
  const confirmRequest = useOpenfallStore((s) => s.confirmRequest);
  const mode = useOpenfallStore((s) => s.mode);
  const perceptionScope = useOpenfallStore((s) => s.perception_scope);
  const a11yElements = useOpenfallStore((s) => s.a11y_elements ?? []);
  const triggerStop = useOpenfallStore((s) => s.triggerStop);
  const lastEscRef = useRef<number>(0);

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

      <AiCursor cursor={cursor} />

      {confirmRequest && <ConfirmPill request={confirmRequest} />}
    </div>
  );
};
