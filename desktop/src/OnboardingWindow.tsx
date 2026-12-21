import React, { useEffect, useRef, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { ArrowLeft, ArrowRight, Calculator, Check, Mic, MousePointer2, Play, Shield, Sparkles, Square, X } from "lucide-react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { BrandMark } from "./BrandMark";
import { ConnectionPanel, providerName } from "./ConnectionPanel";
import { CursorGlyph } from "./AiCursor";
import { shortcutLabel, useOpenfallStore } from "./useOpenfallStore";

const steps = ["Welcome", "Voice", "Your AI", "Access", "Shortcut", "Try it", "Ready"];
const voiceModel = "whisper:tiny";

const exampleConversations = [
  ["Turn on dark mode", "Dark mode is on."],
  ["How do I make text bigger?", "Press Ctrl + Plus to zoom in."],
  ["Open Calculator", "Calculator is open."],
];

const WelcomeConversation: React.FC = () => {
  const [example, setExample] = useState(0);
  const [stage, setStage] = useState<"prompt" | "answer">("prompt");
  const [letters, setLetters] = useState(0);
  const [prompt, answer] = exampleConversations[example];
  const full = stage === "prompt" ? prompt : answer;
  useEffect(() => {
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (reduced) { setLetters(full.length); return; }
    const next = () => {
      if (letters < full.length) setLetters(letters + 1);
      else if (stage === "prompt") { setStage("answer"); setLetters(0); }
      else { setExample((i) => (i + 1) % exampleConversations.length); setStage("prompt"); setLetters(0); }
    };
    const timer = window.setTimeout(next, letters < full.length ? 46 : stage === "prompt" ? 950 : 2300);
    return () => window.clearTimeout(timer);
  }, [example, stage, letters, full]);
  return <div className="welcome-pill animated-example" aria-label="Animated example of an Openfall conversation" data-stage={stage}>
    <BrandMark size={29} wordmark={false}/><span>{full.slice(0, letters)}{letters < full.length && <i className="typing-caret"/>}</span>
    <span className="welcome-mic" aria-hidden="true">{stage === "answer" ? <Check size={17} strokeWidth={1.8}/> : <Mic size={17} strokeWidth={1.65}/>}</span>
  </div>;
};

const SetupDemo: React.FC<{voiceReady:boolean}> = ({voiceReady}) => {
  const [phase,setPhase]=useState<"idle"|"listening"|"checking"|"changing"|"done"|"error">("idle");
  const [notice,setNotice]=useState("");
  const [dark,setDark]=useState(false);
  const [level,setLevel]=useState(0);
  const mounted=useRef(false);
  const generation=useRef(0);
  const cleanup=useRef<(()=>void)|null>(null);
  const store=useOpenfallStore();
  const change=async(next:boolean)=>{
    setPhase("changing");setNotice("");
    try{await store.setSystemAppearance(next);if(mounted.current){setDark(next);setPhase("done");setNotice(next?"There you go — dark mode is on.":"Light mode is back.");}}
    catch(error){if(mounted.current){setPhase("error");setNotice(String(error));}}
  };
  const startVoice=async()=>{
    const run=++generation.current;
    setPhase("listening");setNotice("Say “Turn on dark mode”.");
    try{
      const stream=await navigator.mediaDevices.getUserMedia({audio:{echoCancellation:true,noiseSuppression:true}});
      if(!mounted.current||generation.current!==run){stream.getTracks().forEach(track=>track.stop());return;}
      const context=new AudioContext();await context.resume();
      const source=context.createMediaStreamSource(stream);const processor=context.createScriptProcessor(2048,1,1);const mute=context.createGain();mute.gain.value=0;source.connect(processor);processor.connect(mute);mute.connect(context.destination);
      const chunks:Float32Array[]=[];let samples=0;let speech=0;let quiet=0;let finished=false;
      const stop=()=>{if(finished)return;finished=true;processor.disconnect();source.disconnect();mute.disconnect();stream.getTracks().forEach(track=>track.stop());void context.close();cleanup.current=null;setLevel(0);};cleanup.current=stop;
      processor.onaudioprocess=event=>{
        if(finished)return;const data=event.inputBuffer.getChannelData(0);let sum=0;for(const sample of data)sum+=sample*sample;const rms=Math.sqrt(sum/data.length);setLevel(Math.min(1,rms*7));
        chunks.push(data.slice());samples+=data.length;if(rms>.014){speech+=data.length;quiet=0;}else quiet+=data.length;
        if((speech>context.sampleRate*.16&&quiet>context.sampleRate*1.35)||samples>context.sampleRate*12){
          stop();if(speech<context.sampleRate*.16){setPhase("idle");setNotice("I didn't catch that. Try again or use the button below.");return;}
          setPhase("checking");setNotice("One moment…");const joined=new Float32Array(samples);let offset=0;for(const chunk of chunks){joined.set(chunk,offset);offset+=chunk.length;}
          const ratio=context.sampleRate/16000;const pcm=new Int16Array(Math.floor(samples/ratio));for(let i=0;i<pcm.length;i++)pcm[i]=Math.max(-1,Math.min(1,joined[Math.min(samples-1,Math.round(i*ratio))]))*32767;
          const bytes=new Uint8Array(pcm.buffer);let binary="";for(let i=0;i<bytes.length;i+=4096)binary+=String.fromCharCode(...bytes.subarray(i,i+4096));
          void store.testSpeech(btoa(binary),store.preferences.speech_language).then(text=>{
            if(!mounted.current)return;const command=text.toLowerCase().trim().replace(/[.!?]+$/,"" );
            if(["turn on dark mode","enable dark mode","switch to dark mode","dark mode"].includes(command))void change(true);
            else{setPhase("idle");setNotice(`I heard “${text}”. Try saying “Turn on dark mode”.`);}
          }).catch(error=>{if(mounted.current){setPhase("error");setNotice(String(error));}});
        }
      };
    }catch(error){if(mounted.current){setPhase("error");setNotice("Couldn't hear you. Check microphone access or use the button below.");}}
  };
  useEffect(()=>{mounted.current=true;const timer=window.setTimeout(()=>{if(voiceReady&&store.voice_input_mode==="voice"&&store.preferences.voice_enabled)void startVoice();},250);return()=>{window.clearTimeout(timer);mounted.current=false;generation.current++;cleanup.current?.();};},[]);
  const working=phase==="listening"||phase==="checking"||phase==="changing";
  return <div className="demo-card"><div className={`appearance-demo ${dark?"dark":"light"}`}><div className="appearance-demo-bar"><BrandMark size={25} wordmark={false}/><span>{phase==="listening"?"Listening…":"Turn on dark mode"}</span><span className="demo-mic-level" style={{"--level":level} as React.CSSProperties}><Mic size={16}/></span></div><div className="appearance-mini"><div className="appearance-side"><i/><i/><i/></div><div className="appearance-content"><i/><i/><div className="appearance-card"><span/><span/><span/></div></div></div></div>
    <p className="demo-feedback" role="status">{notice||"Say “Turn on dark mode” and watch your computer switch appearance."}</p>
    <div className="demo-controls">{phase==="listening"?<button className="btn-secondary" onClick={()=>{cleanup.current?.();setPhase("idle");setNotice("Listening stopped.");}}>Stop listening</button>:voiceReady&&!dark&&<button className="btn-secondary" disabled={working} onClick={()=>void startVoice()}><Mic size={15}/> Try by voice</button>}{!dark?<button className="btn btn-primary" disabled={working} onClick={()=>void change(true)}>Turn on dark mode</button>:<button className="btn-secondary" disabled={working} onClick={()=>void change(false)}>Switch to light mode</button>}</div>
  </div>;
};
export const OnboardingWindow: React.FC = () => {
  const [step, setStep] = useState(0);
  const [furthest, setFurthest] = useState(0);
  const [message, setMessage] = useState("");
  const [level, setLevel] = useState(0);
  const [heard, setHeard] = useState(false);
  const [testing, setTesting] = useState(false);
  const [busy, setBusy] = useState(false);
  const [shortcut, setShortcut] = useState(false);
  const shortcutTested = useOpenfallStore((s) => s.shortcutTested);
  const [aiChosen, setAiChosen] = useState(false);
  const cleanupMic = useRef<(() => void) | null>(null);
  const finishMicRef = useRef<() => void>(()=>{});
  const samples = useRef<Float32Array[]>([]);
  const sampleRate = useRef(16000);
  const sampleCount = useRef(0);
  const bodyRef = useRef<HTMLDivElement>(null);
  const finishedSetup = useRef(false);
  const provider = useOpenfallStore((s) => s.provider);
  const native = useOpenfallStore((s) => s.native_engine);
  const onboardingCompleted = useOpenfallStore((s) => s.onboarding_completed);
  const permissions = useOpenfallStore((s) => s.permissions);
  const models = useOpenfallStore((s) => s.onnxModelsInfo);
  const checkPermissions = useOpenfallStore((s) => s.checkPermissions);
  const listModels = useOpenfallStore((s) => s.listOnnxModels);
  const downloadModel = useOpenfallStore((s) => s.downloadOnnxModel);
  const setConfig = useOpenfallStore((s) => s.setConfig);
  const complete = useOpenfallStore((s) => s.completeOnboarding);
  const setVoiceInputMode = useOpenfallStore((s) => s.setVoiceInputMode);
  const preferences = useOpenfallStore((s) => s.preferences);
  const testSpeech = useOpenfallStore((s) => s.testSpeech);
  const modelInstalled = models.some((m) => m.key === voiceModel && m.installed);

  const stopMic = () => {
    cleanupMic.current?.();
    cleanupMic.current = null;
    setTesting(false);
    setLevel(0);
  };
  useEffect(() => () => cleanupMic.current?.(), []);
  useEffect(() => {
    const resetOnReopen = () => {
      if (!finishedSetup.current) return;
      finishedSetup.current = false;
      setStep(0); setFurthest(0); setMessage(""); setShortcut(false); setAiChosen(false);
    };
    window.addEventListener("focus", resetOnReopen);
    return () => window.removeEventListener("focus", resetOnReopen);
  }, []);
  useEffect(() => {
    bodyRef.current?.scrollTo(0, 0);
    if (step !== 1) { stopMic(); samples.current = []; sampleCount.current = 0; }
    if (step === 1) void listModels().catch(() => {});
    if (step === 3) void checkPermissions().catch((error) => setMessage(String(error)));
    if (step !== 4) return;
    setShortcut(false);
    useOpenfallStore.setState({shortcutTested:false});
    const key = (event: KeyboardEvent) => {
      const chord = [event.ctrlKey && "control", event.altKey && "alt", event.shiftKey && "shift", event.metaKey && "super", event.code].filter(Boolean).join("+");
      if (chord.toLowerCase().split("+").sort().join("+") === preferences.shortcut.toLowerCase().split("+").sort().join("+")) {
        event.preventDefault(); setShortcut(true);
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [step, checkPermissions, listModels, preferences.shortcut]);

  const testMic = async () => {
    if (testing) {
      stopMic();
      if (!modelInstalled || sampleCount.current < 3200) { samples.current = []; sampleCount.current = 0; setMessage(heard ? "Your microphone is working." : "No speech detected. Try again."); return; }
      setBusy(true); setMessage("Checking the words you spoke…");
      try {
        const joined = new Float32Array(sampleCount.current);
        let offset = 0;
        for (const chunk of samples.current) { joined.set(chunk, offset); offset += chunk.length; }
        const ratio = sampleRate.current / 16000;
        const pcm = new Int16Array(Math.floor(joined.length / ratio));
        for (let i = 0; i < pcm.length; i++) pcm[i] = Math.max(-1, Math.min(1, joined[Math.min(joined.length - 1, Math.round(i * ratio))])) * 32767;
        const bytes = new Uint8Array(pcm.buffer);
        let binary = "";
        for (let i = 0; i < bytes.length; i += 4096) binary += String.fromCharCode(...bytes.subarray(i, i+4096));
        const text = await testSpeech(btoa(binary), preferences.speech_language);
        setHeard(true); setMessage('Heard “' + text + '”.');
      } catch (error) { setMessage(heard ? "Microphone detected speech. Local transcription could not complete." : String(error)); }
      finally { setBusy(false); samples.current = []; sampleCount.current = 0; }
      return;
    }
    setMessage(""); setBusy(true); setHeard(false);
    try {
      const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
      const context = new AudioContext();
      samples.current = []; sampleCount.current = 0; sampleRate.current = context.sampleRate;
      const analyser = context.createAnalyser(); analyser.fftSize = 256;
      const source = context.createMediaStreamSource(stream);
      source.connect(analyser);
      const processor = context.createScriptProcessor(4096, 1, 1);
      const mute = context.createGain(); mute.gain.value = 0;
      source.connect(processor); processor.connect(mute); mute.connect(context.destination);
      processor.onaudioprocess = (event) => {
        const data = event.inputBuffer.getChannelData(0);
        const count = Math.min(data.length, Math.max(0, context.sampleRate * 16 - sampleCount.current));
        if (count) { samples.current.push(data.slice(0,count)); sampleCount.current += count; }
      };
      const levelSamples = new Uint8Array(analyser.fftSize);
      let frame = 0;
      const startedAt = performance.now();
      let lastSpeech = 0;
      let speechFrames = 0;
      const tick = () => {
        analyser.getByteTimeDomainData(levelSamples);
        const rms = Math.sqrt(levelSamples.reduce((sum, sample) => sum + ((sample - 128) / 128) ** 2, 0) / levelSamples.length);
        setLevel(Math.min(1, rms * 9));
        if (rms > .025) { setHeard(true); lastSpeech = performance.now(); speechFrames++; }
        const now = performance.now();
        if ((speechFrames >= 6 && now-lastSpeech > 1400) || now-startedAt > 15000) { finishMicRef.current(); return; }
        frame = requestAnimationFrame(tick);
      };
      cleanupMic.current = () => {
        processor.disconnect(); source.disconnect(); mute.disconnect();
        cancelAnimationFrame(frame); stream.getTracks().forEach((track) => track.stop()); void context.close();
      };
      setTesting(true); tick();
    } catch (error) { setMessage("Microphone unavailable. Check your system permission or continue with text."); }
    finally { setBusy(false); }
  };
  finishMicRef.current = () => { void testMic(); };
  const installVoice = async () => {
    setBusy(true); setMessage("");
    try { await downloadModel(voiceModel); await setConfig({ sttBackend: "local_whisper" }); setMessage("Local speech is ready."); }
    catch (error) { setMessage(String(error)); }
    finally { setBusy(false); }
  };
  const goTo = (next: number) => {
    setStep(next); setFurthest((reached) => Math.max(reached, next)); setMessage("");
  };
  const advance = async (skip = false) => {
    setMessage("");
    try {
      if (step === 1) {
        stopMic();
        setVoiceInputMode(!skip && modelInstalled && heard ? "voice" : "text");
      }
      if (step === 2 && !aiChosen && !onboardingCompleted) {
        await setConfig({ provider: "demo", model: "scripted" });
      }
      if (step === steps.length - 1) { await complete(); finishedSetup.current = true; return; }
      goTo(step + 1);
    } catch (error) { setMessage(String(error)); }
  };
  const optional = step > 0 && step < steps.length - 1;

  return <main className="setup-flow canyon-setup" data-step={step}>
    <div className="canyon-landscape" aria-hidden="true" />
    <div className="canyon-vignette" aria-hidden="true" />
    <header className="setup-top" data-tauri-drag-region=""><div className="setup-brand" data-tauri-drag-region=""><BrandMark size={31} /></div><button type="button" className="setup-close" aria-label="Close setup" title="Close setup" onClick={() => { stopMic(); if (isTauri()) void getCurrentWindow().close(); else window.close(); }}><X size={16} strokeWidth={1.7}/></button></header>
    <div className="setup-layout">
      <nav className="setup-trail" aria-label="Setup progress">
        {steps.map((label, i) => <button key={label} type="button" disabled={i > furthest || busy} className={i === step ? "current" : i < step ? "complete" : ""} aria-current={i === step ? "step" : undefined} onClick={() => goTo(i)}>
          <span className="trail-mark">{i < step && <Check size={11} strokeWidth={2}/>}</span><span>{label}</span>
        </button>)}
      </nav>
      <div className="setup-body" ref={bodyRef}>
        <div key={step} className={"setup-stage setup-step-" + step}>
      {step === 0 && <div className="setup-intro-new">
        <WelcomeConversation />
        <h1>Meet Openfall.</h1><p>Speak or type a request. Openfall can guide you through a task or work inside your apps.</p>
      </div>}
      {step === 1 && <><div className="setup-step-header"><h1>Say what you need.</h1><p>Test your microphone and enable private, on-device speech.</p></div>
        <div className="voice-test">
          <div className={`mic-orb ${testing ? "listening" : ""}`} style={{ "--level": level } as React.CSSProperties}><Mic size={30} strokeWidth={1.5}/></div>
          <div className="meter" aria-label="Microphone activity">{Array.from({ length: 24 }, (_, i) => <i key={i} className={i / 24 < level ? "lit" : ""} />)}</div>
          <button className="btn-secondary" type="button" onClick={() => void testMic()} disabled={busy}>{testing ? "Finish test" : "Test microphone"}</button>
          <span className="field-hint" aria-live="polite">{testing ? 'Listening. Go ahead, say “Open Calculator”.' : heard ? "Microphone is picking up your voice." : "Try saying “Open Calculator”. This test stays on your device."}</span>
        </div>
        {native && <div className="setup-row"><div><strong>Local speech recognition</strong><small>Whisper · about 78 MB</small></div><button type="button" className="btn-secondary" disabled={busy || modelInstalled} onClick={() => void installVoice()}>{modelInstalled ? "Installed" : busy ? "Please wait…" : "Download"}</button></div>}
      </>}
      {step === 2 && <><div className="setup-step-header"><h1>Choose your AI.</h1><p>Bring your own account, key, or local model. Connect whenever you like.</p></div><ConnectionPanel onConnected={() => setAiChosen(true)} onBusyChange={setBusy} /></>}
      {step === 3 && <><div className="setup-step-header"><h1>Give Openfall access.</h1><p>Enable access to your screen and controls so Openfall can understand and operate your apps.</p></div>
        <div className="setup-access">
          {[["Accessibility", "Find controls and interact with apps.", permissions?.accessibility], ["Screen recording", "Understand what is visible on screen.", permissions?.screenRecording]].map(([label, description, ok]) => <div className="setup-row" key={String(label)}><Shield size={20} strokeWidth={1.6}/><div><strong>{label}</strong><small>{description}</small></div><span className={ok ? "access-ok" : "access-pending"}>{ok ? "Ready" : "Check needed"}</span></div>)}
        </div>
        {permissions?.os === "macos" && <p className="field-hint">Open System Settings → Privacy & Security → Accessibility and Screen Recording. Enable Openfall, then check again.</p>}
        <button type="button" className="btn-secondary self-start" onClick={() => void checkPermissions().catch((error) => setMessage(String(error)))}>Check access</button>
      </>}
      {step === 4 && <div className="shortcut-stage"><div className="setup-step-header"><h1>Always within reach.</h1><p>Tap the shortcut and speak naturally. Openfall listens until you finish.</p></div>
        <div className={`large-keys ${shortcut || shortcutTested ? "detected" : ""}`}>{shortcutLabel(preferences.shortcut).split(" + ").map((key,i)=><kbd key={i}>{key}</kbd>)}</div>
        <div className="shortcut-result">{shortcut || shortcutTested ? <><Check size={17} /> Shortcut detected</> : "Try " + shortcutLabel(preferences.shortcut) + " while this window is focused."}</div>
        <p className="field-hint">Press Esc twice to stop an action immediately.</p>
      </div>}
      {step === 5 && <><div className="setup-step-header"><h1>See it in action.</h1><p>Try a real voice command. You can switch your appearance back afterward.</p></div><SetupDemo voiceReady={modelInstalled && preferences.voice_enabled} /></>}
      {step === 6 && <div className="setup-intro-new ready-stage"><div className="ready-symbol"><Check size={37} strokeWidth={1.4} /></div><h1>You’re ready.</h1><p>Openfall lives on your desktop, tray or menu bar whenever you need it.</p>
        <div className="ready-summary">
          <div><Sparkles size={17}/><span>{providerName(provider)}</span></div>
          <div><MousePointer2 size={17}/><span>Background control</span></div>
          <div><Mic size={17}/><span>{modelInstalled ? "Local speech installed" : "Text input ready"}</span></div>
        </div>
      </div>}
      {message && <p className="connection-message" role="status">{message}</p>}
        </div>
      </div>
    </div>
    <footer className="setup-bottom">
      <button type="button" className="btn-secondary back-button" disabled={step === 0 || busy} onClick={() => goTo(step - 1)} aria-label="Back"><ArrowLeft size={17} /><span>Back</span></button>
      <div className="setup-footer-actions">
        {optional && <button type="button" className="skip-step" disabled={busy} onClick={() => void advance(true)}>Skip for now</button>}
        <button type="button" className="btn btn-primary setup-next" disabled={busy} onClick={() => void advance()}>{step === 0 ? "Get started" : step === 6 ? "Start using Openfall" : "Continue"}<ArrowRight size={17} /></button>
      </div>
    </footer>
  </main>;
};

