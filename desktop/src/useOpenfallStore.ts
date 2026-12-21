import { create } from "zustand";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type ExecutionMode = "dry_run" | "background" | "drive" | "guide";
export type PerceptionScope = "fullscreen_pixels" | "private_app";
export type CursorState =
  | "idle"
  | "listening"
  | "thinking"
  | "acting"
  | "guiding"
  | "waiting_confirm"
  | "paused_human";
export type RiskCategory =
  | "messaging"
  | "email"
  | "delete"
  | "payment"
  | "credentials"
  | "destructive"
  | "live_tool";
export type VoiceState =
  | "ptt_start"
  | "ptt_stop"
  | "vad_speech_start"
  | "vad_speech_end"
  | "live_start"
  | "live_stop";
export type StopReason =
  | "hud_stop"
  | "single_esc"
  | "double_esc"
  | "human_takeover"
  | "user_cancel";

export interface Bounds {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface LogicalRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface Point {
  x: number;
  y: number;
}

export interface A11yElement {
  tag: string;
  role: string;
  name: string;
  value: string | null;
  bounds: Bounds;
  enabled: boolean;
  focused: boolean;
  is_password: boolean;
  patterns: string[];
}

export interface GuideAnnotation {
  id: string;
  kind: "arrow" | "circle" | "highlight" | "answer_card";
  bounds?: Bounds;
  from?: Point;
  to?: Point;
  text?: string;
  target_tag?: string;
  color?: string;
}

export interface ClockMetrics {
  t_audio_capture_ms: number;
  t_stt_ms: number;
  t_perception_ms: number;
  t_decide_ms: number;
  t_plan_first_line_ms: number;
  t_exec_ms: number;
  t_total_ms: number;
}

export interface SessionAckPayload {
  session_id: string;
  server_version: string;
  mode: ExecutionMode;
  privacy_label: string;
  providers_available: string[];
  onnx_models: string[];
}

export interface TranscriptPartialPayload {
  text: string;
  is_final: boolean;
  stt_engine: string;
  latency_ms: number;
}

export interface StatusUpdatePayload {
  state: string;
  task_id?: string;
  step_index?: number;
  step_total?: number;
  active_step?: string;
  privacy_label: string;
  is_elevated_admin_warning?: boolean;
}

export interface CursorStatePayload {
  state: CursorState;
  x?: number;
  y?: number;
  label?: string;
}

export interface ActionActivity {
  action_id: string;
  task_id: string;
  label: string;
  mode: ExecutionMode;
  phase: "started" | "finished";
  ok?: boolean;
  executed?: boolean;
  duration_ms?: number;
  human_takeover?: boolean;
}

export interface SafetyConfirmRequestPayload {
  confirm_id: string;
  task_id: string;
  action_id: string;
  risk_category: RiskCategory;
  summary: string;
  command_preview: string;
  timeout_sec: number;
}

export interface GuideAnnotatePayload {
  clear_existing: boolean;
  annotations: GuideAnnotation[];
}

export interface GuideClearPayload {
  reason: string;
}

export interface TelemetryClockPayload {
  task_id: string;
  turn_id: string;
  clocks: ClockMetrics;
}

export interface ErrorPayload {
  code: string;
  message: string;
  fatal: boolean;
  reply_to?: string;
}

export interface AudioLevelPayload {
  level: number;
  vad_active: boolean;
}

export interface PermissionStatus {
  accessibility: boolean;
  screenRecording: boolean;
  mic: boolean;
  os: string;
}

export interface OnnxModelInfo {
  key: string;
  repo_id: string;
  revision: string;
  installed: boolean;
  size_bytes?: number;
  sha256?: string;
}

export interface RoutineSummary {
  name: string;
  description: string;
  app_key?: string;
  step_count: number;
  steps: unknown[];
}

export interface RoutineInput {
  name: string;
  description?: string;
  app_key?: string;
  steps: unknown[];
}

export interface AppNote {
  app_key: string;
  notes: string;
}

export interface PrivateTarget {
  pid: number;
  start_time_ns: string | number;
  app_name: string;
}

export interface LocalModelsDiscovery {
  ollama: string[];
  lmstudio: string[];
}
export interface LocalSetupInfo { memory_bytes: number; free_bytes: number; runtime_ready: boolean }
export interface LocalModelProgress { status: string; completed: number; total: number }
export interface ConnectionDraft { provider: string; model?: string; endpoint?: string; apiKey?: string }

export type AskBefore = "recommended" | "every_action" | "minimum";
export interface DesktopPreferences {
  voice_enabled: boolean;
  listen_on_open: boolean;
  speech_language: string;
  ask_before: AskBefore;
  shortcut: string;
  instructions: string;
  auto_updates: boolean;
}
export interface UpdateInfo {
  current_version: string;
  latest_version: string | null;
  update_available: boolean;
  release_url: string;
  message: string;
}
export const DEFAULT_PREFERENCES: DesktopPreferences = {
  voice_enabled: true, listen_on_open: false, speech_language: "auto", ask_before: "recommended", shortcut: "control+Space", instructions: "", auto_updates: true,
};
export const shortcutLabel = (shortcut: string) => shortcut.split("+").map((part) => {
  const labels: Record<string, string> = { control: "Ctrl", ctrl: "Ctrl", alt: "Alt", shift: "Shift", super: "Cmd/Win", meta: "Cmd/Win", space: "Space" };
  return labels[part.toLowerCase()] ?? part.replace(/^Key/i, "").replace(/^Digit/i, "").toUpperCase();
}).join(" + ");

export interface AppStateSnapshot {
  preferences: DesktopPreferences;
  app_version: string;
  available_update?: UpdateInfo | null;
  connected: boolean;
  native_engine?: boolean;
  custom_endpoint?: string | null;
  session_id?: string;
  mode: ExecutionMode;
  drive_opt_in: boolean;
  provider: string;
  model: string;
  decide_model: string;
  stt_backend: string;
  tts_enabled: boolean;
  perception_scope: PerceptionScope;
  live_mode: boolean;
  onboarding_completed: boolean;
  privacy_label: string;
  status_state: string;
  active_task_id?: string | null;
  active_step?: string | null;
  step_index?: number | null;
  step_total?: number | null;
  is_elevated_admin_warning: boolean;
  ptt_active?: boolean;
  active_confirm_id?: string | null;
  cursor: CursorStatePayload;
  configured_secrets: string[];
  providers_available: string[];
  onnx_models: string[];
  voice_input_mode: "voice" | "text";
  bound_target?: PrivateTarget | null;
  a11y_elements?: A11yElement[];
}

export interface SetConfigArgs {
  provider?: string;
  customEndpoint?: string;
  model?: string;
  decideModel?: string;
  sttBackend?: string;
  ttsEnabled?: boolean;
  perceptionScope?: PerceptionScope;
  liveMode?: boolean;
  driveOptIn?: boolean;
}

export const SECRET_KEY_NAMES = [
  "OPENAI_API_KEY",
  "ANTHROPIC_API_KEY",
  "GEMINI_API_KEY",
  "OPENROUTER_API_KEY",
  "ELEVENLABS_API_KEY",
  "DEEPGRAM_API_KEY",
  "OPENFALL_CUSTOM_API_KEY",
] as const;

export const PROVIDER_SECRET_KEY: Record<string, string> = {
  openai: "OPENAI_API_KEY",
  anthropic: "ANTHROPIC_API_KEY",
  gemini: "GEMINI_API_KEY",
  openrouter: "OPENROUTER_API_KEY",
  custom: "OPENFALL_CUSTOM_API_KEY",
};

export const DEFAULT_ONNX_MODELS: OnnxModelInfo[] = [
  {
    key: "parakeet:v3",
    repo_id: "istupakov/parakeet-tdt-0.6b-v3-onnx",
    revision: "pinned",
    installed: false,
  },
  {
    key: "canary:180m-flash",
    repo_id: "istupakov/canary-180m-flash-onnx",
    revision: "pinned",
    installed: false,
  },
  {
    key: "whisper:small",
    repo_id: "istupakov/whisper-small-onnx",
    revision: "pinned",
    installed: false,
  },
  {
    key: "whisper:turbo",
    repo_id: "istupakov/whisper-large-v3-turbo-onnx",
    revision: "pinned",
    installed: false,
  },
];

const INITIAL_SNAPSHOT: AppStateSnapshot = {
  preferences: DEFAULT_PREFERENCES,
  app_version: "0.1.0",
  connected: false,
  native_engine: true,
  mode: "background",
  drive_opt_in: false,
  provider: "demo",
  model: "scripted",
  decide_model: "local",
  stt_backend: "local_whisper",
  tts_enabled: false,
  perception_scope: "fullscreen_pixels",
  live_mode: false,
  onboarding_completed: false,
  privacy_label: "Screen -> demo",
  status_state: "idle",
  is_elevated_admin_warning: false,
  cursor: { state: "idle", x: 0, y: 0 },
  configured_secrets: [],
  providers_available: [
    "openai",
    "anthropic",
    "gemini",
    "openrouter",
    "ollama",
    "lmstudio",
    "demo",
  ],
  onnx_models: [],
  voice_input_mode: "voice",
  bound_target: null,
  a11y_elements: [],
};

async function safeInvoke<T>(
  cmd: string,
  args?: Record<string, unknown>,
  fallback?: () => T
): Promise<T> {
  if (!isTauri()) {
    if (fallback) {
      return fallback();
    }
    throw new Error(`Tauri IPC unavailable for command: ${cmd}`);
  }
  return invoke<T>(cmd, args);
}

export interface OpenfallStoreState extends AppStateSnapshot {
  shortcutTested: boolean;
  settingsRequest: number;
  activityTaskId: string | null;
  activityTitle: string;
  activity: ActionActivity[];
  partialTranscript: string;
  transcriptEngine: string;
  transcriptLatencyMs: number;
  transcriptFinal: boolean;
  audioLevel: number;
  vadActive: boolean;
  pttActive: boolean;
  micError: string | null;
  annotations: GuideAnnotation[];
  confirmRequest: SafetyConfirmRequestPayload | null;
  lastTelemetry: TelemetryClockPayload | null;
  lastError: ErrorPayload | null;
  lastReply: string | null;
  onnxModelsInfo: OnnxModelInfo[];
  routines: RoutineSummary[];
  routineProposals: RoutineSummary[];
  localModels: LocalModelsDiscovery;
  runningApps: PrivateTarget[];
  permissions: PermissionStatus | null;
  initialized: boolean;

