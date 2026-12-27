import { computed, onScopeDispose, ref, type Ref } from "vue";
import { aiHasApiKey } from "../ai/ai";
import { buildExplainPrompt, buildOptimizePrompt, buildSummarizePrompt } from "../ai/aiContext";
import { currentLocale } from "../i18n";
import type { AppSettings } from "../settings";
import { insertAiCommand } from "../terminal/terminalInsert";
import type { AiQuickAction, SshConfig, TerminalHandle } from "../types";

interface AiAssistantOptions {
  settings: Ref<AppSettings>;
  osType: Ref<string>;
  activeSshConfig: Readonly<Ref<SshConfig | null>>;
  activeTerminal: () => TerminalHandle | undefined;
  closeOpenMenus: () => void;
}

export function useAiAssistant({ settings, osType, activeSshConfig, activeTerminal, closeOpenMenus }: AiAssistantOptions) {
  const showAiPanel = ref(false);
  const aiHasKey = ref(false);
  const aiDraft = ref("");
  const aiDraftKey = ref(0);
  const aiActionUnavailable = ref(false);
  let noticeTimer: number | undefined;

  const aiEnv = computed(() => ({
    os: osType.value === "unknown" ? undefined : osType.value,
    shell: activeSshConfig.value
      ? `ssh ${activeSshConfig.value.user}@${activeSshConfig.value.host}`
      : settings.value.shellPath ?? undefined,
  }));

  // AI command generation (input bar Ctrl/Cmd+K) is available only when the
  // assistant is enabled and an API key is stored.
  const aiAvailable = computed(() => settings.value.aiConfig.enabled && aiHasKey.value);

  async function refreshAiKeyState() {
    try {
      aiHasKey.value = await aiHasApiKey();
    } catch {
      aiHasKey.value = false;
    }
  }

  function openAiPanel() {
    void refreshAiKeyState();
    showAiPanel.value = true;
  }

  function toggleAiPanel() {
    closeOpenMenus();
    if (showAiPanel.value) {
      showAiPanel.value = false;
      return;
    }
    openAiPanel();
  }

  function draftFor(action: AiQuickAction) {
    const terminal = activeTerminal();
    if (action === "summarize") {
      const output = terminal?.visibleOutputContext();
      return output && buildSummarizePrompt(output, currentLocale());
    }
    const command = terminal?.lastCommandContext(action === "explain-error");
    if (!command) return null;
    return action === "optimize"
      ? buildOptimizePrompt(command, currentLocale())
      : buildExplainPrompt(command, currentLocale());
  }

  // Both the palette and panel seed an editable draft for review.
  function handleAiQuickAction(action: AiQuickAction) {
    closeOpenMenus();
    const draft = draftFor(action);
    window.clearTimeout(noticeTimer);
    aiActionUnavailable.value = !draft;
    if (!draft) {
      noticeTimer = window.setTimeout(() => { aiActionUnavailable.value = false; }, 2500);
      return;
    }
    aiDraft.value = draft;
    aiDraftKey.value += 1;
    openAiPanel();
  }

  function handleAiInsertCommand(text: string) {
    const terminal = activeTerminal();
    if (terminal) insertAiCommand(terminal, text);
  }

  onScopeDispose(() => window.clearTimeout(noticeTimer));
  return {
    showAiPanel, aiHasKey, aiDraft, aiDraftKey, aiActionUnavailable, aiEnv, aiAvailable,
    refreshAiKeyState, toggleAiPanel, handleAiQuickAction, handleAiInsertCommand,
  };
}
