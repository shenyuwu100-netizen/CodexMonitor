export type DataConfidence = "live" | "recent" | "stale" | "unknown";

export type MonitorDataState =
  | "fresh"
  | "last-good"
  | "stale"
  | "error"
  | "unavailable";

export type QuotaSource = "primary" | "secondary" | "named";
export type MonitorSource =
  | "app-server-event"
  | "local-session"
  | "unknown";
export type ActivityStatus = "working" | "idle" | "unknown";
export type TiboIntelSignal = "confirmed" | "likely" | "none" | "unknown";
export type TiboPostSignal = Exclude<TiboIntelSignal, "unknown">;
export type ConnectionStatus =
  | "connected"
  | "connecting"
  | "disconnected"
  | "error";

export interface QuotaWindow {
  id: string;
  label: string;
  usedPercent: number | null;
  remainingPercent: number | null;
  windowDurationMins: number | null;
  /** Unix timestamp in milliseconds after normalization. */
  resetsAt: number | null;
  source: QuotaSource;
  available: boolean;
  confidence: DataConfidence;
}

export interface MonitorSectionState {
  state: MonitorDataState;
  /** Unix timestamp in milliseconds after normalization. */
  updatedAt: number | null;
  error: string | null;
}

export interface MonitorContext {
  totalTokens: number | null;
  contextWindow: number | null;
  inputTokens: number | null;
  cachedInputTokens: number | null;
  outputTokens: number | null;
  reasoningOutputTokens: number | null;
  confidence: DataConfidence;
  source: MonitorSource;
  updatedAt: number | null;
}

export interface MonitorProject {
  name: string | null;
  cwd: string | null;
  repository: string | null;
  branch: string | null;
  threadId: string | null;
  threadName: string | null;
  model: string | null;
  lastActivityAt: number | null;
  confidence: DataConfidence;
  source: MonitorSource;
}

export interface TiboIntelPost {
  id: string;
  text: string;
  /** Unix timestamp in milliseconds after normalization. */
  publishedAt: number;
  url: string;
  signal: TiboPostSignal;
}

export interface TiboIntel {
  account: string;
  source: "x-public-profile" | "codex-reset-feed+x-oembed";
  signal: TiboIntelSignal;
  summary: string;
  /** At most the two newest public posts retained by the backend. */
  posts: TiboIntelPost[];
  recentPostsScanned: number;
  checkedAt: number | null;
  pollIntervalMins: number;
  state: MonitorSectionState;
}

export interface ConnectionDiagnostics {
  status: ConnectionStatus;
  provider: "local-app-server";
  codexDetected: boolean;
  codexVersion: string | null;
  appServerRunning: boolean;
  initialized: boolean;
  protocolSource: string | null;
  codexLoggedIn: boolean | null;
  accountReadSucceeded: boolean | null;
  rateLimitsReadSucceeded: boolean | null;
  lastSuccessfulRpc: string | null;
  lastSuccessfulRpcAt: number | null;
  lastEvent: string | null;
  lastEventAt: number | null;
  error: string | null;
}

export interface MonitorSnapshot {
  /** Unix timestamp in milliseconds after normalization. */
  capturedAt: number;
  lastUpdatedAt: number | null;
  alwaysOnTop: boolean;
  connection: ConnectionDiagnostics;
  quotas: QuotaWindow[];
  quotaState: MonitorSectionState;
  context: MonitorContext | null;
  contextState: MonitorSectionState;
  project: MonitorProject | null;
  projectState: MonitorSectionState;
  activity: ActivityStatus;
  tiboIntel: TiboIntel | null;
}

export type MonitorUnsubscribe = () => void;

export interface MonitorService {
  getSnapshot(): Promise<MonitorSnapshot>;
  refresh(): Promise<MonitorSnapshot>;
  setAlwaysOnTop(enabled: boolean): Promise<MonitorSnapshot | null>;
  hideToTray(): Promise<void>;
  minimize(): Promise<void>;
  quit(): Promise<void>;
  subscribeSnapshot(
    onSnapshot: (snapshot: MonitorSnapshot) => void,
    onError?: (error: unknown) => void,
  ): Promise<MonitorUnsubscribe>;
}
