import { onScopeDispose, type Ref } from "vue";
import type { TerminalHandle } from "../types";
import type { PaneLeafLayout } from "./usePaneLayout";

interface ViewportOptions {
  activeTabId: Ref<string>;
  paneByTabId: Readonly<Ref<Record<string, PaneLeafLayout>>>;
}

/** Each mounted terminal keeps its own viewport, even while its tab is hidden. */
export function useTerminalViewports({ activeTabId, paneByTabId }: ViewportOptions) {
  const termRefs = new Map<string, TerminalHandle>();
  const viewports = new Map<string, HTMLElement>();
  const pending = new Set<string>();
  let frame: number | null = null;

  function flushFits() {
    frame = null;
    const tabIds = [...pending];
    pending.clear();
    for (const id of tabIds) {
      // The pane might have closed or switched tabs since the resize.
      if (paneByTabId.value[id]) termRefs.get(id)?.fit();
    }
  }

  function queueFit(id: string) {
    if (!paneByTabId.value[id]) return;
    pending.add(id);
    if (frame === null) frame = window.requestAnimationFrame(flushFits);
  }

  function fitVisibleTerminals() {
    for (const id of Object.keys(paneByTabId.value)) queueFit(id);
  }

  function focusActiveTerminal() {
    termRefs.get(activeTabId.value)?.focus();
  }

  const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver((entries) => {
    for (const { target, contentRect } of entries) {
      if (contentRect.width < 2 || contentRect.height < 2) continue;
      const id = (target as HTMLElement).dataset.tabId;
      if (id && viewports.get(id) === target) queueFit(id);
    }
  });

  function setPaneViewportRef(id: string, instance: Element | null) {
    const previous = viewports.get(id);
    if (previous === instance) return;
    if (previous) observer?.unobserve(previous);
    if (!(instance instanceof HTMLElement)) {
      viewports.delete(id);
      return;
    }
    instance.dataset.tabId = id;
    viewports.set(id, instance);
    observer?.observe(instance);
    queueFit(id);
  }

  // Vue invokes function refs on every parent render. Search and fit should
  // only be initialized for a newly attached terminal.
  function setTerminalRef(id: string, instance: unknown, onAttached: (id: string) => void) {
    if (!instance) {
      termRefs.delete(id);
      pending.delete(id);
      return;
    }
    if (termRefs.get(id) === instance) return;
    termRefs.set(id, instance as TerminalHandle);
    queueFit(id);
    onAttached(id);
  }

  onScopeDispose(() => {
    if (frame !== null) window.cancelAnimationFrame(frame);
    observer?.disconnect();
    pending.clear();
    viewports.clear();
    termRefs.clear();
  });

  return { termRefs, setTerminalRef, setPaneViewportRef, fitVisibleTerminals, focusActiveTerminal };
}
