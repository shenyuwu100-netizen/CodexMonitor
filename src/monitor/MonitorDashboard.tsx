import {
  Activity,
  BrainCircuit,
  ChevronDown,
  ChevronUp,
  Clock3,
  FolderGit2,
  Gauge,
  GitBranch,
  Minus,
  Pin,
  PinOff,
  Power,
  Radio,
  RefreshCw,
  Server,
  Settings,
  X,
} from "lucide-react";
import {
  formatTokenCount,
  getContextLevel,
  getContextUsedPercent,
  getRemainingContextTokens,
  isContextDisplayable,
} from "./context";
import { isFiveHourWindow, isWeeklyWindow } from "./normalize";
import { formatClockTime, formatCountdown, formatResetDate } from "./time";
import type {
  ActivityStatus,
  ConnectionDiagnostics,
  MonitorDataState,
  MonitorProject,
  MonitorSnapshot,
  QuotaWindow,
  TiboIntel,
  TiboIntelSignal,
  TiboPostSignal,
} from "./types";

interface IconButtonProps {
  label: string;
  active?: boolean;
  controls?: string;
  expanded?: boolean;
  disabled?: boolean;
  className?: string;
  onClick(): void;
  children: React.ReactNode;
}

function IconButton({
  label,
  active,
  controls,
  expanded,
  disabled = false,
  className = "",
  onClick,
  children,
}: IconButtonProps) {
  return (
    <button
      type="button"
      className={`monitor-icon-button ${active === true ? "is-active" : ""} ${className}`}
      aria-label={label}
      title={label}
      aria-controls={controls}
      aria-expanded={expanded}
      aria-pressed={active}
      disabled={disabled}
      onClick={onClick}
    >
      {children}
    </button>
  );
}

function connectionCopy(connection: ConnectionDiagnostics | null) {
  if (!connection) {
    return { label: "正在连接", detail: "本地 app-server", tone: "connecting" };
  }
  if (connection.codexLoggedIn === false) {
    return { label: "Codex 尚未登录", detail: "本地 app-server", tone: "error" };
  }
  switch (connection.status) {
    case "connected":
      return { label: "已连接", detail: "本地 app-server", tone: "connected" };
    case "connecting":
      return { label: "正在连接", detail: "本地 app-server", tone: "connecting" };
    case "error":
      return {
        label: connection.codexDetected ? "连接异常" : "未检测到 Codex",
        detail: "本地 app-server",
        tone: "error",
      };
    default:
      return {
        label: connection.codexDetected ? "连接已断开" : "未检测到 Codex",
        detail: "本地 app-server",
        tone: "disconnected",
      };
  }
}

function stateNotice(state: MonitorDataState, fallbackError: string | null) {
  switch (state) {
    case "last-good":
      return fallbackError
        ? `${fallbackError} · 显示上次可靠数据`
        : "显示上次可靠数据";
    case "stale":
      return "数据可能已过期";
    case "error":
      return fallbackError ?? "数据暂时无法更新";
    default:
      return null;
  }
}

function formatPercent(value: number): string {
  const rounded = Math.round(value * 10) / 10;
  return `${rounded.toLocaleString("zh-CN", { maximumFractionDigits: 1 })}%`;
}

interface QuotaCardProps {
  window: QuotaWindow;
  now: number;
}

export function QuotaCard({ window, now }: QuotaCardProps) {
  const remaining = window.available ? window.remainingPercent : null;
  const stale = window.confidence === "stale";
  return (
    <article className={`monitor-card monitor-quota-card ${stale ? "is-stale" : ""}`}>
      <div className="monitor-card-heading">
        <div>
          <span className="monitor-eyebrow">剩余额度</span>
          <div className="monitor-quota-value">
            {remaining === null ? "不可用" : formatPercent(remaining)}
          </div>
          <div className="monitor-quota-label">Codex · {window.label}</div>
        </div>
        <div className="monitor-reset-block">
          <span className="monitor-eyebrow">距离下次重置</span>
          <strong>{formatCountdown(window.resetsAt, now)}</strong>
          <span>{formatResetDate(window.resetsAt)}</span>
        </div>
      </div>
      {remaining !== null ? (
        <div
          className="monitor-progress monitor-progress-quota"
          role="progressbar"
          aria-label={`${window.label} 剩余额度`}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={remaining}
          aria-valuetext={`${formatPercent(remaining)} 剩余`}
        >
          <span style={{ width: `${remaining}%` }} />
        </div>
      ) : (
        <div className="monitor-inline-unavailable">Codex 未提供可用的额度百分比</div>
      )}
      {stale ? <div className="monitor-card-note">此窗口来自较早的可靠数据</div> : null}
    </article>
  );
}

