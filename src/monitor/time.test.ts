import { describe, expect, it } from "vitest";
import {
  countdownTickDelay,
  evaluateQuotaResets,
  formatCountdown,
  getCountdownParts,
} from "./time";
import type { QuotaWindow } from "./types";

function quota(resetsAt: number | null): QuotaWindow {
  return {
    id: "weekly",
    label: "Weekly",
    usedPercent: 85,
    remainingPercent: 15,
    windowDurationMins: 10_080,
    resetsAt,
    source: "secondary",
    available: true,
    confidence: "live",
  };
}

describe("monitor reset countdown", () => {
  it("formats days, hours, minutes and never shows a negative duration", () => {
    const now = 1_800_000_000_000;
    const reset = now + (5 * 86_400 + 15 * 3600 + 39 * 60) * 1000;
    expect(formatCountdown(reset, now)).toBe("5天 15时 39分");
    expect(getCountdownParts(now - 1000, now)).toMatchObject({
      totalMilliseconds: 0,
      expired: true,
    });
    expect(formatCountdown(now - 1000, now)).toBe("等待额度刷新");
  });

  it("marks each reset timestamp for refresh exactly once", () => {
    const reset = 1_800_000_000_000;
    const first = evaluateQuotaResets([quota(reset)], reset, new Set());
    expect(first.shouldRefresh).toBe(true);
    expect(first.triggeredKeys).toEqual(new Set([`weekly:${reset}`]));

    const second = evaluateQuotaResets([quota(reset)], reset + 60_000, first.triggeredKeys);
    expect(second.shouldRefresh).toBe(false);

    const nextReset = reset + 86_400_000;
    const third = evaluateQuotaResets(
      [quota(nextReset)],
      nextReset,
      second.triggeredKeys,
    );
    expect(third.shouldRefresh).toBe(true);
  });

  it("ticks at display precision without waking every second for long windows", () => {
    const now = 1_800_000_000_250;
    expect(countdownTickDelay([quota(null)], now)).toBeNull();
    expect(countdownTickDelay([quota(now + 15_750)], now)).toBe(1000);
    expect(countdownTickDelay([quota(now + 3_600_500)], now)).toBe(500);
    expect(countdownTickDelay([quota(now)], now)).toBeNull();
    expect(countdownTickDelay([quota(now - 60_000)], now)).toBeNull();
  });
});
