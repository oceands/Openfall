import React, { useCallback, useEffect, useRef, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import {
  AlertTriangle,
  Compass,
  Keyboard,
  Mic,
  MicOff,
  Send,
  Settings,
  Shield,
  Square,
  X,
} from "lucide-react";
import { VoiceWaveform } from "./VoiceWaveform";
import {
  micCapture,
  useOpenfallStore,
  type ExecutionMode,
} from "./useOpenfallStore";

const MODE_OPTIONS: Array<{ id: ExecutionMode; label: string }> = [
  { id: "dry_run", label: "Dry-run" },
  { id: "background", label: "Background" },
  { id: "drive", label: "Drive" },
  { id: "guide", label: "Guide" },
];

export const HudWindow: React.FC = () => {
  const connected = useOpenfallStore((s) => s.connected);
  const mode = useOpenfallStore((s) => s.mode);
  const driveOptIn = useOpenfallStore((s) => s.drive_opt_in);
  const provider = useOpenfallStore((s) => s.provider);
  const perceptionScope = useOpenfallStore((s) => s.perception_scope);
  const privacyLabel = useOpenfallStore((s) => s.privacy_label);
  const boundTarget = useOpenfallStore((s) => s.bound_target);
  const liveMode = useOpenfallStore((s) => s.live_mode);
  const statusState = useOpenfallStore((s) => s.status_state);
  const activeStep = useOpenfallStore((s) => s.active_step);
  const stepIndex = useOpenfallStore((s) => s.step_index);
  const stepTotal = useOpenfallStore((s) => s.step_total);
  const isAdminWarning = useOpenfallStore((s) => s.is_elevated_admin_warning);
  const voiceInputMode = useOpenfallStore((s) => s.voice_input_mode);
  const partialTranscript = useOpenfallStore((s) => s.partialTranscript);
  const transcriptEngine = useOpenfallStore((s) => s.transcriptEngine);
  const audioLevel = useOpenfallStore((s) => s.audioLevel);
  const vadActive = useOpenfallStore((s) => s.vadActive);
  const pttActive = useOpenfallStore((s) => s.pttActive);
  const micError = useOpenfallStore((s) => s.micError);
  const lastError = useOpenfallStore((s) => s.lastError);
  const lastReply = useOpenfallStore((s) => s.lastReply);

  const setMode = useOpenfallStore((s) => s.setMode);
  const sendUserText = useOpenfallStore((s) => s.sendUserText);
  const setVoiceState = useOpenfallStore((s) => s.setVoiceState);
  const setPttActive = useOpenfallStore((s) => s.setPttActive);
  const toggleVoiceInputMode = useOpenfallStore((s) => s.toggleVoiceInputMode);
  const triggerStop = useOpenfallStore((s) => s.triggerStop);
  const openWindow = useOpenfallStore((s) => s.openWindow);
  const clearError = useOpenfallStore((s) => s.clearError);
  const clearReply = useOpenfallStore((s) => s.clearReply);
  const setMicError = useOpenfallStore((s) => s.setMicError);

  const [textDraft, setTextDraft] = useState("");
  const [driveHint, setDriveHint] = useState<string | null>(null);
  const textInputRef = useRef<HTMLInputElement | null>(null);
  const pttPressTimeRef = useRef<number>(0);
  const pttLatchedRef = useRef<boolean>(false);
  const lastEscRef = useRef<number>(0);

  const startVoice = useCallback(async () => {
    setPttActive(true);
    const ok = await micCapture.start();
    if (!ok) {
      setPttActive(false);
      return;
    }
    await setVoiceState(liveMode ? "live_start" : "ptt_start").catch(() => {});
  }, [liveMode, setPttActive, setVoiceState]);

  const stopVoice = useCallback(async () => {
    setPttActive(false);
    pttLatchedRef.current = false;
    await micCapture.stop();
    await setVoiceState(liveMode ? "live_stop" : "ptt_stop").catch(() => {});
  }, [liveMode, setPttActive, setVoiceState]);

  // Keep Web Audio mic capture synchronized with global pttActive from Rust state_sync
  // as well as local HUD PTT button/hotkey transitions.
  useEffect(() => {
    let cancelled = false;
    if (pttActive) {
      if (!micCapture.isActive()) {
        void micCapture.start().then((ok) => {
          if (!ok && !cancelled) {
            setPttActive(false);
          }
        });
      }
    } else if (micCapture.isActive()) {
      void micCapture.stop();
    }
    return () => {
      cancelled = true;
    };
  }, [pttActive, setPttActive]);

  const toggleVoiceClick = useCallback(() => {
    if (useOpenfallStore.getState().pttActive) {
      void stopVoice();
    } else {
      pttLatchedRef.current = true;
      void startVoice();
    }
  }, [startVoice, stopVoice]);

  const handlePttShortcut = useCallback(
    (state: "Pressed" | "Released") => {
      if (state === "Pressed") {
        if (!useOpenfallStore.getState().pttActive) {
          pttPressTimeRef.current = Date.now();
          pttLatchedRef.current = false;
          void startVoice();
        } else {
          // Pressing again while latched stops voice capture
          pttLatchedRef.current = false;
          void stopVoice();
        }
      } else {
        const heldMs = Date.now() - pttPressTimeRef.current;
        if (!pttLatchedRef.current && heldMs >= 260) {
          void stopVoice();
        } else if (useOpenfallStore.getState().pttActive && heldMs < 260) {
          // Quick tap latches PTT on until next tap
          pttLatchedRef.current = true;
        }
      }
    },
    [startVoice, stopVoice]
  );

  // Local keyboard fallback for browser preview or focused HUD window.
  // In Tauri desktop builds, Rust handles global Ctrl+Space and Ctrl/Cmd+D
  // without hijacking macOS Cmd+Space Spotlight.
  useEffect(() => {
    const onKeyDown = (ev: KeyboardEvent) => {
      if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "d") {
        if (!isTauri()) {
          ev.preventDefault();
          toggleVoiceInputMode();
        }
        return;
      }
      if (ev.ctrlKey && ev.code === "Space" && !ev.repeat) {
        if (!isTauri()) {
          ev.preventDefault();
          handlePttShortcut("Pressed");
        }
        return;
      }
      if (ev.key === "Escape") {
        const now = Date.now();
        if (now - lastEscRef.current < 400) {
          lastEscRef.current = 0;
          void triggerStop("double_esc", true);
        } else {
          lastEscRef.current = now;
          void triggerStop("single_esc", false);
        }
      }
    };

    const onKeyUp = (ev: KeyboardEvent) => {
      if (
        !isTauri() &&
        ev.code === "Space" &&
        useOpenfallStore.getState().pttActive
      ) {
        ev.preventDefault();
        handlePttShortcut("Released");
      }
    };

    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
    };
  }, [handlePttShortcut, toggleVoiceInputMode, triggerStop]);

  useEffect(() => {
    if (voiceInputMode === "text") {
      textInputRef.current?.focus();
    }
  }, [voiceInputMode]);

  const handleModeSelect = (nextMode: ExecutionMode) => {
    if (nextMode === "drive" && !driveOptIn) {
      setDriveHint("Enable Drive mode opt-in in Settings first.");
      window.setTimeout(() => setDriveHint(null), 3500);
      return;
    }
    setDriveHint(null);
    void setMode(nextMode);
  };

  const handleSubmitText = (ev: React.FormEvent) => {
    ev.preventDefault();
    const trimmed = textDraft.trim();
    if (!trimmed) return;
    setTextDraft("");
    void sendUserText(trimmed);
  };

  const formattedPrivacy =
    perceptionScope === "private_app" && boundTarget?.app_name
      ? `Private: ${boundTarget.app_name} -> ${provider}`
      : privacyLabel ||
        `${perceptionScope === "private_app" ? "Private App" : "Screen"} -> ${provider}`;

  const stepLabel =
    activeStep ||
    (stepTotal && stepTotal > 0
      ? `Step ${Math.min((stepIndex ?? 0) + 1, stepTotal)}/${stepTotal}`
      : statusState && statusState !== "idle"
      ? statusState
      : "");

  return (
    <div className="hud-root">
      <div className="hud-bar">
        <div className="hud-row">
          <div
            className="hud-brand"
            data-tauri-drag-region=""
            title={connected ? "Brain connected" : "Waiting for Brain"}
          >
            <span className={`hud-dot ${connected ? "" : "offline"}`} />
          </div>

          <button
            type="button"
            className={`hud-ptt-btn ${pttActive ? "active" : ""}`}
            onClick={toggleVoiceClick}
            title="Push-to-talk (Ctrl+Space hold or tap)"
          >
            {pttActive ? <Mic size={14} /> : <MicOff size={14} />}
            <span>{pttActive ? "Listening" : "Ctrl+Space"}</span>
          </button>

          {voiceInputMode === "voice" ? (
            <div className="hud-input-wrap">
              <VoiceWaveform
                audioLevel={audioLevel}
                vadActive={vadActive}
                active={pttActive}
              />
              <div
                className={`hud-transcript ${
                  partialTranscript ? "" : "placeholder"
                }`}
                title={partialTranscript || "Ready for voice command"}
              >
                {partialTranscript || "Say a command or press Ctrl+D to type..."}
              </div>
              {transcriptEngine && (
                <span
                  style={{
                    fontSize: "10px",
                    color: "#64748b",
                    flexShrink: 0,
                  }}
                >
                  {transcriptEngine}
                </span>
              )}
            </div>
          ) : (
            <form className="hud-input-wrap" onSubmit={handleSubmitText}>
              <input
                ref={textInputRef}
                type="text"
                className="hud-text-input"
                value={textDraft}
                onChange={(e) => setTextDraft(e.target.value)}
                placeholder="Type an instruction (Enter to run, Ctrl+D for voice)..."
              />
              <button
                type="submit"
                className="hud-icon-btn"
                title="Send instruction"
                style={{ width: 24, height: 24 }}
              >
                <Send size={12} />
              </button>
            </form>
          )}

          <button
            type="button"
            className="hud-icon-btn"
            onClick={toggleVoiceInputMode}
            title="Switch Voice / Text input (Ctrl/Cmd+D)"
          >
            {voiceInputMode === "voice" ? (
              <Keyboard size={14} />
            ) : (
              <Mic size={14} />
            )}
          </button>

          <button
            type="button"
            className="hud-stop-btn"
            onClick={() => {
              if (pttActive) {
                void stopVoice();
              }
              void triggerStop("hud_stop", true);
            }}
            title="Stop active task (Double-Esc emergency stop)"
          >
            <Square size={11} fill="currentColor" />
            <span>Stop</span>
          </button>

          <button
            type="button"
            className="hud-icon-btn"
            onClick={() => void openWindow("settings")}
            title="Settings"
          >
            <Settings size={14} />
          </button>

          <button
            type="button"
            className="hud-icon-btn"
            onClick={() => void openWindow("onboarding")}
            title="Setup Wizard"
          >
            <Compass size={14} />
          </button>
        </div>

        <div className="hud-meta-row">
          <div className="mode-pills" role="group" aria-label="Execution Mode">
            {MODE_OPTIONS.map((opt) => {
              const isActive = mode === opt.id;
              const isLocked = opt.id === "drive" && !driveOptIn;
              return (
                <button
                  key={opt.id}
                  type="button"
                  className={`mode-pill-btn ${
                    isActive ? `active ${opt.id}` : ""
                  } ${isLocked ? "locked" : ""}`}
                  onClick={() => handleModeSelect(opt.id)}
                  title={
                    isLocked
                      ? "Drive requires explicit opt-in in Settings"
                      : `Switch to ${opt.label} mode`
                  }
                >
                  {opt.label}
                </button>
              );
            })}
          </div>

          <div className="hud-badges">
            {stepLabel && (
              <span className="badge-chip step" title={stepLabel}>
                {stepLabel}
              </span>
            )}

            {isAdminWarning && (
              <span
                className="badge-chip admin-warn"
                title="Foreground window is elevated/Admin; UI automation may be blocked by OS UIPI"
              >
                <AlertTriangle size={11} />
                Admin Window
              </span>
            )}

            <span className="badge-chip privacy" title={formattedPrivacy}>
              <Shield size={11} />
              {formattedPrivacy}
            </span>
          </div>
        </div>
      </div>

      {(driveHint || micError || lastError || lastReply) && (
        <div
          className={`hud-toast ${
            driveHint || micError || lastError ? "" : "info"
          }`}
          role="status"
        >
          <span>
            {driveHint ||
              micError ||
              (lastError
                ? `${lastError.code}: ${lastError.message}`
                : lastReply)}
          </span>
          <button
            type="button"
            className="hud-icon-btn"
            style={{ width: 20, height: 20 }}
            onClick={() => {
              setDriveHint(null);
              setMicError(null);
              clearError();
              clearReply();
            }}
            aria-label="Dismiss alert"
          >
            <X size={11} />
          </button>
        </div>
      )}
    </div>
  );
};