function ContextCard({ snapshot }: { snapshot: MonitorSnapshot }) {
  const context = snapshot.context;
  const displayable = isContextDisplayable(context);
  if (!displayable) {
    return (
      <section className="monitor-card monitor-context-card is-unavailable">
        <div className="monitor-section-title">
          <BrainCircuit aria-hidden="true" />
          <span>上下文容量</span>
        </div>
        <strong className="monitor-unavailable-title">当前上下文暂不可用</strong>
        <span className="monitor-unavailable-copy">
          尚未获得可信的实时事件或本地会话数据
        </span>
      </section>
    );
  }

  const usedPercent = getContextUsedPercent(
    context.totalTokens,
    context.contextWindow,
  )!;
  const level = getContextLevel(usedPercent);
  const remaining = getRemainingContextTokens(context);
  const stateMessage = stateNotice(
    snapshot.contextState.state,
    snapshot.contextState.error,
  );

  return (
    <section
      className={`monitor-card monitor-context-card context-${level.level}`}
    >
      <div className="monitor-context-heading">
        <div>
          <div className="monitor-section-title">
            <BrainCircuit aria-hidden="true" />
            <span>上下文容量</span>
          </div>
          <strong className="monitor-context-total">
            {formatTokenCount(context.totalTokens)} / {formatTokenCount(context.contextWindow)}
          </strong>
          <span className="monitor-context-remaining">
            还剩 {formatTokenCount(remaining)}
          </span>
        </div>
        <span className="monitor-context-status">
          {formatPercent(usedPercent)} · {level.label}
        </span>
      </div>
      <div
        className="monitor-progress monitor-progress-context"
        role="progressbar"
        aria-label="上下文使用量"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={usedPercent}
        aria-valuetext={`${formatPercent(usedPercent)} 已使用，${level.label}`}
      >
        <span style={{ width: `${usedPercent}%` }} />
      </div>
      {stateMessage ? <div className="monitor-card-note">{stateMessage}</div> : null}
    </section>
  );
}

function projectName(project: MonitorProject): string {
  if (project.threadName || project.repository || project.name) {
    return project.threadName ?? project.repository ?? project.name!;
  }
  const segments = project.cwd?.split(/[\\/]/).filter(Boolean);
  return segments && segments.length > 0
    ? segments[segments.length - 1]
    : "未命名项目";
}

function activityPresentation(activity: ActivityStatus) {
  switch (activity) {
    case "working":
      return { label: "正在工作", tone: "working" };
    case "idle":
      return { label: "空闲", tone: "idle" };
    default:
      return { label: "状态未知", tone: "unknown" };
  }
}

function ProjectCard({ snapshot }: { snapshot: MonitorSnapshot }) {
  const project = snapshot.project;
  const activity = activityPresentation(snapshot.activity);
  if (!project) {
    return (
      <section className="monitor-card monitor-project-card is-unavailable">
        <div className="monitor-section-title">
          <FolderGit2 aria-hidden="true" />
          <span>当前项目</span>
        </div>
        <strong className="monitor-unavailable-title">当前没有活跃会话</strong>
        <span className="monitor-unavailable-copy">等待本地只读会话元数据</span>
      </section>
    );
  }

  const metadata = [project.model, project.branch].filter(Boolean).join(" · ");
  const lastActivity = formatClockTime(project.lastActivityAt);
  const stateMessage = stateNotice(
    snapshot.projectState.state,
    snapshot.projectState.error,
  );
  return (
    <section className="monitor-card monitor-project-card">
      <div className="monitor-project-heading">
        <div className="monitor-section-title">
          <FolderGit2 aria-hidden="true" />
          <span>当前项目</span>
        </div>
        <span className={`monitor-activity is-${activity.tone}`}>
          <i aria-hidden="true" />
          {activity.label}
        </span>
      </div>
      <strong className="monitor-project-name" title={projectName(project)}>
        {projectName(project)}
      </strong>
      {metadata ? (
        <span className="monitor-project-metadata">
          {project.branch ? <GitBranch aria-hidden="true" /> : null}
          {metadata}
        </span>
      ) : null}
      {project.cwd ? (
        <span className="monitor-project-path" title={project.cwd}>
          {project.cwd}
        </span>
      ) : null}
      <div className="monitor-project-footer">
        {lastActivity ? <span>最近活动 {lastActivity}</span> : <span>活动时间未知</span>}
        {stateMessage ? <span>{stateMessage}</span> : null}
      </div>
    </section>
  );
}