  hydrateState: () => Promise<AppStateSnapshot>;
  applySnapshot: (snap: Partial<AppStateSnapshot>) => void;
  setVoiceInputMode: (mode: "voice" | "text") => void;
  toggleVoiceInputMode: () => void;
  setPttActive: (active: boolean) => void;
  setAudioLevelLocal: (level: number, vadActive?: boolean) => void;
  setMicError: (err: string | null) => void;
  clearAnnotationsLocal: () => void;
  clearError: () => void;
  clearReply: () => void;

  setMode: (mode: ExecutionMode, driveOptIn?: boolean) => Promise<void>;
  sendUserText: (text: string, taskId?: string) => Promise<void>;
  resumeTask: () => Promise<void>;
  setVoiceState: (state: VoiceState) => Promise<void>;
  sendAudioChunk: (pcmB64: string, rms: number, seq: number) => Promise<void>;
  respondConfirm: (
    confirmId: string,
    approved: boolean,
    reason?: string
  ) => Promise<void>;
  triggerStop: (reason: StopReason, emergency: boolean) => Promise<void>;
  setConfig: (config: SetConfigArgs) => Promise<void>;
  setPreferences: (patch: Partial<DesktopPreferences>) => Promise<DesktopPreferences>;
  testSpeech: (pcmBase64: string, language: string) => Promise<string>;
  checkUpdates: () => Promise<UpdateInfo>;
  openUpdateRelease: () => Promise<void>;
  setSystemAppearance: (dark:boolean)=>Promise<void>;
  testConnection: (draft?: ConnectionDraft) => Promise<string[]>;
  connectAccount: (provider: string) => Promise<void>;
  localSetupInfo: () => Promise<LocalSetupInfo>;
  downloadLocalModel: (model: string) => Promise<void>;
  localModelProgress: LocalModelProgress | null;
  saveSecret: (keyName: string, value: string) => Promise<string[]>;
  deleteSecret: (keyName: string) => Promise<string[]>;
  listSecrets: () => Promise<string[]>;
  listRunningApps: () => Promise<PrivateTarget[]>;
  selectPrivateTarget: (target: PrivateTarget | null) => Promise<void>;
  setConfirmPillBounds: (bounds: LogicalRect | null) => Promise<void>;
  listOnnxModels: () => Promise<OnnxModelInfo[]>;
  downloadOnnxModel: (modelKey: string) => Promise<OnnxModelInfo>;
  removeOnnxModel: (modelKey: string) => Promise<void>;
  listRoutines: () => Promise<RoutineSummary[]>;
  saveRoutine: (routine: RoutineInput) => Promise<RoutineSummary>;
  deleteRoutine: (name: string) => Promise<void>;
  runRoutine: (name: string) => Promise<void>;
  listRoutineProposals: () => Promise<RoutineSummary[]>;
  dismissRoutineProposal: (name: string) => Promise<void>;
  discoverLocalModels: () => Promise<LocalModelsDiscovery>;
  getAppNotes: (appKey: string) => Promise<AppNote>;
  setAppNotes: (appKey: string, notes: string) => Promise<void>;
  checkPermissions: () => Promise<PermissionStatus>;
  completeOnboarding: () => Promise<void>;
  openWindow: (label: "hud" | "overlay" | "onboarding" | "settings") => Promise<void>;
}

export const useOpenfallStore = create<OpenfallStoreState>((set, get) => ({
  ...INITIAL_SNAPSHOT,
  shortcutTested: false,
  settingsRequest: 0,
  activityTaskId: null,
  activityTitle: "",
  activity: [],
  partialTranscript: "",
  transcriptEngine: "",
  transcriptLatencyMs: 0,
  transcriptFinal: true,
  audioLevel: 0,
  vadActive: false,
  pttActive: false,
  micError: null,
  annotations: [],
  confirmRequest: null,
  lastTelemetry: null,
  lastError: null,
  lastReply: null,
  onnxModelsInfo: DEFAULT_ONNX_MODELS,
  routines: [],
  routineProposals: [],
  localModels: { ollama: [], lmstudio: [] },
  localModelProgress: null,
  runningApps: [],
  permissions: null,
  initialized: false,

  applySnapshot: (snap) => {
    set((prev) => {
      const nextConfirm =
        snap.active_confirm_id != null
          ? prev.confirmRequest
          : prev.confirmRequest !== null
          ? null
          : prev.confirmRequest;

      return {
        ...prev,
        ...snap,
        session_id: snap.session_id ?? undefined,
        active_task_id: snap.active_task_id ?? null,
        active_step: snap.active_step ?? null,
        step_index: snap.step_index ?? null,
        step_total: snap.step_total ?? null,
        ptt_active: snap.ptt_active ?? prev.ptt_active,
        pttActive:
          snap.ptt_active !== undefined ? snap.ptt_active : prev.pttActive,
        ...(snap.ptt_active && !prev.pttActive ? { partialTranscript: "", transcriptFinal: false, audioLevel: 0, vadActive: false } : {}),
        active_confirm_id: snap.active_confirm_id ?? null,
        bound_target: snap.bound_target ?? null,
        confirmRequest: nextConfirm,
        cursor: snap.cursor ?? prev.cursor,
      };
    });
  },

  setVoiceInputMode: (voice_input_mode) => set({ voice_input_mode }),
  toggleVoiceInputMode: () =>
    set((s) => ({
      voice_input_mode: s.voice_input_mode === "voice" ? "text" : "voice",
    })),
  setPttActive: (pttActive) => set(prev=>({pttActive, ...(pttActive && !prev.pttActive ? {partialTranscript:"",transcriptFinal:false,audioLevel:0,vadActive:false}: {})})),
  setAudioLevelLocal: (audioLevel, vadActive) =>
    set((s) => ({
      audioLevel,
      vadActive: vadActive ?? s.vadActive,
    })),
  setMicError: (micError) => set({ micError }),
  clearAnnotationsLocal: () => set({ annotations: [] }),
  clearError: () => set({ lastError: null }),
  clearReply: () => set({ lastReply: null }),

  hydrateState: async () => {
    const snap = await safeInvoke<AppStateSnapshot>("get_state", undefined, () => ({
      ...INITIAL_SNAPSHOT,
      connected: true,
      configured_secrets: get().configured_secrets,
      mode: get().mode,
      drive_opt_in: get().drive_opt_in,
      provider: get().provider,
      model: get().model,
      decide_model: get().decide_model,
      stt_backend: get().stt_backend,
      tts_enabled: get().tts_enabled,
      perception_scope: get().perception_scope,
      live_mode: get().live_mode,
      onboarding_completed: get().onboarding_completed,
      voice_input_mode: get().voice_input_mode,
    }));
    get().applySnapshot(snap);
    set({ initialized: true });
    return snap;
  },

  setMode: async (mode, driveOptIn) => {
    await safeInvoke<void>("set_mode", { mode, driveOptIn }, () => undefined);
    set((s) => ({
      mode,
      drive_opt_in: driveOptIn ?? s.drive_opt_in,
    }));
  },

  sendUserText: async (text, taskId) => {
    set({ lastReply: null, lastError: null });
    await safeInvoke<void>("send_user_text", { text, taskId }, () => {
      set({
        partialTranscript: text,
        transcriptFinal: true,
        status_state: "thinking",
        activityTitle: text,
        activity: [],
      });
    });
  },

  resumeTask: async () => safeInvoke<void>("resume_task", undefined, () => undefined),

  setVoiceState: async (state) => {
    await safeInvoke<void>("set_voice_state", { state }, () => undefined);
  },

  sendAudioChunk: async (pcmB64, rms, seq) => {
    await safeInvoke<void>(
      "send_audio_chunk",
      { pcmB64, rms, seq },
      () => undefined
    );
  },

  respondConfirm: async (confirmId, approved, reason) => {
    set({ confirmRequest: null });
    await safeInvoke<void>(
      "respond_confirm",
      { confirmId, approved, reason },
      () => undefined
    );
  },

  triggerStop: async (reason, emergency) => {
    if (reason === "single_esc") {
      set({ annotations: [] });
    } else if (emergency || reason === "hud_stop" || reason === "double_esc") {
      set({
        annotations: [],
        confirmRequest: null,
        pttActive: false,
        status_state: "idle",
        cursor: { state: "idle" },
        active_task_id: null,
        active_step: undefined,
      });
    }
    await safeInvoke<void>(
      "trigger_stop",
      { reason, emergency },
      () => undefined
    );
  },

  setConfig: async (config) => {
    await safeInvoke<void>("set_config", { ...config }, () => undefined);
    set((s) => ({
      provider: config.provider ?? s.provider,
      custom_endpoint: config.customEndpoint ?? s.custom_endpoint,
      model: config.model ?? s.model,
      decide_model: config.decideModel ?? s.decide_model,
      stt_backend: config.sttBackend ?? s.stt_backend,
      tts_enabled: config.ttsEnabled ?? s.tts_enabled,
      perception_scope: config.perceptionScope ?? s.perception_scope,
      live_mode: config.liveMode ?? s.live_mode,
      drive_opt_in: config.driveOptIn ?? s.drive_opt_in,
      privacy_label: `${
        (config.perceptionScope ?? s.perception_scope) === "private_app"
          ? "Private App"
          : "Screen"
      } -> ${config.provider ?? s.provider}`,
    }));
  },
  setPreferences: async (patch) => {
    const preferences = await safeInvoke<DesktopPreferences>("set_preferences", { patch }, () => {
      const combined = { ...get().preferences, ...patch };
      if (!combined.voice_enabled) combined.listen_on_open = false;
      return combined;
    });
    set({ preferences });
    return preferences;
  },
  testSpeech: async (pcmBase64, language) => safeInvoke<string>("test_speech", { pcmBase64, language }, () => {
    throw new Error("Local speech testing is available in the desktop app.");
  }),
  checkUpdates: async () => safeInvoke<UpdateInfo>("check_updates", undefined, () => ({
    current_version: get().app_version, latest_version: null, update_available: false, release_url: "https://github.com/oceands/Openfall/releases/latest", message: "Open the desktop app to check for releases.",
  })),
  openUpdateRelease: async () => safeInvoke<void>("open_update_release",undefined,()=>{window.open("https://github.com/oceands/Openfall/releases/latest","_blank","noopener,noreferrer");}),
  setSystemAppearance: async (dark) => safeInvoke<void>("set_system_appearance",{dark},()=>undefined),
  testConnection: async (draft) => safeInvoke<string[]>("test_connection", { provider: draft?.provider, model: draft?.model, endpoint: draft?.endpoint, apiKey: draft?.apiKey }, () => {
    if ((draft?.provider ?? get().provider) === "demo") return ["scripted"];
    throw new Error("Connection testing is available in the desktop app.");
  }),
  connectAccount: async (provider) => safeInvoke<void>("connect_account", { provider }, () => {
    throw new Error("Account sign-in is available in the desktop app.");
  }),
  localSetupInfo: async () => safeInvoke<LocalSetupInfo>("local_setup_info", undefined, () => ({ memory_bytes: 0, free_bytes: 0, runtime_ready: false })),
  downloadLocalModel: async (model) => {
    set({ localModelProgress: null });
    await safeInvoke<void>("download_local_model", { model }, () => { throw new Error("Model downloads are available in the desktop app."); });
  },

  saveSecret: async (keyName, value) => {
    await safeInvoke<void>("save_secret", { keyName, value }, () => undefined);
    const secrets = await get().listSecrets();
    if (!isTauri() && !secrets.includes(keyName)) {
      const next = [...get().configured_secrets, keyName];
      set({ configured_secrets: next });
      return next;
    }
    return secrets;
  },

  deleteSecret: async (keyName) => {
    await safeInvoke<void>("delete_secret", { keyName }, () => undefined);
    if (!isTauri()) {
      const next = get().configured_secrets.filter((k) => k !== keyName);
      set({ configured_secrets: next });
      return next;
    }
    return get().listSecrets();
  },

  listSecrets: async () => {
    const secrets = await safeInvoke<string[]>(
      "list_secrets",
      undefined,
      () => get().configured_secrets
    );
    set({ configured_secrets: secrets });
    return secrets;
  },

  listRunningApps: async () => {
    const apps = await safeInvoke<PrivateTarget[]>(
      "list_running_apps",
      undefined,
      () => get().runningApps
    );
    set({ runningApps: apps });
    return apps;
  },

  selectPrivateTarget: async (target) => {
    set((s) => ({
      bound_target: target,
      privacy_label:
        s.perception_scope === "private_app"
          ? target
            ? `Private: ${target.app_name} -> ${s.provider}`
            : `Private App -> ${s.provider}`
          : `Screen -> ${s.provider}`,
    }));
    await safeInvoke<void>(
      "select_private_target",
      { target },
      () => undefined
    );
  },

  setConfirmPillBounds: async (bounds) => {
    await safeInvoke<void>(
      "set_confirm_pill_bounds",
      { bounds },
      () => undefined
    );
  },

  listOnnxModels: async () => {
    const models = await safeInvoke<OnnxModelInfo[]>(
      "list_onnx_models",
      undefined,
      () => get().onnxModelsInfo
    );
    set({
      onnxModelsInfo: models,
      onnx_models: models.filter((m) => m.installed).map((m) => m.key),
    });
    return models;
  },

  downloadOnnxModel: async (modelKey) => {
    const updated = await safeInvoke<OnnxModelInfo>(
      "download_onnx_model",
      { modelKey },
      () => {
        const base =
          get().onnxModelsInfo.find((m) => m.key === modelKey) ??
          DEFAULT_ONNX_MODELS[0];
        return { ...base, key: modelKey, installed: true };
      }
    );
    set((s) => {
      const nextList = s.onnxModelsInfo.some((m) => m.key === updated.key)
        ? s.onnxModelsInfo.map((m) => (m.key === updated.key ? updated : m))
        : [...s.onnxModelsInfo, updated];
      return {
        onnxModelsInfo: nextList,
        onnx_models: nextList.filter((m) => m.installed).map((m) => m.key),
      };
    });
    return updated;
  },

  removeOnnxModel: async (modelKey) => {
    await safeInvoke<void>("remove_onnx_model", { modelKey }, () => undefined);
    set((s) => {
      const nextList = s.onnxModelsInfo.map((m) =>
        m.key === modelKey ? { ...m, installed: false } : m
      );
      return {
        onnxModelsInfo: nextList,
        onnx_models: nextList.filter((m) => m.installed).map((m) => m.key),
      };
    });
  },

  listRoutines: async () => {
    const routines = await safeInvoke<RoutineSummary[]>(
      "list_routines",
      undefined,
      () => get().routines
    );
    set({ routines });
    return routines;
  },

  saveRoutine: async (routine) => {
    const saved = await safeInvoke<RoutineSummary>(
      "save_routine",
      { routine },
      () => ({
        name: routine.name,
        description: routine.description ?? "",
        app_key: routine.app_key,
        step_count: routine.steps.length,
        steps: routine.steps,
      })
    );
    set((s) => {
      const exists = s.routines.some((r) => r.name === saved.name);
      return {
        routines: exists
          ? s.routines.map((r) => (r.name === saved.name ? saved : r))
          : [...s.routines, saved],
      };
    });
    return saved;
  },

  deleteRoutine: async (name) => {
    await safeInvoke<void>("delete_routine", { name }, () => undefined);
    set((s) => ({
      routines: s.routines.filter((r) => r.name !== name),
    }));
  },

  runRoutine: async (name) => {
    await safeInvoke<void>("run_routine", { name }, () => undefined);
  },

  listRoutineProposals: async () => {
    const proposals = await safeInvoke<RoutineSummary[]>(
      "list_routine_proposals",
      undefined,
      () => get().routineProposals
    );
    set({ routineProposals: proposals });
    return proposals;
  },

  dismissRoutineProposal: async (name) => {
    await safeInvoke<void>(
      "dismiss_routine_proposal",
      { name },
      () => undefined
    );
    set((s) => ({
      routineProposals: s.routineProposals.filter((p) => p.name !== name),
    }));
  },

  discoverLocalModels: async () => {
    const found = await safeInvoke<LocalModelsDiscovery>(
      "discover_local_models",
      undefined,
      () => get().localModels
    );
    set({ localModels: found });
    return found;
  },

  getAppNotes: async (appKey) => {
    return safeInvoke<AppNote>("get_app_notes", { appKey }, () => ({
      app_key: appKey,
      notes: "",
    }));
  },

  setAppNotes: async (appKey, notes) => {
    await safeInvoke<void>(
      "set_app_notes",
      { appKey, notes },
      () => undefined
    );
  },

  checkPermissions: async () => {
    const status = await safeInvoke<PermissionStatus>(
      "check_permissions",
      undefined,
      () => ({
        accessibility: true,
        screenRecording: true,
        mic:
          typeof navigator !== "undefined" && Boolean(navigator.mediaDevices),
        os:
          typeof navigator !== "undefined" &&
          navigator.platform.toLowerCase().includes("mac")
            ? "macos"
            : "windows",
      })
    );
    set({ permissions: status });
    return status;
  },

  completeOnboarding: async () => {
    set({ onboarding_completed: true });
    await safeInvoke<void>("complete_onboarding", undefined, () => undefined);
  },

  openWindow: async (label) => {
    await safeInvoke<void>("open_window", { label }, () => {
      if (typeof window !== "undefined") {
        window.open(`?window=${label}`, "_blank", "width=760,height=640");
      }
    });
  },
}));

/**
 * Subscribe to all 11 Tauri `openfall://*` events and hydrate initial state.
 * Safe no-op in non-Tauri browser preview environments.
 */
export async function initOpenfallEvents(): Promise<() => void> {
  const store = useOpenfallStore.getState();
  try {
    await store.hydrateState();
  } catch {
    // Allow UI startup even if Brain hasn't connected yet.
  }

  if (!isTauri()) {
    return () => {};
  }

  const unlisteners: UnlistenFn[] = [];

  unlisteners.push(await listen<boolean>("openfall://shortcut_test", () => {
    useOpenfallStore.setState({ shortcutTested: true });
  }));

  unlisteners.push(await listen<boolean>("openfall://open_settings", () => {
    useOpenfallStore.setState((state) => ({ settingsRequest: state.settingsRequest + 1 }));
  }));

  unlisteners.push(
    await listen<AppStateSnapshot>("openfall://state_sync", (event) => {
      useOpenfallStore.getState().applySnapshot(event.payload);
    })
  );

  unlisteners.push(
    await listen<SessionAckPayload>("openfall://ack", (event) => {
      const p = event.payload;
      useOpenfallStore.setState({
        connected: true,
        session_id: p.session_id,
        mode: p.mode,
        privacy_label: p.privacy_label,
        providers_available: p.providers_available,
        onnx_models: p.onnx_models,
      });
    })
  );

  unlisteners.push(
    await listen<StatusUpdatePayload>("openfall://status", (event) => {
      const p = event.payload;
      const previous = useOpenfallStore.getState();
      const newTask = p.state === "thinking" && p.task_id && p.task_id !== previous.activityTaskId;
      useOpenfallStore.setState({
        ...(newTask ? {
          activityTaskId: p.task_id,
          activityTitle: p.active_step ?? "",
          activity: [],
          lastError: null,
          lastReply: null,
        } : {}),
        status_state: p.state,
        active_task_id: p.task_id ?? null,
        step_index: p.step_index ?? null,
        step_total: p.step_total ?? null,
        active_step: p.active_step ?? null,
        privacy_label: p.privacy_label,
        is_elevated_admin_warning: Boolean(p.is_elevated_admin_warning),
      });
    })
  );

  unlisteners.push(
    await listen<TranscriptPartialPayload>("openfall://transcript", (event) => {
      const p = event.payload;
      useOpenfallStore.setState({
        partialTranscript: p.text,
        transcriptFinal: p.is_final,
        transcriptEngine: p.stt_engine,
        transcriptLatencyMs: p.latency_ms,
      });
    })
  );

  unlisteners.push(
    await listen<CursorStatePayload>("openfall://cursor", (event) => {
      useOpenfallStore.setState({ cursor: event.payload });
    })
  );

  unlisteners.push(
    await listen<ActionActivity>("openfall://action_activity", ({ payload }) => {
      useOpenfallStore.setState((state) => {
        const sameTask = state.activityTaskId === payload.task_id;
        const activity = sameTask ? state.activity : [];
        const entry = activity.find((step) => step.action_id === payload.action_id);
        return {
          activityTaskId: payload.task_id,
          activityTitle: sameTask ? state.activityTitle : "",
          activity: (entry
            ? activity.map((step) => step.action_id === payload.action_id ? { ...step, ...payload } : step)
            : [...activity, payload]).slice(-24),
        };
      });
    })
  );

  unlisteners.push(
    await listen<GuideAnnotatePayload>("openfall://guide", (event) => {
      const p = event.payload;
      useOpenfallStore.setState((s) => ({
        annotations: p.clear_existing
          ? p.annotations
          : [...s.annotations, ...p.annotations],
      }));
    })
  );

  unlisteners.push(
    await listen<GuideClearPayload>("openfall://guide_clear", () => {
      useOpenfallStore.setState({ annotations: [] });
    })
  );

  unlisteners.push(
    await listen<SafetyConfirmRequestPayload>(
      "openfall://confirm_request",
      (event) => {
        useOpenfallStore.setState({ confirmRequest: event.payload });
      }
    )
  );

  unlisteners.push(
    await listen<AudioLevelPayload>("openfall://audio_level", (event) => {
      useOpenfallStore.setState({
        audioLevel: event.payload.level,
        vadActive: event.payload.vad_active,
      });
    })
  );

  unlisteners.push(
    await listen<TelemetryClockPayload>("openfall://telemetry", (event) => {
      useOpenfallStore.setState({ lastTelemetry: event.payload });
    })
  );

  unlisteners.push(
    await listen<ErrorPayload>("openfall://error", (event) => {
      useOpenfallStore.setState({ lastError: event.payload });
    })
  );

  unlisteners.push(await listen<LocalModelProgress>("openfall://local_model_progress", (event) => {
    useOpenfallStore.setState({ localModelProgress: event.payload });
  }));

  unlisteners.push(
    await listen<{ text: string; interrupt?: boolean }>(
      "openfall://speech_say",
      (event) => {
        if (event.payload?.text) {
          useOpenfallStore.setState({ lastReply: event.payload.text });
        }
      }
    )
  );

  return () => {
    for (const unlisten of unlisteners) {
      try {
        unlisten();
      } catch {
        // Ignore teardown race
      }
    }
  };
}

// ============================================================================
// Web Audio Mic Capture Helper (16 kHz PCM16LE mono, 20 ms = 320 samples)
// ============================================================================

const TARGET_SAMPLE_RATE = 16000;
const CHUNK_SAMPLES = 320; // 20 ms @ 16 kHz

const WORKLET_PROCESSOR_SOURCE = `
class OpenfallPcmProcessor extends AudioWorkletProcessor {
  process(inputs) {
    const input = inputs[0];
    if (input && input[0] && input[0].length > 0) {
      this.port.postMessage(input[0]);
    }
    return true;
  }
}
registerProcessor("openfall-pcm-processor", OpenfallPcmProcessor);
`;

function uint8ToBase64(bytes: Uint8Array): string {
  let binary = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    const slice = bytes.subarray(i, Math.min(i + chunk, bytes.length));
    binary += String.fromCharCode(...slice);
  }
  return btoa(binary);
}

