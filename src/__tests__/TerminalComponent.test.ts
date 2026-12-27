import { flushPromises, mount } from "@vue/test-utils";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ITerminalOptions } from "@xterm/xterm";
import TerminalComponent from "../terminal/TerminalComponent.vue";
import { DEFAULT_SETTINGS } from "../settings";
import { i18n } from "../i18n";
import type { SessionConfig } from "../types";

const mockState = vi.hoisted(() => {
  const listeners = new Map<string, Array<(event: { payload: unknown }) => void>>();
  const terminals: MockTerminal[] = [];
  const webLinkHandlers: Array<(event: MouseEvent, uri: string) => void> = [];
  const openExternalUrl = vi.fn(async (_uri: string) => undefined);

  class MockTerminal {
    options: ITerminalOptions;
    cols = 80;
    rows = 24;
    unicode = { activeVersion: "" };
    written: string[] = [];
    writtenLines: string[] = [];
    selection = "";
    customKeyHandler: ((event: KeyboardEvent) => boolean) | null = null;
    private dataHandler: ((data: string) => void) | null = null;
    private resizeHandler: ((size: { cols: number; rows: number }) => void) | null = null;
    private selectionHandler: (() => void) | null = null;

    constructor(options: ITerminalOptions) {
      this.options = { ...options };
      terminals.push(this);
    }

    loadAddon() {}

    open() {}

    focus() {}

    dispose() {}

    attachCustomKeyEventHandler(handler: (event: KeyboardEvent) => boolean) {
      this.customKeyHandler = handler;
      return true;
    }

    onSelectionChange(handler: () => void) {
      this.selectionHandler = handler;
      return { dispose() {} };
    }

    onData(handler: (data: string) => void) {
      this.dataHandler = handler;
      return { dispose() {} };
    }

    onResize(handler: (size: { cols: number; rows: number }) => void) {
      this.resizeHandler = handler;
      return { dispose() {} };
    }

    getSelection() {
      return this.selection;
    }

    hasSelection() {
      return this.selection.length > 0;
    }

    clearSelection() {
      this.selection = "";
    }

    paste(text: string) {
      this.dataHandler?.(text);
    }

    write(data: string) {
      this.written.push(data);
    }

    writeln(data: string) {
      this.writtenLines.push(data);
    }

    emitData(data: string) {
      this.dataHandler?.(data);
    }

    emitResize(cols: number, rows: number) {
      this.cols = cols;
      this.rows = rows;
      this.resizeHandler?.({ cols, rows });
    }

    emitSelectionChange() {
      this.selectionHandler?.();
    }
  }

  const startSshSession = vi.fn(async (..._args: unknown[]) => undefined);
  const writeSessionInput = vi.fn(async () => undefined);
  const resizeSession = vi.fn(async () => undefined);
  const closeSession = vi.fn(async () => undefined);
  const persistUpdatedSshPassword = vi.fn(async (..._args: unknown[]) => undefined);
  const appendToLog = vi.fn(async () => undefined);
  const answerSshMfa = vi.fn(async () => undefined);
  const answerSshHostKeyMismatch = vi.fn(async () => undefined);
  const answerSshReconnectChoice = vi.fn(async () => undefined);
  const invoke = vi.fn(async (_command: string, _args?: unknown): Promise<unknown> => undefined);

  const listen = vi.fn(async (eventName: string, handler: (event: { payload: unknown }) => void) => {
    const handlers = listeners.get(eventName) ?? [];
    handlers.push(handler);
    listeners.set(eventName, handlers);

    return () => {
      const current = listeners.get(eventName) ?? [];
      listeners.set(eventName, current.filter((candidate) => candidate !== handler));
    };
  });

  const emitEvent = (eventName: string, payload: unknown) => {
    for (const handler of listeners.get(eventName) ?? []) {
      handler({ payload });
    }
  };

  return {
    MockTerminal,
    answerSshHostKeyMismatch,
    answerSshMfa,
    answerSshReconnectChoice,
    appendToLog,
    closeSession,
    emitEvent,
    invoke,
    listen,
    listeners,
    persistUpdatedSshPassword,
    resizeSession,
    startSshSession,
    terminals,
    webLinkHandlers,
    openExternalUrl,
    writeSessionInput,
  };
});

