import React, { useEffect, useState } from "react";
import { BrandMark } from "./BrandMark";
import {
  CheckCircle2,
  ChevronLeft,
  ChevronRight,
  Cpu,
  Download,
  KeyRound,
  Mic,
  Monitor,
  RefreshCw,
  Rocket,
  ShieldCheck,
  Sliders,
  Trash2,
  AlertCircle,
} from "lucide-react";
import {
  PROVIDER_SECRET_KEY,
  useOpenfallStore,
} from "./useOpenfallStore";

const STEPS = [
  "Privacy",
  "AI provider",
  "Decision strategy",
  "Voice",
  "Safety & modes",
  "Permissions",
];

const PROVIDER_DEFAULTS: Record<string, string> = {
  openai: "gpt-4o-mini",
  anthropic: "claude-3-5-sonnet-latest",
  gemini: "gemini-2.5-flash",
  openrouter: "openai/gpt-4o-mini",
  ollama: "qwen2.5:7b",
  lmstudio: "local-model",
  demo: "scripted",
};

export const OnboardingWindow: React.FC = () => {
  const [step, setStep] = useState(0);
  const [secretDraft, setSecretDraft] = useState("");
  const [savingSecret, setSavingSecret] = useState(false);
  const [busyModel, setBusyModel] = useState<string | null>(null);
  const [statusMsg, setStatusMsg] = useState<string | null>(null);

  const provider = useOpenfallStore((s) => s.provider);
  const model = useOpenfallStore((s) => s.model);
  const decideModel = useOpenfallStore((s) => s.decide_model);
  const sttBackend = useOpenfallStore((s) => s.stt_backend);
  const ttsEnabled = useOpenfallStore((s) => s.tts_enabled);
  const perceptionScope = useOpenfallStore((s) => s.perception_scope);
  const driveOptIn = useOpenfallStore((s) => s.drive_opt_in);
  const configuredSecrets = useOpenfallStore((s) => s.configured_secrets);
  const onnxModelsInfo = useOpenfallStore((s) => s.onnxModelsInfo);
  const localModels = useOpenfallStore((s) => s.localModels);
  const permissions = useOpenfallStore((s) => s.permissions);

  const setConfig = useOpenfallStore((s) => s.setConfig);
  const setMode = useOpenfallStore((s) => s.setMode);
  const saveSecret = useOpenfallStore((s) => s.saveSecret);
  const listSecrets = useOpenfallStore((s) => s.listSecrets);
  const listOnnxModels = useOpenfallStore((s) => s.listOnnxModels);
  const downloadOnnxModel = useOpenfallStore((s) => s.downloadOnnxModel);
  const removeOnnxModel = useOpenfallStore((s) => s.removeOnnxModel);
  const checkPermissions = useOpenfallStore((s) => s.checkPermissions);
  const discoverLocalModels = useOpenfallStore((s) => s.discoverLocalModels);
  const completeOnboarding = useOpenfallStore((s) => s.completeOnboarding);

  useEffect(() => {
    void listSecrets().catch(() => {});
    void listOnnxModels().catch(() => {});
  }, [listSecrets, listOnnxModels]);

  useEffect(() => {
    if (provider === "ollama" || provider === "lmstudio") {
      void discoverLocalModels().catch(() => {});
    }
  }, [provider, discoverLocalModels]);

  useEffect(() => {
    if (step === 5) {
      void checkPermissions().catch(() => {});
    }
  }, [step, checkPermissions]);

  const secretKeyForProvider = PROVIDER_SECRET_KEY[provider];
  const hasSecretForProvider = secretKeyForProvider
    ? configuredSecrets.includes(secretKeyForProvider)
    : true;

  const handleSaveSecret = async () => {
    if (!secretKeyForProvider || !secretDraft.trim()) return;
    setSavingSecret(true);
    setStatusMsg(null);
    try {
      await saveSecret(secretKeyForProvider, secretDraft.trim());
      setSecretDraft("");
      setStatusMsg(`Saved ${secretKeyForProvider} to OS Keyring.`);
    } catch (err) {
      setStatusMsg(
        err instanceof Error ? err.message : "Failed to save secret."
      );
    } finally {
      setSavingSecret(false);
    }
  };

  const handleDownloadOnnx = async (key: string) => {
    setBusyModel(key);
    setStatusMsg(null);
    try {
      await downloadOnnxModel(key);
      setStatusMsg(`Installed ONNX model ${key}.`);
    } catch (err) {
      setStatusMsg(
        err instanceof Error ? err.message : `Failed to install ${key}.`
      );
    } finally {
      setBusyModel(null);
    }
  };

  const handleRemoveOnnx = async (key: string) => {
    setBusyModel(key);
    try {
      await removeOnnxModel(key);
    } finally {
      setBusyModel(null);
    }
  };

  const handleFinish = async () => {
    try {
      await completeOnboarding();
      setStatusMsg("Setup complete. Openfall is ready.");
    } catch (err) {
      setStatusMsg(err instanceof Error ? err.message : "Could not complete setup.");
    }
  };

  return (
    <div className="panel-shell onboarding-shell">
      <aside className="panel-sidebar onboarding-sidebar">
        <BrandMark size={36} />
        <div className="setup-intro">
          <h1>Make it yours.</h1>
          <p>Set up your desktop assistant in six quick steps.</p>
        </div>
        <nav className="stepper" aria-label="Onboarding steps">
        {STEPS.map((label, idx) => (
          <button
            key={label}
            type="button"
            className={`step-pill ${
              idx === step ? "current" : idx < step ? "done" : ""
            }`}
            aria-current={idx === step ? "step" : undefined}
            onClick={() => setStep(idx)}
          >
            <span className="step-number">{idx < step ? <CheckCircle2 size={15} /> : idx + 1}</span>
            <span>{label}</span>
          </button>
        ))}
        </nav>
        <div className="setup-progress">
          <div><span>Step {step + 1} of {STEPS.length}</span><span>{Math.round((step + 1) / STEPS.length * 100)}%</span></div>
          <div className="setup-progress-track"><span style={{ width: `${(step + 1) / STEPS.length * 100}%` }} /></div>
        </div>
      </aside>
      <main className="panel-content onboarding-content">
        <header className="panel-header">
          <span className="section-kicker">SETUP</span>
          <h2 className="panel-title">{STEPS[step]}</h2>
        </header>

      {step === 0 && (
        <div className="card">
          <h2 className="card-title">
            <ShieldCheck size={17} />
            Choose what Openfall can see
          </h2>
          <p className="panel-subtitle">
            Openfall's desktop and local Brain communicate securely on your device. No analytics are collected, and password fields are excluded. Your configured AI provider receives the inputs needed to perform requests.
          </p>
          <fieldset className="privacy-choices">
            <legend className="field-label">Default screen access</legend>
            <label className="privacy-choice">
              <Monitor size={21} />
              <span><strong>Entire screen</strong><small>Openfall can use the visible desktop to understand your request.</small></span>
              <input type="radio" name="screen-scope" checked={perceptionScope === "fullscreen_pixels"}
                onChange={() => void setConfig({ perceptionScope: "fullscreen_pixels" })} />
            </label>
            <label className="privacy-choice">
              <ShieldCheck size={21} />
              <span><strong>Private app only</strong><small>Openfall sees only the selected app. Other windows are masked.</small></span>
              <input type="radio" name="screen-scope" checked={perceptionScope === "private_app"}
                onChange={() => void setConfig({ perceptionScope: "private_app" })} />
            </label>
          </fieldset>
        </div>
      )}

      {step === 1 && (
        <div className="card">
          <h2 className="card-title">
            <KeyRound size={17} />
            Connect your AI provider
          </h2>
          <p className="panel-subtitle">
            API keys are stored exclusively in Windows Credential Manager or
            macOS Keychain and injected only into the local Brain process.
          </p>
          <div className="field-grid">
            <div className="field-group">
              <label className="field-label" htmlFor="onb-provider">
                Primary AI Provider
              </label>
              <select
                id="onb-provider"
                className="select"
                value={provider}
                onChange={(e) => {
                  const next = e.target.value;
                  void setConfig({
                    provider: next,
                    model: PROVIDER_DEFAULTS[next] ?? model,
                  });
                }}
              >
                <option value="openai">OpenAI</option>
                <option value="anthropic">Anthropic</option>
                <option value="gemini">Google Gemini</option>
                <option value="openrouter">OpenRouter</option>
                <option value="ollama">Ollama (127.0.0.1:11434)</option>
                <option value="lmstudio">LM Studio (127.0.0.1:1234)</option>
                <option value="demo">Demo Scripted (Offline)</option>
              </select>
            </div>
            <div className="field-group">
              <label className="field-label" htmlFor="onb-model">
                Model Name
              </label>
              <input
                id="onb-model"
                className="input"
                value={model}
                onChange={(e) => void setConfig({ model: e.target.value })}
                placeholder="gpt-4o-mini"
              />
              {(provider === "ollama" || provider === "lmstudio") && (
                <div
                  style={{
                    display: "flex",
                    gap: "6px",
                    marginTop: "6px",
                    alignItems: "center",
                  }}
                >
                  <select
                    aria-label="Discovered local models"
                    className="select"
                    value=""
                    onChange={(e) => {
                      if (e.target.value) {
                        void setConfig({ model: e.target.value });
                      }
                    }}
                  >
                    <option value="">
                      {localModels[provider].length > 0
                        ? `Select discovered ${provider} model...`
                        : `No ${provider} models detected`}
                    </option>
                    {localModels[provider].map((mName) => (
                      <option key={mName} value={mName}>
                        {mName}
                      </option>
                    ))}
                  </select>
                  <button
                    type="button"
                    className="btn-secondary"
                    onClick={() => void discoverLocalModels()}
                  >
                    Scan
                  </button>
                </div>
              )}
            </div>
          </div>

          {secretKeyForProvider ? (
            <div className="field-group">
              <label className="field-label" htmlFor="onb-secret">
                {secretKeyForProvider}{" "}
                <span
                  className={hasSecretForProvider ? "status-ok" : "status-warn"}
                >
                  ({hasSecretForProvider ? "Configured in OS Keyring" : "Not set"})
                </span>
              </label>
              <div style={{ display: "flex", gap: 8 }}>
                <input
                  id="onb-secret"
                  type="password"
                  className="input"
                  value={secretDraft}
                  onChange={(e) => setSecretDraft(e.target.value)}
                  placeholder="Paste API key (stored in OS Keyring)"
                />
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={savingSecret || !secretDraft.trim()}
                  onClick={() => void handleSaveSecret()}
                >
                  Save Key
                </button>
              </div>
            </div>
          ) : (
            <p className="panel-subtitle">
              No API key required for local/demo provider{" "}
              <strong>{provider}</strong>.
            </p>
          )}
        </div>
      )}

      {step === 2 && (
        <div className="card">
          <h2 className="card-title">
            <Cpu size={17} />
            Choose how Openfall plans
          </h2>
          <p className="panel-subtitle">
            Decides whether a request runs as a fast ~1 ms local command,
            single-step background action, multi-step plan, or guide overlay.
          </p>
          <div className="field-group">
            <label className="field-label" htmlFor="onb-decide">
              Decision Strategy
            </label>
            <select
              id="onb-decide"
              className="select"
              value={
                decideModel.startsWith("structured:")
                  ? "structured"
                  : decideModel === "openai"
                  ? "openai"
                  : "local"
              }
              onChange={(e) => {
                const val = e.target.value;
                if (val === "openai") {
                  void setConfig({ decideModel: "openai" });
                } else if (val === "structured") {
                  void setConfig({
                    decideModel: `structured:${
                      provider === "demo" ? "openai" : provider
                    }`,
                  });
                } else {
                  void setConfig({ decideModel: "local" });
                }
              }}
            >
              <option value="local">
                local — Zero-latency deterministic heuristic fallback
              </option>
              <option value="openai">
                openai — Fast OpenAI structured decision model
              </option>
              <option value="structured">
                structured:&lt;provider&gt; — Structured JSON via selected
                provider
              </option>
            </select>
          </div>
          <div className="field-group">
            <label className="field-label" htmlFor="onb-decide-raw">
              Decide Model Specifier
            </label>
            <input
              id="onb-decide-raw"
              className="input"
              value={decideModel}
              onChange={(e) => void setConfig({ decideModel: e.target.value })}
              placeholder="local | openai | structured:anthropic"
            />
          </div>
        </div>
      )}

      {step === 3 && (
        <div className="card">
          <h2 className="card-title">
            <Mic size={17} />
            Set up voice input
          </h2>
          <div className="field-grid">
            <div className="field-group">
              <label className="field-label" htmlFor="onb-stt">
                Speech-to-Text Backend
              </label>
              <select
                id="onb-stt"
                className="select"
                value={sttBackend}
                onChange={(e) => void setConfig({ sttBackend: e.target.value })}
              >
                <option value="auto">Auto (Local ONNX -&gt; whisper.cpp -&gt; Cloud)</option>
                <option value="local_onnx">On-Device ONNX STT</option>
                <option value="whisper_cpp">whisper.cpp Loopback (127.0.0.1:8080)</option>
                <option value="cloud">Cloud STT</option>
              </select>
            </div>
            <div className="field-group">
              <label className="field-label">Spoken Narration (TTS)</label>
              <label
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: 8,
                  fontSize: 13,
                  paddingTop: 7,
                }}
              >
                <input
                  type="checkbox"
                  checked={ttsEnabled}
                  onChange={(e) =>
                    void setConfig({ ttsEnabled: e.target.checked })
                  }
                />
                Enable OS native TTS narration (off by default)
              </label>
            </div>
          </div>

          <div className="field-group">
            <span className="field-label">
              Optional 1-Click On-Device ONNX STT Models
            </span>
            {onnxModelsInfo.map((m) => (
              <div key={m.key} className="toggle-row">
                <div>
                  <div style={{ fontSize: 13, fontWeight: 500 }}>{m.key}</div>
                  <div style={{ fontSize: 11, color: "var(--muted)" }}>
                    {m.repo_id}
                  </div>
                </div>
                {m.installed ? (
                  <button
                    type="button"
                    className="btn btn-danger"
                    disabled={busyModel === m.key}
                    onClick={() => void handleRemoveOnnx(m.key)}
                  >
                    <Trash2 size={13} />
                    Remove
                  </button>
                ) : (
                  <button
                    type="button"
                    className="btn"
                    disabled={busyModel === m.key}
                    onClick={() => void handleDownloadOnnx(m.key)}
                  >
                    <Download size={13} />
                    {busyModel === m.key ? "Downloading..." : "Download"}
                  </button>
                )}
              </div>
            ))}
          </div>
        </div>
      )}

      {step === 4 && (
        <div className="card">
          <h2 className="card-title">
            <Sliders size={17} />
            Stay in control
          </h2>
          <div style={{ display: "grid", gap: 8, fontSize: 12.5 }}>
            <div>
              <strong>Background (Default):</strong> Uses native OS
              accessibility controls without moving your mouse cursor.
            </div>
            <div>
              <strong>Dry-run:</strong> Plans and logs every step as a safe
              no-op simulation.
            </div>
            <div>
              <strong>Guide:</strong> Draws arrows, highlights, and answer cards
              on screen; mutating actions are blocked in Rust. Press{" "}
              <code>Esc</code> to clear.
            </div>
            <div>
              <strong>Drive (Opt-in):</strong> Dispatches tagged physical input
              and immediately yields on untagged human mouse movement.
            </div>
            <div>
              <strong>Safety Pill &amp; Emergency Stop:</strong> Sensitive
              actions (messaging, email, deletion, payments, credentials, Live
              tools) pause for a 30-second <code>Cancel</code> /{" "}
              <code>Allow Now</code> pill. Double-press <code>Esc</code> anytime
              for an immediate emergency stop.
            </div>
          </div>

          <div className="toggle-row">
            <div>
              <div style={{ fontSize: 13, fontWeight: 500 }}>
                Explicitly Opt In to Drive Mode
              </div>
              <div style={{ fontSize: 11.5, color: "var(--muted)" }}>
                Off by default. You can toggle this anytime in Settings.
              </div>
            </div>
            <input
              type="checkbox"
              checked={driveOptIn}
              onChange={(e) => {
                const checked = e.target.checked;
                void setConfig({ driveOptIn: checked });
                if (!checked && useOpenfallStore.getState().mode === "drive") {
                  void setMode("background", false);
                }
              }}
            />
          </div>
        </div>
      )}

      {step === 5 && (
        <div className="card">
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
            }}
          >
            <h2 className="card-title">
              <Rocket size={17} />
              Allow desktop access
            </h2>
            <button
              type="button"
              className="btn"
              onClick={() => void checkPermissions()}
            >
              <RefreshCw size={13} />
              Re-check
            </button>
          </div>

          <div className="toggle-row">
            <span>Accessibility Control ({permissions?.os ?? "desktop"})</span>
            {permissions?.accessibility ? (
              <span className="status-ok">
                <CheckCircle2 size={14} style={{ verticalAlign: "middle" }} />{" "}
                Granted
              </span>
            ) : (
              <span className="status-warn">
                <AlertCircle size={14} style={{ verticalAlign: "middle" }} />{" "}
                Check OS Accessibility Settings
              </span>
            )}
          </div>
          <div className="toggle-row">
            <span>Screen Capture</span>
            {permissions?.screenRecording ? (
              <span className="status-ok">
                <CheckCircle2 size={14} style={{ verticalAlign: "middle" }} />{" "}
                Granted
              </span>
            ) : (
              <span className="status-warn">
                <AlertCircle size={14} style={{ verticalAlign: "middle" }} />{" "}
                Check Screen Recording Permission
              </span>
            )}
          </div>
          <div className="toggle-row">
            <span>Microphone Input</span>
            {permissions?.mic ? (
              <span className="status-ok">
                <CheckCircle2 size={14} style={{ verticalAlign: "middle" }} />{" "}
                Ready
              </span>
            ) : (
              <span className="status-warn">
                <AlertCircle size={14} style={{ verticalAlign: "middle" }} />{" "}
                Prompt on first PTT press
              </span>
            )}
          </div>
        </div>
      )}

      {statusMsg && (
        <div className="panel-notice" role="status">
          {statusMsg}
        </div>
      )}

      <div className="onboarding-actions">
        <button
          type="button"
          className="btn"
          disabled={step === 0}
          onClick={() => setStep((s) => Math.max(0, s - 1))}
        >
          <ChevronLeft size={14} />
          Back
        </button>

        {step < 5 ? (
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => setStep((s) => Math.min(5, s + 1))}
          >
            Next
            <ChevronRight size={14} />
          </button>
        ) : (
          <button
            type="button"
            className="btn btn-success"
            onClick={() => void handleFinish()}
          >
            <Rocket size={14} />
            Launch Openfall
          </button>
        )}
      </div>
      </main>
    </div>
  );
};