export class MicCaptureController {
  private stream: MediaStream | null = null;
  private audioCtx: AudioContext | null = null;
  private sourceNode: MediaStreamAudioSourceNode | null = null;
  private workletNode: AudioWorkletNode | null = null;
  private scriptNode: ScriptProcessorNode | null = null;
  private workletUrl: string | null = null;
  private sampleBuffer: number[] = [];
  private resampleTail: Float32Array = new Float32Array(0);
  private resampleOffset = 0;
  private seq = 0;
  private active = false;
  private startPromise: Promise<boolean> | null = null;

  isActive(): boolean {
    return this.active;
  }

  private resampleContinuous(
    input: Float32Array,
    fromRate: number,
    toRate: number
  ): Float32Array {
    if (input.length === 0) {
      return input;
    }
    if (fromRate === toRate) {
      this.resampleTail = new Float32Array(0);
      this.resampleOffset = 0;
      return input;
    }

    const combined = new Float32Array(this.resampleTail.length + input.length);
    if (this.resampleTail.length > 0) {
      combined.set(this.resampleTail, 0);
    }
    combined.set(input, this.resampleTail.length);

    const ratio = fromRate / toRate;
    const out: number[] = [];
    let pos = this.resampleOffset;

    while (pos + 1 < combined.length) {
      const i0 = Math.floor(pos);
      const frac = pos - i0;
      out.push(combined[i0] * (1 - frac) + combined[i0 + 1] * frac);
      pos += ratio;
    }

    if (pos >= combined.length) {
      this.resampleTail = new Float32Array(0);
      this.resampleOffset = pos - combined.length;
    } else {
      const consume = Math.floor(pos);
      this.resampleTail = combined.slice(consume);
      this.resampleOffset = pos - consume;
    }

    return new Float32Array(out);
  }