vi.mock("@xterm/xterm", () => ({
  Terminal: mockState.MockTerminal,
}));

vi.mock("@xterm/addon-fit", () => ({
  FitAddon: class {
    fit() {}
  },
}));

vi.mock("@xterm/addon-search", () => ({
  SearchAddon: class {
    constructor(_options?: unknown) {}
  },
}));

vi.mock("@xterm/addon-unicode11", () => ({
  Unicode11Addon: class {},
}));

vi.mock("@xterm/addon-web-links", () => ({
  WebLinksAddon: class {
    constructor(handler: (event: MouseEvent, uri: string) => void) {
      mockState.webLinkHandlers.push(handler);
    }
  },
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: mockState.invoke,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: mockState.listen,
}));

vi.mock("@tauri-apps/plugin-os", () => ({
  type: () => "macos",
}));

vi.mock("@tauri-apps/plugin-shell", () => ({
  open: mockState.openExternalUrl,
}));

vi.mock("../composables/useTerminalSearch", () => ({
  useTerminalSearch: () => ({
    clearSearch: vi.fn(),
    clearSearchActiveDecoration: vi.fn(),
    runSearch: vi.fn(() => false),
  }),
}));

vi.mock("../composables/useTerminalSessionCommands", () => ({
  useTerminalSessionCommands: () => ({
    writeSessionInput: mockState.writeSessionInput,
    resizeSession: mockState.resizeSession,
    closeSession: mockState.closeSession,
    getSshReconnectType: (sshConfig: { reconnectType?: string; autoReconnect?: boolean }) => (
      sshConfig.reconnectType ?? (sshConfig.autoReconnect ? "tmux" : "manual")
    ),
    startSshSession: mockState.startSshSession,
    startTelnetSession: vi.fn(async () => undefined),
    startSerialSession: vi.fn(async () => undefined),
    startLocalSession: vi.fn(async () => undefined),
    persistUpdatedSshPassword: mockState.persistUpdatedSshPassword,
    appendToLog: mockState.appendToLog,
    answerSshMfa: mockState.answerSshMfa,
    answerSshHostKeyMismatch: mockState.answerSshHostKeyMismatch,
    answerSshReconnectChoice: mockState.answerSshReconnectChoice,
  }),
}));

