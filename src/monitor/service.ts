import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { normalizeMonitorSnapshot } from "./normalize";
import type { MonitorService, MonitorSnapshot } from "./types";

async function getSnapshot(): Promise<MonitorSnapshot> {
  return normalizeMonitorSnapshot(await invoke<unknown>("monitor_get_snapshot"));
}

async function refresh(): Promise<MonitorSnapshot> {
  return normalizeMonitorSnapshot(await invoke<unknown>("monitor_refresh"));
}

async function setAlwaysOnTop(
  enabled: boolean,
): Promise<MonitorSnapshot | null> {
  const result = await invoke<unknown>("monitor_set_always_on_top", { enabled });
  return result !== null && typeof result === "object"
    ? normalizeMonitorSnapshot(result)
    : null;
}

async function hideToTray(): Promise<void> {
  await invoke("monitor_hide_to_tray");
}

async function minimize(): Promise<void> {
  await invoke("monitor_minimize");
}

async function quit(): Promise<void> {
  await invoke("monitor_quit");
}

async function subscribeSnapshot(
  onSnapshot: (snapshot: MonitorSnapshot) => void,
  onError?: (error: unknown) => void,
) {
  try {
    return await listen<unknown>("monitor://snapshot", (event) => {
      try {
        onSnapshot(normalizeMonitorSnapshot(event.payload));
      } catch (error) {
        onError?.(error);
      }
    });
  } catch (error) {
    onError?.(error);
    throw error;
  }
}

export const monitorService: MonitorService = {
  getSnapshot,
  refresh,
  setAlwaysOnTop,
  hideToTray,
  minimize,
  quit,
  subscribeSnapshot,
};
