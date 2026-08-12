import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Event, EventCallback } from "@tauri-apps/api/event";
import { monitorService } from "./service";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const rawSnapshot = {
  capturedAt: 1_800_000_000_000,
  connection: { status: "connected", initialized: true },
  quotas: [],
  context: null,
  project: null,
  activity: "idle",
};

describe("monitor IPC service", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("uses only the dedicated monitor command surface", async () => {
    vi.mocked(invoke).mockResolvedValue(rawSnapshot);

    await monitorService.getSnapshot();
    await monitorService.refresh();
    await monitorService.setAlwaysOnTop(true);
    await monitorService.hideToTray();
    await monitorService.minimize();
    await monitorService.quit();

    expect(vi.mocked(invoke).mock.calls).toEqual([
      ["monitor_get_snapshot"],
      ["monitor_refresh"],
      ["monitor_set_always_on_top", { enabled: true }],
      ["monitor_hide_to_tray"],
      ["monitor_minimize"],
      ["monitor_quit"],
    ]);
  });

  it("listens for normalized full snapshot events", async () => {
    let handler: EventCallback<unknown> = () => {};
    const unlisten = vi.fn();
    vi.mocked(listen).mockImplementation((_event, callback) => {
      handler = callback as EventCallback<unknown>;
      return Promise.resolve(unlisten);
    });
    const onSnapshot = vi.fn();

    const stop = await monitorService.subscribeSnapshot(onSnapshot);
    const event: Event<unknown> = {
      event: "monitor://snapshot",
      id: 1,
      payload: {
        ...rawSnapshot,
        quotas: [
          {
            id: "weekly",
            label: "Weekly",
            used_percent: 85,
            window_duration_mins: 10_080,
          },
        ],
      },
    };
    handler(event);

    expect(listen).toHaveBeenCalledWith("monitor://snapshot", expect.any(Function));
    expect(onSnapshot).toHaveBeenCalledWith(
      expect.objectContaining({
        quotas: [expect.objectContaining({ remainingPercent: 15 })],
      }),
    );
    stop();
    expect(unlisten).toHaveBeenCalledTimes(1);
  });
});
