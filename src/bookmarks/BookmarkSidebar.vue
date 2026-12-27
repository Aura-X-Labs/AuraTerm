<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { DEFAULT_SETTINGS, type AppSettings } from "../settings";
import { normalizeReconnectType, type SavedConnection } from "../types";
import { isSerialProtocol } from "../connections/serialTransport";
import {
  buildBookmarkTree,
  filterConnections,
  flattenBookmarkTree,
  moveWithinGroup,
  moveWithinPinned,
  pinnedConnections,
} from "./bookmarks";
import { detectImportFormat, downloadText, shareFileName } from "./bookmarkTransfer";
import { CredentialsLockedError, useBookmarkStore } from "../composables/useBookmarkStore";
import { t } from "../i18n";
import { alertDialog, confirmDialog } from "../dialogs/nativeDialogs";
import BookmarkEditor from "./BookmarkEditor.vue";
import ShareDialog from "./ShareDialog.vue";

const props = withDefaults(defineProps<{
  refreshToken?: number;
  settings?: AppSettings;
  expandGroup?: string;
  /** Explicitly created groups, so empty subfolders travel with a share. */
  bookmarkGroups?: string[];
}>(), {
  settings: () => DEFAULT_SETTINGS,
  expandGroup: undefined,
  bookmarkGroups: () => [],
});

const emit = defineEmits<{
  connect: [connection: SavedConnection];
  /** Open the full bookmark manager page (batch edits, group maintenance). */
  manage: [];
}>();

/* Shared with the manager page: an edit made there shows up here immediately. */
const store = useBookmarkStore();
const { connections, collapsedGroups, groupPaths } = store;

const RECENTLY_USED_LABEL = computed(() => t("bookmarks.recentlyUsed"));
const PINNED_LABEL = computed(() => t("bookmarks.pinned"));

/** Groups in use plus the explicitly created ones, so the editor's group
 *  dropdown offers the same list as the manager page. */
const groupOptions = computed(() => [...new Set([...groupPaths.value, ...props.settings.bookmarkGroups])]
  .sort((left, right) => left.localeCompare(right, undefined, { sensitivity: "base" })));

function buildSubtitle(connection: SavedConnection) {
  if (connection.protocol === "serial") {
    return `${connection.portName ?? "serial"} · ${connection.baudRate ?? 9600} baud`;
  }
  if (connection.protocol === "rfc2217" || connection.protocol === "raw-tcp") {
    return `${connection.protocol}://${connection.host}:${connection.port} · ${connection.baudRate ?? 9600} baud`;
  }
  if (connection.protocol === "telnet") {
    return `telnet://${connection.host}:${connection.port}`;
  }
  return `${connection.user}@${connection.host}:${connection.port}`;
}

function buildIcon(connection: SavedConnection) {
  if (isSerialProtocol(connection.protocol)) {
    return "🔌";
  }
  if (connection.protocol === "telnet") {
    return "🌐";
  }
  return "🖥";
}

/** Session-persistence badge for SSH bookmarks; null when the bookmark does
 *  not restore its remote session (manual/simple), so plain entries stay clean. */
function reconnectBadge(connection: SavedConnection): "tmux" | "screen" | null {
  if (isSerialProtocol(connection.protocol) || connection.protocol === "telnet") {
    return null;
  }
  const type = normalizeReconnectType(connection);
  return type === "tmux" || type === "screen" ? type : null;
}

function reconnectBadgeTitle(badge: "tmux" | "screen") {
  return badge === "tmux" ? t("bookmarks.reconnectTmux") : t("bookmarks.reconnectScreen");
}

function reconnectBadgeLabel(badge: "tmux" | "screen") {
  return badge === "tmux" ? "T" : "S";
}

/** Where the bookmark was right-clicked: moving it reorders that list. The
 *  recent section follows use, so it has no order to change. */
