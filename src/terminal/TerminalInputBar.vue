<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";
import { DEFAULT_INPUT_BAR_HEIGHT, type QuickButton } from "../settings";
import { buildSnippetPayload, snippetApplies, snippetVariables } from "./snippets";
import { t } from "../i18n";
import { promptText } from "../dialogs/promptDialog";
import { confirmDialog } from "../dialogs/nativeDialogs";
import { aiComplete } from "../ai/ai";
import { commandGenerationSystemPrompt, extractCommand } from "../ai/aiPrompts";

const props = defineProps<{
  quickButtons: QuickButton[];
  inputHistory: string[];
  activeHost?: string;
  sessionGroup?: string;
  /** Whether AI command generation is available (enabled + API key present). */
  aiAvailable?: boolean;
  /** Environment hints for the command-generation prompt. */
  aiEnv?: { os?: string; shell?: string };
  /** Text box height to open at (px, 0 = collapsed); defaults to three rows. */
  height?: number;
}>();

const emit = defineEmits<{
  send: [text: string, raw?: boolean];
  buttonsChange: [buttons: QuickButton[]];
  resize: [];
  /** The user dragged or double-clicked the handle to a new height. */
  heightChange: [height: number];
}>();

const SNAP_COLLAPSE_PX = 28;

const text = ref("");
const showEditor = ref(false);
const editButtons = ref<QuickButton[]>([]);
const selectedButtonId = ref<string | null>(null);
const textareaH = ref(props.height ?? DEFAULT_INPUT_BAR_HEIGHT);
const textareaRef = ref<HTMLTextAreaElement | null>(null);
const selectedToolbar = ref("Default");
let dragStartY = 0;
let dragStartH = 0;

// History navigation state
const historyIndex = ref(-1);
const savedTextBeforeNav = ref("");

// AI command-generation state. When `aiMode` is on, the textarea content is a
// natural-language request; Enter generates a command (it does not send).
const aiMode = ref(false);
const aiGenerating = ref(false);
const aiError = ref("");

function toggleAiMode() {
  if (!props.aiAvailable) return;
  aiMode.value = !aiMode.value;
  aiError.value = "";
  if (aiMode.value) {
    void nextTick(() => textareaRef.value?.focus());
  }
}

async function generateCommand() {
  const request = text.value.trim();
  if (!request || aiGenerating.value || !props.aiAvailable) return;
  aiGenerating.value = true;
  aiError.value = "";
  try {
    const system = commandGenerationSystemPrompt(props.aiEnv ?? {});
    const reply = await aiComplete([{ role: "user", content: request }], system);
    const command = extractCommand(reply);
    if (!command) {
      aiError.value = t("inputBar.ai.noCommand");
      return;
    }
    // Drop the generated command into the input for the user to review and run.
    aiMode.value = false;
    text.value = command;
    void nextTick(() => {
      const el = textareaRef.value;
      if (el) {
        el.focus();
        el.selectionStart = el.selectionEnd = text.value.length;
      }
    });
  } catch (error) {
    aiError.value = String(error);
  } finally {
    aiGenerating.value = false;
  }
}

watch(text, () => {
  // Reset history index when user types manually (not during navigation)
  if (historyIndex.value >= 0) {
    historyIndex.value = -1;
    savedTextBeforeNav.value = "";
  }
});

function inputValue(event: Event) {
  return (event.target as HTMLInputElement | HTMLTextAreaElement).value;
}

function handleResizeMouseDown(event: MouseEvent) {
  event.preventDefault();
  dragStartY = event.clientY;
  dragStartH = textareaH.value;

  const handleMove = (moveEvent: globalThis.MouseEvent) => {
    const delta = dragStartY - moveEvent.clientY;
    const nextHeight = Math.max(0, dragStartH + delta);
    textareaH.value = nextHeight < SNAP_COLLAPSE_PX ? 0 : nextHeight;
  };

  const handleUp = () => {
    document.removeEventListener("mousemove", handleMove);
    document.removeEventListener("mouseup", handleUp);
    emit("resize");
    if (textareaH.value !== dragStartH) {
      emit("heightChange", textareaH.value);
    }
  };

  document.addEventListener("mousemove", handleMove);
  document.addEventListener("mouseup", handleUp);
}

