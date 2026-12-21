import React, { useCallback, useEffect, useRef, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import {
  Mic,
  Send,
  SlidersHorizontal,
  Square,
  X,
} from "lucide-react";
import { currentMonitor, getCurrentWindow, LogicalSize, PhysicalPosition } from "@tauri-apps/api/window";
import { BrandMark } from "./BrandMark";
import { VoiceWaveform } from "./VoiceWaveform";
import { SettingsWindow } from "./SettingsWindow";
import { ConnectionPanel, providerName } from "./ConnectionPanel";
import {
  micCapture,
  shortcutLabel,
  useOpenfallStore,
} from "./useOpenfallStore";

export const HudWindow: React.FC = () => {
  const connected = useOpenfallStore((s) => s.connected);
  const mode = useOpenfallStore((s) => s.mode);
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
  const audioLevel = useOpenfallStore((s) => s.audioLevel);
  const vadActive = useOpenfallStore((s) => s.vadActive);
  const pttActive = useOpenfallStore((s) => s.pttActive);
  const micError = useOpenfallStore((s) => s.micError);
  const lastError = useOpenfallStore((s) => s.lastError);
  const lastReply = useOpenfallStore((s) => s.lastReply);
  const settingsRequest = useOpenfallStore((s) => s.settingsRequest);
  const preferences = useOpenfallStore((s) => s.preferences);
  const provider = useOpenfallStore((s) => s.provider);
  const availableUpdate=useOpenfallStore(s=>s.available_update);
  const openUpdateRelease=useOpenfallStore(s=>s.openUpdateRelease);

  const sendUserText = useOpenfallStore((s) => s.sendUserText);
  const resumeTask = useOpenfallStore((s) => s.resumeTask);
  const setVoiceState = useOpenfallStore((s) => s.setVoiceState);
  const setPttActive = useOpenfallStore((s) => s.setPttActive);
  const toggleVoiceInputMode = useOpenfallStore((s) => s.toggleVoiceInputMode);
  const triggerStop = useOpenfallStore((s) => s.triggerStop);
  const openWindow = useOpenfallStore((s) => s.openWindow);
  const clearError = useOpenfallStore((s) => s.clearError);
  const clearReply = useOpenfallStore((s) => s.clearReply);
  const setMicError = useOpenfallStore((s) => s.setMicError);

  const [textDraft, setTextDraft] = useState("");
  const [expanded, setExpanded] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsHeight, setSettingsHeight] = useState(379);
  const [hovered, setHovered] = useState(false);
  const [settingsFocused, setSettingsFocused] = useState(false);
  const [connectChoice, setConnectChoice] = useState<string | null>(null);
  const [pendingRequest, setPendingRequest] = useState("");
  const [connectionReady, setConnectionReady] = useState(false);
  const [resumeError, setResumeError] = useState("");
  const [dismissedUpdate,setDismissedUpdate]=useState<string|null>(null);
  const [responseHeight, setResponseHeight] = useState(130);
  const textInputRef = useRef<HTMLInputElement | null>(null);
  const responseRef = useRef<HTMLDivElement | null>(null);
  const pttPressTimeRef = useRef<number>(0);
  const pttLatchedRef = useRef<boolean>(false);
  const lastEscRef = useRef<number>(0);

  const startVoice = useCallback(async () => {
    if (!useOpenfallStore.getState().preferences.voice_enabled) return;
    setConnectChoice(null); setConnectionReady(false);
    try { await setVoiceState(liveMode ? "live_start" : "ptt_start"); setPttActive(true); }
    catch (error) { setPttActive(false); await micCapture.stop(); setMicError(String(error)); }
  }, [liveMode, setPttActive, setVoiceState, setMicError]);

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
            void triggerStop("user_cancel", true).catch(() => {});
          }
        });
      }
    } else if (micCapture.isActive()) {
      void micCapture.stop();
    }
    return () => {
      cancelled = true;
    };
  }, [pttActive, setPttActive, triggerStop]);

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

  const handleSubmitText = (ev: React.FormEvent) => {
    ev.preventDefault();
    const trimmed = textDraft.trim();
    if (!trimmed) return;
    setTextDraft("");
    setSettingsOpen(false);
    setConnectChoice(null); setConnectionReady(false); setResumeError("");
    setExpanded(true);
    void sendUserText(trimmed);
  };

  const paused = cursor.state === "paused_human" || statusState === "paused_human";
  const busy = !paused && (pttActive || confirmRequest !== null ||
    ["listening", "thinking", "acting", "guiding", "waiting_confirm"].includes(cursor.state) ||
    ["thinking", "running", "waiting_confirm"].includes(statusState));
  const status = !connected ? "Connecting" : lastError ? "Needs attention" :
    pttActive || cursor.state === "listening" ? "Listening" :
    cursor.state === "paused_human" ? "Paused" : confirmRequest || cursor.state === "waiting_confirm" ? "Needs approval" :
    cursor.state === "thinking" ? "Thinking" : busy ? "Working" : "Ready";
  const warning = micError || lastError?.message || (isAdminWarning ? "The target app requires elevated permissions." : null);
  const needsAI = lastError?.code === "ai_required" && (provider === "demo" || provider === "none");
  const reply = lastReply || warning || (busy ? activeStep || "Working on your request…" : "");
  useEffect(() => { if (busy && !pttActive) { setExpanded(true); setSettingsOpen(false); } }, [busy, pttActive]);
  useEffect(() => {
    if (settingsRequest > 0) { setSettingsHeight(379); setSettingsOpen(true); }
  }, [settingsRequest]);
  const showPause = paused && !settingsOpen && !connectChoice;
  const updateNotice = preferences.auto_updates && !busy && !connectChoice && !!availableUpdate?.update_available && availableUpdate.latest_version!==dismissedUpdate;
  const showResponse = !settingsOpen && !showPause && !pttActive && (Boolean(updateNotice)||Boolean(connectChoice) || Boolean(reply) && (expanded || busy || Boolean(warning) || Boolean(lastReply)));
  const panelOpen = settingsOpen || showResponse;
  const showSettingsControl = hovered || settingsOpen || settingsFocused;
  const panelHeight = settingsOpen ? settingsHeight + (busy ? 30 : 0) : showResponse ? responseHeight : 54;
  const panelWidth = panelOpen || showPause ? 350 : 278;
  useEffect(() => {
    const body = responseRef.current;
    if (!showResponse || !body) return;
    const measure = () => setResponseHeight(Math.max(96, Math.min(504, Math.ceil(body.getBoundingClientRect().height) + 70)));
    const observer = new ResizeObserver(measure); observer.observe(body); measure();
    return () => observer.disconnect();
  }, [showResponse, connectChoice]);
  useEffect(() => {
    if (!isTauri()) return;
    let cancelled = false;
    const resize = async () => {
      const win = getCurrentWindow();
      const monitor = await currentMonitor();
      const scale = monitor?.scaleFactor ?? 1;
      const height = monitor ? Math.min(panelHeight, Math.floor(monitor.workArea.size.height / scale) - 20) : panelHeight;
      if (cancelled) return;
      const [pos, size] = await Promise.all([win.outerPosition(),win.outerSize()]);
      const center = pos.x + size.width / 2;
      const area = monitor?.workArea;
      const x = area ? Math.max(area.position.x,Math.min(center-panelWidth*scale/2,area.position.x+area.size.width-panelWidth*scale)) : center-panelWidth*scale/2;
      const y = area ? Math.max(area.position.y,Math.min(pos.y,area.position.y+area.size.height-height*scale)) : pos.y;
      if (cancelled) return;
      await win.setSize(new LogicalSize(panelWidth,height));
      if (!cancelled) await win.setPosition(new PhysicalPosition(Math.round(x),Math.round(y)));
    };
    void resize().catch(() => {});
    return () => { cancelled = true; };
  }, [panelHeight, panelWidth]);

  const toggleSettings = () => {
    if (settingsOpen) { setSettingsOpen(false); if (!busy) setExpanded(false); }
    else { setSettingsHeight(379); setConnectChoice(null); setSettingsOpen(true); }
  };

  const handleStop = () => {
    if (pttActive) { setPttActive(false); pttLatchedRef.current = false; void micCapture.stop(); }
    void triggerStop("hud_stop", true);
  };

  const startConnection = (which: string) => {
    setPendingRequest(activityTitle || partialTranscript); setConnectionReady(false); setConnectChoice(which); setExpanded(true);
  };
  const dismissReply = () => { setExpanded(false); setConnectChoice(null); setConnectionReady(false); clearError(); clearReply(); setMicError(null); };
  const carryOn = async () => { setResumeError(""); try { await resumeTask(); } catch (error) { setResumeError(String(error)); } };

  return (
    <main className={`assistant-window ${panelOpen ? "expanded" : showPause ? "paused" : "compact"} ${settingsOpen ? "settings-open" : ""} ${showSettingsControl ? "settings-control-visible" : ""}`} aria-label="Openfall assistant"
      onPointerEnter={() => setHovered(true)} onPointerLeave={() => setHovered(false)}>
      <section className={`command-box ${pttActive ? "recording" : ""}`} aria-label="Ask Openfall">
        <div className="pill-brand" data-tauri-drag-region="" title="Drag Openfall"><BrandMark size={34} wordmark={false} /></div>
        {showPause ? <>
          <div className="takeover-label" role="status" title={resumeError || "You took control of the mouse."}>{resumeError || "Paused. You took over."}</div>
          <button type="button" className="carry-on" onClick={()=>void carryOn()}>Carry on</button>
          <button type="button" className="icon-button" aria-label="Dismiss paused task" onClick={()=>{setResumeError("");handleStop();dismissReply();}}><X size={15}/></button>
        </> : <>
          {pttActive ? <div className="command-voice"><span className="command-placeholder">Listening…</span><VoiceWaveform audioLevel={audioLevel} vadActive={vadActive} active /></div>
            : <form className="command-form" onSubmit={handleSubmitText}>
              <input ref={textInputRef} value={textDraft} onChange={(event)=>setTextDraft(event.target.value)} placeholder={lastReply || warning ? "Ask a follow-up…" : "Ask Openfall…"} aria-label="Type an instruction" />
              {textDraft.trim() && <button type="submit" className="icon-button send-command" aria-label="Send instruction"><Send size={16} strokeWidth={1.6}/></button>}
            </form>}
          <button type="button" className={`icon-button pill-settings ${settingsOpen ? "selected" : ""}`} aria-label={settingsOpen ? "Close settings" : "Settings"} aria-expanded={settingsOpen} title={settingsOpen ? "Close settings" : "Settings"}
            onFocus={(event)=>setSettingsFocused(event.currentTarget.matches(":focus-visible"))} onBlur={()=>setSettingsFocused(false)} onClick={toggleSettings}>{settingsOpen ? <X size={16} strokeWidth={1.7}/> : <SlidersHorizontal size={16} strokeWidth={1.7}/>}</button>
          <button type="button" className="command-mic" aria-label={pttActive?"Stop listening":"Start listening"} aria-pressed={pttActive} disabled={!preferences.voice_enabled} onClick={toggleVoiceClick} title={preferences.voice_enabled?"Speak your request ("+shortcutLabel(preferences.shortcut)+")":"Voice input is off"}>{pttActive?<Square size={14} fill="currentColor"/>:<Mic size={18} strokeWidth={1.75}/>}</button>
        </>}
      </section>
      {panelOpen && <div className="expanded-panel">
        {settingsOpen ? <>
          {busy && <div className="settings-active-task"><span>{status}</span><button className="stop-button" onClick={handleStop}>Stop</button></div>}
          <SettingsWindow embedded onHeightChange={setSettingsHeight} onSetup={()=>{setSettingsOpen(false);setExpanded(false);void openWindow("onboarding");}}/>
        </> : <div className="reply-scroll"><div className="reply-body" ref={responseRef} aria-live="polite">
          {updateNotice&&!reply ? <><div className="reply-topline"><p>Openfall {availableUpdate?.latest_version} is ready.</p><button className="icon-button" aria-label="Dismiss update" onClick={()=>setDismissedUpdate(availableUpdate?.latest_version??null)}><X size={15}/></button></div><button type="button" className="btn btn-primary wide-button" onClick={()=>void openUpdateRelease()}>Get update</button></> : connectChoice ? <>
            <div className="reply-topline"><strong>{connectionReady?`${providerName(provider)} is ready`:"Connect your AI"}</strong><button className="icon-button" aria-label="Close connection" onClick={dismissReply}><X size={15}/></button></div>
            <ConnectionPanel initialProvider={connectChoice === "other" ? undefined : connectChoice} onConnected={()=>setConnectionReady(true)}/>
            {connectionReady && <button className="btn btn-primary wide-button" onClick={()=>{const request=pendingRequest;setConnectChoice(null);setConnectionReady(false);clearError();if(request)void sendUserText(request);}}>Continue request</button>}
          </> : needsAI ? <>
            <div className="reply-topline"><p>Connect your AI to carry out this request.</p><button className="icon-button" aria-label="Dismiss reply" onClick={dismissReply}><X size={15}/></button></div>
            <div className="inline-connect"><button className="btn btn-primary" onClick={()=>startConnection("codex")}>Sign in with ChatGPT</button><button className="btn-secondary" onClick={()=>startConnection("claude")}>Sign in with Claude</button></div>
            <button className="plain-button" onClick={()=>startConnection("other")}>Other connection options</button>
          </> : busy ? <div className="reply-progress"><span className="status-dot"/><span>{mode === "dry_run" ? "Previewing · " : mode === "guide" ? "Guiding · " : ""}{status === "Needs approval" ? "Waiting for your approval…" : reply}</span><button className="stop-button" onClick={handleStop} title="Emergency stop (Esc twice)">Stop</button></div>
            : <div className="reply-topline"><p className="reply-text">{reply}</p><button className="icon-button reply-dismiss" aria-label="Dismiss reply" title="Dismiss reply" onClick={dismissReply}><X size={15}/></button></div>}
          {updateNotice&&reply&&<div className="reply-progress update-banner"><span>Update available · {availableUpdate?.latest_version}</span><button className="btn-secondary" onClick={()=>void openUpdateRelease()}>Update</button><button className="icon-button" aria-label="Dismiss update" onClick={()=>setDismissedUpdate(availableUpdate?.latest_version??null)}><X size={15}/></button></div>}
        </div></div>}
      </div>}
    </main>
  );
};
