import type {
  ActivityStatus,
  ConnectionDiagnostics,
  ConnectionStatus,
  DataConfidence,
  MonitorContext,
  MonitorDataState,
  MonitorProject,
  MonitorSectionState,
  MonitorSnapshot,
  MonitorSource,
  QuotaSource,
  QuotaWindow,
  TiboIntel,
  TiboIntelPost,
  TiboIntelSignal,
  TiboPostSignal,
} from "./types";

type UnknownRecord = Record<string, unknown>;

const WEEKLY_MINUTES = 7 * 24 * 60;
const FIVE_HOUR_MINUTES = 5 * 60;

function asRecord(value: unknown): UnknownRecord | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as UnknownRecord)
    : null;
}

function read(source: UnknownRecord, ...keys: string[]): unknown {
  for (const key of keys) {
    if (source[key] !== undefined) {
      return source[key];
    }
  }
  return undefined;
}

function readNested(
  source: UnknownRecord,
  containerKeys: string[],
  valueKeys: string[],
): unknown {
  for (const containerKey of containerKeys) {
    const container = asRecord(source[containerKey]);
    if (!container) {
      continue;
    }
    const value = read(container, ...valueKeys);
    if (value !== undefined) {
      return value;
    }
  }
  return undefined;
}

export function toFiniteNumber(value: unknown): number | null {
  if (typeof value === "number") {
    return Number.isFinite(value) ? value : null;
  }
  if (typeof value === "string" && value.trim() !== "") {
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

function toNonNegativeNumber(value: unknown): number | null {
  const parsed = toFiniteNumber(value);
  return parsed !== null && parsed >= 0 ? parsed : null;
}

function toBoolean(value: unknown): boolean | null {
  return typeof value === "boolean" ? value : null;
}

function toText(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0
    ? value.trim()
    : null;
}

/** Accepts protocol seconds, milliseconds, and ISO timestamps. */
export function toEpochMilliseconds(value: unknown): number | null {
  if (typeof value === "string" && value.trim() !== "") {
    const numeric = toNonNegativeNumber(value);
    if (numeric === null) {
      const parsedDate = Date.parse(value);
      return Number.isFinite(parsedDate) ? parsedDate : null;
    }
  }
  const parsed = toNonNegativeNumber(value);
  if (parsed === null) {
    return null;
  }
  return parsed > 0 && parsed < 100_000_000_000 ? parsed * 1000 : parsed;
}

export function clampPercent(value: number): number {
  return Math.min(100, Math.max(0, value));
}

export function computeRemainingPercent(usedPercent: unknown): number | null {
  const parsed = toFiniteNumber(usedPercent);
  return parsed === null ? null : clampPercent(100 - parsed);
}

function normalizeUsedPercent(value: unknown): number | null {
  const parsed = toFiniteNumber(value);
  return parsed === null ? null : clampPercent(parsed);
}

function normalizeConfidence(value: unknown): DataConfidence {
  switch (value) {
    case "live":
    case "recent":
    case "stale":
    case "unknown":
      return value;
    default:
      return "unknown";
  }
}

function normalizeMonitorSource(value: unknown): MonitorSource {
  switch (value) {
    case "app-server-event":
    case "app_server_event":
      return "app-server-event";
    case "local-session":
    case "local_session":
      return "local-session";
    default:
      return "unknown";
  }
}

function normalizeQuotaSource(value: unknown, fallback: QuotaSource): QuotaSource {
  switch (value) {
    case "primary":
    case "secondary":
    case "named":
      return value;
    default:
      return fallback;
  }
}

function isNearDuration(value: number | null, target: number): boolean {
  if (value === null) {
    return false;
  }
  const tolerance = target === WEEKLY_MINUTES ? 180 : 30;
  return Math.abs(value - target) <= tolerance;
}

export function isWeeklyWindow(
  window: Pick<QuotaWindow, "windowDurationMins">,
): boolean {
  return isNearDuration(window.windowDurationMins, WEEKLY_MINUTES);
}

export function isFiveHourWindow(
  window: Pick<QuotaWindow, "windowDurationMins">,
): boolean {
  return isNearDuration(window.windowDurationMins, FIVE_HOUR_MINUTES);
}

function formatDurationLabel(minutes: number | null): string | null {
  if (minutes === null) {
    return null;
  }
  if (isNearDuration(minutes, WEEKLY_MINUTES)) {
    return "Weekly";
  }
  if (isNearDuration(minutes, FIVE_HOUR_MINUTES)) {
    return "5 小时";
  }
  if (minutes % 1440 === 0) {
    return `${minutes / 1440} 天`;
  }
  if (minutes % 60 === 0) {
    return `${minutes / 60} 小时`;
  }
  return `${minutes} 分钟`;
}

function normalizeQuotaWindow(
  value: unknown,
  index: number,
  fallbackSource: QuotaSource = "named",
  fallbackId?: string,
): QuotaWindow | null {
  const source = asRecord(value);
  if (!source) {
    return null;
  }

  const quotaSource = normalizeQuotaSource(
    read(source, "source", "quotaSource", "quota_source"),
    fallbackSource,
  );
  const windowDurationMins = toNonNegativeNumber(
    read(source, "windowDurationMins", "window_duration_mins"),
  );
  const id =
    toText(read(source, "id", "limitId", "limit_id")) ??
    fallbackId ??
    `${quotaSource}-${index}`;
  const label =
    toText(read(source, "label", "limitName", "limit_name")) ??
    formatDurationLabel(windowDurationMins) ??
    (quotaSource === "primary"
      ? "Primary"
      : quotaSource === "secondary"
        ? "Secondary"
        : id);
  const rawUsedPercent = read(source, "usedPercent", "used_percent");
  const usedPercent = normalizeUsedPercent(rawUsedPercent);

  return {
    id,
    label,
    usedPercent,
    // Always derive this value. A missing/invalid used value stays unknown.
    remainingPercent: computeRemainingPercent(rawUsedPercent),
    windowDurationMins,
    resetsAt: toEpochMilliseconds(read(source, "resetsAt", "resets_at")),
    source: quotaSource,
    available:
      toBoolean(read(source, "available", "isAvailable", "is_available")) ?? true,
    confidence: normalizeConfidence(read(source, "confidence")),
  };
}

function windowsFromLegacyShape(source: UnknownRecord): QuotaWindow[] {
  const windows: QuotaWindow[] = [];
  for (const [key, quotaSource] of [
    ["primary", "primary"],
    ["secondary", "secondary"],
  ] as const) {
    const rawWindow = source[key];
    if (rawWindow === null || rawWindow === undefined) {
      continue;
    }
    const normalized = normalizeQuotaWindow(
      rawWindow,
      windows.length,
      quotaSource,
      key,
    );
    if (normalized) {
      windows.push(normalized);
    }
  }

  const named = asRecord(
    read(source, "rateLimitsByLimitId", "rate_limits_by_limit_id"),
  );
  if (named) {
    for (const [limitId, rawWindow] of Object.entries(named)) {
      const normalized = normalizeQuotaWindow(
        rawWindow,
        windows.length,
        "named",
        limitId,
      );
      if (normalized) {
        windows.push(normalized);
      }
    }
  }
  return windows;
}

/** Converts only windows present in the payload; no quota placeholder is made. */
export function normalizeQuotaWindows(value: unknown): QuotaWindow[] {
  const container = asRecord(value);
  let input = value;
  if (container) {
    const nested = read(
      container,
      "quotas",
      "quotaWindows",
      "quota_windows",
      "windows",
    );
    if (nested === undefined) {
      return windowsFromLegacyShape(container);
    }
    input = nested;
  }

  if (!Array.isArray(input)) {
    return [];
  }
  return input.flatMap((rawWindow, index) => {
    const normalized = normalizeQuotaWindow(rawWindow, index);
    return normalized ? [normalized] : [];
  });
}

function normalizeDataState(value: unknown, fallback: MonitorDataState): MonitorDataState {
  const record = asRecord(value);
  const candidate = record
    ? read(record, "state", "status", "freshness")
    : value;
  switch (candidate) {
    case "fresh":
    case "last-good":
    case "stale":
    case "error":
    case "unavailable":
      return candidate;
    case "last_good":
    case "lastGood":
      return "last-good";
    case "ok":
    case "live":
    case "recent":
      return "fresh";
    default:
      return fallback;
  }
}

function normalizeSectionState(
  value: unknown,
  fallback: MonitorDataState,
  fallbackUpdatedAt: number | null,
): MonitorSectionState {
  const source = asRecord(value);
  return {
    state: normalizeDataState(value, fallback),
    updatedAt:
      toEpochMilliseconds(
        source
          ? read(source, "updatedAt", "updated_at", "lastGoodAt", "last_good_at")
          : undefined,
      ) ?? fallbackUpdatedAt,
    error: source ? toText(read(source, "error", "message")) : null,
  };
}

function fallbackStateForConfidence(
  confidence: DataConfidence | undefined,
): MonitorDataState {
  if (confidence === "stale") {
    return "stale";
  }
  return confidence === "live" || confidence === "recent"
    ? "fresh"
    : "unavailable";
}

export function normalizeMonitorContext(value: unknown): MonitorContext | null {
  const source = asRecord(value);
  if (!source) {
    return null;
  }
  return {
    totalTokens: toNonNegativeNumber(
      read(source, "totalTokens", "total_tokens", "usedTokens", "used_tokens") ??
        readNested(source, ["total"], ["totalTokens", "total_tokens"]),
    ),
    contextWindow: toNonNegativeNumber(
      read(
        source,
        "contextWindow",
        "context_window",
        "modelContextWindow",
        "model_context_window",
      ),
    ),
    inputTokens: toNonNegativeNumber(read(source, "inputTokens", "input_tokens")),
    cachedInputTokens: toNonNegativeNumber(
      read(source, "cachedInputTokens", "cached_input_tokens"),
    ),
    outputTokens: toNonNegativeNumber(read(source, "outputTokens", "output_tokens")),
    reasoningOutputTokens: toNonNegativeNumber(
      read(source, "reasoningOutputTokens", "reasoning_output_tokens"),
    ),
    confidence: normalizeConfidence(read(source, "confidence")),
    source: normalizeMonitorSource(read(source, "source")),
    updatedAt: toEpochMilliseconds(read(source, "updatedAt", "updated_at")),
  };
}

function normalizeMonitorProject(value: unknown): MonitorProject | null {
  const source = asRecord(value);
  if (!source) {
    return null;
  }
  return {
    name: toText(read(source, "name", "projectName", "project_name")),
    cwd: toText(read(source, "cwd")),
    repository: toText(
      read(source, "repository", "repositoryName", "repository_name"),
    ),
    branch: toText(read(source, "branch", "gitBranch", "git_branch")),
    threadId: toText(read(source, "threadId", "thread_id")),
    threadName: toText(read(source, "threadName", "thread_name")),
    model: toText(read(source, "model", "modelName", "model_name")),
    lastActivityAt: toEpochMilliseconds(
      read(source, "lastActivityAt", "last_activity_at"),
    ),
    confidence: normalizeConfidence(read(source, "confidence")),
    source: normalizeMonitorSource(read(source, "source")),
  };
}

function normalizeTiboSignal(value: unknown): TiboIntelSignal {
  switch (value) {
    case "confirmed":
    case "likely":
    case "none":
    case "unknown":
      return value;
    default:
      return "unknown";
  }
}

function normalizeTiboPostSignal(value: unknown): TiboPostSignal | null {
  switch (value) {
    case "confirmed":
    case "likely":
    case "none":
      return value;
    default:
      return null;
  }
}

function sanitizePublicPostText(value: unknown, maxLength: number): string | null {
  if (typeof value !== "string") {
    return null;
  }
  const cleaned = Array.from(value)
    .map((character) => {
      const codePoint = character.codePointAt(0) ?? 0;
      const unsafe =
        codePoint <= 0x1f ||
        (codePoint >= 0x7f && codePoint <= 0x9f) ||
        codePoint === 0x061c ||
        codePoint === 0x200e ||
        codePoint === 0x200f ||
        (codePoint >= 0x202a && codePoint <= 0x202e) ||
        (codePoint >= 0x2066 && codePoint <= 0x2069);
      return unsafe ? " " : character;
    })
    .join("")
    .replace(/\s+/g, " ")
    .trim();
  if (!cleaned) {
    return null;
  }
  const characters = Array.from(cleaned);
  return characters.length <= maxLength
    ? cleaned
    : `${characters.slice(0, maxLength - 1).join("")}…`;
}

function normalizeTiboPost(value: unknown): TiboIntelPost | null {
  const source = asRecord(value);
  if (!source) {
    return null;
  }
  const id = toText(read(source, "id"));
  const text = sanitizePublicPostText(read(source, "text"), 360);
  const publishedAt = toEpochMilliseconds(
    read(source, "publishedAt", "published_at"),
  );
  const signal = normalizeTiboPostSignal(read(source, "signal"));
  if (!id || !/^\d{10,22}$/.test(id) || !text || publishedAt === null || signal === null) {
    return null;
  }
  const canonicalUrl = `https://x.com/thsottiaux/status/${id}`;
  if (toText(read(source, "url")) !== canonicalUrl) {
    return null;
  }
  return {
    id,
    text,
    publishedAt,
    url: canonicalUrl,
    signal,
  };
}

export function normalizeTiboIntel(value: unknown): TiboIntel | null {
  const source = asRecord(value);
  if (!source) {
    return null;
  }
  const rawPosts = read(source, "posts");
  const posts = Array.isArray(rawPosts)
    ? rawPosts.flatMap((post) => {
        const normalized = normalizeTiboPost(post);
        return normalized ? [normalized] : [];
      }).slice(0, 2)
    : [];
  const checkedAt = toEpochMilliseconds(
    read(source, "checkedAt", "checked_at"),
  );
  const recentPostsScanned = toNonNegativeNumber(
    read(source, "recentPostsScanned", "recent_posts_scanned"),
  );
  const pollIntervalMins = toNonNegativeNumber(
    read(source, "pollIntervalMins", "poll_interval_mins"),
  );

  return {
    account: "@thsottiaux",
    source:
      read(source, "source") === "codex-reset-feed+x-oembed"
        ? "codex-reset-feed+x-oembed"
        : "x-public-profile",
    signal: normalizeTiboSignal(read(source, "signal")),
    summary: sanitizePublicPostText(read(source, "summary"), 180) ?? "",
    posts,
    recentPostsScanned:
      recentPostsScanned === null ? posts.length : Math.trunc(recentPostsScanned),
    checkedAt,
    pollIntervalMins:
      pollIntervalMins === null ? 120 : Math.max(1, Math.trunc(pollIntervalMins)),
    state: normalizeSectionState(
      read(source, "state"),
      checkedAt === null ? "unavailable" : "fresh",
      checkedAt,
    ),
  };
}

function normalizeConnectionStatus(
  value: unknown,
  initialized: boolean,
  appServerRunning: boolean,
): ConnectionStatus {
  switch (value) {
    case "connected":
    case "connecting":
    case "disconnected":
    case "error":
      return value;
    default:
      return initialized
        ? "connected"
        : appServerRunning
          ? "connecting"
          : "disconnected";
  }
}

function normalizeConnection(value: unknown): ConnectionDiagnostics {
  const source = asRecord(value) ?? {};
  const initialized =
    toBoolean(
      read(source, "initialized", "initializeSucceeded", "initialize_succeeded"),
    ) ?? false;
  const appServerRunning =
    toBoolean(read(source, "appServerRunning", "app_server_running")) ?? false;
  return {
    status: normalizeConnectionStatus(
      read(source, "status"),
      initialized,
      appServerRunning,
    ),
    provider: "local-app-server",
    codexDetected:
      toBoolean(read(source, "codexDetected", "codex_detected")) ?? false,
    codexVersion: toText(read(source, "codexVersion", "codex_version")),
    appServerRunning,
    initialized,
    protocolSource: toText(read(source, "protocolSource", "protocol_source")),
    codexLoggedIn: toBoolean(
      read(source, "codexLoggedIn", "codex_logged_in", "loggedIn", "logged_in"),
    ),
    accountReadSucceeded: toBoolean(
      read(source, "accountReadSucceeded", "account_read_succeeded"),
    ),
    rateLimitsReadSucceeded: toBoolean(
      read(source, "rateLimitsReadSucceeded", "rate_limits_read_succeeded"),
    ),
    lastSuccessfulRpc: toText(
      read(source, "lastSuccessfulRpc", "last_successful_rpc"),
    ),
    lastSuccessfulRpcAt: toEpochMilliseconds(
      read(source, "lastSuccessfulRpcAt", "last_successful_rpc_at"),
    ),
    lastEvent: toText(read(source, "lastEvent", "last_event")),
    lastEventAt: toEpochMilliseconds(
      read(source, "lastEventAt", "last_event_at"),
    ),
    error: toText(read(source, "error", "lastError", "last_error")),
  };
}

function normalizeActivity(value: unknown): ActivityStatus {
  switch (value) {
    case "working":
    case "idle":
    case "unknown":
      return value;
    case "active":
    case "running":
      return "working";
    default:
      return "unknown";
  }
}

export function normalizeMonitorSnapshot(value: unknown): MonitorSnapshot {
  const source = asRecord(value) ?? {};
  const capturedAt =
    toEpochMilliseconds(read(source, "capturedAt", "captured_at")) ?? Date.now();
  const lastUpdatedAt = toEpochMilliseconds(
    read(source, "lastUpdatedAt", "last_updated_at", "updatedAt", "updated_at"),
  );
  const quotas = normalizeQuotaWindows(
    read(source, "quotas", "quotaWindows", "quota_windows") ??
      read(source, "rateLimits", "rate_limits") ??
      [],
  );
  const context = normalizeMonitorContext(read(source, "context"));
  const project = normalizeMonitorProject(read(source, "project"));
  const tiboIntel = normalizeTiboIntel(read(source, "tiboIntel", "tibo_intel"));
  const activity = normalizeActivity(
    read(
      source,
      "activity",
      "activityStatus",
      "activity_status",
      "currentStatus",
      "current_status",
    ) ??
      (project
        ? read(asRecord(read(source, "project")) ?? {}, "status", "activity")
        : undefined),
  );

  return {
    capturedAt,
    lastUpdatedAt,
    alwaysOnTop:
      toBoolean(read(source, "alwaysOnTop", "always_on_top")) ?? false,
    connection: normalizeConnection(read(source, "connection", "diagnostics")),
    quotas,
    quotaState: normalizeSectionState(
      read(source, "quotaState", "quota_state"),
      quotas.length > 0 ? "fresh" : "unavailable",
      lastUpdatedAt,
    ),
    context,
    contextState: normalizeSectionState(
      read(source, "contextState", "context_state"),
      fallbackStateForConfidence(context?.confidence),
      context?.updatedAt ?? lastUpdatedAt,
    ),
    project,
    projectState: normalizeSectionState(
      read(source, "projectState", "project_state"),
      fallbackStateForConfidence(project?.confidence),
      project?.lastActivityAt ?? lastUpdatedAt,
    ),
    activity,
    tiboIntel,
  };
}
