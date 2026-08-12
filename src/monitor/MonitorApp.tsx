import { useState } from "react";
import { MonitorDashboard } from "./MonitorDashboard";
import { monitorService } from "./service";
import type { MonitorService } from "./types";
import { useMonitor } from "./useMonitor";
import "./monitor.css";

export interface MonitorAppProps {
  /** Intended for tests and alternate native adapters; production uses Tauri IPC. */
  service?: MonitorService;
}

export function MonitorApp({ service = monitorService }: MonitorAppProps) {
  const controller = useMonitor(service);
  const [settingsOpen, setSettingsOpen] = useState(false);

  return (
    <MonitorDashboard
      snapshot={controller.snapshot}
      now={controller.now}
      loading={controller.loading}
      refreshing={controller.refreshing}
      pendingAction={controller.pendingAction}
      error={controller.error}
      settingsOpen={settingsOpen}
      onToggleSettings={() => setSettingsOpen((open) => !open)}
      onRefresh={() => {
        void controller.refresh();
      }}
      onSetAlwaysOnTop={(enabled) => {
        void controller.setAlwaysOnTop(enabled);
      }}
      onMinimize={() => {
        void controller.minimize();
      }}
      onHideToTray={() => {
        void controller.hideToTray();
      }}
      onQuit={() => {
        void controller.quit();
      }}
    />
  );
}

export default MonitorApp;