type MenuSection = "tree" | "pinned" | "recent";
const contextMenu = ref<{ x: number; y: number; connection: SavedConnection; section: MenuSection } | null>(null);
/** Group-level right-click: export or share the whole subtree. */
const folderMenu = ref<{ x: number; y: number; path: string } | null>(null);
const shareTarget = ref<string | null>(null);
const editingConnection = ref<SavedConnection | null>(null);
const contextMenuRef = ref<HTMLDivElement | null>(null);
const searchQuery = ref("");
const importFileInput = ref<HTMLInputElement | null>(null);
const importMessage = ref("");

watch(() => props.refreshToken, () => {
  void store.refresh(props.expandGroup);
}, { immediate: true });

watch(folderMenu, (value, _previous, onCleanup) => {
  if (!value) {
    return;
  }
  const dismiss = () => { folderMenu.value = null; };
  document.addEventListener("mousedown", dismiss);
  onCleanup(() => document.removeEventListener("mousedown", dismiss));
});

watch(contextMenu, (value, _previous, onCleanup) => {
  if (!value) {
    return;
  }

  const handleClickOutside = (event: MouseEvent) => {
    if (contextMenuRef.value && !contextMenuRef.value.contains(event.target as Node)) {
      contextMenu.value = null;
    }
  };

  document.addEventListener("mousedown", handleClickOutside);
  onCleanup(() => {
    document.removeEventListener("mousedown", handleClickOutside);
  });
});

const filteredConnections = computed(() => filterConnections(connections.value, searchQuery.value));

const pinned = computed(() => pinnedConnections(connections.value));

/* Pinned bookmarks already sit at the top; repeating them here would only
 * push other recent ones out of the five slots. */
const recentlyUsed = computed(() => [...connections.value]
    .filter(c => c.lastUsed && !c.pinned)
    .sort((a, b) => (b.lastUsed || 0) - (a.lastUsed || 0))
    .slice(0, 5));

/** The shortcut sections above the tree. Hidden while searching, where the
 *  tree alone answers the query. */
const shortcutSections = computed(() => (searchQuery.value.trim() ? [] : [
  // Folding state shares one set with group paths. A normalized group path
  // never starts with "/", so these keys cannot collide with a group the user
  // named "Pinned", and they survive a change of UI language.
  { key: "pinned" as const, foldKey: "/pinned", label: PINNED_LABEL.value, items: pinned.value },
  { key: "recent" as const, foldKey: "/recent", label: RECENTLY_USED_LABEL.value, items: recentlyUsed.value },
].filter((section) => section.items.length > 0)));

const bookmarkRows = computed(() => flattenBookmarkTree(
  buildBookmarkTree(filteredConnections.value),
  collapsedGroups.value,
));

async function handleDoubleClick(connection: SavedConnection) {
  await store.touch(connection.id);
  emit("connect", connection);
}

function handleContextMenu(event: MouseEvent, connection: SavedConnection, section: MenuSection) {
  event.preventDefault();
  contextMenu.value = { x: event.clientX, y: event.clientY, connection, section };
}

/** The list's order after the move, or null at that end of it. */
function movedOrder(connection: SavedConnection, section: MenuSection, direction: -1 | 1) {
  return section === "pinned"
    ? moveWithinPinned(connections.value, connection.id, direction)
    : moveWithinGroup(connections.value, connection.id, direction);
}

/** The open menu's move targets, worked out once per menu rather than per render. */
const menuMoves = computed(() => {
  const menu = contextMenu.value;
  if (!menu || menu.section === "recent") {
    return { up: null, down: null };
  }
  return {
    up: movedOrder(menu.connection, menu.section, -1),
    down: movedOrder(menu.connection, menu.section, 1),
  };
});

async function moveConnection(direction: -1 | 1) {
  const menu = contextMenu.value;
  const ids = direction < 0 ? menuMoves.value.up : menuMoves.value.down;
  contextMenu.value = null;
  if (!menu || !ids) {
    return;
  }
  try {
    await store.reorder(ids, menu.section === "pinned");
  } catch (error) {
    console.error("Failed to reorder connections", error);
    await reportFailure("bookmarks.saveFailed", error);
  }
}

