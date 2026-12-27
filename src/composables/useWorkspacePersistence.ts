import { invoke } from "@tauri-apps/api/core";
import { onBeforeUnmount, type Ref } from "vue";
import { normalizeAppSettings, type AppSettings } from "../settings";

interface UseWorkspacePersistenceOptions {
  settings: Ref<AppSettings>;
  hasLoadedSettings: Ref<boolean>;
  createPersistedPaneLayoutState: () => unknown;
  createPersistedWorkspaceState: (restoreEnabled: boolean) => unknown;
}

export function useWorkspacePersistence({
  settings,
  hasLoadedSettings,
  createPersistedPaneLayoutState,
  createPersistedWorkspaceState,
}: UseWorkspacePersistenceOptions) {
  let persistWorkspaceStateTimer: number | null = null;
  let lastPersistedPaneLayoutSnapshot: string | null = null;
  let lastPersistedWorkspaceStateSnapshot: string | null = null;

  // Raised from 700ms: workspace snapshots only need to land on disk well after the user
  // finishes a burst of tab drags / split resizes. Coalescing more aggressively reduces
  // JSON.stringify churn on the pane tree during active interaction.
  const PERSIST_WORKSPACE_DEBOUNCE_MS = 1200;

  function snapshotState(value: unknown) {
    try {
      return JSON.stringify(value);
    } catch {
      // Fallback token to avoid blocking persistence on rare circular payloads.
      return "__snapshot_error__";
    }
  }

  function ensurePersistedStateSnapshots() {
    if (lastPersistedPaneLayoutSnapshot !== null && lastPersistedWorkspaceStateSnapshot !== null) {
      return;
    }

    lastPersistedPaneLayoutSnapshot = snapshotState(settings.value.paneLayout);
    lastPersistedWorkspaceStateSnapshot = snapshotState(settings.value.workspaceState);
  }

  function prepareSettingsForSave(baseSettings: AppSettings) {
    return normalizeAppSettings({
      ...baseSettings,
      paneLayout: createPersistedPaneLayoutState(),
      workspaceState: createPersistedWorkspaceState(baseSettings.restoreTabsOnStartup),
    });
  }

  function clearScheduledWorkspacePersistence() {
    if (persistWorkspaceStateTimer !== null) {
      window.clearTimeout(persistWorkspaceStateTimer);
      persistWorkspaceStateTimer = null;
    }
  }

  function persistNormalizedSettings(normalizedSettings: AppSettings) {
    lastPersistedPaneLayoutSnapshot = snapshotState(normalizedSettings.paneLayout);
    lastPersistedWorkspaceStateSnapshot = snapshotState(normalizedSettings.workspaceState);
    settings.value = normalizedSettings;
    return invoke<void>("save_settings", { settings: normalizedSettings }).catch((error) => {
      console.error("save_settings failed", error);
    });
  }

  function persistSettingsSilently(newSettings: AppSettings) {
    return persistNormalizedSettings(prepareSettingsForSave(newSettings));
  }

  function scheduleWorkspaceStatePersistence() {
    if (!hasLoadedSettings.value) {
      return;
    }

    clearScheduledWorkspacePersistence();
    persistWorkspaceStateTimer = window.setTimeout(() => {
      persistWorkspaceStateTimer = null;
      ensurePersistedStateSnapshots();

      const nextSettings = prepareSettingsForSave(settings.value);
      const nextPaneLayoutSnapshot = snapshotState(nextSettings.paneLayout);
      const nextWorkspaceStateSnapshot = snapshotState(nextSettings.workspaceState);
      if (lastPersistedPaneLayoutSnapshot === nextPaneLayoutSnapshot
        && lastPersistedWorkspaceStateSnapshot === nextWorkspaceStateSnapshot) {
        return;
      }

      void persistNormalizedSettings(nextSettings);
    }, PERSIST_WORKSPACE_DEBOUNCE_MS);
  }

  onBeforeUnmount(() => {
    clearScheduledWorkspacePersistence();
    if (hasLoadedSettings.value) {
      void persistSettingsSilently(settings.value);
    }
  });

  return { persistSettingsSilently, scheduleWorkspaceStatePersistence };
}