function tiboSignalPresentation(signal: TiboIntelSignal) {
  switch (signal) {
    case "confirmed":
      return { label: "已确认重置", tone: "confirmed" };
    case "likely":
      return { label: "疑似即将重置", tone: "likely" };
    case "none":
      return { label: "近期未发现", tone: "none" };
    default:
      return { label: "暂不可用", tone: "unknown" };
  }
}

function tiboPostSignalLabel(signal: TiboPostSignal) {
  switch (signal) {
    case "confirmed":
      return "明确重置信息";
    case "likely":
      return "疑似重置信息";
    default:
      return "普通动态";
  }
}

function tiboFallbackSummary(signal: TiboIntelSignal) {
  switch (signal) {
    case "confirmed":
      return "公开动态中发现明确的重置信息。";
    case "likely":
      return "公开动态中发现可能与重置有关的信息。";
    case "none":
      return "近期公开动态未发现重置信息。";
    default:
      return "暂时无法读取公开动态。";
  }
}

function formatIntelTime(timestamp: number | null) {
  if (timestamp === null || !Number.isFinite(timestamp) || timestamp <= 0) {
    return "时间未知";
  }
  return new Intl.DateTimeFormat("zh-CN", {
    month: "numeric",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  }).format(timestamp);
}

function pollIntervalLabel(minutes: number) {
  if (minutes % 60 === 0) {
    return `每${minutes / 60}小时`;
  }
  return `每${minutes}分钟`;
}

function TiboIntelCard({ intel }: { intel: TiboIntel }) {
  const presentation = tiboSignalPresentation(intel.signal);
  const stateMessage = stateNotice(intel.state.state, intel.state.error);
  return (
    <section className={`monitor-card monitor-tibo-card is-${presentation.tone}`}>
      <div className="monitor-tibo-heading">
        <div className="monitor-section-title">
          <Radio aria-hidden="true" />
          <span>Tibo 重置情报 · {intel.posts.length}/2</span>
        </div>
        <span className={`monitor-tibo-status is-${presentation.tone}`}>
          <i aria-hidden="true" />
          {presentation.label}
        </span>
      </div>

      <p className="monitor-tibo-summary">
        {intel.summary || tiboFallbackSummary(intel.signal)}
      </p>

      {intel.posts.length > 0 ? (
        <div className="monitor-tibo-posts">
          {intel.posts.map((post) => (
            <article className="monitor-tibo-post" key={post.id} title={post.url || post.text}>
              <p>{post.text}</p>
              <span>
                发布 {formatIntelTime(post.publishedAt)} · {tiboPostSignalLabel(post.signal)}
              </span>
            </article>
          ))}
        </div>
      ) : null}

      <div className="monitor-tibo-footer">
        <span>
          社区发现 · X 官方复核 · {pollIntervalLabel(intel.pollIntervalMins)} · 0 token
        </span>
        <span>最近检查 {formatIntelTime(intel.checkedAt)}</span>
      </div>
      {stateMessage ? <div className="monitor-card-note">{stateMessage}</div> : null}
    </section>
  );
}

function diagnosticValue(value: boolean | null) {
  return value === null ? "未知" : value ? "成功" : "不可用";
}

function sourceLabel(source: string | undefined) {
  switch (source) {
    case "app-server-event":
      return "app-server 事件";
    case "local-session":
      return "本地会话";
    default:
      return "未知";
  }
}

function confidenceLabel(confidence: string | undefined) {
  switch (confidence) {
    case "live":
      return "实时";
    case "recent":
      return "近期";
    case "stale":
      return "可能过期";
    default:
      return "未知";
  }
}

function dataStateLabel(state: MonitorDataState) {
  switch (state) {
    case "fresh":
      return "最新";
    case "last-good":
      return "上次可靠值";
    case "stale":
      return "可能过期";
    case "error":
      return "更新失败";
    default:
      return "不可用";
  }
}