function handleResizeDblClick() {
  textareaH.value = textareaH.value === 0 ? DEFAULT_INPUT_BAR_HEIGHT : 0;
  emit("resize");
  emit("heightChange", textareaH.value);
}

const availableToolbars = computed(() => {
  const names = props.quickButtons
    .filter((button) => snippetApplies(button, props.activeHost, props.sessionGroup))
    .map((button) => button.toolbar || "Default");
  return [...new Set(names)];
});

/** Every button on the selected toolbar that applies to this session. */
const toolbarButtons = computed(() => props.quickButtons.filter((button) => (
  snippetApplies(button, props.activeHost, props.sessionGroup)
  && (button.toolbar || "Default") === selectedToolbar.value
)));

/** Sentinel for the bar's group picker: show every group of the toolbar. */
const ALL_GROUPS = "";
const selectedGroup = ref(ALL_GROUPS);

/** Groups present on the selected toolbar, in first-seen order. */
const availableGroups = computed(() => [...new Set(toolbarButtons.value.map((button) => button.group || "General"))]);

const visibleButtons = computed(() => (selectedGroup.value === ALL_GROUPS
  ? toolbarButtons.value
  : toolbarButtons.value.filter((button) => (button.group || "General") === selectedGroup.value)));

watch(availableToolbars, (toolbars) => {
  if (!toolbars.includes(selectedToolbar.value)) {
    selectedToolbar.value = toolbars[0] || "Default";
  }
}, { immediate: true });

// Fall back to "all groups" when the picked group leaves the toolbar
// (buttons edited, toolbar switched, session changed).
watch(availableGroups, (groups) => {
  if (selectedGroup.value !== ALL_GROUPS && !groups.includes(selectedGroup.value)) {
    selectedGroup.value = ALL_GROUPS;
  }
});

function doSend(payload: string, raw = false) {
  if (raw ? payload.length === 0 : !payload.trim()) {
    return;
  }
  emit("send", raw ? payload : (payload.endsWith("\n") ? payload : `${payload}\n`), raw);
}

function navigateHistory(direction: 1 | -1) {
  if (direction === 1) { // Older
    if (props.inputHistory.length === 0) return;
    if (historyIndex.value < 0) {
      savedTextBeforeNav.value = text.value;
    }
    const nextIndex = Math.min(historyIndex.value + 1, props.inputHistory.length - 1);
    if (nextIndex !== historyIndex.value) {
      historyIndex.value = nextIndex;
      text.value = props.inputHistory[nextIndex] ?? "";
    }
  } else { // Newer
    if (historyIndex.value < 0) return;
    const nextIndex = historyIndex.value - 1;
    if (nextIndex < 0) {
      historyIndex.value = -1;
      text.value = savedTextBeforeNav.value;
      savedTextBeforeNav.value = "";
    } else {
      historyIndex.value = nextIndex;
      text.value = props.inputHistory[nextIndex] ?? "";
    }
  }

  // Move cursor to end
  setTimeout(() => {
    if (textareaRef.value) {
      textareaRef.value.selectionStart = textareaRef.value.selectionEnd = text.value.length;
    }
  }, 0);
}

