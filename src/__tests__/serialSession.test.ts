import { invoke } from "@tauri-apps/api/core";
import { mount } from "@vue/test-utils";
import { describe, expect, it, vi } from "vitest";
import { shallowRef } from "vue";
import type { PaneLayoutTab } from "../composables/usePaneLayout";
import { useSerialSession } from "../composables/useSerialSession";
import SerialStatusBar from "../connections/SerialStatusBar.vue";
import { i18n, t } from "../i18n";
import { DEFAULT_SETTINGS } from "../settings";
import type { SerialParams, SerialStatus } from "../types";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const requested: SerialParams = {
  baudRate: 115200, dataBits: 8, stopBits: 1, parity: "none", flowControl: "none",
};
const config = { ...requested, portName: "COM1" };
const status: SerialStatus = {
  id: "a", transport: "local", controllable: true,
  rfc2217Negotiated: false, negotiationSettled: true, binaryNegotiated: false,
  requested, effective: { ...requested, baudRate: 31250, parity: "even" },
  confirmed: { baudRate: true, dataBits: true, stopBits: true, parity: true, flowControl: true },
  modem: { cts: true, dsr: false, cd: false, ri: false },
  signals: { dtr: true, rts: false },
  lineErrors: { framing: true, parity: false, overrun: false, breakDetected: false },
};

function tab(id: string, portName = config.portName): PaneLayoutTab {
  return { id, title: portName, session: { protocol: "serial", serialConfig: { ...config, portName } } };
}

function setup() {
  const activeTab = shallowRef<PaneLayoutTab>(tab("a"));
  const settings = shallowRef({ ...DEFAULT_SETTINGS });
  const notify = vi.fn();
  const serial = useSerialSession({
    activeTab, settings, notify, persistSettingsSilently: (next) => { settings.value = next; },
  });
  return { serial, activeTab, settings, notify };
}

describe("serial sessions", () => {
  it("isolates background events, disables unavailable controls and forgets closed tabs", async () => {
    const { serial, activeTab } = setup();
    serial.updateSerialStatus("a", status);
    serial.updateSerialConnectionState("a", "connected");
    serial.updateSerialStatus("b", { ...status, id: "b", controllable: false });
    expect(serial.activeSerialStatus.value?.id).toBe("a");
    activeTab.value = tab("b", "COM2");
    expect(serial.activeSerialConnectionState.value).toBe("connecting");
    await serial.handleSendSerialBreak();
    expect(invoke).not.toHaveBeenCalled();
    activeTab.value = tab("a");
    expect(serial.activeSerialConnectionState.value).toBe("connected");
    serial.removeSerialSession("a");
    expect(serial.activeSerialStatus.value).toBeNull();
    expect(serial.activeSerialConnectionState.value).toBe("connecting");
  });

  it("retains negotiated framing on baud changes and surfaces control errors", async () => {
    const { serial, notify } = setup();
    serial.updateSerialStatus("a", status);
    await serial.handleSerialBaudChange(9600);
    expect(invoke).toHaveBeenCalledWith("set_serial_params", { id: "a", ...status.effective, baudRate: 9600 });
    vi.mocked(invoke).mockRejectedValueOnce("Port closed");
    await serial.handleToggleSerialSignal("dtr");
    expect(invoke).toHaveBeenCalledWith("set_serial_signals", { id: "a", dtr: false, rts: null });
    expect(notify).toHaveBeenCalledWith("Port closed", true);
  });

  it("moves reused ports to the front and keeps eight distinct recent configurations", () => {
    const { serial, settings } = setup();
    for (let i = 1; i <= 9; i++) serial.rememberSerialSession(tab(String(i), `COM${i}`));
    serial.rememberSerialSession(tab("again", "COM3"));
    expect(settings.value.recentSerialConfigs.map((item) => item.portName)).toEqual([
      "COM3", "COM9", "COM8", "COM7", "COM6", "COM5", "COM4", "COM2",
    ]);
    expect(settings.value.lastSerialConfig).toEqual(settings.value.recentSerialConfigs[0]);
  });
});

it("switches from configured to negotiated parameters and hides controls on read-only links", async () => {
  const bar = mount(SerialStatusBar, { props: { config, status: null }, global: { plugins: [i18n] } });
  expect(bar.get(".terminal-status-pill").text()).toBe("115200 baud");
  await bar.setProps({ status });
  expect(bar.get("select").element.value).toBe("31250");
  expect(bar.get(".terminal-status-frame.clamped").text()).toBe("8E1");
  expect(bar.get(".terminal-status-lineerror").text()).toContain(t("serial.errFraming"));
  await bar.get("select").setValue("9600");
  await bar.get("button").trigger("click");
  expect(bar.emitted("change-baud")).toEqual([[9600]]);
  expect(bar.emitted("send-break")).toHaveLength(1);
  await bar.setProps({ status: { ...status, controllable: false } });
  expect(bar.find("select, button").exists()).toBe(false);
  expect(bar.get(".terminal-status-pill").text()).toBe("31250");
  bar.unmount();
});
