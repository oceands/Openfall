import React from "react";
import type {
  A11yElement,
  Bounds,
  GuideAnnotation,
  Point,
} from "./useOpenfallStore";

export interface GuideCanvasProps {
  annotations: GuideAnnotation[];
  a11yElements?: A11yElement[];
}

function resolveBounds(
  ann: GuideAnnotation,
  a11yElements?: A11yElement[]
): Bounds | undefined {
  if (ann.bounds) {
    return ann.bounds;
  }
  if (ann.target_tag && a11yElements) {
    const found = a11yElements.find(
      (el) => el.tag === ann.target_tag && !el.is_password
    );
    return found?.bounds;
  }
  return undefined;
}

function defaultFallbackBounds(): Bounds {
  const vw = typeof window !== "undefined" ? window.innerWidth : 1280;
  const vh = typeof window !== "undefined" ? window.innerHeight : 720;
  return {
    x: Math.round(vw * 0.42),
    y: Math.round(vh * 0.34),
    w: 220,
    h: 64,
  };
}

function centerOfBounds(b: Bounds): Point {
  return {
    x: b.x + b.w / 2,
    y: b.y + b.h / 2,
  };
}

export const GuideCanvas: React.FC<GuideCanvasProps> = ({
  annotations,
  a11yElements,
}) => {
  if (annotations.length === 0) {
    return null;
  }

  const answerCards: Array<{ ann: GuideAnnotation; x: number; y: number }> = [];
  const arrowColors: string[] = [];
  for (const ann of annotations) {
    if (ann.kind === "arrow") {
      const c = ann.color || "#B6FF2E";
      if (!arrowColors.includes(c)) {
        arrowColors.push(c);
      }
    }
  }

  return (
    <>
      <svg
        aria-label="Openfall Guide Annotations"
        style={{
          position: "fixed",
          inset: 0,
          width: "100vw",
          height: "100vh",
          pointerEvents: "none",
          zIndex: 15,
        }}
      >
        <defs>
          {arrowColors.map((arrowColor, idx) => (
            <marker
              key={arrowColor}
              id={`openfall-guide-arrow-${idx}`}
              markerWidth="10"
              markerHeight="10"
              refX="8"
              refY="5"
              orient="auto"
            >
              <path d="M0,1 L9,5 L0,9 Z" fill={arrowColor} />
            </marker>
          ))}
        </defs>

        {annotations.map((ann) => {
          const color = ann.color || "#B6FF2E";
          const rawBounds = resolveBounds(ann, a11yElements);
          const bounds =
            rawBounds ??
            (ann.kind === "highlight" ||
            ann.kind === "circle" ||
            (ann.kind === "arrow" && !ann.to)
              ? defaultFallbackBounds()
              : undefined);

          if (ann.kind === "answer_card") {
            const x = bounds
              ? Math.max(16, Math.min(window.innerWidth - 360, bounds.x))
              : ann.from
              ? ann.from.x
              : Math.max(20, window.innerWidth - 370);
            const y = bounds
              ? Math.max(16, bounds.y)
              : ann.from
              ? ann.from.y
              : 136;
            answerCards.push({ ann, x, y });
            return null;
          }

          if (ann.kind === "highlight" && bounds) {
            return (
              <g key={ann.id}>
                <rect
                  x={bounds.x}
                  y={bounds.y}
                  width={Math.max(4, bounds.w)}
                  height={Math.max(4, bounds.h)}
                  rx="8"
                  fill="rgba(182, 255, 46, 0.16)"
                  stroke={color}
                  strokeWidth="2.5"
                />
                {ann.text && (
                  <text
                    x={bounds.x}
                    y={Math.max(16, bounds.y - 8)}
                    fill="#E2E8F0"
                    fontSize="12"
                    fontWeight="500"
                    style={{
                      paintOrder: "stroke",
                      stroke: "#000F12",
                      strokeWidth: "4px",
                    }}
                  >
                    {ann.text}
                  </text>
                )}
              </g>
            );
          }

          if (ann.kind === "circle" && bounds) {
            const c = centerOfBounds(bounds);
            const rx = Math.max(16, bounds.w / 2 + 8);
            const ry = Math.max(16, bounds.h / 2 + 8);
            return (
              <g key={ann.id}>
                <ellipse
                  cx={c.x}
                  cy={c.y}
                  rx={rx}
                  ry={ry}
                  fill="rgba(182, 255, 46, 0.10)"
                  stroke={ann.color || "#B6FF2E"}
                  strokeWidth="2.5"
                />
                {ann.text && (
                  <text
                    x={c.x}
                    y={Math.max(18, c.y - ry - 8)}
                    textAnchor="middle"
                    fill="#E2E8F0"
                    fontSize="12"
                    fontWeight="500"
                    style={{
                      paintOrder: "stroke",
                      stroke: "#000F12",
                      strokeWidth: "4px",
                    }}
                  >
                    {ann.text}
                  </text>
                )}
              </g>
            );
          }

          if (ann.kind === "arrow") {
            const target = ann.to ?? (bounds ? centerOfBounds(bounds) : undefined);
            if (!target) return null;
            const origin = ann.from ?? {
              x: Math.max(24, target.x - 95),
              y: Math.max(24, target.y - 75),
            };
            const midX = (origin.x + target.x) / 2;
            const ctrlY = Math.min(origin.y, target.y) - 24;
            const markerIdx = Math.max(0, arrowColors.indexOf(color));
            return (
              <g key={ann.id}>
                <path
                  d={`M ${origin.x} ${origin.y} Q ${midX} ${ctrlY} ${target.x} ${target.y}`}
                  fill="none"
                  stroke={color}
                  strokeWidth="3"
                  strokeLinecap="round"
                  markerEnd={`url(#openfall-guide-arrow-${markerIdx})`}
                />
                {ann.text && (
                  <text
                    x={origin.x}
                    y={Math.max(18, origin.y - 10)}
                    fill="#E2E8F0"
                    fontSize="12"
                    fontWeight="500"
                    style={{
                      paintOrder: "stroke",
                      stroke: "#000F12",
                      strokeWidth: "4px",
                    }}
                  >
                    {ann.text}
                  </text>
                )}
              </g>
            );
          }

          return null;
        })}
      </svg>

      {answerCards.map(({ ann, x, y }) => (
        <div
          key={ann.id}
          className="guide-answer-card"
          style={{
            left: `${Math.round(x)}px`,
            top: `${Math.round(y)}px`,
            borderColor: ann.color || "rgba(182, 255, 46, 0.6)",
          }}
        >
          <div>{ann.text ?? ""}</div>
          <div className="guide-answer-card-hint">Press Esc to dismiss</div>
        </div>
      ))}
    </>
  );
};