function handleKeyDown(event: KeyboardEvent) {
  // While an input method is composing, arrows/PageUp/PageDown pick and page
  // through candidates and Enter/Escape commit or cancel — they are not ours.
  // WebKit reports some composition keydowns only through keyCode 229.
  if (event.isComposing || event.keyCode === 229) {
    return;
  }

  // Ctrl/Cmd+K: toggle AI command-generation mode.
  if ((event.ctrlKey || event.metaKey) && (event.key === "k" || event.key === "K")) {
    event.preventDefault();
    toggleAiMode();
    return;
  }

  // While in AI mode, Enter generates a command (does not send); Escape exits.
  if (aiMode.value) {
    if (event.key === "Escape") {
      event.preventDefault();
      aiMode.value = false;
      aiError.value = "";
      return;
    }
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
      event.preventDefault();
      void generateCommand();
      return;
    }
  }

  // PageUp: navigate to older history (index increases)
  if (event.key === "PageUp") {
    event.preventDefault();
    navigateHistory(1);
    return;
  }

  // PageDown: navigate to newer history (index decreases)
  if (event.key === "PageDown") {
    event.preventDefault();
    navigateHistory(-1);
    return;
  }

  // ArrowUp: navigate older history if cursor is on the first line
  if (event.key === "ArrowUp") {
    const textarea = textareaRef.value;
    if (textarea) {
      const before = text.value.substring(0, textarea.selectionStart ?? 0);
      if (!before.includes("\n")) {
        event.preventDefault();
        navigateHistory(1);
      }
    }
    return;
  }

  // ArrowDown: navigate newer history if cursor is on the last line
  if (event.key === "ArrowDown") {
    const textarea = textareaRef.value;
    if (textarea) {
      const after = text.value.substring(textarea.selectionStart ?? text.value.length);
      if (!after.includes("\n") && historyIndex.value >= 0) {
        event.preventDefault();
        navigateHistory(-1);
      }
    }
    return;
  }

  if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
    event.preventDefault();
    doSend(text.value);
    text.value = "";
  }
}

async function handleQuickButton(button: QuickButton) {
  const values: Record<string, string> = {};
  for (const variable of snippetVariables(button.command)) {
    const value = await promptText(t("inputBar.valuePrompt", { variable: `{{${variable}}}` }));
    if (value === null) return;
    values[variable] = value;
  }
  const payload = buildSnippetPayload(button, values);
  doSend(payload, button.sendMode === "raw");
  textareaRef.value?.focus();
}

/** Open the library, on `focusId` when given, otherwise on the first button. */
function openEditor(focusId?: string) {
  try {
    editButtons.value = structuredClone(props.quickButtons);
  } catch (error) {
    // Fallback to compatible deep copy approach
    editButtons.value = props.quickButtons.map(btn => ({ ...btn }));
  }
  const focused = editButtons.value.find((button) => button.id === focusId);
  selectedButtonId.value = focused?.id ?? editButtons.value[0]?.id ?? null;
  customGroupButtonId.value = null;
  editorToolbarFilter.value = "";
  editorGroupFilter.value = "";
  showEditor.value = true;
}

/* Right-click menu of the bar. `button` is the one clicked on, absent when the
 * click landed on the bar itself. */
const barMenu = ref<{ x: number; y: number; button?: QuickButton } | null>(null);
const barMenuRef = ref<HTMLDivElement | null>(null);

function openBarMenu(event: MouseEvent, button?: QuickButton) {
  barMenu.value = { x: event.clientX, y: event.clientY, button };
  // The bar sits at the bottom of the window: keep the menu on screen.
  void nextTick(() => {
    const menu = barMenuRef.value;
    if (!menu || !barMenu.value) return;
    const { width, height } = menu.getBoundingClientRect();
    barMenu.value = {
      ...barMenu.value,
      x: Math.max(0, Math.min(barMenu.value.x, window.innerWidth - width)),
      y: Math.max(0, Math.min(barMenu.value.y, window.innerHeight - height)),
    };
  });
}

