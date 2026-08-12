import type { QuotaWindow } from "./types";

export interface CountdownParts {
  totalMilliseconds: number;
  days: number;
  hours: number;
  minutes: number;
  seconds: number;
  expired: boolean;
}

export function getCountdownParts(
  resetsAt: number | null,
  now: number,
): CountdownParts | null {
  if (resetsAt === null || !Number.isFinite(resetsAt) || !Number.isFinite(now)) {
    return null;
  }
  const totalMilliseconds = Math.max(0, resetsAt - now);
  const totalSeconds = Math.floor(totalMilliseconds / 1000);
  return {
    totalMilliseconds,
    days: Math.floor(totalSeconds / 86_400),
    hours: Math.floor((totalSeconds % 86_400) / 3600),
    minutes: Math.floor((totalSeconds % 3600) / 60),
    seconds: totalSeconds % 60,
    expired: totalMilliseconds === 0,
  };
}

export function formatCountdown(resetsAt: number | null, now: number): string {
  const parts = getCountdownParts(resetsAt, now);
  if (!parts) {
    return "重置时间未知";
  }
  if (parts.expired) {
    return "等待额度刷新";
  }
  if (parts.days > 0) {
    return `${parts.days}天 ${parts.hours}时 ${parts.minutes}分`;
  }
  if (parts.hours > 0) {
    return `${parts.hours}时 ${parts.minutes}分`;
  }
  return `${parts.minutes}分 ${parts.seconds}秒`;
}

export function formatResetDate(resetsAt: number | null): string {
  if (resetsAt === null || !Number.isFinite(resetsAt)) {
    return "未提供重置时间";
  }
  const formatted = new Intl.DateTimeFormat("zh-CN", {
    month: "numeric",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  }).format(new Date(resetsAt));
  return `${formatted} 重置`;
}

export function formatClockTime(value: number | null): string | null {
  if (value === null || !Number.isFinite(value)) {
    return null;
  }
  return new Intl.DateTimeFormat("zh-CN", {
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  }).format(new Date(value));
}

export function quotaResetKey(window: QuotaWindow): string | null {
  return window.resetsAt === null ? null : `${window.id}:${window.resetsAt}`;
}

export interface QuotaResetEvaluation {
  triggeredKeys: ReadonlySet<string>;
  shouldRefresh: boolean;
}

/**
 * Wake only when the rendered countdown can change. Above one hour the UI
 * renders whole minutes; below one hour it renders seconds.
 */
export function countdownTickDelay(
  windows: readonly QuotaWindow[],
  now: number,
): number | null {
  const remaining = windows.flatMap((window) =>
    window.resetsAt !== null &&
    Number.isFinite(window.resetsAt) &&
    window.resetsAt > now
      ? [window.resetsAt - now]
      : [],
  );
  if (remaining.length === 0) {
    return null;
  }

  const delays = remaining.map((milliseconds) => {
    if (milliseconds < 60 * 60 * 1000) {
      return Math.min(1000, milliseconds);
    }
    const untilMinuteBoundary = milliseconds % 60_000;
    return untilMinuteBoundary === 0 ? 60_000 : untilMinuteBoundary;
  });
  return Math.max(50, Math.min(...delays));
}

/** Pure transition used by the one-shot reset refresh timer. */
export function evaluateQuotaResets(
  windows: readonly QuotaWindow[],
  now: number,
  previouslyTriggered: ReadonlySet<string>,
): QuotaResetEvaluation {
  const triggeredKeys = new Set(previouslyTriggered);
  let shouldRefresh = false;
  for (const window of windows) {
    const key = quotaResetKey(window);
    if (
      key &&
      window.resetsAt !== null &&
      window.resetsAt <= now &&
      !triggeredKeys.has(key)
    ) {
      triggeredKeys.add(key);
      shouldRefresh = true;
    }
  }
  return { triggeredKeys, shouldRefresh };
}