describe("TerminalComponent", () => {
  beforeEach(() => {
    mockState.listeners.clear();
    mockState.terminals.length = 0;
    mockState.webLinkHandlers.length = 0;
    mockState.openExternalUrl.mockReset();
    mockState.listen.mockClear();
    mockState.invoke.mockReset();
    mockState.startSshSession.mockClear();
    mockState.writeSessionInput.mockClear();
    mockState.resizeSession.mockClear();
    mockState.closeSession.mockClear();
    mockState.persistUpdatedSshPassword.mockClear();
    mockState.appendToLog.mockClear();
    mockState.answerSshMfa.mockClear();
    mockState.answerSshHostKeyMismatch.mockClear();
    mockState.answerSshReconnectChoice.mockClear();
  });

  it("pastes inserted multiline text through real xterm bracketed-paste processing", async () => {
    vi.stubGlobal("matchMedia", () => ({
      matches: false,
      addListener() {},
      removeListener() {},
      addEventListener() {},
      removeEventListener() {},
    }));
    const canvas = vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
    const { Terminal } = await vi.importActual<typeof import("@xterm/xterm")>("@xterm/xterm");
    const realTerminal = new Terminal();
    const root = document.createElement("div");
    document.body.append(root);
    realTerminal.open(root);
    await new Promise<void>((resolve) => realTerminal.write("\x1b[?2004h", resolve));
    const wrapper = mount(TerminalComponent, {
      global: { plugins: [i18n] },
      props: {
        sessionId: "paste-session",
        isVisible: true,
        isFocused: true,
        broadcast: true,
        session: { protocol: "ssh", sshConfig: { host: "example.com", port: 22, user: "root" } },
        settings: DEFAULT_SETTINGS,
      },
    });
    await flushPromises();
    const terminal = mockState.terminals[0];
    const paste = vi.spyOn(terminal, "paste").mockImplementation((text) => realTerminal.paste(text));
    realTerminal.onData((data) => terminal.emitData(data));
    const text = "echo first\necho second";
    wrapper.vm.pasteText(text);
    await new Promise((resolve) => setTimeout(resolve, 30));
    expect(paste).toHaveBeenCalledExactlyOnceWith(text);
    const bracketed = "\x1b[200~echo first\recho second\x1b[201~";
    expect(mockState.writeSessionInput).toHaveBeenCalledWith(
      "paste-session", bracketed, expect.anything(),
    );
    expect(wrapper.emitted("broadcastInput")).toEqual([[bracketed]]);
    wrapper.unmount();
    realTerminal.dispose();
    root.remove();
    canvas.mockRestore();
    vi.unstubAllGlobals();
  });

  describe.each(["OSC 8", "plain URL"])("%s links", (kind) => {
    function mountLinkTerminal() {
      const wrapper = mount(TerminalComponent, {
        global: { plugins: [i18n] },
        props: {
          sessionId: "link-session",
          isVisible: true,
          isFocused: true,
          session: { protocol: "ssh", sshConfig: { host: "example.com", port: 22, user: "root" } },
          settings: DEFAULT_SETTINGS,
        },
      });
      const activate = (event: MouseEvent, uri: string) => {
        if (kind === "OSC 8") {
          const handler = mockState.terminals[0].options.linkHandler;
          expect(handler).toBeDefined();
          handler!.activate(event, uri, { start: { x: 1, y: 1 }, end: { x: 80, y: 1 } });
        } else {
          mockState.webLinkHandlers[0](event, uri);
        }
      };
      return { wrapper, activate };
    }

    it("opens the complete OAuth URL in the system browser on a plain left click", async () => {
      const { wrapper, activate } = mountLinkTerminal();
      // Long enough to wrap, with encoded redirect and scope values that must
      // reach the browser unchanged (synthetic authorization parameters).
      const uri = "https://claude.com/oauth/authorize?client_id=test-client&response_type=code"
        + "&redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback"
        + "&scope=user%3Aprofile+user%3Asessions&code_challenge=test-challenge&state=test-state";
      activate(new MouseEvent("click", { button: 0 }), uri);
      await flushPromises();
      expect(mockState.openExternalUrl).toHaveBeenCalledExactlyOnceWith(uri);
      wrapper.unmount();
    });

    it("ignores middle and right clicks", async () => {
      const { wrapper, activate } = mountLinkTerminal();
      for (const button of [1, 2]) {
        activate(new MouseEvent("click", { button }), "https://example.com");
      }
      await flushPromises();
      expect(mockState.openExternalUrl).not.toHaveBeenCalled();
      wrapper.unmount();
    });

    it("handles a rejected browser launch", async () => {
      const error = new Error("Browser unavailable");
      mockState.openExternalUrl.mockRejectedValueOnce(error);
      const logError = vi.spyOn(console, "error").mockImplementation(() => {});
      const { wrapper, activate } = mountLinkTerminal();
      activate(new MouseEvent("click", { button: 0 }), "https://example.com");
      await flushPromises();
      expect(logError).toHaveBeenCalledWith("failed to open link", error);
      wrapper.unmount();
    });
  });

  it("accepts reconnect success events after a manual reconnect", async () => {
    const session: SessionConfig = {
      protocol: "ssh",
      sshConfig: {
        host: "example.com",
        port: 22,
        user: "root",
        reconnectType: "manual",
      },
    };

    const wrapper = mount(TerminalComponent, {
      global: { plugins: [i18n] },
      props: {
        sessionId: "ssh-session-1",
        isVisible: true,
        isFocused: true,
        session,
        settings: DEFAULT_SETTINGS,
      },
    });

    await flushPromises();

    const terminal = mockState.terminals[0];
    expect(terminal).toBeDefined();
    expect(mockState.startSshSession).toHaveBeenCalledTimes(1);

    mockState.emitEvent("pty-exit:ssh-session-1", {
      id: "ssh-session-1",
      message: "Connection dropped",
    });
    await flushPromises();

    expect(terminal.writtenLines).toContain("\r\n[Press r or R to reconnect]");

    terminal.emitData("r");
    await flushPromises();

    expect(mockState.startSshSession).toHaveBeenCalledTimes(2);
    expect(terminal.writtenLines).toContain("\r\n[Reconnecting...]");

    mockState.emitEvent("ssh-connected:ssh-session-1", { id: "ssh-session-1" });
    await flushPromises();

    expect(terminal.writtenLines).toContain("\r\n[Connected]");

    wrapper.unmount();
  });

  it("asks for the password when password auth has none stored", async () => {
    const session: SessionConfig = {
      protocol: "ssh",
      sshConfig: {
        host: "example.com",
        port: 22,
        user: "root",
        authType: "password",
        reconnectType: "manual",
      },
    };
    mockState.startSshSession.mockRejectedValueOnce("Password is required");

    const wrapper = mount(TerminalComponent, {
      global: { plugins: [i18n] },
      props: {
        sessionId: "ssh-session-1",
        isVisible: true,
        isFocused: true,
        session,
        settings: DEFAULT_SETTINGS,
      },
    });
    await flushPromises();

    const terminal = mockState.terminals[0];
    expect(terminal.writtenLines.some((line) => line.includes("[Failed to start session]"))).toBe(false);
    expect(wrapper.find(".password-retry-title").text()).toBe("Password Required");

    // The owning tab hands the updated session back, which is what reconnects.
    const submitPassword = async (password: string) => {
      await wrapper.find(".password-retry-input").setValue(password);
      await wrapper.find(".password-retry-form").trigger("submit");
      const updates = wrapper.emitted("sessionUpdate") ?? [];
      await wrapper.setProps({ session: updates[updates.length - 1][0] as SessionConfig });
      await flushPromises();
    };

    mockState.startSshSession.mockRejectedValueOnce("Authentication failed");
    await submitPassword("wrong");

    expect(mockState.startSshSession).toHaveBeenCalledTimes(2);
    expect(mockState.startSshSession.mock.calls[1][1]).toMatchObject({ password: "wrong" });
    expect(wrapper.find(".password-retry-title").text()).toBe("Authentication Failed");

    await submitPassword("hunter2");

    expect(wrapper.find(".password-retry-overlay").exists()).toBe(false);
    expect(mockState.startSshSession).toHaveBeenCalledTimes(3);
    expect(mockState.startSshSession.mock.calls[2][1]).toMatchObject({ password: "hunter2" });
    // The password was never stored, so neither attempt may write it to a bookmark.
    expect(mockState.persistUpdatedSshPassword).not.toHaveBeenCalled();

    wrapper.unmount();
  });

  it("stores the corrected password when a saved one is rejected", async () => {
    const session: SessionConfig = {
      protocol: "ssh",
      sshConfig: {
        host: "example.com",
        port: 22,
        user: "root",
        authType: "password",
        password: "stale",
        reconnectType: "manual",
      },
    };
    mockState.startSshSession.mockRejectedValueOnce("Authentication failed");

    const wrapper = mount(TerminalComponent, {
      global: { plugins: [i18n] },
      props: {
        sessionId: "ssh-session-1",
        isVisible: true,
        isFocused: true,
        session,
        settings: DEFAULT_SETTINGS,
      },
    });
    await flushPromises();

    expect(wrapper.find(".password-retry-title").text()).toBe("Authentication Failed");

    await wrapper.find(".password-retry-input").setValue("hunter2");
    await wrapper.find(".password-retry-form").trigger("submit");
    await flushPromises();

    expect(mockState.persistUpdatedSshPassword).toHaveBeenCalledTimes(1);
    expect(mockState.persistUpdatedSshPassword.mock.calls[0][0]).toMatchObject({ password: "hunter2" });

    wrapper.unmount();
  });

  it("keeps a jump host's missing password a plain failure", async () => {
    const session: SessionConfig = {
      protocol: "ssh",
      sshConfig: {
        host: "example.com",
        port: 22,
        user: "root",
        authType: "password",
        password: "hunter2",
        reconnectType: "manual",
      },
    };
    const error = "ProxyJump jump@bastion:22: Password is required";
    mockState.startSshSession.mockRejectedValueOnce(error);

    const wrapper = mount(TerminalComponent, {
      global: { plugins: [i18n] },
      props: {
        sessionId: "ssh-session-1",
        isVisible: true,
        isFocused: true,
        session,
        settings: DEFAULT_SETTINGS,
      },
    });
    await flushPromises();

    expect(mockState.terminals[0].writtenLines).toContain(`\r\n[Failed to start session] ${error}`);
    expect(wrapper.find(".password-retry-overlay").exists()).toBe(false);

    wrapper.unmount();
  });

  it("lets Ctrl+F escape xterm so the window handler can open the search bar", async () => {
    const wrapper = mount(TerminalComponent, {
      global: { plugins: [i18n] },
      props: {
        sessionId: "local-session-find",
        isVisible: true,
        isFocused: true,
        session: { protocol: "local" } satisfies SessionConfig,
        settings: DEFAULT_SETTINGS,
      },
    });
    await flushPromises();

    const handler = mockState.terminals[0]?.customKeyHandler;
    expect(handler).toBeTypeOf("function");

    // Returning false keeps xterm from handling (and stopPropagation-ing) the key.
    expect(handler!(new KeyboardEvent("keydown", { key: "f", ctrlKey: true }))).toBe(false);
    expect(handler!(new KeyboardEvent("keydown", { key: "F", metaKey: true }))).toBe(false);
    // Ctrl+Shift+F is not an app shortcut, so xterm keeps it.
    expect(handler!(new KeyboardEvent("keydown", { key: "f", ctrlKey: true, shiftKey: true }))).toBe(true);
    // A bare "f" must still reach the shell.
    expect(handler!(new KeyboardEvent("keydown", { key: "f" }))).toBe(true);

    wrapper.unmount();
  });

  it("uses one output rule for highlighting and automatic response", async () => {
    const session: SessionConfig = {
      protocol: "ssh",
      sshConfig: { host: "prod-01", port: 22, user: "ops", reconnectType: "manual" },
    };
    const settings = {
      ...DEFAULT_SETTINGS,
      outputRules: [{
        id: "ready",
        name: "Ready",
        enabled: true,
        pattern: "READY (\\d+)",
        isRegex: true,
        caseSensitive: true,
        scope: "global" as const,
        hosts: [],
        foreground: "#00ff00",
        bell: false,
        notify: false,
        autoResponse: "continue $1\\n",
        cooldownMs: 1000,
      }],
    };

    const wrapper = mount(TerminalComponent, {
      global: { plugins: [i18n] },
      props: {
        sessionId: "ssh-session-rule",
        isVisible: true,
        isFocused: true,
        session,
        settings,
      },
    });
    await flushPromises();

    mockState.emitEvent("pty-output:ssh-session-rule", { id: "ssh-session-rule", data: "READY 7\r\n" });
    await flushPromises();

    const terminal = mockState.terminals[0];
    expect(terminal.written.join("")).toContain("\x1b[38;2;0;255;0mREADY 7\x1b[0m");
    expect(mockState.writeSessionInput).toHaveBeenCalledWith("ssh-session-rule", "continue 7\n", session);
    wrapper.unmount();
  });

  it("clears the selection after Ctrl+C copies it so the next Ctrl+C interrupts", async () => {
    const writeText = vi.fn(async (_text: string) => undefined);
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText, readText: vi.fn(async () => "") } });
    const wrapper = mount(TerminalComponent, {
      global: { plugins: [i18n] },
      props: {
        sessionId: "local-session-copy",
        isVisible: true,
        isFocused: true,
        session: { protocol: "local" } satisfies SessionConfig,
        settings: { ...DEFAULT_SETTINGS, ctrlCCopy: true },
      },
    });
    await flushPromises();

    const terminal = mockState.terminals[0];
    const handler = terminal.customKeyHandler!;
    terminal.selection = "selected text";
    // First Ctrl+C copies the selection and is swallowed.
    expect(handler(new KeyboardEvent("keydown", { key: "c", ctrlKey: true }))).toBe(false);
    expect(writeText).toHaveBeenCalledWith("selected text");
    expect(terminal.getSelection()).toBe("");
    // With the selection gone, the next Ctrl+C reaches the shell as SIGINT.
    expect(handler(new KeyboardEvent("keydown", { key: "c", ctrlKey: true }))).toBe(true);

    wrapper.unmount();
    vi.unstubAllGlobals();
  });

  it("routes middle-click paste through xterm's paste flow", async () => {
    vi.stubGlobal("navigator", {
      ...navigator,
      clipboard: { writeText: vi.fn(async () => undefined), readText: vi.fn(async () => "echo one\necho two") },
    });
    const wrapper = mount(TerminalComponent, {
      global: { plugins: [i18n] },
      props: {
        sessionId: "local-session-middle",
        isVisible: true,
        isFocused: true,
        broadcast: true,
        session: { protocol: "local" } satisfies SessionConfig,
        settings: { ...DEFAULT_SETTINGS, middleClickPaste: true },
      },
    });
    await flushPromises();

    const terminal = mockState.terminals[0];
    const paste = vi.spyOn(terminal, "paste");
    const root = wrapper.element.querySelector(":scope > div") as HTMLElement;
    root.dispatchEvent(new MouseEvent("auxclick", { button: 1, bubbles: true }));
    await flushPromises();
    await new Promise((resolve) => setTimeout(resolve, 30));

    expect(paste).toHaveBeenCalledExactlyOnceWith("echo one\necho two");
    // Delivered once, via onData's batched path, and fanned out to other panes.
    expect(mockState.writeSessionInput).toHaveBeenCalledTimes(1);
    expect(mockState.writeSessionInput).toHaveBeenCalledWith(
      "local-session-middle", "echo one\necho two", expect.anything(),
    );
    expect(wrapper.emitted("broadcastInput")).toEqual([["echo one\necho two"]]);

    wrapper.unmount();
    vi.unstubAllGlobals();
  });

  it("debounces and dedupes PTY resizes from window resizes and divider drags", async () => {
    const wrapper = mount(TerminalComponent, {
      global: { plugins: [i18n] },
      props: {
        sessionId: "local-session-resize",
        isVisible: true,
        isFocused: true,
        session: { protocol: "local" } satisfies SessionConfig,
        settings: DEFAULT_SETTINGS,
      },
    });
    await flushPromises();

    const terminal = mockState.terminals[0];
    // A drag produces one xterm resize per frame, and each window resize
    // event also asked for a resize of its own.
    for (let cols = 81; cols <= 90; cols++) {
      terminal.emitResize(cols, 30);
      window.dispatchEvent(new Event("resize"));
    }
    expect(mockState.resizeSession).not.toHaveBeenCalled();
    await new Promise((resolve) => setTimeout(resolve, 200));
    expect(mockState.resizeSession).toHaveBeenCalledExactlyOnceWith(
      "local-session-resize", 90, 30, expect.anything(),
    );

    // A window resize that leaves the grid unchanged sends nothing.
    window.dispatchEvent(new Event("resize"));
    await new Promise((resolve) => setTimeout(resolve, 200));
    expect(mockState.resizeSession).toHaveBeenCalledTimes(1);

    wrapper.unmount();
  });

  it("retries a resize the backend rejected instead of deduping it away", async () => {
    const wrapper = mount(TerminalComponent, {
      global: { plugins: [i18n] },
      props: {
        sessionId: "local-session-resize-retry",
        isVisible: true,
        isFocused: true,
        session: { protocol: "local" } satisfies SessionConfig,
        settings: DEFAULT_SETTINGS,
      },
    });
    await flushPromises();
    const consoleError = vi.spyOn(console, "error").mockImplementation(() => {});

    // As a Telnet session does while it is still connecting.
    mockState.resizeSession.mockRejectedValueOnce(new Error("Telnet session not found"));
    mockState.terminals[0].emitResize(100, 40);
    await new Promise((resolve) => setTimeout(resolve, 200));
    expect(mockState.resizeSession).toHaveBeenCalledTimes(1);

    // The same grid is sent again on the next resize, now that it can land.
    window.dispatchEvent(new Event("resize"));
    await new Promise((resolve) => setTimeout(resolve, 200));
    expect(mockState.resizeSession).toHaveBeenCalledTimes(2);
    expect(mockState.resizeSession).toHaveBeenLastCalledWith(
      "local-session-resize-retry", 100, 40, expect.anything(),
    );

    wrapper.unmount();
    consoleError.mockRestore();
  });

  it("only reapplies terminal options when terminal-relevant settings change", async () => {
    const wrapper = mount(TerminalComponent, {
      global: { plugins: [i18n] },
      props: {
        sessionId: "local-session-settings",
        isVisible: false,
        isFocused: false,
        session: { protocol: "local" } satisfies SessionConfig,
        settings: { ...DEFAULT_SETTINGS },
      },
    });
    await flushPromises();

    const terminal = mockState.terminals[0];
    const themeBefore = terminal.options.theme;
    // A workspace autosave hands every terminal a fresh settings object whose
    // terminal options are unchanged; that must not re-render hidden tabs.
    await wrapper.setProps({ settings: { ...DEFAULT_SETTINGS, restoreTabsOnStartup: !DEFAULT_SETTINGS.restoreTabsOnStartup } });
    await flushPromises();
    expect(terminal.options.theme).toBe(themeBefore);

    await wrapper.setProps({ settings: { ...DEFAULT_SETTINGS, fontSize: DEFAULT_SETTINGS.fontSize + 2 } });
    await flushPromises();
    expect(terminal.options.fontSize).toBe(DEFAULT_SETTINGS.fontSize + 2);
    expect(terminal.options.theme).toBe(themeBefore);

    await wrapper.setProps({
      settings: { ...DEFAULT_SETTINGS, theme: { ...DEFAULT_SETTINGS.theme, background: "#123456" } },
    });
    await flushPromises();
    expect(terminal.options.theme).toMatchObject({ background: "#123456" });

    wrapper.unmount();
  });

  it("sends input-bar and snippet lines with CR, like xterm's Enter key", async () => {
    const wrapper = mount(TerminalComponent, {
      global: { plugins: [i18n] },
      props: {
        sessionId: "serial-session-lines",
        isVisible: true,
        isFocused: true,
        session: { protocol: "local" } satisfies SessionConfig,
        settings: DEFAULT_SETTINGS,
      },
    });
    await flushPromises();

    wrapper.vm.sendData("show version\n");
    wrapper.vm.sendData("configure terminal\r\nexit");
    await new Promise((resolve) => setTimeout(resolve, 30));

    expect(mockState.writeSessionInput).toHaveBeenCalledExactlyOnceWith(
      "serial-session-lines", "show version\rconfigure terminal\rexit\r", expect.anything(),
    );
    wrapper.unmount();
  });

  describe.each([
    ["assist", "assist-client-state", { protocol: "assist", assistConfig: { code: "BCDF-GHJK-LMNP" } }],
    ["relay", "relay-client-state", {
      protocol: "relay",
      relayConfig: { deviceId: "device-1", sessionId: "cloud-1", deviceLabel: "Desk", shareLabel: "build" },
    }],
  ] as const)("%s guest tab", (_kind, stateEvent, session) => {
    function mountGuest(sessionId: string) {
      return mount(TerminalComponent, {
        global: { plugins: [i18n] },
        props: {
          sessionId,
          isVisible: true,
          isFocused: true,
          session: session as SessionConfig,
          settings: DEFAULT_SETTINGS,
        },
      });
    }

    it("releases its state listener when the tab closes", async () => {
      mockState.invoke.mockResolvedValue({ fingerprint: "ABCD-EFGH" });
      const wrapper = mountGuest("guest-tab");
      await flushPromises();
      expect(mockState.listeners.get(`${stateEvent}:guest-tab`)).toHaveLength(1);
      wrapper.unmount();
      await flushPromises();
      expect(mockState.listeners.get(`${stateEvent}:guest-tab`) ?? []).toHaveLength(0);
    });

    it("releases a state listener that registers after the tab closed", async () => {
      let release: () => void = () => {};
      const gate = new Promise<void>((resolve) => { release = resolve; });
      const plainListen = mockState.listen.getMockImplementation()!;
      mockState.listen.mockImplementation(async (eventName, handler) => {
        if (eventName.startsWith(`${stateEvent}:`)) await gate;
        return plainListen(eventName, handler);
      });
      mockState.invoke.mockResolvedValue({ fingerprint: "ABCD-EFGH" });
      try {
        const wrapper = mountGuest("guest-slow");
        await flushPromises();
        wrapper.unmount();
        release();
        await flushPromises();
        expect(mockState.listeners.get(`${stateEvent}:guest-slow`) ?? []).toHaveLength(0);
        // The tab is gone: it must not go on to join.
        expect(mockState.invoke).not.toHaveBeenCalled();
      } finally {
        mockState.listen.mockImplementation(plainListen);
      }
    });
  });
});