watch(barMenu, (value, _previous, onCleanup) => {
  if (!value) return;
  const dismiss = (event: Event) => {
    if (!barMenuRef.value?.contains(event.target as Node)) barMenu.value = null;
  };
  const dismissOnEscape = (event: KeyboardEvent) => {
    if (event.key === "Escape") barMenu.value = null;
  };
  document.addEventListener("mousedown", dismiss);
  document.addEventListener("keydown", dismissOnEscape);
  onCleanup(() => {
    document.removeEventListener("mousedown", dismiss);
    document.removeEventListener("keydown", dismissOnEscape);
  });
}, { flush: "post" });

/** New button, placed on the toolbar and group the bar is showing (or next to
 *  the button right-clicked on). */
function addFromBar(near?: QuickButton) {
  barMenu.value = null;
  openEditor();
  addButton({
    toolbar: near?.toolbar || selectedToolbar.value || "Default",
    group: near?.group || (selectedGroup.value === ALL_GROUPS ? "General" : selectedGroup.value),
  });
}

function editFromBar(button?: QuickButton) {
  barMenu.value = null;
  openEditor(button?.id);
}

async function deleteFromBar(button: QuickButton) {
  barMenu.value = null;
  const name = button.label.trim() || button.command.slice(0, 20);
  if (!await confirmDialog(t("inputBar.confirmDelete", { name }))) return;
  emit("buttonsChange", props.quickButtons.filter((candidate) => candidate.id !== button.id));
}

/* Sidebar filters. Empty string means "everything", like the bar's picker. */
const editorToolbarFilter = ref("");
const editorGroupFilter = ref("");

const editorToolbars = computed(() => [...new Set(editButtons.value.map((button) => button.toolbar?.trim() || "Default"))]
  .sort((left, right) => left.localeCompare(right, undefined, { sensitivity: "base" })));

/** Buttons on the toolbar the sidebar is narrowed to (all of them by default). */
const toolbarFilteredButtons = computed(() => (editorToolbarFilter.value
  ? editButtons.value.filter((button) => (button.toolbar?.trim() || "Default") === editorToolbarFilter.value)
  : editButtons.value));

/** Groups offered by the sidebar's group filter: only those on the chosen toolbar. */
const editorFilterGroups = computed(() => [...new Set(toolbarFilteredButtons.value.map((button) => button.group?.trim() || "General"))]
  .sort((left, right) => left.localeCompare(right, undefined, { sensitivity: "base" })));

/** What the sidebar lists, in library order. */
const sidebarButtons = computed(() => (editorGroupFilter.value
  ? toolbarFilteredButtons.value.filter((button) => (button.group?.trim() || "General") === editorGroupFilter.value)
  : toolbarFilteredButtons.value));

/** Keep the detail pane on something the sidebar still shows after a filter change. */
function applySidebarFilter() {
  if (editorGroupFilter.value && !editorFilterGroups.value.includes(editorGroupFilter.value)) {
    editorGroupFilter.value = "";
  }
  if (!sidebarButtons.value.some((button) => button.id === selectedButtonId.value)) {
    selectedButtonId.value = sidebarButtons.value[0]?.id ?? null;
  }
}

function handleToolbarFilterChange(event: Event) {
  editorToolbarFilter.value = inputValue(event);
  applySidebarFilter();
}

function handleGroupFilterChange(event: Event) {
  editorGroupFilter.value = inputValue(event);
  applySidebarFilter();
}

function saveEditor() {
  emit("buttonsChange", editButtons.value.filter((button) => button.label.trim() || button.command.trim()));
  showEditor.value = false;
}

function addButton(place?: { toolbar: string; group: string }) {
  const newId = crypto.randomUUID();
  // A new button lands where the sidebar is looking, so it shows up at once.
  editButtons.value = [...editButtons.value, {
    id: newId,
    label: "",
    command: "",
    toolbar: place?.toolbar || editorToolbarFilter.value || selectedToolbar.value || "Default",
    group: place?.group || editorGroupFilter.value || "General",
    hosts: [],
    sessionGroups: [],
    sendMode: "line",
  }];
  selectedButtonId.value = newId;
}

