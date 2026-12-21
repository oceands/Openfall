import React, { useEffect, useRef, useState } from "react";
import { ArrowUpRight, Check, Cpu, KeyRound, Link2, MessageCircle, Server, Sparkles, LoaderCircle } from "lucide-react";
import { PROVIDER_SECRET_KEY, useOpenfallStore, type LocalSetupInfo } from "./useOpenfallStore";

const names: Record<string, string> = {
  codex: "ChatGPT", claude: "Claude", openai: "OpenAI", anthropic: "Anthropic",
  gemini: "Google Gemini", openrouter: "OpenRouter", ollama: "Ollama", lmstudio: "LM Studio", custom: "Custom server", demo: "No AI",
};
const defaults: Record<string, string> = { codex: "gpt-6.1-terra", claude: "default", openai: "gpt-6.1-terra", anthropic: "claude-haiku-4-5", gemini: "gemini-2.5-flash", openrouter: "openai/gpt-4o-mini" };
const apiProviders = ["openai", "anthropic", "gemini", "openrouter"];
const localCatalog = [{ id: "qwen3-vl:2b", label: "Qwen3-VL 2B", size: "1.9 GB", memory: 7.5e9, storage: 3e9, required: "8 GB RAM" }, { id: "qwen3-vl:4b", label: "Qwen3-VL 4B", size: "3.3 GB", memory: 11.5e9, storage: 5e9, required: "12 GB RAM" }];
const choices = [
  { id: "codex", label: "Use ChatGPT", icon: MessageCircle, description: "Sign in with your ChatGPT account." },
  { id: "claude", label: "Use Claude", icon: Sparkles, description: "Sign in with your Claude account." },
  { id: "local", label: "On this device", icon: Cpu, description: "Download a private vision model." },
  { id: "key", label: "API key", icon: KeyRound, description: "Connect a model provider." },
  { id: "custom", label: "Custom server", icon: Server, description: "Connect an OpenAI-compatible endpoint." },
];
const account = (provider: string) => provider === "codex" || provider === "claude";
const groupOf = (provider: string) => apiProviders.includes(provider) ? "key" : ["ollama", "lmstudio"].includes(provider) ? "local" : provider === "demo" ? "" : provider;
export const providerName = (id: string) => names[id] ?? id;

export function detectKeyProvider(value: string): string | null {
  if (/^sk-ant-/.test(value)) return "anthropic";
  if (/^sk-or-/.test(value)) return "openrouter";
  if (/^AIza/.test(value)) return "gemini";
  if (/^sk-(proj-|svcacct-)/.test(value)) return "openai";
  if (/^sk-/.test(value)) return "openai";
  return null;
}
const keyLooksValid = (value: string) => value.length >= 16 && !/\s/.test(value);
function recommend(provider: string, models: string[], current?: string) {
  if (current && models.includes(current)) return current;
  if (models.includes(defaults[provider])) return defaults[provider];
  return models.find(model => /qwen.*vl|llava|vision|gpt-4o|gpt-5|claude|gemini/i.test(model) && !/audio|realtime|embedding|tts|image-gen/i.test(model)) ?? models[0] ?? "";
}
const gb = (value: number) => `${(value / 1e9).toFixed(value > 10e9 ? 0 : 1)} GB`;

