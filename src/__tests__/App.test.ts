import { flushPromises, shallowMount } from "@vue/test-utils";
import { nextTick } from "vue";
import { afterEach, expect, it, vi } from "vitest";
import App from "../App.vue";
import MasterPasswordDialog from "../dialogs/MasterPasswordDialog.vue";
import ConnectDialog from "../connections/ConnectDialog.vue";
import { i18n } from "../i18n";

const { invoke, listeners, close } = vi.hoisted(() => ({
  invoke: vi.fn(),
  listeners: new Map<string, () => void>(),
  close: vi.fn(async () => {}),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, handler: () => void) => {
    listeners.set(name, handler);
    return () => listeners.delete(name);
  },
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({ isFullscreen: async () => false, close }),
}));
vi.mock("@tauri-apps/plugin-os", () => ({ type: () => "windows" }));
vi.mock("../terminal/TerminalComponent.vue", () => ({
  default: { name: "TerminalComponent", template: "<div />", methods: { fit() {}, focus() {} } },
}));

afterEach(() => {
  listeners.clear();
  vi.unstubAllGlobals();
});

it.each([
  { passwordEnabled: false, autoUnlocked: false, prompt: false },
  { passwordEnabled: true, autoUnlocked: true, prompt: false },
  { passwordEnabled: true, autoUnlocked: false, prompt: true },
])("starts the workspace and registers menu actions with %o", async ({ passwordEnabled, autoUnlocked, prompt }) => {
  vi.stubGlobal("requestAnimationFrame", () => 1);
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  invoke.mockImplementation(async (command: string) => {
    switch (command) {
      case "get_settings": return { language: "en" };
      case "get_credential_security_state": return { passwordEnabled, unlocked: false, rememberAvailable: true };
      case "try_auto_unlock": return autoUnlocked;
      case "cloud_bridge_status": return { enrolled: false, shares: [] };
      case "relay_provider_status": return { enabled: false, peers: [] };
      case "get_connections": return [];
      default: return null;
    }
  });

  const wrapper = shallowMount(App, { global: { plugins: [i18n] } });
  try {
    await flushPromises();
    expect(invoke.mock.calls.some(([name]) => name === "try_auto_unlock")).toBe(passwordEnabled);
    const dialog = wrapper.getComponent(MasterPasswordDialog);
    expect(dialog.props("isOpen")).toBe(prompt);
    if (prompt) {
      dialog.vm.$emit("cancel");
      expect(close).toHaveBeenCalledOnce();
      dialog.vm.$emit("unlocked");
      await nextTick();
      expect(dialog.props("isOpen")).toBe(false);
    }
    expect(listeners.has("menu-new-serial")).toBe(true);
    listeners.get("menu-new-serial")?.();
    await nextTick();
    expect(wrapper.getComponent(ConnectDialog).props("initialProtocol")).toBe("serial");
  } finally {
    wrapper.unmount();
  }
  expect(listeners.size).toBe(0);
});