function updateButton<K extends keyof QuickButton>(id: string, field: K, value: QuickButton[K]) {
  editButtons.value = editButtons.value.map((button) => (
    button.id === id ? { ...button, [field]: value } : button
  ));
}

/** Sentinel `<select>` value that reveals the free-text field for a brand-new group. */
const NEW_GROUP_OPTION = "__auraterm_new_group__";
/** The button whose group is being typed rather than picked, if any. */
const customGroupButtonId = ref<string | null>(null);
const customGroupInput = ref<HTMLInputElement | null>(null);
// The input sits inside a v-for, where a string ref would collect an array.
function setCustomGroupInput(el: unknown) {
  customGroupInput.value = el instanceof HTMLInputElement ? el : null;
}

/** Groups already used by any button in the library, so the picker offers them. */
const editorGroups = computed(() => [...new Set(editButtons.value.map((button) => button.group?.trim() || "General"))]
  .sort((left, right) => left.localeCompare(right, undefined, { sensitivity: "base" })));

/** True while the button's group comes from the text field instead of the dropdown. */
function isCustomGroup(button: QuickButton) {
  return customGroupButtonId.value === button.id;
}

function handleGroupSelectionChange(button: QuickButton, event: Event) {
  const choice = inputValue(event);
  if (choice === NEW_GROUP_OPTION) {
    customGroupButtonId.value = button.id;
    updateButton(button.id, "group", "");
    void nextTick(() => customGroupInput.value?.focus());
    return;
  }
  customGroupButtonId.value = null;
  updateButton(button.id, "group", choice);
}

function parseScopes(value: string) {
  return value.split(",").map((item) => item.trim()).filter(Boolean);
}

function deleteButton(id: string) {
  const index = editButtons.value.findIndex(b => b.id === id);
  editButtons.value = editButtons.value.filter((button) => button.id !== id);
  if (selectedButtonId.value === id) {
    if (editButtons.value.length > 0) {
      const nextIndex = Math.min(index, editButtons.value.length - 1);
      selectedButtonId.value = editButtons.value[nextIndex].id;
    } else {
      selectedButtonId.value = null;
    }
  }
}

/**
 * Swap a button with its neighbour *as the sidebar shows them*. With a filter
 * on, the neighbour may sit several places away in the library; the two trade
 * places there, so the buttons in between keep their spots.
 */
function moveButton(id: string, direction: -1 | 1) {
  const shown = sidebarButtons.value;
  const shownIndex = shown.findIndex((button) => button.id === id);
  const neighbour = shown[shownIndex + direction];
  if (shownIndex < 0 || !neighbour) {
    return;
  }
  const index = editButtons.value.findIndex((button) => button.id === id);
  const nextIndex = editButtons.value.findIndex((button) => button.id === neighbour.id);
  const nextButtons = [...editButtons.value];
  [nextButtons[index], nextButtons[nextIndex]] = [nextButtons[nextIndex], nextButtons[index]];
  editButtons.value = nextButtons;
}

function closeEditor() {
  showEditor.value = false;
}
</script>