/** Report a failure, naming the master-password lock when that is the cause. */
async function reportFailure(messageKey: string, error: unknown) {
  if (error instanceof CredentialsLockedError) {
    await alertDialog(t("bookmarkManager.lockedBlocked"), "warning");
    return;
  }
  await alertDialog(t(messageKey, { error: String(error) }), "error");
}

async function handleDelete(connection: SavedConnection) {
  contextMenu.value = null;
  if (!await confirmDialog(t("bookmarkManager.confirmDeleteOne", { name: connection.name }))) {
    return;
  }
  try {
    await store.remove(connection.id);
  } catch (error) {
    console.error("Failed to delete connection", error);
    await reportFailure("bookmarkManager.deleteFailed", error);
  }
}

async function togglePinned(connection: SavedConnection) {
  contextMenu.value = null;
  try {
    await store.setPinned(connection.id, !connection.pinned);
  } catch (error) {
    console.error("Failed to pin connection", error);
    await reportFailure("bookmarks.saveFailed", error);
  }
}

function openEditDialog(connection: SavedConnection) {
  editingConnection.value = connection;
  contextMenu.value = null;
}

function closeEditDialog() {
  editingConnection.value = null;
}

async function handleSaveConnection(normalized: SavedConnection) {
  try {
    await store.save(normalized);
    closeEditDialog();
  } catch (error) {
    console.error("Failed to save connection", error);
    // window.alert is a silent no-op in the macOS WebView — use the plugin dialog.
    await reportFailure("bookmarks.saveFailed", error);
  }
}

function handleFolderContextMenu(event: MouseEvent, path: string) {
  event.preventDefault();
  contextMenu.value = null;
  folderMenu.value = { x: event.clientX, y: event.clientY, path };
}

/** Write the group out as a share bundle the user can send as a file. */
async function exportFolder(path: string) {
  folderMenu.value = null;
  try {
    const content = await store.exportGroup(path, props.bookmarkGroups);
    downloadText(shareFileName(path), content);
    importMessage.value = t("bookmarkManager.groupExported", { group: path });
  } catch (error) {
    importMessage.value = t("bookmarkManager.exportFailed", { error: String(error) });
  }
}

function shareFolder(path: string) {
  folderMenu.value = null;
  shareTarget.value = path;
}

async function handleImportFile(event: Event) {
  const input = event.target as HTMLInputElement;
  const file = input.files?.[0];
  input.value = "";
  if (!file) return;
  importMessage.value = t("bookmarks.importing");
  try {
    const content = await file.text();
    const imported = await store.importWithPreview(detectImportFormat(file.name, content), content);
    if (!imported) {
      importMessage.value = "";
      return;
    }
    const { result } = imported;
    importMessage.value = t("bookmarks.importResult", {
      imported: result.imported,
      updated: result.updated,
      skipped: result.skipped,
    }) + (result.warnings.length ? `. ${result.warnings.join(" ")}` : "");
  } catch (error) {
    importMessage.value = t("bookmarks.importFailed", { error: String(error) });
  }
}
</script>

