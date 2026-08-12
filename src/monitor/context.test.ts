import { describe, expect, it } from "vitest";
import {
  getContextLevel,
  getContextUsedPercent,
  isContextDisplayable,
} from "./context";
import type { MonitorContext } from "./types";

function context(overrides: Partial<MonitorContext> = {}): MonitorContext {
  return {
    totalTokens: 51_700,
    contextWindow: 258_400,
    inputTokens: null,
    cachedInputTokens: null,
    outputTokens: null,
    reasoningOutputTokens: null,
    confidence: "live",
    source: "app-server-event",
    updatedAt: 1_800_000_000_000,
    ...overrides,
  };
}

describe("monitor context presentation", () => {
  it("uses the documented percentage thresholds", () => {
    expect(getContextLevel(59.99)).toEqual({ level: "safe", label: "安全" });
    expect(getContextLevel(60)).toEqual({ level: "notice", label: "注意" });
    expect(getContextLevel(79.99)).toEqual({ level: "notice", label: "注意" });
    expect(getContextLevel(80)).toEqual({ level: "high", label: "较高" });
    expect(getContextLevel(89.99)).toEqual({ level: "high", label: "较高" });
    expect(getContextLevel(90)).toEqual({ level: "danger", label: "危险" });
  });

  it("does not turn missing or invalid context into zero", () => {
    expect(getContextUsedPercent(null, 258_400)).toBeNull();
    expect(getContextUsedPercent(0, null)).toBeNull();
    expect(getContextUsedPercent(0, 0)).toBeNull();
    expect(isContextDisplayable(context({ confidence: "unknown" }))).toBe(false);
    expect(isContextDisplayable(context({ totalTokens: null }))).toBe(false);
    expect(isContextDisplayable(context({ totalTokens: 0 }))).toBe(true);
  });

  it("clamps context usage to a valid percentage", () => {
    expect(getContextUsedPercent(300, 200)).toBe(100);
    expect(getContextUsedPercent(50, 200)).toBe(25);
  });
});