interface DebugPanelProps {
  snapshot: MonitorSnapshot;
  onQuit(): void;
  quitting: boolean;
}

function DebugPanel({ snapshot, onQuit, quitting }: DebugPanelProps) {
  const connection = snapshot.connection;
  const weeklyCount = snapshot.quotas.filter(isWeeklyWindow).length;
  const fiveHourCount = snapshot.quotas.filter(isFiveHourWindow).length;
  const rows = [
    ["Codex binary", connection.codexDetected ? "已检测" : "未检测"],
    ["Codex 版本", connection.codexVersion ?? "未知"],
    ["app-server", connection.appServerRunning ? "运行中" : "未运行"],
    ["initialize", connection.initialized ? "成功" : "不可用"],
    ["Codex 登录状态", diagnosticValue(connection.codexLoggedIn)],
    ["account/read", diagnosticValue(connection.accountReadSucceeded)],
    ["account/rateLimits/read", diagnosticValue(connection.rateLimitsReadSucceeded)],
    ["实际额度窗口", `${snapshot.quotas.length} 个`],
    ["额度状态", dataStateLabel(snapshot.quotaState.state)],
    ["Weekly 窗口", weeklyCount > 0 ? `${weeklyCount} 个` : "未检测到"],
    ["5 小时窗口", fiveHourCount > 0 ? `${fiveHourCount} 个` : "未检测到"],
    ["Context 来源", sourceLabel(snapshot.context?.source)],
    ["Context 置信度", confidenceLabel(snapshot.context?.confidence)],
    ["Context 状态", dataStateLabel(snapshot.contextState.state)],
    ["Project 来源", sourceLabel(snapshot.project?.source)],
    ["Project 置信度", confidenceLabel(snapshot.project?.confidence)],
    ["Project 状态", dataStateLabel(snapshot.projectState.state)],
    ["协议来源", connection.protocolSource ?? "运行时 app-server"],
    ["最近成功 RPC", connection.lastSuccessfulRpc ?? "暂无"],
    ["最近事件", connection.lastEvent ?? "暂无"],
  ];

  return (
    <section id="monitor-debug" className="monitor-debug" aria-label="监控器设置与诊断">
      <div className="monitor-debug-heading">
        <div>
          <strong>监控器设置</strong>
          <span>只读连接诊断，不会创建会话或任务</span>
        </div>
        <Server aria-hidden="true" />
      </div>
      <dl className="monitor-diagnostics">
        {rows.map(([label, value]) => (
          <div key={label}>
            <dt>{label}</dt>
            <dd>{value}</dd>
          </div>
        ))}
      </dl>
      {connection.error ? (
        <div className="monitor-debug-error">{connection.error}</div>
      ) : null}
      <button
        type="button"
        className="monitor-quit-button"
        disabled={quitting}
        onClick={onQuit}
      >
        <Power aria-hidden="true" />
        {quitting ? "正在退出…" : "退出监控器"}
      </button>
    </section>
  );
}

export interface MonitorDashboardProps {
  snapshot: MonitorSnapshot | null;
  now: number;
  loading: boolean;
  refreshing: boolean;
  pendingAction: string | null;
  error: string | null;
  settingsOpen: boolean;
  onToggleSettings(): void;
  onRefresh(): void;
  onSetAlwaysOnTop(enabled: boolean): void;
  onMinimize(): void;
  onHideToTray(): void;
  onQuit(): void;
}