<template>
  <div class="bookmark-sidebar">
    <div class="bookmark-sidebar-header">
      <span class="bookmark-sidebar-title">{{ $t('bookmarks.quickConnect') }}</span>
      <div class="bookmark-header-actions">
        <input ref="importFileInput" type="file" accept=".reg,.conf,.config,text/plain" hidden @change="handleImportFile">
        <button class="bookmark-refresh-btn" :title="$t('bookmarks.importTitle')" @click="importFileInput?.click()">{{ $t('bookmarks.import') }}</button>
        <button class="bookmark-refresh-btn" :title="$t('menu.bookmarkManager')" @click="emit('manage')">⚙</button>
        <button class="bookmark-refresh-btn" :title="$t('bookmarks.refreshList')" @click="store.refresh()">↻</button>
      </div>
    </div>

    <div v-if="importMessage" class="bookmark-import-message" @click="importMessage = ''">{{ importMessage }}</div>

    <div class="bookmark-search-container">
      <input
        v-model="searchQuery"
        type="text"
        class="bookmark-search-input"
        :placeholder="$t('bookmarks.searchPlaceholder')"
        autocapitalize="none"
        autocorrect="off"
        spellcheck="false"
      >
      <button v-if="searchQuery" class="bookmark-search-clear" @click="searchQuery = ''">×</button>
    </div>

    <div v-if="connections.length === 0" class="bookmark-empty">
      {{ $t('bookmarks.emptyTitle') }}
      <br>
      <br>
      {{ $t('bookmarks.emptyHint') }}
    </div>

    <div v-else-if="filteredConnections.length === 0" class="bookmark-empty">
      {{ $t('bookmarks.noMatch') }}
    </div>

    <div v-else class="bookmark-list">
      <div
        v-for="section in shortcutSections"
        :key="section.key"
        class="bookmark-group"
        :class="[`bookmark-group--${section.key}`, { collapsed: store.isGroupCollapsed(section.foldKey) }]"
      >
        <div class="bookmark-group-header" @click="store.toggleGroup(section.foldKey)">
          <div class="bookmark-group-header-left">
            <span class="bookmark-group-arrow">›</span>
            <span class="bookmark-group-name">{{ section.label }}</span>
          </div>
          <span class="bookmark-group-count">{{ section.items.length }}</span>
        </div>
        <ul v-if="!store.isGroupCollapsed(section.foldKey)" class="bookmark-group-list">
          <li
            v-for="connection in section.items"
            :key="connection.id"
            class="bookmark-item"
            :title="`${buildSubtitle(connection)}\n${$t('bookmarks.doubleClickToConnect')}`"
            @dblclick="handleDoubleClick(connection)"
            @contextmenu="handleContextMenu($event, connection, section.key)"
          >
            <span class="bookmark-icon">{{ buildIcon(connection) }}</span>
            <div class="bookmark-info">
              <div class="bookmark-name-row">
                <span class="bookmark-name">{{ connection.name }}</span>
                <span
                  v-if="reconnectBadge(connection)"
                  class="bookmark-badge"
                  :title="reconnectBadgeTitle(reconnectBadge(connection)!)"
                >{{ reconnectBadgeLabel(reconnectBadge(connection)!) }}</span>
              </div>
              <span class="bookmark-host">{{ buildSubtitle(connection) }}</span>
            </div>
          </li>
        </ul>
      </div>

      <template v-for="row in bookmarkRows" :key="row.key">
        <div
          v-if="row.kind === 'folder'"
          class="bookmark-group-header bookmark-tree-folder"
          :class="{ collapsed: store.isGroupCollapsed(row.folder.path) }"
          :style="{ paddingLeft: `${8 + row.depth * 14}px` }"
          @click="store.toggleGroup(row.folder.path)"
          @contextmenu="handleFolderContextMenu($event, row.folder.path)"
        >
          <div class="bookmark-group-header-left">
            <span class="bookmark-group-arrow">›</span>
            <span class="bookmark-group-name">{{ row.folder.name }}</span>
          </div>
          <span class="bookmark-group-count">{{ row.folder.count }}</span>
        </div>
        <div
          v-else
          class="bookmark-item"
          :style="{ paddingLeft: `${16 + row.depth * 14}px` }"
          :title="`${buildSubtitle(row.connection)}\n${$t('bookmarks.doubleClickToConnect')}`"
          @dblclick="handleDoubleClick(row.connection)"
          @contextmenu="handleContextMenu($event, row.connection, 'tree')"
        >
          <span class="bookmark-icon">{{ buildIcon(row.connection) }}</span>
          <div class="bookmark-info">
            <div class="bookmark-name-row">
              <span class="bookmark-name">{{ row.connection.name }}</span>
              <span v-if="row.connection.pinned" class="bookmark-pin-mark" :title="$t('bookmarks.pinned')">📌</span>
              <span
                v-if="reconnectBadge(row.connection)"
                class="bookmark-badge"
                :title="reconnectBadgeTitle(reconnectBadge(row.connection)!)"
              >{{ reconnectBadgeLabel(reconnectBadge(row.connection)!) }}</span>
            </div>
            <span class="bookmark-host">{{ buildSubtitle(row.connection) }}</span>
          </div>
        </div>
      </template>
    </div>

    <ShareDialog
      v-if="shareTarget"
      :root="shareTarget"
      :bookmark-groups="props.bookmarkGroups"
      @close="shareTarget = null"
    />

    <div
      v-if="folderMenu"
      class="bookmark-context-menu"
      :style="{ top: `${folderMenu.y}px`, left: `${folderMenu.x}px` }"
    >
      <button class="bookmark-context-item" @click="exportFolder(folderMenu.path)">⤓ {{ $t('bookmarkManager.shareGroup') }}</button>
      <button class="bookmark-context-item" @click="shareFolder(folderMenu.path)">🔗 {{ $t('bookmarkShare.shareGroup') }}</button>
    </div>

    <div
      v-if="contextMenu"
      ref="contextMenuRef"
      class="bookmark-context-menu"
      :style="{ top: `${contextMenu.y}px`, left: `${contextMenu.x}px` }"
    >
      <button class="bookmark-context-item bookmark-context-item--pin" @click="togglePinned(contextMenu.connection)">
        📌 {{ contextMenu.connection.pinned ? $t('bookmarks.unpin') : $t('bookmarks.pin') }}
      </button>
      <template v-if="contextMenu.section !== 'recent' && !searchQuery.trim()">
        <button
          class="bookmark-context-item bookmark-context-item--up"
          :disabled="!menuMoves.up"
          @click="moveConnection(-1)"
        >⬆ {{ $t('bookmarks.moveUp') }}</button>
        <button
          class="bookmark-context-item bookmark-context-item--down"
          :disabled="!menuMoves.down"
          @click="moveConnection(1)"
        >⬇ {{ $t('bookmarks.moveDown') }}</button>
      </template>
      <button class="bookmark-context-item" @click="openEditDialog(contextMenu.connection)">✏️ {{ $t('common.edit') }}</button>
      <button class="bookmark-context-item" @click="contextMenu = null; emit('manage')">🗂 {{ $t('menu.bookmarkManager') }}</button>
      <button class="bookmark-context-item danger" @click="handleDelete(contextMenu.connection)">🗑 {{ $t('common.delete') }}</button>
    </div>

    <BookmarkEditor
      v-if="editingConnection"
      :connection="editingConnection"
      :settings="props.settings"
      :groups="groupOptions"
      @save="handleSaveConnection"
      @cancel="closeEditDialog"
    />
  </div>
