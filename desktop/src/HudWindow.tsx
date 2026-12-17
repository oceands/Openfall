import React, { useCallback, useEffect, useRef, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import {
  AlertTriangle,
  Check,
  ChevronDown,
  Circle,
  Compass,
  LockKeyhole,
  Minus,
  Pause,
  Keyboard,
  Mic,
  Send,
  Settings,
  Shield,
  Square,
  X,
} from "lucide-react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { BrandMark } from "./BrandMark";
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
  const cursor = useOpenfallStore((s) => s.cursor);
  const activity = useOpenfallStore((s) => s.activity);
  const activityTitle = useOpenfallStore((s) => s.activityTitle);
  const confirmRequest = useOpenfallStore((s) => s.confirmRequest);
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
  const activityScrollRef = useRef<HTMLDivElement | null>(null);
  const followActivityRef = useRef(true);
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

  useEffect(() => {
    followActivityRef.current = true;
  }, [activityTitle]);
  useEffect(() => {
    const card = activityScrollRef.current;
    if (card && followActivityRef.current) card.scrollTop = card.scrollHeight;
  }, [activity, lastReply, activityTitle]);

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

  const MODE_DESCRIPTIONS: Record<ExecutionMode, string> = {
    dry_run: "Previews actions without changing anything.",
    background: "Works inside your apps. Your pointer stays put.",
    drive: "Controls your pointer. Move it to take over.",
    guide: "Shows you where to go without taking action.",
  };
  const busy = pttActive || confirmRequest !== null ||
    ["listening", "thinking", "acting", "guiding", "waiting_confirm"].includes(cursor.state) ||
    (!isTauri() && statusState === "thinking");
  const status = !connected ? "Connecting" : lastError ? "Needs attention" :
    pttActive || cursor.state === "listening" ? "Listening" :
    cursor.state === "paused_human" ? "Paused" : confirmRequest || cursor.state === "waiting_confirm" ? "Needs approval" :
    cursor.state === "thinking" ? "Thinking" : busy ? "Working" : "Ready";
  const warning = driveHint || micError || (lastError ? lastError.message : null);
  const title = activityTitle || (busy ? partialTranscript || activeStep || "Working on your request" : "");

  const handleStop = () => {
    if (pttActive) void stopVoice();
    void triggerStop("hud_stop", true);
  };

  return (
    <main className="assistant-window" aria-label="Openfall assistant">
      <header className="assistant-header">
        <div className="assistant-brand" data-tauri-drag-region="">
          <BrandMark size={30} />
        </div>
        <div className="assistant-controls">
          <span className="connection-status" data-status={status} role="status">
            <span className="status-dot" />{status}
          </span>
          <button type="button" className="icon-button" aria-label="Settings" title="Settings"
            onClick={() => void openWindow("settings")}><Settings size={17} /></button>
          <button type="button" className="icon-button" aria-label="Hide assistant" title="Hide to tray"
            onClick={() => { if (isTauri()) void getCurrentWindow().hide(); }}><Minus size={17} /></button>
        </div>
      </header>

      <section className={`command-box ${pttActive ? "recording" : ""}`} aria-label="Ask Openfall">
        <button type="button" className="command-mic" aria-label={pttActive ? "Stop listening" : "Start listening"}
          aria-pressed={pttActive} onClick={toggleVoiceClick} title="Push-to-talk (Ctrl+Space)">
          {pttActive ? <Square size={15} fill="currentColor" /> : <Mic size={19} />}
        </button>
        {voiceInputMode === "voice" ? (
          <div className="command-voice">
            <button className="command-placeholder" type="button" onClick={toggleVoiceInputMode}
              title="Switch to text input (Ctrl+D)">{pttActive ? "Listening..." : "Ask Openfall anything"}</button>
            {pttActive && <VoiceWaveform audioLevel={audioLevel} vadActive={vadActive} active />}
            {!pttActive && <kbd>Ctrl Space</kbd>}
          </div>
        ) : (
          <form className="command-form" onSubmit={handleSubmitText}>
            <input ref={textInputRef} value={textDraft} onChange={(e) => setTextDraft(e.target.value)}
              placeholder="Ask anything..." aria-label="Type an instruction" />
            <button type="submit" className="icon-button" aria-label="Send instruction" disabled={!textDraft.trim()}>
              <Send size={16} />
            </button>
          </form>
        )}
        <button type="button" className="icon-button input-switch" aria-label={voiceInputMode === "voice" ? "Switch to text input" : "Switch to voice input"}
          title="Switch voice/text (Ctrl+D)" onClick={toggleVoiceInputMode}>
          {voiceInputMode === "voice" ? <Keyboard size={16} /> : <Mic size={16} />}
        </button>
      </section>
      {(pttActive || (partialTranscript && cursor.state === "listening")) && (
        <div className="voice-caption" title={transcriptEngine || undefined}>{partialTranscript || "Speak your request"}</div>
      )}
      <section className="mode-section" aria-label="Execution mode">
        <div className="mode-pills" role="group" aria-label="Execution mode">
          {MODE_OPTIONS.map((opt) => (
            <button key={opt.id} type="button" className={`mode-pill-btn ${mode === opt.id ? "active" : ""}`}
              aria-pressed={mode === opt.id} onClick={() => handleModeSelect(opt.id)}
              title={opt.id === "drive" && !driveOptIn ? "Drive requires opt-in in Settings" : MODE_DESCRIPTIONS[opt.id]}>
              {opt.label}{opt.id === "drive" && !driveOptIn && <LockKeyhole size={10} />}
            </button>
          ))}
        </div>
        <p>{MODE_DESCRIPTIONS[mode]}</p>
      </section>
      <div className="assistant-divider" />
      <section className="activity-section" aria-label="Task activity">
        <div className="section-heading"><span>Activity</span>
          <button type="button" className="stop-button" onClick={handleStop} title="Emergency stop (Esc twice)">
            <Square size={10} fill="currentColor" /> Stop
          </button>
        </div>
        <div className="activity-card" aria-live="polite" ref={activityScrollRef}
          onScroll={(event) => {
            const card = event.currentTarget;
            followActivityRef.current = card.scrollHeight - card.scrollTop - card.clientHeight < 24;
          }}>
          {title || activity.length || lastReply ? <>
            <div className="activity-title"><strong>{title || "Current task"}</strong>
              {busy && <span className="working-dot" aria-label="In progress" />}
            </div>
            {activity.length > 0 && <ol className="activity-list">
              {activity.map((step) => (
                <li key={step.action_id} data-phase={step.phase} data-result={step.human_takeover || (step.phase === "started" && !busy) ? "paused" : step.ok === false ? "error" : step.ok ? "ok" : "pending"}>
                  <span className="activity-marker">{step.human_takeover || (step.phase === "started" && !busy) ? <Pause size={12} /> : step.phase === "started" ? <Circle size={14} /> : step.ok === false ? <X size={13} /> : <Check size={13} />}</span>
                  <span className="activity-label">{step.label.replace(/([a-z])([A-Z])/g, "$1 $2")}{step.phase === "finished" && step.ok && !step.executed && <small> &middot; Simulated</small>}</span>
                  {step.duration_ms != null && <span className="activity-time">{step.duration_ms < 1000 ? `${Math.round(step.duration_ms)} ms` : `${(step.duration_ms / 1000).toFixed(1)} s`}</span>}
                </li>
              ))}
            </ol>}
            {busy && activity.length === 0 && <p className="activity-message">{status === "Needs approval" ? "Waiting for your approval" : status === "Listening" ? "Listening for your request..." : "Preparing your request..."}</p>}
            {lastReply && <div className="activity-reply">{lastReply}</div>}
            {!busy && !lastReply && activeStep && activeStep !== title && <div className="activity-reply">{activeStep}</div>}
          </> : <div className="activity-empty">
            <div className="empty-mark"><BrandMark size={38} wordmark={false} /></div>
            <strong>Ready when you are.</strong>
            <span>Speak or type a request to get started.</span>
          </div>}
        </div>
        {(warning || isAdminWarning) && <div className="assistant-warning" role="alert">
          <AlertTriangle size={15} /><span>{warning || "Elevated app detected. Automation may be restricted."}</span>
          {warning && <button type="button" className="icon-button" aria-label="Dismiss message" onClick={() => {
            setDriveHint(null); setMicError(null); clearError(); clearReply();
          }}><X size={14} /></button>}
        </div>}
      </section>
      <footer className="assistant-footer">
        <button type="button" className="privacy-link" title={formattedPrivacy} onClick={() => void openWindow("settings")}>
          <Shield size={14} /><span>{perceptionScope === "private_app" ? boundTarget?.app_name || "Private app" : "Screen access"} &middot; {provider}</span><ChevronDown size={12} />
        </button>
        <button className="icon-button" type="button" title="Setup" aria-label="Setup" onClick={() => void openWindow("onboarding")}><Compass size={15} /></button>
      </footer>
    </main>
  );
};
