import React, { useEffect, useRef, useState } from "react";
import { ShieldAlert, Check, X } from "lucide-react";
import {
  useOpenfallStore,
  type SafetyConfirmRequestPayload,
} from "./useOpenfallStore";

export interface ConfirmPillProps {
  request: SafetyConfirmRequestPayload;
}

export const ConfirmPill: React.FC<ConfirmPillProps> = ({ request }) => {
  const respondConfirm = useOpenfallStore((s) => s.respondConfirm);
  const setConfirmPillBounds = useOpenfallStore((s) => s.setConfirmPillBounds);
  const pillRef = useRef<HTMLDivElement | null>(null);
  const totalSec = Math.max(1, request.timeout_sec || 30);
  const [remainingSec, setRemainingSec] = useState<number>(totalSec);

  useEffect(() => {
    setRemainingSec(totalSec);
    const startedAt = Date.now();
    const timer = window.setInterval(() => {
      const elapsed = Math.floor((Date.now() - startedAt) / 1000);
      const next = Math.max(0, totalSec - elapsed);
      setRemainingSec(next);
      if (next === 0) {
        window.clearInterval(timer);
        void respondConfirm(request.confirm_id, false, "timeout");
      }
    }, 250);
    return () => {
      window.clearInterval(timer);
    };
  }, [request.confirm_id, totalSec, respondConfirm]);

  useEffect(() => {
    const publishBounds = () => {
      const el = pillRef.current;
      if (!el) return;
      const rect = el.getBoundingClientRect();
      void setConfirmPillBounds({
        x: Math.round(rect.left),
        y: Math.round(rect.top),
        w: Math.round(rect.width),
        h: Math.round(rect.height),
      }).catch(() => {});
    };

    publishBounds();
    const ro =
      typeof ResizeObserver !== "undefined"
        ? new ResizeObserver(() => publishBounds())
        : null;
    if (ro && pillRef.current) {
      ro.observe(pillRef.current);
    }
    window.addEventListener("resize", publishBounds);

    return () => {
      ro?.disconnect();
      window.removeEventListener("resize", publishBounds);
      void setConfirmPillBounds(null).catch(() => {});
    };
  }, [request.confirm_id, setConfirmPillBounds]);

  const pct = Math.max(0, Math.min(100, (remainingSec / totalSec) * 100));

  return (
    <div className="confirm-pill-anchor">
      <div
        ref={pillRef}
        className="confirm-pill"
        role="alertdialog"
        aria-modal="true"
        aria-label="Safety confirmation required"
      >
        <div className="confirm-pill-header">
          <span className="confirm-risk-badge">
            <ShieldAlert size={13} />
            {request.risk_category}
          </span>
          <span className="confirm-countdown">{remainingSec}s</span>
        </div>

        <div className="confirm-summary">{request.summary}</div>

        {request.command_preview && (
          <pre className="confirm-preview">{request.command_preview}</pre>
        )}

        <div className="confirm-progress-track">
          <div
            className="confirm-progress-fill"
            style={{ width: `${pct}%` }}
          />
        </div>

        <div className="confirm-actions">
          <button
            type="button"
            className="btn btn-danger"
            onClick={() =>
              void respondConfirm(request.confirm_id, false, "user_cancel")
            }
          >
            <X size={14} />
            Cancel
          </button>
          <button
            type="button"
            className="btn btn-success"
            onClick={() =>
              void respondConfirm(request.confirm_id, true, "user_approved")
            }
          >
            <Check size={14} />
            Allow Now
          </button>
        </div>
      </div>
    </div>
  );
};