</template>

<style>
.bookmark-sidebar {
  width: 260px;
  background: var(--app-sidebar-bg);
  border-right: 1px solid var(--app-border);
  display: flex;
  flex-direction: column;
  flex-shrink: 0;
  user-select: none;
}

.bookmark-sidebar-header {
  padding: 12px 16px;
  display: flex;
  justify-content: space-between;
  align-items: center;
}

.bookmark-sidebar-title {
  font-size: 0.85rem;
  font-weight: 600;
  color: var(--app-text-secondary);
  text-transform: uppercase;
  letter-spacing: 0.5px;
}

.bookmark-refresh-btn {
  background: none;
  border: none;
  color: var(--app-text-muted);
  cursor: pointer;
  font-size: 1.1rem;
  padding: 4px;
  border-radius: 4px;
  line-height: 1;
}

.bookmark-refresh-btn:hover {
  background: var(--app-hover);
  color: var(--app-text);
}

.bookmark-search-container {
  padding: 6px 12px 12px 12px;
  position: relative;
  border-bottom: 1px solid var(--app-border);
}

.bookmark-search-input {
  width: 100%;
  box-sizing: border-box;
  background: var(--app-input-bg);
  border: 1px solid var(--app-border);
  border-radius: 4px;
  padding: 4px 24px 4px 8px;
  color: var(--app-text-secondary);
  font-size: 0.8rem;
  outline: none;
}

