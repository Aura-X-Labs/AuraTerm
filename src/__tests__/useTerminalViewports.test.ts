import { afterEach, describe, expect, it, vi } from "vitest";
import { effectScope, ref, shallowRef } from "vue";
import type { PaneLeafLayout } from "../composables/usePaneLayout";
import { useTerminalViewports } from "../composables/useTerminalViewports";

function setup() {
  const scope = effectScope();
  const activeTabId = ref("a");
  const paneByTabId = shallowRef<Record<string, PaneLeafLayout>>({
    a: { paneId: "pane", tabId: "a", rect: { left: 0, top: 0, width: 500, height: 400 } },
  });
  let flush!: FrameRequestCallback;
  const schedule = vi.fn((fn: FrameRequestCallback) => { flush = fn; return 1; });
  const cancel = vi.fn();
  vi.stubGlobal("requestAnimationFrame", schedule);
  vi.stubGlobal("cancelAnimationFrame", cancel);
  const view = scope.run(() => useTerminalViewports({ activeTabId, paneByTabId }))!;
  return { ...view, scope, paneByTabId, schedule, cancel, flush: () => flush(0) };
}

describe("terminal viewports", () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it("merges fits, ignores unchanged refs and skips hidden or detached terminals", () => {
    const view = setup();
    const attached = vi.fn();
    const a = { fit: vi.fn(), focus: vi.fn() };
    const b = { fit: vi.fn() };
    view.setTerminalRef("a", a, attached);
    view.setTerminalRef("b", b, attached);
    view.fitVisibleTerminals();
    expect(view.schedule).toHaveBeenCalledOnce();
    view.flush();
    expect(a.fit).toHaveBeenCalledOnce();
    expect(b.fit).not.toHaveBeenCalled();
    view.setTerminalRef("a", a, attached);
    expect(attached).toHaveBeenCalledTimes(2);
    expect(view.schedule).toHaveBeenCalledOnce();
    view.focusActiveTerminal();
    expect(a.focus).toHaveBeenCalledOnce();

    view.fitVisibleTerminals();
    view.paneByTabId.value = {};
    view.flush();
    expect(a.fit).toHaveBeenCalledOnce();
    view.setTerminalRef("a", null, attached);
    expect(view.termRefs.has("a")).toBe(false);
    view.scope.stop();
  });

  it("observes only the current viewport and cancels pending work on disposal", () => {
    const observe = vi.fn(), unobserve = vi.fn(), disconnect = vi.fn();
    vi.stubGlobal("ResizeObserver", class {
      observe = observe;
      unobserve = unobserve;
      disconnect = disconnect;
    });
    const view = setup();
    const first = document.createElement("div");
    view.setPaneViewportRef("a", first);
    view.setPaneViewportRef("a", first);
    expect(observe).toHaveBeenCalledOnce();
    view.setPaneViewportRef("a", document.createElement("div"));
    expect(unobserve).toHaveBeenCalledWith(first);
    view.scope.stop();
    expect(disconnect).toHaveBeenCalledOnce();
    expect(view.cancel).toHaveBeenCalledWith(1);
  });
});
