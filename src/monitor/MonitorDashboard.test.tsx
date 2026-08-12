/** @vitest-environment jsdom */
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MonitorDashboard } from "./MonitorDashboard";
import { normalizeMonitorSnapshot } from "./normalize";

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const callbacks = {
  onToggleSettings: vi.fn(),
  onRefresh: vi.fn(),
  onSetAlwaysOnTop: vi.fn(),
  onMinimize: vi.fn(),
  onHideToTray: vi.fn(),
  onQuit: vi.fn(),
};

function dashboard(
  snapshot: ReturnType<typeof normalizeMonitorSnapshot>,
  settingsOpen = false,
) {
  return (
    <MonitorDashboard
      snapshot={snapshot}
      now={1_800_000_000_000}
      loading={false}
      refreshing={false}
      pendingAction={null}
      error={null}
      settingsOpen={settingsOpen}
      {...callbacks}
    />
  );
}

describe("MonitorDashboard", () => {
  it("renders only the real weekly quota card and no five-hour placeholder", () => {
    const snapshot = normalizeMonitorSnapshot({
      capturedAt: 1_800_000_000_000,
      connection: {
        status: "connected",
        codexDetected: true,
        appServerRunning: true,
        initialized: true,
      },
      quotas: [
        {
          id: "weekly",
          label: "Weekly",
          usedPercent: 85,
          windowDurationMins: 10_080,
          resetsAt: 1_800_086_400_000,
          source: "secondary",
          available: true,
          confidence: "live",
        },
      ],
      context: null,
      project: null,
      activity: "unknown",
    });

    render(dashboard(snapshot));

    expect(screen.getByText("15%")).toBeTruthy();
    expect(screen.getByText("Codex · Weekly")).toBeTruthy();
    expect(screen.queryByText(/5 小时/)).toBeNull();
    expect(screen.getByText("当前上下文暂不可用")).toBeTruthy();
    expect(screen.queryByText(/0\s*\/\s*0/)).toBeNull();
  });

  it("keeps the quota refresh failure visible beside last-good data", () => {
    const snapshot = normalizeMonitorSnapshot({
      connection: { status: "connected", initialized: true },
      quotas: [{ id: "weekly", label: "Weekly", usedPercent: 40 }],
      quotaState: {
        state: "last-good",
        updatedAt: 1_800_000_000_000,
        error: "额度暂时无法更新",
      },
    });

    render(dashboard(snapshot));

    expect(
      screen.getByText("额度暂时无法更新 · 显示上次可靠数据"),
    ).toBeTruthy();
    expect(screen.getByText("60%")).toBeTruthy();
  });

  it("renders multiple real windows and a reliable context status", () => {
    const snapshot = normalizeMonitorSnapshot({
      capturedAt: 1_800_000_000_000,
      connection: { status: "connected", initialized: true },
      quotas: [
        {
          id: "daily",
          label: "24 小时",
          usedPercent: 40,
          windowDurationMins: 1440,
        },
        {
          id: "weekly",
          label: "Weekly",
          usedPercent: 85,
          windowDurationMins: 10_080,
        },
      ],
      context: {
        totalTokens: 51_700,
        contextWindow: 258_400,
        confidence: "recent",
        source: "local-session",
      },
      project: {
        name: "Codex Monitor",
        cwd: "D:\\Projects\\codex-monitor",
        branch: "main",
        model: "GPT-Codex",
        confidence: "recent",
        source: "local-session",
      },
      activity: "working",
    });

    render(dashboard(snapshot));

    expect(screen.getByText("Codex · 24 小时")).toBeTruthy();
    expect(screen.getByText("Codex · Weekly")).toBeTruthy();
    expect(screen.getByText("51.7K / 258.4K")).toBeTruthy();
    expect(screen.getByText(/20% · 安全/)).toBeTruthy();
    expect(screen.getByText("Codex Monitor")).toBeTruthy();
    expect(screen.getByText("正在工作")).toBeTruthy();
  });

  it("uses thread, repository, generic name, then cwd for the project title", () => {
    const snapshot = normalizeMonitorSnapshot({
      connection: { status: "connected" },
      project: {
        name: "通用名称",
        repository: "repository-name",
        cwd: "D:\\Projects\\cwd-name",
        confidence: "recent",
      },
    });

    const { rerender } = render(dashboard(snapshot));
    expect(screen.getByText("repository-name")).toBeTruthy();
    expect(screen.queryByText("通用名称")).toBeNull();

    rerender(
      dashboard({
        ...snapshot,
        project: snapshot.project
          ? { ...snapshot.project, threadName: "线程名称" }
          : null,
      }),
    );
    expect(screen.getByText("线程名称")).toBeTruthy();
  });

  it("renders bounded Tibo reset intel without an external-link action", () => {
    const snapshot = normalizeMonitorSnapshot({
      connection: { status: "connected" },
      tiboIntel: {
        account: "@thsottiaux",
        source: "x-public-profile",
        signal: "confirmed",
        summary: "公开动态中出现明确的额度重置信息",
        posts: [
          {
            id: "2086972933566857393",
            text: "Reset is rolling out now. Check your Codex usage again.",
            publishedAt: 1_800_000_000,
            url: "https://x.com/thsottiaux/status/2086972933566857393",
            signal: "confirmed",
          },
        ],
        recentPostsScanned: 12,
        checkedAt: 1_800_000_600,
        pollIntervalMins: 120,
        state: { state: "fresh", updatedAt: 1_800_000_600 },
      },
    });

    render(dashboard(snapshot));

    expect(screen.getByText("Tibo 重置情报 · 1/2")).toBeTruthy();
    expect(screen.getByText("已确认重置")).toBeTruthy();
    expect(screen.getByText("Reset is rolling out now. Check your Codex usage again."))
      .toBeTruthy();
    expect(screen.getByText(/发布 .* · 明确重置信息/)).toBeTruthy();
    expect(screen.getByText("社区发现 · X 官方复核 · 每2小时 · 0 token")).toBeTruthy();
    expect(screen.getByText(/最近检查/)).toBeTruthy();
    expect(screen.queryByRole("link")).toBeNull();
  });

  it("shows unavailable Tibo intel without inventing posts", () => {
    const snapshot = normalizeMonitorSnapshot({
      connection: { status: "connected" },
      tibo_intel: {
        signal: "unknown",
        posts: [],
        recent_posts_scanned: 0,
        checked_at: null,
        poll_interval_mins: 120,
        state: { state: "unavailable" },
      },
    });

    render(dashboard(snapshot));

    expect(screen.getByText("Tibo 重置情报 · 0/2")).toBeTruthy();
    expect(screen.getByText("暂不可用")).toBeTruthy();
    expect(screen.getByText("暂时无法读取公开动态。")).toBeTruthy();
  });

  it("keeps title chrome draggable while controls remain buttons", () => {
    const snapshot = normalizeMonitorSnapshot({
      connection: { status: "connected" },
    });
    render(dashboard(snapshot));

    const title = screen.getByText("Codex 实时监控");
    expect(title.closest(".monitor-title-group")?.hasAttribute("data-tauri-drag-region"))
      .toBe(true);
    expect(
      screen.getByRole("button", { name: "立即刷新" }).hasAttribute(
        "data-tauri-drag-region",
      ),
    ).toBe(false);
    expect(screen.getByRole("button", { name: "置顶窗口" }).getAttribute("aria-pressed"))
      .toBe("false");
  });

  it("distinguishes a logged-out Codex from a missing binary", () => {
    const snapshot = normalizeMonitorSnapshot({
      connection: {
        status: "connected",
        codexDetected: true,
        codexLoggedIn: false,
      },
    });
    render(dashboard(snapshot));

    expect(screen.getByText("Codex 尚未登录")).toBeTruthy();
    expect(screen.queryByText("未检测到 Codex")).toBeNull();
  });

  it("exposes diagnostics state and a keyboard-operable quit action", () => {
    const snapshot = normalizeMonitorSnapshot({
      connection: { status: "connected", initialized: true },
      context: {
        totalTokens: 10,
        contextWindow: 100,
        confidence: "recent",
        source: "local-session",
      },
      project: {
        cwd: "D:\\Projects\\monitor",
        confidence: "stale",
        source: "local-session",
      },
    });
    render(dashboard(snapshot, true));

    const settingsButton = screen.getByRole("button", { name: "收起设置" });
    expect(settingsButton.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByText("Context 置信度")).toBeTruthy();
    expect(screen.getByText("Project 置信度")).toBeTruthy();
    expect(screen.getAllByText("可能过期").length).toBeGreaterThan(0);

    fireEvent.click(screen.getByRole("button", { name: "退出监控器" }));
    expect(callbacks.onQuit).toHaveBeenCalledTimes(1);
  });
});
