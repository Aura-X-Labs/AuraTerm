import { mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ref } from "vue";

import { useWorkspacePersistence } from "../composables/useWorkspacePersistence";
import { normalizeAppSettings } from "../settings";

const invoke = vi.hoisted(() => vi.fn().mockResolvedValue(undefined));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

function mountWorkspace(loaded = true) {
  const settings = ref(normalizeAppSettings({ paneLayout: { split: 50 } }));
  const layout = { split: 50, activeTab: "tab-1" };
  const snapshot = vi.fn(() => ({ split: layout.split }));
  let persistence!: ReturnType<typeof useWorkspacePersistence>;
  const wrapper = mount({
    setup() {
      persistence = useWorkspacePersistence({
        settings,
        hasLoadedSettings: ref(loaded),
        createPersistedPaneLayoutState: snapshot,
        createPersistedWorkspaceState: (restore) => restore ? { activeTab: layout.activeTab } : null,
      });
      return () => null;
    },
  });
  return { wrapper, settings, layout, snapshot, ...persistence };
}

describe("useWorkspacePersistence", () => {
  beforeEach(() => { vi.useFakeTimers(); });
  afterEach(() => { vi.useRealTimers(); });

  it("coalesces resizes and saves the latest settings and workspace together", () => {
    const { wrapper, settings, layout, scheduleWorkspaceStatePersistence: schedule } = mountWorkspace();
    layout.split = 60;
    schedule();
    vi.advanceTimersByTime(800);
    layout.split = 70;
    schedule();
    settings.value = { ...settings.value, fontSize: 22, restoreTabsOnStartup: true };
    vi.advanceTimersByTime(800);
    expect(invoke).not.toHaveBeenCalled();
    vi.runOnlyPendingTimers();
    expect(settings.value).toMatchObject({
      fontSize: 22, paneLayout: { split: 70 }, workspaceState: { activeTab: "tab-1" },
    });
    expect(invoke).toHaveBeenCalledExactlyOnceWith("save_settings", { settings: settings.value });
    wrapper.unmount();
  });

  it("skips unchanged snapshots after loading and after an explicit save", async () => {
    const { wrapper, settings, layout, scheduleWorkspaceStatePersistence: schedule, persistSettingsSilently } = mountWorkspace();
    schedule();
    vi.runOnlyPendingTimers();
    expect(invoke).not.toHaveBeenCalled();

    await persistSettingsSilently({ ...settings.value, restoreTabsOnStartup: true });
    schedule();
    vi.runOnlyPendingTimers();
    expect(invoke).toHaveBeenCalledOnce();

    layout.activeTab = "tab-2";
    schedule();
    vi.runOnlyPendingTimers();
    expect(invoke).toHaveBeenCalledTimes(2);
    expect(settings.value.workspaceState).toEqual({ activeTab: "tab-2" });
    wrapper.unmount();
  });

  it("does not write before settings load, even on unmount", () => {
    const { wrapper, layout, scheduleWorkspaceStatePersistence } = mountWorkspace(false);
    layout.split = 60;
    scheduleWorkspaceStatePersistence();
    vi.runOnlyPendingTimers();
    wrapper.unmount();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("cancels the timer and saves the final layout immediately on unmount", () => {
    const { wrapper, layout, snapshot, scheduleWorkspaceStatePersistence } = mountWorkspace();
    scheduleWorkspaceStatePersistence();
    layout.split = 80;
    wrapper.unmount();
    expect(invoke).toHaveBeenCalledExactlyOnceWith("save_settings", {
      settings: expect.objectContaining({ paneLayout: { split: 80 }, workspaceState: null }),
    });
    vi.runOnlyPendingTimers();
    expect(snapshot).toHaveBeenCalledOnce();
  });
});
