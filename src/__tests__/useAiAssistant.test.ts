import { afterEach, describe, expect, it, vi } from "vitest";
import { effectScope, ref } from "vue";
import { buildExplainPrompt, buildOptimizePrompt, buildSummarizePrompt } from "../ai/aiContext";
import { useAiAssistant } from "../composables/useAiAssistant";
import { currentLocale } from "../i18n";
import { normalizeAppSettings } from "../settings";
import type { TerminalHandle } from "../types";

vi.mock("../ai/ai", () => ({ aiHasApiKey: async () => true }));

function terminal(overrides: Partial<TerminalHandle> = {}): TerminalHandle {
  return {
    sendData: vi.fn(), writeInput: vi.fn(), pasteText: vi.fn(), fit: vi.fn(), focus: vi.fn(),
    findNext: vi.fn(), findPrevious: vi.fn(), clearSearch: vi.fn(), clearSearchActiveDecoration: vi.fn(),
    previousCommand: vi.fn(), nextCommand: vi.fn(), rerunLastCommand: vi.fn(), copyLastCommand: vi.fn(),
    lastCommandContext: () => null, visibleOutputContext: () => null, ...overrides,
  };
}

function harness() {
  const scope = effectScope();
  const activeTerminal = vi.fn<() => TerminalHandle | undefined>();
  const assistant = scope.run(() => useAiAssistant({
    settings: ref(normalizeAppSettings()), osType: ref("linux"), activeSshConfig: ref(null),
    activeTerminal, closeOpenMenus: vi.fn(),
  }))!;
  return { scope, activeTerminal, ...assistant };
}

describe("useAiAssistant", () => {
  afterEach(() => { vi.useRealTimers(); });

  it("drafts from the active terminal and pastes suggestions without executing them", () => {
    const ai = harness();
    const command = { command: "ls missing", output: "not found", exitCode: 1 };
    const output = { output: "visible lines" };
    const lastCommandContext = vi.fn(() => command);
    ai.activeTerminal.mockReturnValue(terminal({ lastCommandContext }));
    ai.handleAiQuickAction("explain-error");
    expect(lastCommandContext).toHaveBeenCalledWith(true);
    expect(ai.aiDraft.value).toBe(buildExplainPrompt(command, currentLocale()));
    ai.handleAiQuickAction("optimize");
    expect(lastCommandContext).toHaveBeenLastCalledWith(false);
    expect(ai.aiDraft.value).toBe(buildOptimizePrompt(command, currentLocale()));

    const next = terminal({ visibleOutputContext: () => output });
    ai.activeTerminal.mockReturnValue(next);
    ai.handleAiQuickAction("summarize");
    expect(ai.aiDraft.value).toBe(buildSummarizePrompt(output, currentLocale()));
    expect(ai.aiDraftKey.value).toBe(3);
    expect(ai.showAiPanel.value).toBe(true);
    ai.handleAiInsertCommand("pwd");
    expect(next.pasteText).toHaveBeenCalledExactlyOnceWith("pwd");
    expect(next.writeInput).not.toHaveBeenCalled();
    expect(next.sendData).not.toHaveBeenCalled();
    ai.scope.stop();
  });

  it("expires the empty-context notice and clears any pending timer on disposal", () => {
    vi.useFakeTimers();
    const ai = harness();
    ai.activeTerminal.mockReturnValue(terminal());
    ai.handleAiQuickAction("explain-error");
    expect(ai.showAiPanel.value).toBe(false);
    expect(ai.aiActionUnavailable.value).toBe(true);
    vi.runOnlyPendingTimers();
    expect(ai.aiActionUnavailable.value).toBe(false);
    ai.handleAiQuickAction("optimize");
    expect(vi.getTimerCount()).toBe(1);
    ai.scope.stop();
    expect(vi.getTimerCount()).toBe(0);
  });
});
