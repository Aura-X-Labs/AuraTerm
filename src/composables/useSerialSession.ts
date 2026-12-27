import { computed, shallowReactive, type Ref } from "vue";
import { t } from "../i18n";
import { formatSerialParams, serialConfigOf, serialHistoryKey } from "../connections/serialTransport";
import type { AppSettings, SerialHistoryItem } from "../settings";
import type { SerialConnectionState, SerialStatus } from "../types";
import type { PaneLayoutTab } from "./usePaneLayout";
import { purgeSerialBuffers, sendSerialBreak, setSerialParams, setSerialSignals } from "./useTerminalSessionCommands";

interface SerialSessionOptions {
  activeTab: Readonly<Ref<PaneLayoutTab | undefined>>;
  settings: Ref<AppSettings>;
  persistSettingsSilently: (settings: AppSettings) => void;
  notify: (text: string, error?: boolean) => void;
}

/** Status events replace whole snapshots. Only the focused tab drives the controls. */
export function useSerialSession({ activeTab, settings, persistSettingsSilently, notify }: SerialSessionOptions) {
  const statuses = shallowReactive(new Map<string, SerialStatus>());
  const states = shallowReactive(new Map<string, SerialConnectionState>());
  const activeSerialConfig = computed(() => activeTab.value ? serialConfigOf(activeTab.value.session) : null);
  const activeSerialStatus = computed(() => activeTab.value && activeSerialConfig.value
    ? statuses.get(activeTab.value.id) ?? null : null);
  const activeSerialConnectionState = computed(() => activeTab.value && activeSerialConfig.value
    ? states.get(activeTab.value.id) ?? "connecting" : null);
  const serialControllable = computed(() => activeSerialStatus.value?.controllable ?? false);

  function rememberSerialSession(tab: PaneLayoutTab) {
    const config = serialConfigOf(tab.session);
    if (!config) return;

    states.set(tab.id, "connecting");
    const item: SerialHistoryItem = {
      ...config,
      id: crypto.randomUUID(),
      name: config.portName + " · " + formatSerialParams(config),
      transport: config.transport ?? "local",
    };
    const key = serialHistoryKey(item);
    const previous = settings.value.recentSerialConfigs.filter((entry) => serialHistoryKey(entry) !== key);
    persistSettingsSilently({
      ...settings.value,
      lastSerialConfig: item,
      recentSerialConfigs: [item, ...previous].slice(0, 8),
    });
  }

  function removeSerialSession(tabId: string) {
    states.delete(tabId);
    statuses.delete(tabId);
  }

  function updateSerialStatus(tabId: string, status: SerialStatus) {
    statuses.set(tabId, status);
  }

  function updateSerialConnectionState(tabId: string, state: SerialConnectionState) {
    states.set(tabId, state);
  }

  async function runSerialControl(action: () => Promise<void>, success?: string) {
    try {
      await action();
      if (success) {
        notify(success);
      }
    } catch (error) {
      // The backend explains *why* a control is unavailable (raw TCP has no
      // control channel, the server never accepted option 44); surface that text
      // rather than a generic failure.
      notify(String(error), true);
    }
  }

  async function handleSerialBaudChange(baudRate: number) {
    const status = activeSerialStatus.value;
    const tabId = activeTab.value?.id;
    if (!status?.controllable || !tabId) {
      return;
    }
    await runSerialControl(() => setSerialParams(tabId, { ...status.effective, baudRate }));
  }

  async function handleSendSerialBreak() {
    const tabId = activeTab.value?.id;
    if (!serialControllable.value || !tabId) {
      return;
    }
    await runSerialControl(() => sendSerialBreak(tabId), t("serial.breakSent"));
  }

  async function handleToggleSerialSignal(line: "dtr" | "rts") {
    const status = activeSerialStatus.value;
    const tabId = activeTab.value?.id;
    if (!status?.controllable || !tabId) {
      return;
    }
    const next = !status.signals[line];
    await runSerialControl(
      () => setSerialSignals(tabId, { [line]: next }),
      t(next ? "serial.signalHigh" : "serial.signalLow", { line: line.toUpperCase() }),
    );
  }

  async function handlePurgeSerialBuffers() {
    const tabId = activeTab.value?.id;
    if (!serialControllable.value || !tabId) {
      return;
    }
    await runSerialControl(() => purgeSerialBuffers(tabId), t("serial.purged"));
  }

  return {
    activeSerialConfig, activeSerialStatus, activeSerialConnectionState, serialControllable,
    rememberSerialSession, removeSerialSession, updateSerialStatus, updateSerialConnectionState,
    handleSerialBaudChange, handleSendSerialBreak, handleToggleSerialSignal, handlePurgeSerialBuffers,
  };
}