  async start(): Promise<boolean> {
    if (this.active) {
      return true;
    }
    if (this.startPromise) {
      return this.startPromise;
    }

    this.startPromise = this.startInternal().finally(() => {
      this.startPromise = null;
    });
    return this.startPromise;
  }

  private async startInternal(): Promise<boolean> {
    if (
      typeof navigator === "undefined" ||
      !navigator.mediaDevices ||
      typeof navigator.mediaDevices.getUserMedia !== "function"
    ) {
      useOpenfallStore
        .getState()
        .setMicError("Microphone capture unavailable in this environment.");
      return false;
    }

    try {
      this.stream = await navigator.mediaDevices.getUserMedia({
        audio: {
          channelCount: 1,
          sampleRate: TARGET_SAMPLE_RATE,
          echoCancellation: true,
          noiseSuppression: true,
          autoGainControl: true,
        },
        video: false,
      });

      const AudioCtx =
        window.AudioContext ||
        (window as unknown as { webkitAudioContext: typeof AudioContext })
          .webkitAudioContext;

      try {
        this.audioCtx = new AudioCtx({ sampleRate: TARGET_SAMPLE_RATE });
      } catch {
        this.audioCtx = new AudioCtx();
      }

      if (this.audioCtx.state === "suspended") {
        await this.audioCtx.resume();
      }

      this.sourceNode = this.audioCtx.createMediaStreamSource(this.stream);
      this.sampleBuffer = [];
      this.resampleTail = new Float32Array(0);
      this.resampleOffset = 0;
      this.active = true;
      useOpenfallStore.getState().setMicError(null);

      const handleSamples = (floatSamples: Float32Array) => {
        if (!this.active || !this.audioCtx) return;
        const resampled = this.resampleContinuous(
          floatSamples,
          this.audioCtx.sampleRate,
          TARGET_SAMPLE_RATE
        );
        for (let i = 0; i < resampled.length; i++) {
          this.sampleBuffer.push(resampled[i]);
        }

        while (this.sampleBuffer.length >= CHUNK_SAMPLES) {
          const frame = this.sampleBuffer.splice(0, CHUNK_SAMPLES);
          const pcmBytes = new Uint8Array(CHUNK_SAMPLES * 2);
          const view = new DataView(pcmBytes.buffer);
          let sumSq = 0;
          for (let i = 0; i < CHUNK_SAMPLES; i++) {
            const clamped = Math.max(-1, Math.min(1, frame[i]));
            sumSq += clamped * clamped;
            const int16 =
              clamped < 0
                ? Math.round(clamped * 0x8000)
                : Math.round(clamped * 0x7fff);
            view.setInt16(i * 2, int16, true);
          }
          const rms = Math.sqrt(sumSq / CHUNK_SAMPLES);
          const pcmB64 = uint8ToBase64(pcmBytes);
          const currentSeq = this.seq++;
          const store = useOpenfallStore.getState();
          store.setAudioLevelLocal(Math.min(1, rms * 4.5));
          void store.sendAudioChunk(pcmB64, rms, currentSeq).catch(() => {
            // Avoid unhandled rejection if backend isn't ready
          });
        }
      };

      if (
        this.audioCtx.audioWorklet &&
        typeof AudioWorkletNode !== "undefined"
      ) {
        try {
          const blob = new Blob([WORKLET_PROCESSOR_SOURCE], {
            type: "application/javascript",
          });
          this.workletUrl = URL.createObjectURL(blob);
          await this.audioCtx.audioWorklet.addModule(this.workletUrl);
          this.workletNode = new AudioWorkletNode(
            this.audioCtx,
            "openfall-pcm-processor"
          );
          this.workletNode.port.onmessage = (ev: MessageEvent<Float32Array>) => {
            if (ev.data) {
              handleSamples(ev.data);
            }
          };
          this.sourceNode.connect(this.workletNode);
          return true;
        } catch {
          // Fall back to ScriptProcessorNode below if AudioWorklet module load fails
        }
      }

      // Fallback for webviews without AudioWorklet
      this.scriptNode = this.audioCtx.createScriptProcessor(1024, 1, 1);
      this.scriptNode.onaudioprocess = (ev) => {
        const input = ev.inputBuffer.getChannelData(0);
        handleSamples(input);
      };
      this.sourceNode.connect(this.scriptNode);
      this.scriptNode.connect(this.audioCtx.destination);
      return true;
    } catch (err) {
      const msg =
        err instanceof Error
          ? err.message
          : "Microphone permission denied or unavailable.";
      useOpenfallStore.getState().setMicError(msg);
      await this.stop();
      return false;
    }
  }

  async stop(): Promise<void> {
    this.active = false;
    this.sampleBuffer = [];
    this.resampleTail = new Float32Array(0);
    this.resampleOffset = 0;

    if (this.workletNode) {
      try {
        this.workletNode.disconnect();
      } catch {
        // ignore
      }
      this.workletNode = null;
    }
    if (this.scriptNode) {
      try {
        this.scriptNode.disconnect();
      } catch {
        // ignore
      }
      this.scriptNode = null;
    }
    if (this.sourceNode) {
      try {
        this.sourceNode.disconnect();
      } catch {
        // ignore
      }
      this.sourceNode = null;
    }
    if (this.workletUrl) {
      URL.revokeObjectURL(this.workletUrl);
      this.workletUrl = null;
    }
    if (this.audioCtx) {
      try {
        await this.audioCtx.close();
      } catch {
        // ignore
      }
      this.audioCtx = null;
    }
    if (this.stream) {
      for (const track of this.stream.getTracks()) {
        track.stop();
      }
      this.stream = null;
    }
    useOpenfallStore.getState().setAudioLevelLocal(0, false);
  }
}

export const micCapture = new MicCaptureController();