.bookmark-search-input:focus {
  border-color: var(--app-border-accent);
}

.bookmark-search-clear {
  position: absolute;
  right: 18px;
  top: 4px;
  background: none;
  border: none;
  color: var(--app-text-muted);
  cursor: pointer;
  font-size: 1rem;
  padding: 0;
  line-height: 1;
}

.bookmark-search-clear:hover {
  color: var(--app-text);
}

.bookmark-empty {
  padding: 40px 20px;
  text-align: center;
  color: var(--app-text-dim);
  font-size: 0.85rem;
  line-height: 1.6;
}

.bookmark-list {
  flex: 1;
  overflow-y: auto;
  padding: 8px 0;
}

.bookmark-group {
  margin-bottom: 12px;
}

.bookmark-group-header {
  padding: 4px 12px 4px 8px;
  display: flex;
  justify-content: space-between;
  align-items: center;
  background: var(--app-surface-2);
  margin-bottom: 4px;
  cursor: pointer;
}

.bookmark-group-header:hover {
  background: var(--app-hover);
}

.bookmark-group-header-left {
  display: flex;
  align-items: center;
  gap: 4px;
}

.bookmark-group-arrow {
  font-size: 1.1rem;
  color: var(--app-text-dim);
  transition: transform 0.2s;
  width: 16px;
  text-align: center;
  display: inline-block;
  transform: rotate(90deg);
}

.bookmark-group.collapsed .bookmark-group-arrow {
  transform: rotate(0deg);
}

.bookmark-group-name {
  font-size: 0.75rem;
  font-weight: 600;
  color: var(--app-text-muted);
}

.bookmark-group[data-group="Recently Used"] .bookmark-group-header {
  border-top: 1px solid var(--app-border);
}

.bookmark-group[data-group="Recently Used"] .bookmark-group-name {
  color: var(--app-accent);
  font-style: italic;
}

.bookmark-group-count {
  font-size: 0.7rem;
  color: var(--app-text-muted);
  background: var(--app-surface-3);
  padding: 1px 6px;
  border-radius: 10px;
}

.bookmark-group-list {
  list-style: none;
  padding: 0;
  margin: 0;
}

.bookmark-item {
  padding: 8px 16px;
  display: flex;
  align-items: center;
  gap: 12px;
  cursor: pointer;
  transition: background 0.1s;
}

.bookmark-item:hover {
  background: var(--app-hover-soft);
}

.bookmark-icon {
  font-size: 1.2rem;
  opacity: 0.8;
}

.bookmark-info {
  display: flex;
  flex-direction: column;
  min-width: 0;
}

.bookmark-name-row {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.bookmark-name {
  font-size: 0.9rem;
  color: var(--app-text-secondary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.bookmark-badge {
  flex-shrink: 0;
  font-size: 0.62rem;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  color: var(--app-accent);
  border: 1px solid var(--app-border-accent);
  padding: 0 4px;
  border-radius: 3px;
  line-height: 1.5;
}

.bookmark-pin-mark {
  flex-shrink: 0;
  font-size: 0.65rem;
  opacity: 0.7;
}

.bookmark-host {
  font-size: 0.75rem;
  color: var(--app-text-dim);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.bookmark-context-menu {
  position: fixed;
  background: var(--app-menu-bg);
  border: 1px solid var(--app-border);
  box-shadow: 0 4px 12px var(--app-shadow);
  border-radius: 4px;
  padding: 4px;
  z-index: 1000;
  min-width: 120px;
}

.bookmark-context-item {
  display: block;
  width: 100%;
  padding: 6px 12px;
  text-align: left;
  background: none;
  border: none;
  color: var(--app-text-secondary);
  font-size: 0.85rem;
  cursor: pointer;
  border-radius: 2px;
}

.bookmark-context-item:hover:not(:disabled) {
  background: var(--app-accent);
  color: var(--app-accent-contrast);
}

.bookmark-context-item:disabled {
  opacity: 0.4;
  cursor: default;
}

.bookmark-context-item.danger:hover {
  background: var(--app-danger);
}
</style>
