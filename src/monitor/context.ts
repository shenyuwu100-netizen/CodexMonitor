import { clampPercent } from "./normalize";
import type { MonitorContext } from "./types";

export type ContextLevel = "safe" | "notice" | "high" | "danger";

export interface ContextLevelPresentation {
  level: ContextLevel;
  label: "安全" | "注意" | "较高" | "危险";
}

export function getContextUsedPercent(
  totalTokens: number | null,
  contextWindow: number | null,
): number | null {
  if (
    totalTokens === null ||
    contextWindow === null ||
    !Number.isFinite(totalTokens) ||
    !Number.isFinite(contextWindow) ||
    totalTokens < 0 ||
    contextWindow <= 0
  ) {
    return null;
  }
  return clampPercent((totalTokens / contextWindow) * 100);
}

export function getContextLevel(usedPercent: number): ContextLevelPresentation {
  if (usedPercent < 60) {
    return { level: "safe", label: "安全" };
  }
  if (usedPercent < 80) {
    return { level: "notice", label: "注意" };
  }
  if (usedPercent < 90) {
    return { level: "high", label: "较高" };
  }
  return { level: "danger", label: "危险" };
}

export function isContextDisplayable(
  context: MonitorContext | null,
): context is MonitorContext {
  return (
    context !== null &&
    context.confidence !== "unknown" &&
    getContextUsedPercent(context.totalTokens, context.contextWindow) !== null
  );
}

export function getRemainingContextTokens(
  context: MonitorContext,
): number | null {
  if (context.totalTokens === null || context.contextWindow === null) {
    return null;
  }
  return Math.max(0, context.contextWindow - context.totalTokens);
}

export function formatTokenCount(value: number | null): string {
  if (value === null || !Number.isFinite(value)) {
    return "不可用";
  }
  if (value >= 1_000_000) {
    return `${(value / 1_000_000).toFixed(value >= 10_000_000 ? 0 : 1)}M`;
  }
  if (value >= 1000) {
    return `${(value / 1000).toFixed(value >= 100_000 ? 1 : 1)}K`;
  }
  return Math.round(value).toLocaleString("zh-CN");
}
