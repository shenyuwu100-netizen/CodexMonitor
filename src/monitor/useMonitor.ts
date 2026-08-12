import { useCallback, useEffect, useRef, useState } from "react";
import { countdownTickDelay, evaluateQuotaResets } from "./time";
import type { MonitorService, MonitorSnapshot } from "./types";

function errorMessage(error: unknown): string {
  if (error instanceof Error && error.message.trim()) {
    return error.message;
  }
  if (typeof error === "string" && error.trim()) {
    return error;
  }
  return "监控器暂时无法读取本地 Codex 状态";
}

export interface MonitorController {
  snapshot: MonitorSnapshot | null;
  now: number;
  loading: boolean;
  refreshing: boolean;
  pendingAction: string | null;
  error: string | null;
  refresh(): Promise<void>;
  setAlwaysOnTop(enabled: boolean): Promise<void>;
  hideToTray(): Promise<void>;
  minimize(): Promise<void>;
  quit(): Promise<void>;
  clearError(): void;
}

export function useMonitor(service: MonitorService): MonitorController {
  const [snapshot, setSnapshot] = useState<MonitorSnapshot | null>(null);
  const [now, setNow] = useState(Date.now());
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [pendingAction, setPendingAction] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const resetRefreshes = useRef<ReadonlySet<string>>(new Set());
  const quotaWindows = snapshot?.quotas;

  const acceptSnapshot = useCallback((next: MonitorSnapshot) => {
    setSnapshot(next);
    setLoading(false);
    setError(null);
  }, []);

  useEffect(() => {
    let disposed = false;
    let unsubscribe: (() => void) | null = null;

    void service
      .subscribeSnapshot(
        (next) => {
          if (!disposed) {
            acceptSnapshot(next);
          }
        },
        (listenError) => {
          if (!disposed) {
            setError(errorMessage(listenError));
          }
        },
      )
      .then((stop) => {
        if (disposed) {
          stop();
        } else {
          unsubscribe = stop;
        }
      })
      .catch(() => {
        // subscribeSnapshot already routes the useful error to the UI.
      });

    void service
      .getSnapshot()
      .then((next) => {
        if (!disposed) {
          acceptSnapshot(next);
        }
      })
      .catch((snapshotError) => {
        if (!disposed) {
          setLoading(false);
          setError(errorMessage(snapshotError));
        }
      });

    return () => {
      disposed = true;
      unsubscribe?.();
    };
  }, [acceptSnapshot, service]);

  const refresh = useCallback(async () => {
    setRefreshing(true);
    try {
      acceptSnapshot(await service.refresh());
    } catch (refreshError) {
      setError(errorMessage(refreshError));
    } finally {
      setRefreshing(false);
    }
  }, [acceptSnapshot, service]);

  useEffect(() => {
    if (!quotaWindows) {
      return undefined;
    }
    let timer: number | null = null;
    const tick = () => {
      const current = Date.now();
      setNow(current);
      const delay = countdownTickDelay(quotaWindows, current);
      if (delay !== null) {
        timer = window.setTimeout(tick, delay);
      }
    };
    tick();
    return () => {
      if (timer !== null) {
        window.clearTimeout(timer);
      }
    };
  }, [quotaWindows]);

  useEffect(() => {
    if (!snapshot) {
      return;
    }
    const evaluation = evaluateQuotaResets(
      snapshot.quotas,
      now,
      resetRefreshes.current,
    );
    resetRefreshes.current = evaluation.triggeredKeys;
    if (evaluation.shouldRefresh) {
      void refresh();
    }
  }, [now, refresh, snapshot]);

  const runAction = useCallback(
    async (name: string, action: () => Promise<void>) => {
      setPendingAction(name);
      try {
        await action();
        setError(null);
      } catch (actionError) {
        setError(errorMessage(actionError));
      } finally {
        setPendingAction(null);
      }
    },
    [],
  );

  const setAlwaysOnTop = useCallback(
    async (enabled: boolean) => {
      await runAction("always-on-top", async () => {
        const next = await service.setAlwaysOnTop(enabled);
        if (next) {
          acceptSnapshot(next);
        } else {
          setSnapshot((current) =>
            current ? { ...current, alwaysOnTop: enabled } : current,
          );
        }
      });
    },
    [acceptSnapshot, runAction, service],
  );

  const hideToTray = useCallback(
    () => runAction("hide", () => service.hideToTray()),
    [runAction, service],
  );
  const minimize = useCallback(
    () => runAction("minimize", () => service.minimize()),
    [runAction, service],
  );
  const quit = useCallback(
    () => runAction("quit", () => service.quit()),
    [runAction, service],
  );

  return {
    snapshot,
    now,
    loading,
    refreshing,
    pendingAction,
    error,
    refresh,
    setAlwaysOnTop,
    hideToTray,
    minimize,
    quit,
    clearError: () => setError(null),
  };
}
