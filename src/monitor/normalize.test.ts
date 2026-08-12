import { describe, expect, it } from "vitest";
import {
  computeRemainingPercent,
  isFiveHourWindow,
  isWeeklyWindow,
  normalizeMonitorSnapshot,
  normalizeQuotaWindows,
  normalizeTiboIntel,
} from "./normalize";

describe("monitor quota normalization", () => {
  it("derives remaining as clamp(100 - used)", () => {
    expect(computeRemainingPercent(25)).toBe(75);
    expect(computeRemainingPercent(120)).toBe(0);
    expect(computeRemainingPercent(-20)).toBe(100);
    expect(computeRemainingPercent("12.5")).toBe(87.5);
  });

  it("keeps an unknown percentage unknown instead of converting it to zero", () => {
    expect(computeRemainingPercent(undefined)).toBeNull();
    expect(computeRemainingPercent(null)).toBeNull();
    expect(computeRemainingPercent("invalid")).toBeNull();

    const [window] = normalizeQuotaWindows([
      { id: "weekly", label: "Weekly", remainingPercent: 0 },
    ]);
    expect(window.usedPercent).toBeNull();
    expect(window.remainingPercent).toBeNull();
  });

  it("accepts camelCase and snake_case window fields", () => {
    const windows = normalizeQuotaWindows([
      {
        id: "camel",
        label: "Daily",
        usedPercent: 20,
        windowDurationMins: 1440,
        resetsAt: 1_800_000_000,
        source: "named",
        available: true,
        confidence: "live",
      },
      {
        limit_id: "snake",
        limit_name: "Weekly",
        used_percent: 85,
        window_duration_mins: 10_080,
        resets_at: 1_800_086_400,
        quota_source: "secondary",
        is_available: true,
        confidence: "recent",
      },
    ]);

    expect(windows).toHaveLength(2);
    expect(windows[0]).toMatchObject({
      id: "camel",
      usedPercent: 20,
      remainingPercent: 80,
      windowDurationMins: 1440,
    });
    expect(windows[0].resetsAt).toBe(1_800_000_000_000);
    expect(windows[1]).toMatchObject({
      id: "snake",
      label: "Weekly",
      usedPercent: 85,
      remainingPercent: 15,
      windowDurationMins: 10_080,
      source: "secondary",
    });
  });

  it("does not synthesize a five-hour window for weekly-only data", () => {
    const windows = normalizeQuotaWindows({
      secondary: {
        used_percent: 85,
        window_duration_mins: 10_080,
        resets_at: 1_800_000_000,
      },
    });

    expect(windows).toHaveLength(1);
    expect(isWeeklyWindow(windows[0])).toBe(true);
    expect(isFiveHourWindow(windows[0])).toBe(false);
    expect(windows.some(isFiveHourWindow)).toBe(false);
  });

  it("normalizes snake_case snapshot diagnostics without inventing values", () => {
    const snapshot = normalizeMonitorSnapshot({
      captured_at: 1_800_000_000_000,
      last_updated_at: 1_800_000_000_000,
      always_on_top: true,
      connection: {
        status: "connected",
        codex_detected: true,
        codex_version: "codex-cli 1.2.3",
        app_server_running: true,
        initialize_succeeded: true,
        codex_logged_in: true,
        rate_limits_read_succeeded: true,
      },
      quota_windows: [
        {
          id: "weekly",
          label: "Weekly",
          used_percent: 85,
          window_duration_mins: 10_080,
        },
      ],
      context: {
        total_tokens: 51_700,
        model_context_window: 258_400,
        confidence: "recent",
        source: "local_session",
      },
      project: {
        project_name: "Monitor",
        git_branch: "main",
        confidence: "recent",
        source: "local_session",
      },
      activity_status: "idle",
    });

    expect(snapshot.alwaysOnTop).toBe(true);
    expect(snapshot.connection.initialized).toBe(true);
    expect(snapshot.connection.codexLoggedIn).toBe(true);
    expect(snapshot.quotas[0].remainingPercent).toBe(15);
    expect(snapshot.context).toMatchObject({
      totalTokens: 51_700,
      contextWindow: 258_400,
      source: "local-session",
    });
    expect(snapshot.project).toMatchObject({ name: "Monitor", branch: "main" });
    expect(snapshot.activity).toBe("idle");
    expect(snapshot.tiboIntel).toBeNull();
  });

  it("normalizes bounded camelCase and snake_case Tibo public intel", () => {
    const intel = normalizeTiboIntel({
      account: "@thsottiaux",
      source: "codex-reset-feed+x-oembed",
      signal: "likely",
      summary: "发现一条可能与重置有关的公开动态",
      posts: [
        {
          id: "2087423996115681767",
          text: "First public post",
          publishedAt: 1_800_000_000,
          url: "https://x.com/thsottiaux/status/2087423996115681767",
          signal: "likely",
        },
        {
          id: "2086972933566857393",
          text: "Second public post",
          published_at: 1_800_003_600,
          url: "https://x.com/thsottiaux/status/2086972933566857393",
          signal: "none",
        },
        {
          id: "2086972802457063486",
          text: "A third post must not cross the UI boundary",
          published_at: 1_800_007_200,
          url: "https://x.com/thsottiaux/status/2086972802457063486",
          signal: "confirmed",
        },
      ],
      recent_posts_scanned: "8",
      checked_at: 1_800_007_200,
      poll_interval_mins: 120,
      state: {
        state: "last_good",
        updated_at: 1_800_007_200,
      },
    });

    expect(intel).toMatchObject({
      account: "@thsottiaux",
      source: "codex-reset-feed+x-oembed",
      signal: "likely",
      summary: "发现一条可能与重置有关的公开动态",
      recentPostsScanned: 8,
      pollIntervalMins: 120,
      state: { state: "last-good" },
    });
    expect(intel?.posts).toHaveLength(2);
    expect(intel?.posts[0]).toMatchObject({
      id: "2087423996115681767",
      publishedAt: 1_800_000_000_000,
      signal: "likely",
    });
    expect(intel?.checkedAt).toBe(1_800_007_200_000);
    expect(intel?.state.updatedAt).toBe(1_800_007_200_000);
  });

  it("rejects non-canonical Tibo URLs and sanitizes untrusted public text", () => {
    const intel = normalizeTiboIntel({
      account: "@attacker",
      signal: "confirmed",
      summary: `  reset\u202e${"x".repeat(250)}  `,
      posts: [
        {
          id: "2087423996115681767",
          text: "safe\u202etext",
          publishedAt: 1_800_000_000,
          url: "https://example.com/thsottiaux/status/2087423996115681767",
          signal: "confirmed",
        },
      ],
    });

    expect(intel?.account).toBe("@thsottiaux");
    expect(intel?.posts).toEqual([]);
    expect(intel?.summary).not.toContain("\u202e");
    expect(Array.from(intel?.summary ?? "")).toHaveLength(180);
  });

  it("derives stale and unavailable section states from confidence", () => {
    const stale = normalizeMonitorSnapshot({
      context: {
        totalTokens: 10,
        contextWindow: 100,
        confidence: "stale",
      },
      project: {
        cwd: "D:\\Projects\\monitor",
        confidence: "stale",
      },
    });
    expect(stale.contextState.state).toBe("stale");
    expect(stale.projectState.state).toBe("stale");

    const unknown = normalizeMonitorSnapshot({
      context: { totalTokens: 0, contextWindow: 100, confidence: "unknown" },
      project: { cwd: "D:\\Projects\\monitor", confidence: "unknown" },
    });
    expect(unknown.contextState.state).toBe("unavailable");
    expect(unknown.projectState.state).toBe("unavailable");
  });
});