<template>
  <div class="terminal-input-bar">
    <div
      class="terminal-input-resize-handle"
      :class="{ collapsed: textareaH === 0 }"
      :title="$t('inputBar.resizeHandle')"
      @mousedown="handleResizeMouseDown"
      @dblclick="handleResizeDblClick"
    >
      <span class="terminal-input-resize-grip" />
    </div>

    <div class="quick-buttons-bar" @contextmenu.prevent="openBarMenu($event)">
      <select
        v-if="availableToolbars.length > 1"
        v-model="selectedToolbar"
        class="quick-toolbar-select"
        :title="$t('inputBar.snippetToolbar')"
      >
        <option v-for="toolbar in availableToolbars" :key="toolbar" :value="toolbar">{{ toolbar }}</option>
      </select>
      <select
        v-if="availableGroups.length > 1"
        v-model="selectedGroup"
        class="quick-toolbar-select quick-group-select"
        :title="$t('inputBar.snippetGroup')"
      >
        <option :value="ALL_GROUPS">{{ $t('inputBar.allGroups') }}</option>
        <option v-for="group in availableGroups" :key="group" :value="group">{{ group }}</option>
      </select>
      <button v-if="visibleButtons.length === 0" type="button" class="quick-buttons-hint" @click="addFromBar()">
        {{ $t('inputBar.noSnippets') }}
      </button>
      <template v-for="(button, index) in visibleButtons" :key="button.id">
        <span
          v-if="selectedGroup === ALL_GROUPS && (index === 0 || (visibleButtons[index - 1]?.group || 'General') !== (button.group || 'General'))"
          class="quick-button-group-label"
        >{{ button.group || 'General' }}</span>
        <button
          class="quick-btn"
          type="button"
          :title="`${button.command}${button.sendMode === 'raw' ? ' (raw)' : ''}`"
          @click="handleQuickButton(button)"
          @contextmenu.prevent.stop="openBarMenu($event, button)"
        >
          {{ button.label.trim() || button.command.slice(0, 20) }}
        </button>
      </template>
    </div>

    <div
      v-if="barMenu"
      ref="barMenuRef"
      class="quick-bar-menu"
      :style="{ top: `${barMenu.y}px`, left: `${barMenu.x}px` }"
      @contextmenu.prevent
    >
      <template v-if="barMenu.button">
        <button type="button" class="quick-bar-menu-item quick-bar-menu-item--edit" @click="editFromBar(barMenu.button)">
          {{ $t('inputBar.menuEdit') }}
        </button>
        <button type="button" class="quick-bar-menu-item quick-bar-menu-item--delete danger" @click="deleteFromBar(barMenu.button)">
          {{ $t('inputBar.menuDelete') }}
        </button>
        <div class="quick-bar-menu-separator" />
      </template>
      <button type="button" class="quick-bar-menu-item quick-bar-menu-item--add" @click="addFromBar(barMenu.button)">
        {{ $t('inputBar.menuAdd') }}
      </button>
      <button type="button" class="quick-bar-menu-item quick-bar-menu-item--manage" @click="editFromBar()">
        {{ $t('inputBar.menuManage') }}
      </button>
    </div>

    <div v-if="textareaH > 0" class="terminal-input-row" :class="{ 'ai-mode': aiMode }">
      <textarea
        ref="textareaRef"
        class="terminal-input-textarea"
        :style="{ height: `${textareaH}px` }"
        :value="text"
        :placeholder="aiMode ? $t('inputBar.ai.placeholder') : $t('inputBar.placeholder')"
        spellcheck="false"
        autocorrect="off"
        autocapitalize="off"
        @input="text = inputValue($event)"
        @keydown="handleKeyDown"
      />
      <div class="terminal-input-actions">
        <button
          v-if="aiAvailable"
          class="terminal-input-ai-btn"
          :class="{ active: aiMode }"
          type="button"
          :title="$t('inputBar.ai.toggleHint')"
          @click="toggleAiMode"
        >AI</button>
        <button
          v-if="aiMode"
          class="terminal-input-send-btn"
          type="button"
          :disabled="aiGenerating || !text.trim()"
          :title="$t('inputBar.ai.generate')"
          @click="generateCommand"
        >{{ aiGenerating ? '…' : '✨' }}</button>
        <button
          v-else
          class="terminal-input-send-btn"
          type="button"
          :title="$t('inputBar.send')"
          @click="doSend(text); text = ''"
        >▶</button>
      </div>
    </div>
    <div v-if="aiMode && textareaH > 0" class="terminal-input-ai-status">
      <span v-if="aiError" class="terminal-input-ai-error">{{ aiError }}</span>
      <span v-else class="terminal-input-ai-hint">{{ aiGenerating ? $t('inputBar.ai.generating') : $t('inputBar.ai.hint') }}</span>
    </div>

    <div v-if="showEditor" class="quick-btn-editor-overlay" @click="closeEditor">
      <div class="quick-btn-editor" @click.stop>
        <div class="quick-btn-editor-header">
          <span>{{ $t('inputBar.snippetLibrary') }}</span>
          <button type="button" class="quick-btn-editor-close" @click="closeEditor">×</button>
        </div>

        <div class="quick-btn-editor-body">
          <div class="quick-btn-editor-sidebar">
            <div class="quick-btn-editor-filters">
              <select
                v-if="editorToolbars.length > 1"
                class="quick-btn-editor-input quick-btn-editor-filter quick-btn-editor-filter--toolbar"
                :value="editorToolbarFilter"
                :title="$t('inputBar.toolbar')"
                @change="handleToolbarFilterChange"
              >
                <option value="">{{ $t('inputBar.allToolbars') }}</option>
                <option v-for="toolbar in editorToolbars" :key="toolbar" :value="toolbar">{{ toolbar }}</option>
              </select>
              <select
                class="quick-btn-editor-input quick-btn-editor-filter quick-btn-editor-filter--group"
                :value="editorGroupFilter"
                :title="$t('inputBar.group')"
                @change="handleGroupFilterChange"
              >
                <option value="">{{ $t('inputBar.allGroups') }}</option>
                <option v-for="group in editorFilterGroups" :key="group" :value="group">{{ group }}</option>
              </select>
            </div>
            <div class="quick-btn-editor-sidebar-list">
              <div
                v-for="(button, index) in sidebarButtons"
                :key="button.id"
                class="quick-btn-editor-sidebar-item"
                :class="{ active: selectedButtonId === button.id }"
                @click="selectedButtonId = button.id"
              >
                <span class="quick-btn-editor-sidebar-text">
                  <span class="quick-btn-editor-sidebar-label">
                    {{ button.label.trim() || $t('inputBar.noLabel') }}
                  </span>
                  <span class="quick-btn-editor-sidebar-meta">
                    {{ button.toolbar?.trim() || 'Default' }} · {{ button.group?.trim() || 'General' }}
                  </span>
                </span>
                <div class="quick-btn-editor-sidebar-actions">
                  <button type="button" :disabled="index === 0" :title="$t('inputBar.moveUp')" @click.stop="moveButton(button.id, -1)">▲</button>
                  <button
                    type="button"
                    :disabled="index === sidebarButtons.length - 1"
                    :title="$t('inputBar.moveDown')"
                    @click.stop="moveButton(button.id, 1)"
                  >
                    ▼
                  </button>
                  <button type="button" class="quick-btn-editor-sidebar-delete" :title="$t('common.delete')" @click.stop="deleteButton(button.id)">×</button>
                </div>
              </div>
              <p v-if="editButtons.length === 0" class="quick-btn-editor-empty">
                {{ $t('inputBar.noButtons') }}
              </p>
              <p v-else-if="sidebarButtons.length === 0" class="quick-btn-editor-empty">
                {{ $t('inputBar.noButtonsInFilter') }}
              </p>
            </div>
          </div>

          <div class="quick-btn-editor-content">
            <template v-if="selectedButtonId">
              <div
                v-for="button in editButtons.filter(b => b.id === selectedButtonId)"
                :key="button.id"
                class="quick-btn-editor-detail"
              >
                <div class="quick-btn-editor-field">
                  <label>{{ $t('inputBar.label') }}</label>
                  <input
                    type="text"
                    class="quick-btn-editor-input quick-btn-editor-input--label"
                    :placeholder="$t('inputBar.displayName')"
                    :value="button.label"
                    @input="updateButton(button.id, 'label', inputValue($event))"
                  >
                </div>
                <div class="quick-btn-editor-field quick-btn-editor-field--command">
                  <label>{{ $t('inputBar.commandHint') }}</label>
                  <textarea
                    class="quick-btn-editor-input quick-btn-editor-input--command"
                    :placeholder="$t('inputBar.commandPlaceholder')"
                    :value="button.command"
                    autocapitalize="none"
                    autocorrect="off"
                    spellcheck="false"
                    @input="updateButton(button.id, 'command', inputValue($event))"
                  />
                </div>
                <div class="quick-btn-editor-fields-grid">
                  <div class="quick-btn-editor-field">
                    <label>{{ $t('inputBar.toolbar') }}</label>
                    <input class="quick-btn-editor-input" type="text" :value="button.toolbar || 'Default'" @input="updateButton(button.id, 'toolbar', inputValue($event))">
                  </div>
                  <div class="quick-btn-editor-field">
                    <label>{{ $t('inputBar.group') }}</label>
                    <select
                      class="quick-btn-editor-input"
                      :value="isCustomGroup(button) ? NEW_GROUP_OPTION : (button.group?.trim() || 'General')"
                      @change="handleGroupSelectionChange(button, $event)"
                    >
                      <option v-for="group in editorGroups" :key="group" :value="group">{{ group }}</option>
                      <option :value="NEW_GROUP_OPTION">{{ $t('connect.groupNew') }}</option>
                    </select>
                    <input
                      v-if="isCustomGroup(button)"
                      :ref="setCustomGroupInput"
                      class="quick-btn-editor-input quick-btn-editor-input--group-name"
                      type="text"
                      :value="button.group ?? ''"
                      :placeholder="$t('inputBar.groupNamePlaceholder')"
                      @input="updateButton(button.id, 'group', inputValue($event))"
                    >
                  </div>
                  <div class="quick-btn-editor-field">
                    <label>{{ $t('inputBar.sshHosts') }}</label>
                    <input class="quick-btn-editor-input" type="text" :value="(button.hosts || []).join(', ')" :placeholder="$t('inputBar.allHosts')" @input="updateButton(button.id, 'hosts', parseScopes(inputValue($event)))">
                  </div>
                  <div class="quick-btn-editor-field">
                    <label>{{ $t('inputBar.connectionGroups') }}</label>
                    <input class="quick-btn-editor-input" type="text" :value="(button.sessionGroups || []).join(', ')" :placeholder="$t('inputBar.allBookmarkGroups')" @input="updateButton(button.id, 'sessionGroups', parseScopes(inputValue($event)))">
                  </div>
                  <div class="quick-btn-editor-field">
                    <label>{{ $t('inputBar.sendMode') }}</label>
                    <select class="quick-btn-editor-input" :value="button.sendMode || 'line'" @change="updateButton(button.id, 'sendMode', inputValue($event) === 'raw' ? 'raw' : 'line')">
                      <option value="line">{{ $t('inputBar.sendModeLine') }}</option>
                      <option value="raw">{{ $t('inputBar.sendModeRaw') }}</option>
                    </select>
                  </div>
                </div>
              </div>
            </template>
            <div v-else class="quick-btn-editor-content-empty">
              {{ $t('inputBar.selectButtonPre') }}<strong>{{ $t('inputBar.addLabel') }}</strong>{{ $t('inputBar.selectButtonPost') }}
            </div>
          </div>
        </div>

        <div class="quick-btn-editor-footer">
          <button type="button" class="quick-btn-editor-add" @click="addButton()">{{ $t('inputBar.addLabel') }}</button>
          <span style="flex: 1" />
          <button type="button" class="quick-btn-editor-cancel" @click="closeEditor">{{ $t('common.cancel') }}</button>
          <button type="button" class="quick-btn-editor-save" @click="saveEditor">{{ $t('common.save') }}</button>
        </div>
      </div>
    </div>
  </div>
</template>