export const ConnectionPanel: React.FC<{ onConnected?: () => void; onBusyChange?: (busy: boolean) => void; initialProvider?: string }> = ({ onConnected, onBusyChange, initialProvider }) => {
  const s = useOpenfallStore();
  const [group, setGroup] = useState(groupOf(s.provider));
  const [provider, setProvider] = useState(s.provider === "demo" ? "" : s.provider);
  const [model, setModel] = useState(s.model === "scripted" ? "" : s.model);
  const [endpoint, setEndpoint] = useState(s.custom_endpoint ?? "");
  const [key, setKey] = useState("");
  const [models, setModels] = useState<string[]>(s.provider !== "demo" && s.model ? [s.model] : []);
  const [busy, setBusy] = useState(false);
  const [stage, setStage] = useState<"idle"|"signing"|"discovering"|"verifying"|"done"|"error">("idle");
  const [message, setMessage] = useState("");
  const [hardware, setHardware] = useState<LocalSetupInfo | null>(null);
  const [localChoice, setLocalChoice] = useState(localCatalog[0].id);
  const [localRunning, setLocalRunning] = useState(false);
  const [localLoading, setLocalLoading] = useState(false);
  const kickoff = useRef(false);
  const existingChecked = useRef(false);
  const secretName = PROVIDER_SECRET_KEY[provider];
  const hasKey = !!secretName && s.configured_secrets.includes(secretName) && (provider !== "custom" || endpoint === s.custom_endpoint);
  const detected = detectKeyProvider(key.trim());
  const verified = stage === "done";
  const savedAccount = account(group) && group === s.provider && !!s.model;
  const progress = s.localModelProgress;

  useEffect(() => { onBusyChange?.(busy); }, [busy, onBusyChange]);
  useEffect(() => { void s.listSecrets().catch(() => {}); }, [s.listSecrets]);
  useEffect(() => {
    if (initialProvider || existingChecked.current || !s.initialized || !s.native_engine || s.provider === "demo" || provider !== s.provider) return;
    let alive = true;
    const timer=window.setTimeout(()=>{
      existingChecked.current = true;
      setBusy(true); setStage("discovering");
      void s.testConnection({provider:s.provider, ...(s.provider === "custom" && {endpoint:s.custom_endpoint ?? undefined})}).then(found=>{
      if (!alive) return;
      const picked = recommend(s.provider, found, s.model === "default" && s.provider === "codex" ? undefined : s.model);
      setModels([...new Set([...(picked ? [picked] : []), ...found, s.model].filter(Boolean))]); setModel(picked || s.model);
      setStage("done");
      if (s.provider === "codex" && s.model === "default" && picked && picked !== "default") void s.setConfig({model:picked}).catch(error=>setMessage(String(error)));
    }).catch(error=>{if(alive){setStage("error");setMessage(String(error));}}).finally(()=>{if(alive)setBusy(false)});
    },0);
    return ()=>{alive=false;window.clearTimeout(timer)};
  }, [initialProvider,s.initialized,s.native_engine,s.provider,s.custom_endpoint,provider,s.testConnection]);

  const connect = async (which: string, signIn = false, proposedModel?: string) => {
    existingChecked.current = true;
    setBusy(true); setMessage(""); setProvider(which); setStage(signIn ? "signing" : "discovering");
    try {
      if (signIn) { await s.connectAccount(which); setStage("discovering"); }
      const draft = { provider: which, ...(which === "custom" ? { endpoint: endpoint.trim() } : {}), ...(key.trim() && (apiProviders.includes(which) || which === "custom") ? {apiKey:key.trim()} : {}) };
      const found = await s.testConnection(draft);
      setModels(found);
      const picked = recommend(which, found, proposedModel || (which === s.provider ? s.model : undefined));
      if (!picked) throw new Error("No models are available. Load a model on your server and try again.");
      setModel(picked);
      setStage("verifying");
      if (account(which)) await s.testConnection({provider:which, model:picked});
      await s.setConfig({provider:which, model:picked, ...(which === "custom" && {customEndpoint:endpoint.trim()})});
      const secret = PROVIDER_SECRET_KEY[which];
      if (secret && key.trim()) { await s.saveSecret(secret,key.trim()); setKey(""); }
      setStage("done"); setMessage(`${providerName(which)} is connected.`); onConnected?.();
    } catch (error) { setStage("error"); setMessage(String(error)); }
    finally { setBusy(false); }
  };

  useEffect(() => {
    if (initialProvider && !kickoff.current) {
      kickoff.current = true; setGroup(groupOf(initialProvider)); setProvider(initialProvider);
      if (account(initialProvider)) void connect(initialProvider, true);
    }
  }, [initialProvider]);

  useEffect(() => {
    if (group !== "local") return;
    let mounted = true;
    setLocalLoading(true);
    void Promise.allSettled([s.localSetupInfo(), s.discoverLocalModels()]).then(results => {
      if (!mounted) return;
      if (results[0].status === "fulfilled") setHardware(results[0].value);
      else setMessage(String(results[0].reason));
      setLocalLoading(false);
    });
    return () => { mounted = false; };
  }, [group, s.localSetupInfo, s.discoverLocalModels]);

  const choose = (id: string) => {
    setGroup(id); setProvider(id === "key" ? "" : id === "local" ? "ollama" : id);
    setModel(""); setKey(""); setModels([]); setStage("idle"); setMessage("");
    if (account(id)) void connect(id,id !== s.provider);
  };
  const changeModel = async (next: string) => {
    setModel(next);
    if (savedAccount) {
      try { await s.setConfig({model:next}); setStage("done"); setMessage("Model updated."); }
      catch(error){setModel(s.model);setMessage(String(error));}
      return;
    }
    await connect(provider, false, next);
  };
  const download = async () => {
    setLocalRunning(true); setBusy(true); setMessage(""); setStage("discovering");
    try { await s.downloadLocalModel(localChoice); await connect("ollama", false, localChoice); }
    catch(error) { setStage("error"); setMessage(String(error)); }
    finally { setLocalRunning(false); setBusy(false); }
  };
  const skip = async () => {
    setBusy(true);
    try { await s.setConfig({provider:"demo",model:"scripted"}); setGroup(""); setProvider(""); setStage("idle"); setMessage("Direct commands are available without AI."); onConnected?.(); }
    catch(error) { setMessage(String(error)); } finally { setBusy(false); }
  };
  const selectedLocal = localCatalog.find(item => item.id === localChoice)!;
  const enoughMemory = !!hardware && hardware.memory_bytes >= selectedLocal.memory;
  const enoughStorage = !!hardware && hardware.free_bytes >= selectedLocal.storage;
  const picker = models.length > 0 && <div className="field-group model-picker"><label className="field-label" htmlFor="model-choice">Model</label>
    <select id="model-choice" className="select" value={model} disabled={busy} onChange={event=>void changeModel(event.target.value)}>{models.map(id=><option key={id} value={id}>{id === "default" ? "Automatic (provider default)" : id}{id === model ? " · Selected" : ""}</option>)}</select></div>;
  const check = (done: boolean, running: boolean) => done ? <Check size={17} className="flow-check"/> : running ? <LoaderCircle size={17} className="flow-spinner"/> : <span className="flow-wait"/>;

  return <div className="connection-panel" data-view={group || "choices"}>
    {!initialProvider && group && <button className="plain-button connection-back" type="button" disabled={busy} onClick={()=>{setGroup("");setProvider("");setKey("");setModels([]);setStage("idle");setMessage("");}}>← Change connection type</button>}
    {!initialProvider && !group && <div className="connection-options" role="group" aria-label="Connection type">
      {choices.map(item=><button key={item.id} type="button" disabled={busy} className={group===item.id?"chosen":""} onClick={()=>choose(item.id)} aria-pressed={group===item.id}><item.icon size={20} strokeWidth={1.65}/><span><strong>{item.label}</strong><small>{item.description}</small></span></button>)}
    </div>}
    {savedAccount && <div className="connection-flow"><div className="connection-flow-title"><strong>{providerName(group)} is connected</strong><small>Choose the model you want to work with.</small></div>{picker}<button type="button" className="btn-secondary wide-button" disabled={busy} onClick={()=>{setBusy(true);void s.testConnection({provider:group}).then(found=>{setModels([...new Set([s.model,...found])]);setMessage("Models refreshed.");setStage("done");}).catch(error=>setMessage(String(error))).finally(()=>setBusy(false));}}>{busy?"Refreshing models…":"Refresh models"}</button><button className="plain-button" disabled={busy} onClick={()=>void connect(group,true)}>Reconnect account</button></div>}
    {account(group) && !savedAccount && <div className="connection-flow">
      <div className="connection-flow-title"><strong>{verified?`${providerName(group)} is connected`:`Connect ${providerName(group)}`}</strong><small>{verified?"You can change the model any time.":"Openfall prepares the official connector and opens your browser for sign-in."}</small></div>
      <div className="flow-row">{check(["discovering","verifying","done"].includes(stage),stage==="signing")}<span><strong>Prepare connector and sign in</strong><small>Use your existing account in your browser.</small></span></div>
      <div className="flow-row">{check(["verifying","done"].includes(stage),stage==="discovering")}<span><strong>Find available models</strong><small>Choose a default automatically.</small></span></div>
      <div className="flow-row">{check(verified,stage==="verifying")}<span><strong>Verify connection</strong><small>{verified?model:"Check the selected model."}</small></span></div>
      {picker}
      {!busy && !verified && <button className="btn btn-primary wide-button" onClick={()=>void connect(group,true)}>Sign in with {providerName(group)}</button>}
      <a className="release-link" href={group==="codex"?"https://developers.openai.com/codex/cli":"https://code.claude.com/docs/en/setup"} target="_blank" rel="noreferrer">Connector help <ArrowUpRight size={12}/></a>
    </div>}
    {group==="key" && <div className="connection-flow">
      <div className="connection-flow-title"><strong>Paste your API key</strong><small>We’ll suggest a provider from its format, then verify it with that provider.</small></div>
      <div className="key-entry"><input id="provider-key" className="input" type="password" autoComplete="off" value={key} disabled={busy} placeholder={hasKey?"Saved in your system keychain":"Paste API key"} onChange={event=>{const value=event.target.value;setKey(value);setStage("idle");setMessage("");setModels([]);const found=detectKeyProvider(value.trim());if(found)setProvider(found);}}/>{detected&&<span className="key-detected">{providerName(detected)}</span>}</div>
      <label className="field-label" htmlFor="provider-choice">Confirm provider</label><select id="provider-choice" className="select" value={provider} disabled={busy} onChange={event=>{setProvider(event.target.value);setStage("idle");setMessage("");setModels([]);}}><option value="">Choose a provider</option>{apiProviders.map(id=><option key={id} value={id}>{providerName(id)}</option>)}</select>
      <small className="field-hint">{key && !keyLooksValid(key.trim()) ? "Paste the complete key without spaces." : "Keys are sent only to the selected provider and saved in your system keychain after verification."}</small>
      {picker}<button className="btn btn-primary wide-button" disabled={busy || !provider || (!keyLooksValid(key.trim())&&!hasKey) || (!!detected&&detected!==provider)} onClick={()=>void connect(provider)}>{busy?"Checking key…":verified?"Verify again":"Verify & connect"}</button>
    </div>}
    {group==="local" && <div className="connection-flow">
      <div className="connection-flow-title"><strong>Private on this device</strong><small>Download a vision model to use with Ollama. Screen context stays on this device.</small></div>
      {localLoading?<p className="field-hint"><LoaderCircle size={13} className="flow-spinner"/> Checking this device…</p>:<>
        <div className="flow-row">{check(enoughMemory,false)}<span><strong>Memory</strong><small>{selectedLocal.required} recommended</small></span><small>{hardware?gb(hardware.memory_bytes):"Unavailable"}</small></div>
        <div className="flow-row">{check(enoughStorage,false)}<span><strong>Available storage</strong><small>{gb(selectedLocal.storage)} needed</small></span><small>{hardware?gb(hardware.free_bytes):"Unavailable"}</small></div>
        <div className="settings-radio-list">{localCatalog.map(item=><label className="settings-radio-row" key={item.id}><input type="radio" name="local-model" checked={localChoice===item.id} disabled={busy} onChange={()=>setLocalChoice(item.id)}/><span><strong>{item.label}</strong><small>{item.required} · {item.size}</small></span></label>)}</div>
        {localRunning && <div className="download-progress"><progress max={progress?.total||1} value={progress?.total?progress.completed:undefined}/><small>{progress?.status||"Preparing download…"}{progress?.total?` · ${gb(progress.completed)} / ${gb(progress.total)}`:""}</small></div>}
        <button className="btn btn-primary wide-button" disabled={busy || !enoughMemory || !enoughStorage} onClick={()=>void download()}>{localRunning?"Downloading…":"Download & connect"}</button>
        {(["ollama","lmstudio"] as const).map(id=>s.localModels[id].length>0&&<div className="field-group" key={id}><label className="field-label">Already installed · {providerName(id)}</label><select className="select" disabled={busy} value="" onChange={event=>{if(event.target.value)void connect(id,false,event.target.value)}}><option value="">Connect an installed model</option>{s.localModels[id].map(item=><option value={item} key={item}>{item}</option>)}</select></div>)}
        {picker}
      </>}
    </div>}
    {group==="custom" && <div className="connection-flow"><div className="connection-flow-title"><strong>Connect your own server</strong><small>Use an OpenAI-compatible endpoint.</small></div><label className="field-label" htmlFor="server-url">Server base URL</label><input id="server-url" className="input" value={endpoint} disabled={busy} placeholder="http://localhost:1234/v1" onChange={event=>{setEndpoint(event.target.value);setStage("idle");}}/><label className="field-label" htmlFor="custom-key">API key (optional)</label><input id="custom-key" className="input" type="password" value={key} disabled={busy} onChange={event=>setKey(event.target.value)} placeholder={hasKey?"Saved in keychain":"If required"}/>{picker}<button className="btn btn-primary" disabled={busy||!endpoint.trim()} onClick={()=>void connect("custom")}>{busy?"Connecting…":"Connect & verify"}</button></div>}
    {message&&<p className={verified?"connection-message success":"connection-message"} role="status">{message}</p>}
    {!onConnected&&!initialProvider&&<button type="button" className="plain-button" disabled={busy} onClick={()=>void skip()}><Link2 size={14}/> Continue without AI</button>}
  </div>;
};
