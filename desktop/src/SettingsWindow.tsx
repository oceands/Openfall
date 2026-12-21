import React, { useEffect, useRef, useState } from "react";
import { ArrowLeft, ArrowUpRight, ChevronRight, RefreshCw, Trash2 } from "lucide-react";
import { ConnectionPanel, providerName } from "./ConnectionPanel";
import { DEFAULT_PREFERENCES, SECRET_KEY_NAMES, shortcutLabel, useOpenfallStore, type AskBefore, type DesktopPreferences, type ExecutionMode, type PerceptionScope, type UpdateInfo } from "./useOpenfallStore";

type Page = "home" | "models" | "keys" | "voice" | "language" | "privacy" | "ask" | "access" | "shortcut" | "more" | "commands" | "instructions" | "updates" | "routines";
const titles: Record<Page, string> = { home: "Settings", models: "Your AI", keys: "API keys", voice: "Voice", language: "Language", privacy: "Control & privacy", ask: "Ask before", access: "Access", shortcut: "Shortcut", more: "More", commands: "What you can say", instructions: "Instructions", updates: "Updates", routines: "Routines" };
const parents: Partial<Record<Page, Page>> = { keys: "models", language: "voice", ask: "privacy", commands: "more", instructions: "more", updates: "more", routines: "more" };
const languages = [["auto","Automatic"],["en","English"],["es","Spanish"],["fr","French"],["de","German"],["it","Italian"],["pt","Portuguese"],["hi","Hindi"],["ja","Japanese"],["ko","Korean"],["zh","Chinese"],["ar","Arabic"],["nl","Dutch"],["ru","Russian"]];
const askOptions: { id: AskBefore; label: string; description: string }[] = [
  { id:"recommended", label:"When it matters", description:"Review sensitive or uncertain actions before they run." },
  { id:"every_action", label:"Every action", description:"Approve each click, keystroke or other change." },
  { id:"minimum", label:"Minimum prompts", description:"Skip discretionary prompts for simple actions. Sensitive actions still require approval." },
];
const commands = [["Open Calculator","Open an app"],["Show numbers","Label accessible controls"],["Click 4","Select a numbered control"],["Scroll down","Scroll in the target app"],["Type hello","Enter text"],["Press Enter","Send a key"],["Clear guide","Remove on-screen guides"]];

const NavRow: React.FC<{ label: string; description?: string; trailing?: string; onClick: () => void }> = ({ label, description, trailing, onClick }) => (
  <button type="button" className="settings-list-row" onClick={onClick}>
    <span><strong>{label}</strong>{description && <small>{description}</small>}</span>
    {trailing && <small className="row-trailing">{trailing}</small>}<ChevronRight size={15} strokeWidth={1.6} />
  </button>
);
const ToggleRow: React.FC<{ label: string; description?: string; checked: boolean; disabled?: boolean; onChange: (value: boolean) => void }> = ({ label, description, checked, disabled, onChange }) => (
  <label className="settings-toggle-row"><span><strong>{label}</strong>{description && <small>{description}</small>}</span>
    <input type="checkbox" className="settings-switch" checked={checked} disabled={disabled} onChange={(e) => onChange(e.target.checked)} /></label>
);

