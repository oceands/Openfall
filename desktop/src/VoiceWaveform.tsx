import React from "react";

export interface VoiceWaveformProps {
  audioLevel: number;
  vadActive: boolean;
  active?: boolean;
  barCount?: number;
}

const BAR_WEIGHTS = [0.42, 0.72, 1.0, 0.85, 0.56, 0.92, 0.65];

export const VoiceWaveform: React.FC<VoiceWaveformProps> = ({
  audioLevel,
  vadActive,
  active = false,
  barCount = 7,
}) => {
  const clampedLevel = Math.max(0, Math.min(1, audioLevel));
  const weights = BAR_WEIGHTS.slice(0, barCount);

  return (
    <div
      aria-label="Voice audio level waveform"
      data-vad-active={vadActive ? "true" : "false"}
      style={{
        display: "inline-flex",
        alignItems: "center",
        gap: "2.5px",
        height: "20px",
        padding: "0 2px",
        flexShrink: 0,
      }}
    >
      {weights.map((weight, idx) => {
        const dynamicHeight = active
          ? Math.max(4, Math.round(4 + clampedLevel * 16 * weight))
          : Math.max(3, Math.round(3 + clampedLevel * 10 * weight));
        const color = vadActive
          ? "#34d399"
          : active
          ? "#38bdf8"
          : "rgba(148, 163, 184, 0.45)";

        return (
          <span
            key={idx}
            style={{
              width: "2.5px",
              height: `${dynamicHeight}px`,
              borderRadius: "999px",
              background: color,
              boxShadow: vadActive ? "0 0 6px rgba(52, 211, 153, 0.65)" : "none",
              transition: "height 75ms ease-out, background-color 150ms ease",
            }}
          />
        );
      })}
    </div>
  );
};