export function MonitorDashboard({
  snapshot,
  now,
  loading,
  refreshing,
  pendingAction,
  error,
  settingsOpen,
  onToggleSettings,
  onRefresh,
  onSetAlwaysOnTop,
  onMinimize,
  onHideToTray,
  onQuit,
}: MonitorDashboardProps) {
  const alwaysOnTop = snapshot?.alwaysOnTop ?? false;
  const connection = connectionCopy(snapshot?.connection ?? null);
  const quotaMessage = snapshot
    ? stateNotice(snapshot.quotaState.state, snapshot.quotaState.error)
    : null;
  const lastUpdated = formatClockTime(snapshot?.lastUpdatedAt ?? null);

  return (
    <main className="monitor-app">
      <header className="monitor-titlebar" data-tauri-drag-region>
        <div className="monitor-title-group" data-tauri-drag-region>
          <div className="monitor-title" data-tauri-drag-region>
            <Activity aria-hidden="true" />
            <span>Codex 实时监控</span>
          </div>
          <div
            className={`monitor-connection is-${connection.tone}`}
            data-tauri-drag-region
            role="status"
            aria-live="polite"
          >
            <i aria-hidden="true" />
            <span>{connection.label}</span>
            <b>·</b>
            <span>{connection.detail}</span>
          </div>
        </div>
        <div className="monitor-window-actions">
          <IconButton
            label={alwaysOnTop ? "取消置顶" : "置顶窗口"}
            active={alwaysOnTop}
            disabled={!snapshot || pendingAction === "always-on-top"}
            onClick={() => onSetAlwaysOnTop(!alwaysOnTop)}
          >
            {alwaysOnTop ? <PinOff aria-hidden="true" /> : <Pin aria-hidden="true" />}
          </IconButton>
          <IconButton label="立即刷新" disabled={refreshing} onClick={onRefresh}>
            <RefreshCw className={refreshing ? "is-spinning" : ""} aria-hidden="true" />
          </IconButton>
          <IconButton
            label={settingsOpen ? "收起设置" : "打开设置"}
            active={settingsOpen}
            controls="monitor-debug"
            expanded={settingsOpen}
            onClick={onToggleSettings}
          >
            <Settings aria-hidden="true" />
          </IconButton>
          <IconButton
            label="最小化"
            disabled={pendingAction === "minimize"}
            onClick={onMinimize}
          >
            <Minus aria-hidden="true" />
          </IconButton>
          <IconButton
            label="隐藏到系统托盘"
            className="monitor-close-button"
            disabled={pendingAction === "hide"}
            onClick={onHideToTray}
          >
            <X aria-hidden="true" />
          </IconButton>
        </div>
      </header>

      <div className="monitor-scroll-area">
        {error ? (
          <div className="monitor-error-banner" role="alert">
            <span>{error}</span>
            <button type="button" onClick={onRefresh} disabled={refreshing}>
              重试
            </button>
          </div>
        ) : null}

        {loading && !snapshot ? (
          <section className="monitor-loading" aria-live="polite">
            <RefreshCw className="is-spinning" aria-hidden="true" />
            <strong>正在读取本地 Codex 状态</strong>
            <span>通过本机 app-server 建立只读连接…</span>
          </section>
        ) : null}

        {snapshot ? (
          <>
            <section className="monitor-quota-section" aria-labelledby="monitor-quota-title">
              <div className="monitor-section-header">
                <div className="monitor-section-title" id="monitor-quota-title">
                  <Gauge aria-hidden="true" />
                  <span>Codex 额度</span>
                </div>
                {quotaMessage ? (
                  <span role="status" aria-live="polite">
                    {quotaMessage}
                  </span>
                ) : null}
              </div>
              {snapshot.quotas.length > 0 ? (
                <div className="monitor-quota-grid">
                  {snapshot.quotas.map((window) => (
                    <QuotaCard key={window.id} window={window} now={now} />
                  ))}
                </div>
              ) : (
                <div className="monitor-card monitor-empty-quota">
                  <strong>当前没有可用额度窗口</strong>
                  <span>Codex 未返回额度数据，不会显示推测值</span>
                </div>
              )}
            </section>

            <ContextCard snapshot={snapshot} />
            <ProjectCard snapshot={snapshot} />
            {snapshot.tiboIntel ? <TiboIntelCard intel={snapshot.tiboIntel} /> : null}

            <button
              type="button"
              className="monitor-debug-toggle"
              aria-expanded={settingsOpen}
              aria-controls="monitor-debug"
              onClick={onToggleSettings}
            >
              <span>
                <Clock3 aria-hidden="true" />
                {lastUpdated ? `最后更新 ${lastUpdated}` : "尚无成功更新时间"}
              </span>
              <span>
                连接诊断
                {settingsOpen ? (
                  <ChevronUp aria-hidden="true" />
                ) : (
                  <ChevronDown aria-hidden="true" />
                )}
              </span>
            </button>

            {settingsOpen ? (
              <DebugPanel
                snapshot={snapshot}
                onQuit={onQuit}
                quitting={pendingAction === "quit"}
              />
            ) : null}
          </>
        ) : null}
      </div>
    </main>
  );
}
