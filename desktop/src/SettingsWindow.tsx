import React, { useEffect, useState } from "react";
import {
  BookOpen,
  Cpu,
  Download,
  KeyRound,
  Play,
  Plus,
  Radio,
  Shield,
  Trash2,
} from "lucide-react";
import {
  SECRET_KEY_NAMES,
  useOpenfallStore,
  type ExecutionMode,
  type PerceptionScope,
} from "./useOpenfallStore";

type SettingsTab = "models" | "secrets" | "safety" | "voice" | "routines";

export const SettingsWindow: React.FC = () => {
  const [tab, setTab] = useState<SettingsTab>("models");
  const [secretInputs, setSecretInputs] = useState<Record<string, string>>({});
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [busyModel, setBusyModel] = useState<string | null>(null);
  const [appKeyDraft, setAppKeyDraft] = useState("notepad");
  const [appNotesDraft, setAppNotesDraft] = useState("");
  const [routineName, setRoutineName] = useState("");
  const [routineDesc, setRoutineDesc] = useState("");
  const [routineStepsJson, setRoutineStepsJson] = useState(
    '[{"kind":"say","text":"Routine ready"}]'
  );
  const [notice, setNotice] = useState<string | null>(null);

  const mode = useOpenfallStore((s) => s.mode);
  const driveOptIn = useOpenfallStore((s) => s.drive_opt_in);
  const provider = useOpenfallStore((s) => s.provider);
  const model = useOpenfallStore((s) => s.model);
  const decideModel = useOpenfallStore((s) => s.decide_model);
  const sttBackend = useOpenfallStore((s) => s.stt_backend);
  const ttsEnabled = useOpenfallStore((s) => s.tts_enabled);
  const perceptionScope = useOpenfallStore((s) => s.perception_scope);
  const liveMode = useOpenfallStore((s) => s.live_mode);
  const configuredSecrets = useOpenfallStore((s) => s.configured_secrets);
  const onnxModelsInfo = useOpenfallStore((s) => s.onnxModelsInfo);
  const routines = useOpenfallStore((s) => s.routines);
  const routineProposals = useOpenfallStore((s) => s.routineProposals);
  const localModels = useOpenfallStore((s) => s.localModels);
  const boundTarget = useOpenfallStore((s) => s.bound_target);
  const runningApps = useOpenfallStore((s) => s.runningApps);

  const setConfig = useOpenfallStore((s) => s.setConfig);
  const setMode = useOpenfallStore((s) => s.setMode);
  const saveSecret = useOpenfallStore((s) => s.saveSecret);
  const deleteSecret = useOpenfallStore((s) => s.deleteSecret);
  const listSecrets = useOpenfallStore((s) => s.listSecrets);
  const listRunningApps = useOpenfallStore((s) => s.listRunningApps);
  const selectPrivateTarget = useOpenfallStore((s) => s.selectPrivateTarget);
  const listOnnxModels = useOpenfallStore((s) => s.listOnnxModels);
  const downloadOnnxModel = useOpenfallStore((s) => s.downloadOnnxModel);
  const removeOnnxModel = useOpenfallStore((s) => s.removeOnnxModel);
  const listRoutines = useOpenfallStore((s) => s.listRoutines);
  const saveRoutine = useOpenfallStore((s) => s.saveRoutine);
  const deleteRoutine = useOpenfallStore((s) => s.deleteRoutine);
  const runRoutine = useOpenfallStore((s) => s.runRoutine);
  const listRoutineProposals = useOpenfallStore((s) => s.listRoutineProposals);
  const dismissRoutineProposal = useOpenfallStore(
    (s) => s.dismissRoutineProposal
  );
  const discoverLocalModels = useOpenfallStore((s) => s.discoverLocalModels);
  const getAppNotes = useOpenfallStore((s) => s.getAppNotes);
  const setAppNotes = useOpenfallStore((s) => s.setAppNotes);

  useEffect(() => {
    void listSecrets().catch(() => {});
    void listOnnxModels().catch(() => {});
    void listRoutines().catch(() => {});
    void listRoutineProposals().catch(() => {});
    void listRunningApps().catch(() => {});
  }, [
    listSecrets,
    listOnnxModels,
    listRoutines,
    listRoutineProposals,
    listRunningApps,
  ]);

  useEffect(() => {
    if (provider === "ollama" || provider === "lmstudio") {
      void discoverLocalModels().catch(() => {});
    }
  }, [provider, discoverLocalModels]);

  const handleSaveSecret = async (keyName: string) => {
    const val = (secretInputs[keyName] || "").trim();
    if (!val) return;
    setBusyKey(keyName);
    try {
      await saveSecret(keyName, val);
      setSecretInputs((prev) => ({ ...prev, [keyName]: "" }));
      setNotice(`Saved ${keyName} to OS Keyring.`);
    } catch (err) {
      setNotice(err instanceof Error ? err.message : "Failed to save secret.");
    } finally {
      setBusyKey(null);
    }
  };

  const handleDeleteSecret = async (keyName: string) => {
    setBusyKey(keyName);
    try {
      await deleteSecret(keyName);
      setNotice(`Removed ${keyName} from OS Keyring.`);
    } catch (err) {
      setNotice(err instanceof Error ? err.message : "Failed to delete secret.");
    } finally {
      setBusyKey(null);
    }
  };

  const handleLoadAppNotes = async () => {
    const key = appKeyDraft.trim();
    if (!key) return;
    try {
      const res = await getAppNotes(key);
      setAppNotesDraft(res.notes);
      setNotice(`Loaded notes for "${key}".`);
    } catch (err) {
      setNotice(err instanceof Error ? err.message : "Could not load app notes.");
    }
  };

  const handleSaveAppNotes = async () => {
    const key = appKeyDraft.trim();
    if (!key) return;
    try {
      await setAppNotes(key, appNotesDraft);
      setNotice(`Saved secret-scrubbed notes for "${key}".`);
    } catch (err) {
      setNotice(err instanceof Error ? err.message : "Could not save app notes.");
    }
  };

  const handleSaveRoutine = async () => {
    const name = routineName.trim();
    if (!name) return;
    try {
      const parsed = JSON.parse(routineStepsJson);
      if (!Array.isArray(parsed)) {
        setNotice("Routine steps must be a JSON array.");
        return;
      }
      await saveRoutine({
        name,
        description: routineDesc.trim() || undefined,
        app_key: appKeyDraft.trim() || undefined,
        steps: parsed,
      });
      setRoutineName("");
      setRoutineDesc("");
      setNotice(`Saved routine "${name}".`);
    } catch (err) {
      setNotice(
        err instanceof Error ? err.message : "Invalid routine steps JSON."
      );
    }
  };

  return (
    <div className="panel-shell">
      <div className="panel-header">
        <div>
          <h1 className="panel-title">Openfall Settings</h1>
          <p className="panel-subtitle">
            Providers, OS Keyring secrets, execution guardrails, local ONNX STT,
            Live mode, and routines.
          </p>
        </div>
      </div>

      <div className="tabs-bar" role="tablist">
        <button
          type="button"
          className={`tab-btn ${tab === "models" ? "active" : ""}`}
          onClick={() => setTab("models")}
        >
          Models &amp; Scope
        </button>
        <button
          type="button"
          className={`tab-btn ${tab === "secrets" ? "active" : ""}`}
          onClick={() => setTab("secrets")}
        >
          OS Keyring Secrets
        </button>
        <button
          type="button"
          className={`tab-btn ${tab === "safety" ? "active" : ""}`}
          onClick={() => setTab("safety")}
        >
          Modes, Safety &amp; Live
        </button>
        <button
          type="button"
          className={`tab-btn ${tab === "voice" ? "active" : ""}`}
          onClick={() => setTab("voice")}
        >
          Voice &amp; ONNX STT
        </button>
        <button
          type="button"
          className={`tab-btn ${tab === "routines" ? "active" : ""}`}
          onClick={() => setTab("routines")}
        >
          Routines &amp; App Notes
        </button>
      </div>

      {tab === "models" && (
        <div className="card">
          <h2 className="card-title">
            <Cpu size={16} color="#38bdf8" />
            Provider, Model &amp; Fast Decide Configuration
          </h2>
          <div className="field-grid">
            <div className="field-group">
              <label className="field-label" htmlFor="set-provider">
                Provider
              </label>
              <select
                id="set-provider"
                className="select"
                value={provider}
                onChange={(e) => void setConfig({ provider: e.target.value })}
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
              <label className="field-label" htmlFor="set-model">
                Planner Model
              </label>
              <input
                id="set-model"
                className="input"
                value={model}
                onChange={(e) => void setConfig({ model: e.target.value })}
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
                        : `No ${provider} models discovered yet`}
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
            <div className="field-group">
              <label className="field-label" htmlFor="set-decide">
                Fast Decision Model
              </label>
              <input
                id="set-decide"
                className="input"
                value={decideModel}
                onChange={(e) => void setConfig({ decideModel: e.target.value })}
                placeholder="openai | structured:<provider> | local"
              />
            </div>
            <div className="field-group">
              <label className="field-label" htmlFor="set-scope">
                Perception Scope
              </label>
              <select
                id="set-scope"
                className="select"
                value={perceptionScope}
                onChange={(e) =>
                  void setConfig({
                    perceptionScope: e.target.value as PerceptionScope,
                  })
                }
              >
                <option value="fullscreen_pixels">fullscreen_pixels</option>
                <option value="private_app">private_app</option>
              </select>
            </div>
            <div className="field-group">
              <label className="field-label" htmlFor="set-target-app">
                Target App (Private / Background)
              </label>
              <div style={{ display: "flex", gap: "8px", alignItems: "center" }}>
                <select
                  id="set-target-app"
                  className="select"
                  value={
                    boundTarget
                      ? `${boundTarget.pid}:${boundTarget.start_time_ns}`
                      : ""
                  }
                  onChange={(e) => {
                    const val = e.target.value;
                    if (!val) {
                      void selectPrivateTarget(null);
                      return;
                    }
                    const found =
                      runningApps.find(
                        (app) => `${app.pid}:${app.start_time_ns}` === val
                      ) ?? null;
                    void selectPrivateTarget(found);
                  }}
                >
                  <option value="">Auto (last active non-Openfall app)</option>
                  {boundTarget &&
                    !runningApps.some(
                      (app) =>
                        app.pid === boundTarget.pid &&
                        app.start_time_ns === boundTarget.start_time_ns
                    ) && (
                      <option
                        value={`${boundTarget.pid}:${boundTarget.start_time_ns}`}
                      >
                        {boundTarget.app_name} (PID {boundTarget.pid})
                      </option>
                    )}
                  {runningApps.map((app) => (
                    <option
                      key={`${app.pid}:${app.start_time_ns}`}
                      value={`${app.pid}:${app.start_time_ns}`}
                    >
                      {app.app_name} (PID {app.pid})
                    </option>
                  ))}
                </select>
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={() => void listRunningApps()}
                >
                  Refresh
                </button>
              </div>
            </div>
          </div>
        </div>
      )}

      {tab === "secrets" && (
        <div className="card">
          <h2 className="card-title">
            <KeyRound size={16} color="#38bdf8" />
            OS Keyring Secrets (Never Saved to Disk)
          </h2>
          {SECRET_KEY_NAMES.map((keyName) => {
            const configured = configuredSecrets.includes(keyName);
            return (
              <div key={keyName} className="toggle-row">
                <div style={{ minWidth: 185 }}>
                  <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                    {keyName}
                  </div>
                  <div
                    className={configured ? "status-ok" : "status-warn"}
                    style={{ fontSize: 11 }}
                  >
                    {configured ? "Stored in OS Keyring" : "Not configured"}
                  </div>
                </div>
                <div style={{ display: "flex", gap: 8, flex: 1 }}>
                  <input
                    type="password"
                    className="input"
                    value={secretInputs[keyName] ?? ""}
                    onChange={(e) =>
                      setSecretInputs((prev) => ({
                        ...prev,
                        [keyName]: e.target.value,
                      }))
                    }
                    placeholder={configured ? "••••••••••••" : "Enter API key"}
                  />
                  <button
                    type="button"
                    className="btn btn-primary"
                    disabled={
                      busyKey === keyName ||
                      !(secretInputs[keyName] ?? "").trim()
                    }
                    onClick={() => void handleSaveSecret(keyName)}
                  >
                    Save
                  </button>
                  {configured && (
                    <button
                      type="button"
                      className="btn btn-danger"
                      disabled={busyKey === keyName}
                      onClick={() => void handleDeleteSecret(keyName)}
                    >
                      <Trash2 size={13} />
                    </button>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      )}

      {tab === "safety" && (
        <div className="card">
          <h2 className="card-title">
            <Shield size={16} color="#fbbf24" />
            Execution Modes, Drive Opt-In &amp; Live Mode
          </h2>

          <div className="field-group">
            <label className="field-label" htmlFor="set-mode">
              Active Execution Mode
            </label>
            <select
              id="set-mode"
              className="select"
              value={mode}
              onChange={(e) => {
                const next = e.target.value as ExecutionMode;
                if (next === "drive" && !driveOptIn) {
                  setNotice("Enable Drive Mode Opt-In below before activating Drive.");
                  return;
                }
                void setMode(next);
              }}
            >
              <option value="background">Background (Default)</option>
              <option value="dry_run">Dry-run (Simulation)</option>
              <option value="guide">Guide (Annotations only)</option>
              <option value="drive" disabled={!driveOptIn}>
                Drive (OS pointer input — opt-in)
              </option>
            </select>
          </div>

          <div className="toggle-row">
            <div>
              <div style={{ fontSize: 13, fontWeight: 600 }}>
                Explicit Drive Mode Opt-In
              </div>
              <div style={{ fontSize: 11.5, color: "#94a3b8" }}>
                Allows tagged SendInput / CGEvent OS input. Yields immediately
                if human mouse moves.
              </div>
            </div>
            <input
              type="checkbox"
              checked={driveOptIn}
              onChange={(e) => {
                const checked = e.target.checked;
                void setConfig({ driveOptIn: checked });
                if (!checked && mode === "drive") {
                  void setMode("background", false);
                }
              }}
            />
          </div>

          <div className="toggle-row">
            <div>
              <div
                style={{
                  fontSize: 13,
                  fontWeight: 600,
                  display: "flex",
                  alignItems: "center",
                  gap: 6,
                }}
              >
                <Radio size={14} color="#818cf8" />
                Live Mode (Gemini Live / OpenAI Realtime)
              </div>
              <div style={{ fontSize: 11.5, color: "#94a3b8" }}>
                Streams real-time audio &amp; frames; all tool calls route
                through the mandatory 30s LiveToolGate confirmation pill.
              </div>
            </div>
            <input
              type="checkbox"
              checked={liveMode}
              onChange={(e) => void setConfig({ liveMode: e.target.checked })}
            />
          </div>
        </div>
      )}

      {tab === "voice" && (
        <div className="card">
          <h2 className="card-title">Voice, TTS &amp; On-Device ONNX STT</h2>
          <div className="field-grid">
            <div className="field-group">
              <label className="field-label" htmlFor="set-stt">
                STT Backend
              </label>
              <select
                id="set-stt"
                className="select"
                value={sttBackend}
                onChange={(e) => void setConfig({ sttBackend: e.target.value })}
              >
                <option value="auto">auto</option>
                <option value="local_onnx">local_onnx</option>
                <option value="whisper_cpp">whisper_cpp</option>
                <option value="cloud">cloud</option>
              </select>
            </div>
          </div>

          <div className="toggle-row">
            <div>
              <div style={{ fontSize: 13, fontWeight: 600 }}>
                Spoken TTS Narration
              </div>
              <div style={{ fontSize: 11.5, color: "#94a3b8" }}>
                Off by default. Uses OS native speech synthesis via the Brain.
              </div>
            </div>
            <input
              type="checkbox"
              checked={ttsEnabled}
              onChange={(e) => void setConfig({ ttsEnabled: e.target.checked })}
            />
          </div>

          <div style={{ marginTop: 6 }}>
            <div className="field-label" style={{ marginBottom: 6 }}>
              1-Click On-Device ONNX STT Models (SHA-256 Verified)
            </div>
            {onnxModelsInfo.map((m) => (
              <div key={m.key} className="toggle-row">
                <div>
                  <div style={{ fontSize: 13, fontWeight: 600 }}>{m.key}</div>
                  <div style={{ fontSize: 11, color: "#94a3b8" }}>
                    {m.repo_id} ({m.revision})
                  </div>
                </div>
                {m.installed ? (
                  <button
                    type="button"
                    className="btn btn-danger"
                    disabled={busyModel === m.key}
                    onClick={() => {
                      setBusyModel(m.key);
                      void removeOnnxModel(m.key)
                        .then(() => setNotice(`Removed ${m.key}.`))
                        .catch((err) =>
                          setNotice(
                            err instanceof Error
                              ? err.message
                              : "ONNX removal failed."
                          )
                        )
                        .finally(() => setBusyModel(null));
                    }}
                  >
                    <Trash2 size={13} />
                    Remove
                  </button>
                ) : (
                  <button
                    type="button"
                    className="btn btn-primary"
                    disabled={busyModel === m.key}
                    onClick={() => {
                      setBusyModel(m.key);
                      void downloadOnnxModel(m.key)
                        .then(() => setNotice(`Downloaded ${m.key}.`))
                        .catch((err) =>
                          setNotice(
                            err instanceof Error
                              ? err.message
                              : "ONNX download failed."
                          )
                        )
                        .finally(() => setBusyModel(null));
                    }}
                  >
                    <Download size={13} />
                    {busyModel === m.key ? "Installing..." : "Download"}
                  </button>
                )}
              </div>
            ))}
          </div>
        </div>
      )}

      {tab === "routines" && (
        <>
          {routineProposals.length > 0 && (
            <div className="card">
              <h2 className="card-title">
                <Plus size={16} color="#38bdf8" />
                Suggested Semantic Routines
              </h2>
              {routineProposals.map((p) => (
                <div key={p.name} className="toggle-row">
                  <div>
                    <div style={{ fontSize: 13, fontWeight: 600 }}>
                      {p.name}{" "}
                      <span style={{ color: "#94a3b8", fontWeight: 400 }}>
                        ({p.step_count} steps)
                      </span>
                    </div>
                    {p.description && (
                      <div style={{ fontSize: 11.5, color: "#94a3b8" }}>
                        {p.description}
                      </div>
                    )}
                  </div>
                  <div style={{ display: "flex", gap: 6 }}>
                    <button
                      type="button"
                      className="btn btn-primary"
                      onClick={() => {
                        void saveRoutine({
                          name: p.name,
                          description: p.description,
                          app_key: p.app_key,
                          steps: p.steps,
                        })
                          .then(() => dismissRoutineProposal(p.name))
                          .then(() => setNotice(`Saved suggested routine "${p.name}".`));
                      }}
                    >
                      Save Routine
                    </button>
                    <button
                      type="button"
                      className="btn btn-danger"
                      onClick={() => void dismissRoutineProposal(p.name)}
                    >
                      Dismiss
                    </button>
                  </div>
                </div>
              ))}
            </div>
          )}

          <div className="card">
            <h2 className="card-title">
              <Play size={16} color="#34d399" />
              Saved Routines
            </h2>
            {routines.length === 0 ? (
              <div className="panel-subtitle">No saved routines yet.</div>
            ) : (
              routines.map((r) => (
                <div key={r.name} className="toggle-row">
                  <div>
                    <div style={{ fontSize: 13, fontWeight: 600 }}>
                      {r.name}{" "}
                      <span style={{ color: "#94a3b8", fontWeight: 400 }}>
                        ({r.step_count} steps)
                      </span>
                    </div>
                    {r.description && (
                      <div style={{ fontSize: 11.5, color: "#94a3b8" }}>
                        {r.description}
                      </div>
                    )}
                  </div>
                  <div style={{ display: "flex", gap: 6 }}>
                    <button
                      type="button"
                      className="btn btn-success"
                      onClick={() => void runRoutine(r.name)}
                    >
                      <Play size={12} />
                      Run
                    </button>
                    <button
                      type="button"
                      className="btn btn-danger"
                      onClick={() => void deleteRoutine(r.name)}
                    >
                      <Trash2 size={12} />
                    </button>
                  </div>
                </div>
              ))
            )}

            <div className="field-grid">
              <div className="field-group">
                <label className="field-label" htmlFor="rtn-name">
                  New Routine Name
                </label>
                <input
                  id="rtn-name"
                  className="input"
                  value={routineName}
                  onChange={(e) => setRoutineName(e.target.value)}
                  placeholder="daily_standup"
                />
              </div>
              <div className="field-group">
                <label className="field-label" htmlFor="rtn-desc">
                  Description
                </label>
                <input
                  id="rtn-desc"
                  className="input"
                  value={routineDesc}
                  onChange={(e) => setRoutineDesc(e.target.value)}
                  placeholder="Optional description"
                />
              </div>
            </div>
            <div className="field-group">
              <label className="field-label" htmlFor="rtn-steps">
                Steps JSON
              </label>
              <textarea
                id="rtn-steps"
                className="textarea"
                value={routineStepsJson}
                onChange={(e) => setRoutineStepsJson(e.target.value)}
              />
            </div>
            <div>
              <button
                type="button"
                className="btn btn-primary"
                disabled={!routineName.trim()}
                onClick={() => void handleSaveRoutine()}
              >
                <Plus size={13} />
                Save Routine
              </button>
            </div>
          </div>

          <div className="card">
            <h2 className="card-title">
              <BookOpen size={16} color="#38bdf8" />
              Per-App Notes (Secret-Scrubbed)
            </h2>
            <div style={{ display: "flex", gap: 8 }}>
              <input
                className="input"
                value={appKeyDraft}
                onChange={(e) => setAppKeyDraft(e.target.value)}
                placeholder="Application key (e.g. notepad, slack, code)"
              />
              <button
                type="button"
                className="btn"
                onClick={() => void handleLoadAppNotes()}
              >
                Load
              </button>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => void handleSaveAppNotes()}
              >
                Save Notes
              </button>
            </div>
            <textarea
              className="textarea"
              value={appNotesDraft}
              onChange={(e) => setAppNotesDraft(e.target.value)}
              placeholder="Per-app hints or semantic workflow notes..."
            />
          </div>
        </>
      )}

      {notice && (
        <div
          style={{
            fontSize: 12.5,
            color: "#bae6fd",
            background: "rgba(14, 116, 144, 0.22)",
            border: "1px solid rgba(56, 189, 248, 0.35)",
            borderRadius: 9,
            padding: "8px 12px",
          }}
        >
          {notice}
        </div>
      )}
    </div>
  );
};