export const SettingsWindow: React.FC<{ embedded?: boolean; onSetup?: () => void; onHeightChange?: (height: number) => void }> = ({ embedded = false, onSetup, onHeightChange }) => {
  const [page, setPage] = useState<Page>("home");
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);
  const [capture, setCapture] = useState(false);
  const [accessMic, setAccessMic] = useState<"unknown"|"granted"|"denied">("unknown");
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  const [instructionsDraft, setInstructionsDraft] = useState("");
  const [secretInputs, setSecretInputs] = useState<Record<string,string>>({});
  const [routineName, setRoutineName] = useState("");
  const [routineDesc, setRoutineDesc] = useState("");
  const [routineSteps, setRoutineSteps] = useState('[{"kind":"say","text":"Routine ready"}]');
  const [notesApp, setNotesApp] = useState("notepad");
  const [notes, setNotes] = useState("");
  const pageBody = useRef<HTMLDivElement>(null);

  const s = useOpenfallStore();
  const prefs = s.preferences ?? DEFAULT_PREFERENCES;
  const local = s.stt_backend !== "cloud";
  const native = s.native_engine === true;
  const model = s.onnxModelsInfo.find((item) => item.key === "whisper:tiny");
  const askLabel = askOptions.find((item) => item.id === prefs.ask_before)?.label ?? "When it matters";
  const languageLabel = languages.find(([id]) => id === prefs.speech_language)?.[1] ?? "Automatic";

  useEffect(() => { void s.listSecrets().catch(() => {}); }, [s.listSecrets]);
  useEffect(() => {
    const body = pageBody.current;
    if (!body || !onHeightChange) return;
    const measure = () => onHeightChange(Math.min(504, Math.max(180, Math.ceil(body.getBoundingClientRect().height) + (page === "home" ? 73 : 115))));
    const observer = new ResizeObserver(measure);
    observer.observe(body);
    measure();
    return () => observer.disconnect();
  }, [page, onHeightChange]);
  useEffect(() => {
    if (page === "voice") void s.listOnnxModels().catch(() => {});
    if (page === "access") void s.checkPermissions().catch(() => {});
    if (page === "privacy") void s.listRunningApps().catch(() => {});
    if (page === "routines") {
      void s.listRoutines().catch(() => {});
      void s.listRoutineProposals().catch(() => {});
    }
    if (page === "instructions") setInstructionsDraft(s.preferences.instructions);
    setCapture(false);
    setNotice("");
  }, [page]);

  const navigate = (next: Page) => setPage(next);
  const task = async (action: () => Promise<unknown>, success?: string) => {
    setBusy(true); setNotice("");
    try { await action(); if (success) setNotice(success); }
    catch (error) { setNotice(String(error)); }
    finally { setBusy(false); }
  };
  const savePrefs = (patch: Partial<DesktopPreferences>) => task(() => s.setPreferences(patch));

  useEffect(() => {
    if (!capture) return;
    const listener = (event: KeyboardEvent) => {
      event.preventDefault(); event.stopPropagation();
      if (event.key === "Escape") { setCapture(false); return; }
      if (["Control","Shift","Alt","Meta"].includes(event.key)) return;
      if (!event.ctrlKey && !event.altKey && !event.metaKey) { setNotice("Include Ctrl, Alt or Command."); return; }
      if (!/^(Space|Key[A-Z]|Digit[0-9]|F[1-9]|F1[0-2]|Enter|Tab|Backspace|Arrow(Up|Down|Left|Right))$/.test(event.code)) { setNotice("Choose a letter, number, function key or Space."); return; }
      const combo = [event.ctrlKey && "control", event.altKey && "alt", event.shiftKey && "shift", event.metaKey && "super", event.code].filter(Boolean).join("+");
      setCapture(false);
      void task(() => s.setPreferences({ shortcut: combo }), "Shortcut saved.");
    };
    window.addEventListener("keydown", listener, true);
    return () => window.removeEventListener("keydown", listener, true);
  }, [capture]);

  const testAccess = async () => task(async () => {
    await s.checkPermissions();
    let stream: MediaStream | null = null;
    try { stream = await navigator.mediaDevices.getUserMedia({audio:true}); setAccessMic("granted"); }
    catch { setAccessMic("denied"); }
    finally { stream?.getTracks().forEach((track) => track.stop()); }
  }, "Access check complete.");

  const setLocal = (enabled: boolean) => {
    if (!enabled && !s.configured_secrets.includes("OPENAI_API_KEY")) { setNotice("Add an OpenAI API key under Your AI before using cloud speech."); return; }
    void task(() => s.setConfig({sttBackend:enabled ? (native ? "local_whisper" : "local_onnx") : "cloud"}));
  };
  const setupAgain = onSetup ?? (() => { void s.openWindow("onboarding"); });
  const saveSecret = (key: string) => task(async () => {
    const value = secretInputs[key]?.trim();
    if (!value) return;
    await s.saveSecret(key,value);
    setSecretInputs((old)=>({...old,[key]:""}));
  }, "Credential saved securely.");

  return <section className={`embedded-settings minimal-settings ${page === "home" ? "settings-home" : "settings-detail"}`} aria-label="Openfall settings">
    {page !== "home" && <header className="settings-page-header">
      <button type="button" className="icon-button settings-back" aria-label="Back to settings" onClick={() => navigate(parents[page] ?? "home")}><ArrowLeft size={16} strokeWidth={1.7}/></button>
      <h2>{titles[page]}</h2>
    </header>}
    <div className="settings-page-content" key={page}><div className="settings-page-body" ref={pageBody}>
    {page === "home" && <nav className="settings-list" aria-label="Settings categories">
      <NavRow label="Your AI" description={providerName(s.provider) + (s.provider !== "demo" && s.model ? " · " + s.model : "")} onClick={()=>navigate("models")} />
      <NavRow label="Voice" description={prefs.voice_enabled ? (local ? "Transcribed on this device" : "Cloud transcription") : "Off"} onClick={()=>navigate("voice")} />
      <NavRow label="Control & privacy" description={askLabel} onClick={()=>navigate("privacy")} />
      <NavRow label="Access" description={s.permissions ? (s.permissions.accessibility && s.permissions.screenRecording ? "Screen and controls enabled" : "Review permissions") : "Check device permissions"} onClick={()=>navigate("access")} />
      <NavRow label="Shortcut" description={shortcutLabel(prefs.shortcut)} onClick={()=>navigate("shortcut")} />
      <NavRow label="More" trailing={"Version " + s.app_version} onClick={()=>navigate("more")} />
    </nav>}

    {page === "models" && <>
      <ConnectionPanel />
      <nav className="settings-list nested-list"><NavRow label="Saved API keys" description={s.configured_secrets.length ? s.configured_secrets.length + " saved in system keychain" : "Add or manage provider credentials"} onClick={()=>navigate("keys")} /></nav>
    </>}

    {page === "keys" && <div className="credential-list">
      {SECRET_KEY_NAMES.map((key) => <div className="credential-row" key={key}>
        <label className="field-label" htmlFor={key}>{key.replace(/_/g," ")}</label>
        <div className="credential-field">
          <input id={key} className="input" type="password" value={secretInputs[key] ?? ""} placeholder={s.configured_secrets.includes(key) ? "Stored in keychain" : "Paste key"} onChange={(e)=>setSecretInputs(prev=>({...prev,[key]:e.target.value}))}/>
          <button className="btn-secondary" type="button" disabled={busy || !secretInputs[key]?.trim()} onClick={()=>void saveSecret(key)}>Save</button>
          {s.configured_secrets.includes(key) && <button className="icon-button" type="button" aria-label={"Remove "+key} title="Remove saved key" disabled={busy} onClick={()=>void task(()=>s.deleteSecret(key),"Credential removed.")}><Trash2 size={15}/></button>}
        </div>
      </div>)}
    </div>}

    {page === "voice" && <>
      <ToggleRow label="Voice input" description="Speak your request aloud." checked={prefs.voice_enabled} disabled={busy} onChange={voice_enabled=>void savePrefs({voice_enabled})}/>
      <NavRow label="Language" description={languageLabel} onClick={()=>navigate("language")} />
      <ToggleRow label="Listen when Openfall opens" description="Start the microphone when you open the assistant." checked={prefs.listen_on_open} disabled={busy || !prefs.voice_enabled} onChange={listen_on_open=>void savePrefs({listen_on_open})}/>
      <ToggleRow label="Transcribe on this device" description={local ? "Speech stays on your computer." : "Audio is sent to OpenAI for transcription."} checked={local} disabled={busy} onChange={setLocal}/>
      {local && <div className="settings-field"><label className="field-label" htmlFor="local-engine">Local speech engine</label><select id="local-engine" className="select" value={s.stt_backend} onChange={(e)=>void task(()=>s.setConfig({sttBackend:e.target.value}))}>{native ? <option value="local_whisper">Built-in Whisper</option> : <><option value="auto">Automatic</option><option value="local_onnx">ONNX speech</option></>}<option value="whisper_cpp">Local Whisper server</option></select></div>}
      {local && native && s.stt_backend === "local_whisper" && <div className="settings-toggle-row"><span><strong>Speech model</strong><small>{model?.installed ? "Installed · 78 MB" : "Download once to speak offline · 78 MB"}</small></span><button className="btn-secondary" type="button" disabled={busy || !!model?.installed} onClick={()=>void task(()=>s.downloadOnnxModel("whisper:tiny"),"Speech model installed.")}>{model?.installed ? "Ready" : "Download"}</button></div>}
      {local && native && model?.installed && <button className="plain-button" disabled={busy} onClick={()=>void task(()=>s.removeOnnxModel("whisper:tiny"),"Local speech model removed.")}>Remove local speech model</button>}
      {!native && s.onnxModelsInfo.map(item=><div key={item.key} className="settings-toggle-row"><span><strong>{item.key}</strong><small>{item.installed ? "Installed" : "On-device model"}</small></span><button className="btn-secondary" disabled={busy} onClick={()=>void task(()=>item.installed ? s.removeOnnxModel(item.key) : s.downloadOnnxModel(item.key))}>{item.installed ? "Remove" : "Download"}</button></div>)}
    </>}

    {page === "language" && <div role="radiogroup" aria-label="Speech language" className="settings-radio-list">
      {languages.map(([id,label])=><label key={id} className="settings-radio-row"><input type="radio" name="speech-language" checked={prefs.speech_language===id} disabled={busy} onChange={()=>void savePrefs({speech_language:id})}/><span>{label}</span></label>)}
    </div>}

    {page === "privacy" && <>
      <NavRow label="Ask before" description={askLabel} onClick={()=>navigate("ask")}/>
      <div className="settings-field"><label className="field-label" htmlFor="privacy-mode">Execution mode</label><select id="privacy-mode" className="select" value={s.mode} onChange={e=>void task(()=>s.setMode(e.target.value as ExecutionMode))}><option value="background">Background</option><option value="guide">Guide only</option><option value="dry_run">Dry-run</option><option value="drive" disabled={!s.drive_opt_in}>Drive</option></select><small className="field-hint">{{background:"Works through named controls in the selected window while you use other apps. Keep the target open and unminimized.",guide:"Shows where to click and explains the screen without changing it.",dry_run:"Previews an action without changing your computer.",drive:"Uses your mouse and keyboard. You can take over at any time."}[s.mode]}</small></div>
      <ToggleRow label="Allow Drive" description="Let Openfall control your pointer in Drive mode." checked={s.drive_opt_in} disabled={busy} onChange={enabled=>void task(async()=>{await s.setConfig({driveOptIn:enabled});if(!enabled&&s.mode==="drive")await s.setMode("background",false);})}/>
      <div className="settings-field"><label className="field-label" htmlFor="privacy-scope">Screen context</label><select id="privacy-scope" className="select" value={s.perception_scope} onChange={e=>void task(()=>s.setConfig({perceptionScope:e.target.value as PerceptionScope}))}><option value="fullscreen_pixels">Entire screen</option><option value="private_app">Private app only</option></select></div>
      <div className="settings-field"><label htmlFor="target-app" className="field-label">Target app</label><div className="credential-field"><select className="select" id="target-app" value={s.bound_target ? String(s.bound_target.pid)+":"+s.bound_target.start_time_ns : ""} onChange={e=>void task(()=>s.selectPrivateTarget(s.runningApps.find(app=>String(app.pid)+":"+app.start_time_ns===e.target.value) ?? null))}><option value="">Auto (last active app)</option>{s.bound_target && !s.runningApps.some(app=>app.pid===s.bound_target?.pid&&app.start_time_ns===s.bound_target?.start_time_ns) && <option value={String(s.bound_target.pid)+":"+s.bound_target.start_time_ns}>{s.bound_target.app_name}</option>}{s.runningApps.map(app=><option key={String(app.pid)+":"+app.start_time_ns} value={String(app.pid)+":"+app.start_time_ns}>{app.app_name}</option>)}</select><button className="icon-button" title="Refresh apps" aria-label="Refresh apps" onClick={()=>void task(()=>s.listRunningApps())}><RefreshCw size={15}/></button></div></div>
      <NavRow label="Access" description="Microphone, screen and controls" onClick={()=>navigate("access")}/>
      {!native && <ToggleRow label="Live mode" description="Stream voice and screen context to your configured provider." checked={s.live_mode} disabled={busy} onChange={enabled=>void task(()=>s.setConfig({liveMode:enabled}))}/>}
    </>}

    {page === "ask" && <><div role="radiogroup" aria-label="Ask before" className="settings-radio-list">{askOptions.map(option=><label className="settings-radio-row" key={option.id}><input type="radio" name="ask-before" checked={prefs.ask_before===option.id} disabled={busy || !native} onChange={()=>void savePrefs({ask_before:option.id})}/><span><strong>{option.label}</strong><small>{option.description}</small></span></label>)}</div><p className="field-hint">Stop any task with Esc twice.</p>{!native&&<p className="field-hint">These preferences apply to the native engine.</p>}</>}

    {page === "access" && <>
      <div className="permission-row"><span className={accessMic==="granted"?"permission-ok":"permission-wait"}>●</span><span><strong>Microphone</strong><small>Hear your voice</small></span><small>{accessMic==="granted"?"Allowed":accessMic==="denied"?"Unavailable":"Not tested"}</small></div>
      <div className="permission-row"><span className={s.permissions?.accessibility?"permission-ok":"permission-wait"}>●</span><span><strong>Accessibility</strong><small>Find and operate controls</small></span><small>{s.permissions?.accessibility?"Allowed":"Check needed"}</small></div>
      <div className="permission-row"><span className={s.permissions?.screenRecording?"permission-ok":"permission-wait"}>●</span><span><strong>Screen access</strong><small>Understand your screen</small></span><small>{s.permissions?.screenRecording?"Allowed":"Check needed"}</small></div>
      {s.permissions?.os==="macos" && <p className="field-hint">Manage permissions in System Settings → Privacy & Security.</p>}
      <p className="field-hint">The microphone check runs locally and releases the microphone immediately.</p>
      <button type="button" className="btn-secondary wide-button" disabled={busy} onClick={()=>void testAccess()}>{busy?"Checking…":"Test access"}</button>
    </>}

    {page === "shortcut" && <>
      <div className={`shortcut-preview ${capture?"capturing":""}`}>{capture ? <span>Press your new shortcut…</span> : shortcutLabel(prefs.shortcut).split(" + ").map((key,index)=><kbd key={index}>{key}</kbd>)}</div>
      <p className="field-hint">{prefs.voice_enabled ? "Tap the shortcut and speak. Openfall submits your request when you finish. Tap again to stop manually." : "Voice is off, so the shortcut opens the text input."}</p>
      <button className="btn-secondary wide-button" disabled={busy} onClick={()=>{setNotice("");setCapture(!capture);}}>{capture?"Cancel capture":"Change shortcut"}</button>
      <button className="plain-button" disabled={busy} onClick={()=>void savePrefs({shortcut:"control+Space"})}>Restore default</button>
      <div className="settings-toggle-row"><span><strong>Text input</strong><small>Open the assistant to type</small></span><kbd>Ctrl / Cmd + D</kbd></div><div className="settings-toggle-row"><span><strong>Emergency stop</strong></span><kbd>Esc twice</kbd></div>
    </>}

    {page === "more" && <nav className="settings-list">
      <NavRow label="What you can say" onClick={()=>navigate("commands")}/>
      <NavRow label="Instructions" description={prefs.instructions?"Custom instructions saved":"Set your preferences"} onClick={()=>navigate("instructions")}/>
      <NavRow label="Updates" trailing={"Version "+s.app_version} onClick={()=>navigate("updates")}/>
      <NavRow label="Routines" onClick={()=>navigate("routines")}/>
      <NavRow label="Run setup again" onClick={setupAgain}/>
    </nav>}
    {page === "commands" && <><p className="field-hint">These commands work instantly, even without an AI connection.</p><div className="settings-list">{commands.map(([command,description])=><div className="say-row" key={command}><strong>“{command}”</strong><small>{description}</small></div>)}</div><p className="field-hint">Connect your AI for tasks that need planning or screen understanding.</p></>}
    {page === "instructions" && <>
      <textarea className="textarea instructions-input" aria-label="Personal instructions" value={instructionsDraft} maxLength={2000} onChange={event=>setInstructionsDraft(event.target.value)} placeholder="For example, use metric units and keep my emails concise."/>
      <p className="field-hint">These preferences are included with AI requests. Keep passwords and API keys out of this field.</p>
      <button className="btn-primary btn wide-button" disabled={busy} onClick={()=>void task(async()=>{const saved=await s.setPreferences({instructions:instructionsDraft});setInstructionsDraft(saved.instructions);},"Instructions saved.")}>Save instructions</button>
    </>}

    {page === "updates" && <>
      <ToggleRow label="Automatic update checks" description="Notify me in the Openfall bar when a newer version is available." checked={prefs.auto_updates} disabled={busy} onChange={auto_updates=>void savePrefs({auto_updates})}/>
      <div className="settings-toggle-row"><span><strong>Openfall {s.app_version}</strong><small>Desktop version</small></span></div>
      {update && <div className="settings-update"><strong>{update.message}</strong>{update.latest_version && <small>Latest public release {update.latest_version}</small>}</div>}
      <button className="btn-secondary wide-button" disabled={busy} onClick={()=>void task(async()=>setUpdate(await s.checkUpdates()))}>{busy?"Checking…":"Check for updates"}</button>
      <a className="release-link" href="https://github.com/oceands/Openfall/releases/latest" target="_blank" rel="noreferrer">View releases <ArrowUpRight size={13}/></a>
    </>}

    {page === "routines" && <>
      {s.routineProposals.length>0 && <div className="settings-field"><strong>Suggested routines</strong>{s.routineProposals.map(item=><div className="settings-toggle-row" key={item.name}><span>{item.name}</span><button className="btn-secondary" onClick={()=>void task(async()=>{await s.saveRoutine({name:item.name,description:item.description,app_key:item.app_key,steps:item.steps});await s.dismissRoutineProposal(item.name);})}>Save</button><button className="icon-button" aria-label={"Dismiss "+item.name} onClick={()=>void task(()=>s.dismissRoutineProposal(item.name))}><Trash2 size={14}/></button></div>)}</div>}
      <div className="settings-field"><strong>Saved routines</strong>{!s.routines.length&&<p className="field-hint">No saved routines yet.</p>}{s.routines.map(item=><div className="settings-toggle-row" key={item.name}><span><strong>{item.name}</strong><small>{item.step_count} steps</small></span><button className="btn-secondary" disabled={busy} onClick={()=>void task(()=>s.runRoutine(item.name))}>Run</button><button className="icon-button" aria-label={"Delete "+item.name} disabled={busy} onClick={()=>void task(()=>s.deleteRoutine(item.name))}><Trash2 size={14}/></button></div>)}</div>
      <div className="settings-field"><strong>Create a routine</strong><input className="input" placeholder="Routine name" value={routineName} onChange={e=>setRoutineName(e.target.value)}/><input className="input" placeholder="Description" value={routineDesc} onChange={e=>setRoutineDesc(e.target.value)}/><textarea className="textarea" value={routineSteps} onChange={e=>setRoutineSteps(e.target.value)}/><button className="btn-secondary" disabled={busy||!routineName.trim()} onClick={()=>void task(async()=>{const steps=JSON.parse(routineSteps);if(!Array.isArray(steps))throw Error("Steps must be a JSON array.");await s.saveRoutine({name:routineName.trim(),description:routineDesc.trim()||undefined,app_key:notesApp.trim()||undefined,steps});setRoutineName("");setRoutineDesc("");},"Routine saved.")}>Save routine</button></div>
      <div className="settings-field"><strong>Application notes</strong><input className="input" value={notesApp} onChange={e=>setNotesApp(e.target.value)} placeholder="App name"/><textarea className="textarea" value={notes} onChange={e=>setNotes(e.target.value)} placeholder="Per-app hints"/><div className="credential-field"><button className="btn-secondary" onClick={()=>void task(async()=>setNotes((await s.getAppNotes(notesApp)).notes))}>Load</button><button className="btn-primary btn" onClick={()=>void task(()=>s.setAppNotes(notesApp,notes),"Notes saved.")}>Save</button></div></div>
    </>}
    {notice && <p className="settings-notice" role="status">{notice}</p>}
    </div></div>
  </section>;
};

