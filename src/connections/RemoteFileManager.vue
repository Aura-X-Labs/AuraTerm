<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { defaultFilesDir } from "../distribution";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import { t } from "../i18n";
import { confirmDialog } from "../dialogs/nativeDialogs";
import { promptText } from "../dialogs/promptDialog";
import type { RemoteDirectoryListing, RemoteFileEntry, RemoteTransferMode, RemoteTransferProgress, SshConfig } from "../types";
import "./RemoteFileManager.css";

const props = defineProps<{
  sessionId: string;
  sshConfig: SshConfig;
}>();

const emit = defineEmits<{
  close: [];
}>();

const entries = ref<RemoteFileEntry[]>([]);
const currentPath = ref("");
const parentPath = ref<string | null>(null);
const selectedPath = ref<string | null>(null);
const transferMode = ref<RemoteTransferMode>("sftp");
// Resume assumes the existing file is a prefix of the selected file, so keep it opt-in.
const resumeTransfers = ref(false);
const downloadDirectory = ref(`${defaultFilesDir}/downloads`);
const loading = ref(false);
const busy = ref(false);
const errorMessage = ref("");
const statusMessage = ref("");
const fileListRef = ref<HTMLElement | null>(null);
const transfer = ref<RemoteTransferProgress | null>(null);
// The transfer the Cancel button stops; also filters progress events.
const activeTransferId = ref<string | null>(null);
type UploadQueueItem = { id: string; name: string; status: "waiting" | "active" | "completed" | "failed" | "cancelled" };
const uploadQueue = ref<UploadQueueItem[]>([]);
const draggingFiles = ref(false);
const editorPath = ref<string | null>(null);
const editorName = ref("");
const editorContent = ref("");
const editorOriginal = ref("");
const editorLoading = ref(false);
const editorSaving = ref(false);
const cleanupFns: UnlistenFn[] = [];

// Directories with thousands of entries render in pages: the first page right
// away, the next one whenever the list is scrolled near its end.
const ENTRY_RENDER_PAGE = 200;
const entryRenderLimit = ref(ENTRY_RENDER_PAGE);
const visibleEntries = computed(() => entries.value.slice(0, entryRenderLimit.value));

const selectedEntry = computed(() => (
  entries.value.find((entry: RemoteFileEntry) => entry.path === selectedPath.value) ?? null
));
const editorDirty = computed(() => editorContent.value !== editorOriginal.value);

const breadcrumbs = computed(() => {
  if (!currentPath.value) {
    return [] as Array<{ label: string; path: string }>;
  }

  if (currentPath.value === "/") {
    return [{ label: "/", path: "/" }];
  }

  const parts = currentPath.value.split("/").filter(Boolean);
  const segments: Array<{ label: string; path: string }> = [{ label: "/", path: "/" }];
  let accumulated = "";
  for (const part of parts) {
    accumulated += `/${part}`;
    segments.push({ label: part, path: accumulated });
  }
  return segments;
});

const transferPercent = computed(() => {
  if (!transfer.value?.totalBytes || transfer.value.totalBytes <= 0) {
    return null;
  }

  const ratio = transfer.value.transferredBytes / transfer.value.totalBytes;
  return Math.max(0, Math.min(100, Math.round(ratio * 100)));
});

const transferBarWidth = computed(() => {
  if (!transfer.value) {
    return 0;
  }
  if (transfer.value.status === "completed") {
    return 100;
  }
  if (transferPercent.value !== null) {
    return Math.max(6, transferPercent.value);
  }
  return 12;
});

const transferActive = computed(() => (
  transfer.value !== null
  && activeTransferId.value !== null
  && (transfer.value.status === "started" || transfer.value.status === "progress")
));

const transferSummary = computed(() => {
  if (!transfer.value) {
    return "";
  }

  switch (transfer.value.status) {
    case "cancelled":
      return transfer.value.direction === "upload" ? t("remoteFiles.transferUploadCancelled") : t("remoteFiles.transferDownloadCancelled");
    case "completed":
      return transfer.value.direction === "upload" ? t("remoteFiles.transferUploadCompleted") : t("remoteFiles.transferDownloadCompleted");
    case "failed":
      return transfer.value.direction === "upload" ? t("remoteFiles.transferUploadFailed") : t("remoteFiles.transferDownloadFailed");
    default:
      return transfer.value.direction === "upload" ? t("remoteFiles.uploading") : t("remoteFiles.downloading");
  }
});

const transferSourceLabel = computed(() => {
  if (!transfer.value) {
    return "";
  }
  return transfer.value.direction === "upload" ? t("remoteFiles.localFile") : t("remoteFiles.remoteFile");
});

const transferSourcePath = computed(() => {
  if (!transfer.value) {
    return "";
  }
  if (transfer.value.direction === "upload") {
    return transfer.value.localPath || transfer.value.fileName;
  }
  return transfer.value.remotePath;
});

const transferDestinationLabel = computed(() => {
  if (!transfer.value) {
    return "";
  }
  return transfer.value.direction === "upload" ? t("remoteFiles.remoteDestination") : t("remoteFiles.localDestination");
});

const transferDestinationPath = computed(() => {
  if (!transfer.value) {
    return "";
  }
  if (transfer.value.direction === "upload") {
    return transfer.value.remotePath;
  }
  return transfer.value.localPath || downloadDirectory.value;
});

const transferProgressLabel = computed(() => {
  if (!transfer.value) {
    return "";
  }
  if (transferPercent.value !== null) {
    return `${transferPercent.value}%`;
  }
  return formatSize(transfer.value.transferredBytes);
});

const transferBytesLabel = computed(() => {
  if (!transfer.value) {
    return "";
  }
  if (transfer.value.totalBytes === 0) {
    return "0 B / 0 B";
  }
  if (!transfer.value.totalBytes || transfer.value.totalBytes < 0) {
    return formatSize(transfer.value.transferredBytes);
  }
  return `${formatSize(transfer.value.transferredBytes)} / ${formatSize(transfer.value.totalBytes)}`;
});

function formatSize(size: number) {
  if (!Number.isFinite(size) || size < 1024) {
    return `${size || 0} B`;
  }

  const units = ["KB", "MB", "GB", "TB"];
  let value = size;
  let unitIndex = -1;
  while (value >= 1024 && unitIndex < units.length - 1) {
    value /= 1024;
    unitIndex += 1;
  }

  return `${value.toFixed(value >= 10 ? 0 : 1)} ${units[unitIndex]}`;
}

function formatDate(timestamp?: number | null) {
  if (!timestamp) {
    return "-";
  }
  return new Date(timestamp * 1000).toLocaleString();
}

function describeError(error: unknown) {
  const message = String(error);
  if (message.toLowerCase().includes("not ready")) {
    return t("remoteFiles.sessionNotReady");
  }
  return message;
}

function setError(error: unknown) {
  errorMessage.value = describeError(error);
  statusMessage.value = "";
}

function setStatus(message: string) {
  statusMessage.value = message;
  errorMessage.value = "";
}

function joinRemotePath(base: string, name: string) {
  const cleanName = name.replace(/^\/+|\/+$/g, "");
  if (!base) {
    return cleanName;
  }
  if (base === "/") {
    return `/${cleanName}`;
  }
  return `${base.replace(/\/+$/, "")}/${cleanName}`;
}

/** The backend's error text for a transfer stopped by `ssh_cancel_transfer`. */
const TRANSFER_CANCELLED = "Transfer cancelled";

function isCancelled(error: unknown) {
  return String(error).includes(TRANSFER_CANCELLED);
}

function markTransferEnded(error: unknown) {
  if (!transfer.value) {
    return;
  }

  transfer.value = {
    ...transfer.value,
    status: isCancelled(error) ? "cancelled" : "failed",
    message: describeError(error),
  };
}

async function cancelTransfer() {
  const transferId = activeTransferId.value;
  if (!transferId) {
    return;
  }
  try {
    await invoke("ssh_cancel_transfer", { transferId });
  } catch (error) {
    setError(error);
  }
}

function baseName(path: string) {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

function resetTransferState() {
  transfer.value = null;
}

async function loadDirectory(path?: string | null) {
  loading.value = true;
  errorMessage.value = "";

  try {
    const listing = await invoke<RemoteDirectoryListing>("ssh_list_remote_dir", {
      id: props.sessionId,
      path: path ?? null,
    });
    currentPath.value = listing.path;
    parentPath.value = listing.parent ?? null;
    entries.value = listing.entries;
    entryRenderLimit.value = ENTRY_RENDER_PAGE;
    if (!entries.value.some((entry: RemoteFileEntry) => entry.path === selectedPath.value)) {
      selectedPath.value = null;
    }
  } catch (error) {
    entries.value = [];
    setError(error);
  } finally {
    loading.value = false;
  }
}

function handleFileListScroll() {
  const element = fileListRef.value;
  if (!element || entryRenderLimit.value >= entries.value.length) {
    return;
  }
  if (element.scrollTop + element.clientHeight >= element.scrollHeight - 400) {
    entryRenderLimit.value += ENTRY_RENDER_PAGE;
  }
}

function selectEntry(entry: RemoteFileEntry) {
  selectedPath.value = selectedPath.value === entry.path ? null : entry.path;
}

function openEntry(entry: RemoteFileEntry) {
  if (busy.value) {
    return;
  }
  if (entry.isDir) {
    void loadDirectory(entry.path);
  } else {
    void openRemoteEditor(entry);
  }
}

async function triggerUpload() {
  // A native picker hands back paths, so the backend streams each file from
  // disk instead of the webview reading it into memory.
  let picked: string | string[] | null;
  try {
    picked = await openFileDialog({ multiple: true, directory: false });
  } catch (error) {
    setError(error);
    return;
  }
  const paths = picked === null ? [] : Array.isArray(picked) ? picked : [picked];
  await uploadPaths(paths);
}

async function uploadPaths(paths: string[]) {
  if (paths.length === 0 || busy.value) {
    return;
  }

  const queued: UploadQueueItem[] = paths.map((path) => ({
    id: crypto.randomUUID(),
    name: baseName(path),
    status: "waiting",
  }));
  uploadQueue.value = [...uploadQueue.value.filter((item) => item.status === "active"), ...queued];
  statusMessage.value = "";
  errorMessage.value = "";
  busy.value = true;
  try {
    for (let index = 0; index < paths.length; index += 1) {
      const path = paths[index];
      const queueItem = queued[index];
      const transferId = crypto.randomUUID();
      activeTransferId.value = transferId;
      uploadQueue.value = uploadQueue.value.map((item) => (
        item.id === queueItem.id ? { ...item, status: "active" } : item
      ));
      transfer.value = {
        id: props.sessionId,
        transferId,
        direction: "upload",
        status: "started",
        mode: transferMode.value,
        fileName: queueItem.name,
        remotePath: joinRemotePath(currentPath.value || ".", queueItem.name),
        localPath: path,
        transferredBytes: 0,
        totalBytes: null,
        message: null,
      };

      await invoke("ssh_upload_file", {
        id: props.sessionId,
        remoteDir: currentPath.value || ".",
        localPath: path,
        transferId,
        mode: transferMode.value,
        resume: transferMode.value === "sftp" && resumeTransfers.value,
      });
      uploadQueue.value = uploadQueue.value.map((item) => (
        item.id === queueItem.id ? { ...item, status: "completed" } : item
      ));
    }
    setStatus(t("remoteFiles.uploaded", { count: paths.length, path: currentPath.value || "." }));
    await loadDirectory(currentPath.value);
  } catch (error) {
    const cancelled = isCancelled(error);
    // A cancel stops the rest of the queue too; a failure leaves it unsent.
    uploadQueue.value = uploadQueue.value.map((item) => {
      if (!queued.some((entry) => entry.id === item.id)) return item;
      if (item.status === "active") return { ...item, status: cancelled ? "cancelled" : "failed" };
      if (item.status === "waiting") return { ...item, status: "cancelled" };
      return item;
    });
    markTransferEnded(error);
    if (cancelled) {
      setStatus(t("remoteFiles.transferUploadCancelled"));
    } else {
      setError(error);
    }
    await loadDirectory(currentPath.value);
  } finally {
    activeTransferId.value = null;
    busy.value = false;
  }
}

/** Whether a native drag-and-drop position is over the file list. */
function isOverFileList(position: { x: number; y: number }) {
  const element = fileListRef.value;
  if (!element) {
    return false;
  }
  const rect = element.getBoundingClientRect();
  const scale = window.devicePixelRatio || 1;
  const x = position.x / scale;
  const y = position.y / scale;
  return x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom;
}

async function openRemoteEditor(entry: RemoteFileEntry) {
  if (entry.size > 2 * 1024 * 1024) {
    setError("Remote quick edit supports files up to 2 MiB.");
    return;
  }
  editorLoading.value = true;
  errorMessage.value = "";
  editorPath.value = entry.path;
  editorName.value = entry.name;
  try {
    const content = await invoke<string>("ssh_read_remote_text_file", {
      id: props.sessionId,
      path: entry.path,
    });
    editorContent.value = content;
    editorOriginal.value = content;
  } catch (error) {
    editorPath.value = null;
    editorName.value = "";
    setError(error);
  } finally {
    editorLoading.value = false;
  }
}

async function saveRemoteEditor() {
  if (!editorPath.value || editorSaving.value) return;
  editorSaving.value = true;
  try {
    await invoke("ssh_write_remote_text_file", {
      id: props.sessionId,
      path: editorPath.value,
      content: editorContent.value,
    });
    editorOriginal.value = editorContent.value;
    setStatus(t("remoteFiles.saved", { name: editorName.value }));
    await loadDirectory(currentPath.value);
  } catch (error) {
    setError(error);
  } finally {
    editorSaving.value = false;
  }
}

async function closeRemoteEditor() {
  if (editorDirty.value && !(await confirmDialog(t("remoteFiles.confirmDiscardChanges")))) return;
  editorPath.value = null;
  editorName.value = "";
  editorContent.value = "";
  editorOriginal.value = "";
}

async function closeManager() {
  if (editorDirty.value && !(await confirmDialog(t("remoteFiles.confirmCloseDiscard")))) return;
  emit("close");
}

function handleEditorKeydown(event: KeyboardEvent) {
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s") {
    event.preventDefault();
    void saveRemoteEditor();
  }
}

async function downloadSelected() {
  if (!selectedEntry.value || selectedEntry.value.isDir) {
    return;
  }

  statusMessage.value = "";
  errorMessage.value = "";
  busy.value = true;
  const transferId = crypto.randomUUID();
  activeTransferId.value = transferId;
  try {
    transfer.value = {
      id: props.sessionId,
      transferId,
      direction: "download",
      status: "started",
      mode: transferMode.value,
      fileName: selectedEntry.value.name,
      remotePath: selectedEntry.value.path,
      localPath: downloadDirectory.value,
      transferredBytes: 0,
      totalBytes: selectedEntry.value.size,
      message: null,
    };

    const localPath = await invoke<string>("ssh_download_file", {
      id: props.sessionId,
      remotePath: selectedEntry.value.path,
      localDir: downloadDirectory.value || null,
      expectedSize: selectedEntry.value.size,
      transferId,
      mode: transferMode.value,
      resume: transferMode.value === "sftp" && resumeTransfers.value,
    });
    setStatus(t("remoteFiles.downloaded", { path: localPath }));
  } catch (error) {
    markTransferEnded(error);
    if (isCancelled(error)) {
      setStatus(t("remoteFiles.transferDownloadCancelled"));
    } else {
      setError(error);
    }
  } finally {
    activeTransferId.value = null;
    busy.value = false;
  }
}

async function deleteSelected() {
  if (!selectedEntry.value) {
    return;
  }

  const label = selectedEntry.value.isDir ? t("remoteFiles.labelFolder") : t("remoteFiles.labelFile");
  if (!(await confirmDialog(t("remoteFiles.confirmDelete", { label, name: selectedEntry.value.name })))) {
    return;
  }

  busy.value = true;
  try {
    await invoke("ssh_remove_remote_entry", {
      id: props.sessionId,
      path: selectedEntry.value.path,
      isDir: selectedEntry.value.isDir,
    });
    setStatus(t("remoteFiles.deleted", { name: selectedEntry.value.name }));
    selectedPath.value = null;
    await loadDirectory(currentPath.value);
  } catch (error) {
    setError(error);
  } finally {
    busy.value = false;
  }
}

async function createFolder() {
  const name = await promptText(t("remoteFiles.newFolderPrompt"), t("remoteFiles.newFolderDefault"));
  if (!name) {
    return;
  }

  busy.value = true;
  try {
    await invoke("ssh_create_remote_dir", {
      id: props.sessionId,
      parentPath: currentPath.value || ".",
      name,
    });
    setStatus(t("remoteFiles.createdFolder", { name }));
    await loadDirectory(currentPath.value);
  } catch (error) {
    setError(error);
  } finally {
    busy.value = false;
  }
}

watch(() => props.sessionId, () => {
  selectedPath.value = null;
  currentPath.value = "";
  parentPath.value = null;
  entries.value = [];
  errorMessage.value = "";
  statusMessage.value = "";
  resetTransferState();
  editorPath.value = null;
  editorContent.value = "";
  editorOriginal.value = "";
  void loadDirectory();
});

onMounted(async () => {
  try {
    cleanupFns.push(await listen<RemoteTransferProgress>("ssh-transfer-progress", (event: { payload: RemoteTransferProgress }) => {
      if (event.payload.id !== props.sessionId) {
        return;
      }
      if (event.payload.transferId && event.payload.transferId !== activeTransferId.value) {
        return;
      }
      transfer.value = {
        ...event.payload,
        message: event.payload.message ?? null,
      };
    }));
  } catch (error) {
    console.error("Failed to setup SSH transfer progress listener:", error);
  }

  try {
    // Native drops: the window's drag-and-drop handler sees file paths (the
    // HTML drop event only offers in-memory File objects, if anything).
    cleanupFns.push(await getCurrentWebview().onDragDropEvent((event) => {
      const payload = event.payload;
      if (payload.type === "leave") {
        draggingFiles.value = false;
        return;
      }
      const inside = !editorPath.value && isOverFileList(payload.position);
      if (payload.type === "drop") {
        draggingFiles.value = false;
        if (inside) {
          void uploadPaths(payload.paths);
        }
        return;
      }
      draggingFiles.value = inside && !busy.value;
    }));
  } catch (error) {
    console.error("Failed to setup file drop listener:", error);
  }

  void loadDirectory();
});

onBeforeUnmount(() => {
  while (cleanupFns.length > 0) {
    const cleanup = cleanupFns.pop();
    cleanup?.();
  }
});
</script>

<template>
  <aside class="remote-file-manager">
    <div class="remote-file-manager-header">
      <div>
        <div class="remote-file-manager-title">{{ $t('remoteFiles.title') }}</div>
        <div class="remote-file-manager-subtitle">{{ sshConfig.user }}@{{ sshConfig.host }}:{{ sshConfig.port }}</div>
      </div>
      <button class="remote-file-manager-close" type="button" @click="closeManager">×</button>
    </div>

    <div class="remote-file-manager-toolbar">
      <div class="remote-file-manager-mode-switch">
        <button
          type="button"
          class="remote-file-manager-mode-btn"
          :class="{ active: transferMode === 'sftp' }"
          :disabled="busy"
          @click="transferMode = 'sftp'"
        >SFTP</button>
        <button
          type="button"
          class="remote-file-manager-mode-btn"
          :class="{ active: transferMode === 'scp' }"
          :disabled="busy"
          @click="transferMode = 'scp'"
        >SCP</button>
      </div>

      <div class="remote-file-manager-actions">
        <button type="button" :title="$t('remoteFiles.goUp')" :disabled="loading || busy || !parentPath" @click="void loadDirectory(parentPath)">
          <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m18 15-6-6-6 6"/></svg>
        </button>
        <button type="button" :title="$t('remoteFiles.download')" :disabled="loading || busy || !selectedEntry || selectedEntry.isDir" @click="void downloadSelected()">
          <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" x2="12" y1="15" y2="3"/></svg>
        </button>
        <button type="button" :title="$t('remoteFiles.upload')" :disabled="loading || busy" @click="triggerUpload">
          <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="17 8 12 3 7 8"/><line x1="12" x2="12" y1="3" y2="15"/></svg>
        </button>
        <button type="button" :title="$t('remoteFiles.refresh')" :disabled="loading || busy" @click="void loadDirectory(currentPath)">
          <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M3 21v-5h5"/></svg>
        </button>
        <button type="button" :title="$t('remoteFiles.newFolder')" :disabled="loading || busy" @click="void createFolder()">
          <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 20h16a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.93a2 2 0 0 1-1.66-.9l-.82-1.2A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13c0 1.1.9 2 2 2Z"/><line x1="12" x2="12" y1="10" y2="16"/><line x1="9" x2="15" y1="13" y2="13"/></svg>
        </button>
        <button type="button" class="danger" :title="$t('common.delete')" :disabled="loading || busy || !selectedEntry" @click="void deleteSelected()">
          <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/><line x1="10" x2="10" y1="11" y2="17"/><line x1="14" x2="14" y1="11" y2="17"/></svg>
        </button>
      </div>

      <label class="remote-file-manager-resume">
        <input v-model="resumeTransfers" type="checkbox" :disabled="transferMode !== 'sftp' || busy">
        {{ $t('remoteFiles.resumeTransfers') }}
      </label>

    </div>

    <div v-if="editorPath" class="remote-file-editor-toolbar">
      <button type="button" :disabled="editorSaving" @click="closeRemoteEditor">{{ $t('remoteFiles.back') }}</button>
      <strong :title="editorPath">{{ editorName }}</strong>
      <span v-if="editorDirty">{{ $t('remoteFiles.modified') }}</span>
      <button type="button" :disabled="editorSaving || !editorDirty" @click="void saveRemoteEditor()">
        {{ editorSaving ? $t('remoteFiles.saving') : $t('common.save') }}
      </button>
    </div>

    <div v-else class="remote-file-manager-pathbar">
      <button
        v-for="segment in breadcrumbs"
        :key="segment.path"
        type="button"
        class="remote-file-manager-path-segment"
        @click="void loadDirectory(segment.path)"
      >
        {{ segment.label }}
      </button>
    </div>

    <div
      v-if="!editorPath"
      ref="fileListRef"
      class="remote-file-manager-list"
      :class="{ 'dragging-files': draggingFiles }"
      @scroll.passive="handleFileListScroll"
    >
      <div v-if="draggingFiles" class="remote-file-manager-drop-hint">{{ $t('remoteFiles.dropHint', { path: currentPath }) }}</div>
      <div class="remote-file-manager-list-head">
        <span>{{ $t('remoteFiles.colName') }}</span>
        <span>{{ $t('remoteFiles.colSize') }}</span>
        <span>{{ $t('remoteFiles.colModified') }}</span>
      </div>

      <div v-if="loading" class="remote-file-manager-empty">{{ $t('remoteFiles.loadingDir') }}</div>
      <div v-else-if="entries.length === 0" class="remote-file-manager-empty">{{ $t('remoteFiles.emptyDir') }}</div>

      <button
        v-for="entry in visibleEntries"
        :key="entry.path"
        type="button"
        class="remote-file-manager-row"
        :class="{ selected: selectedPath === entry.path }"
        @click="selectEntry(entry)"
        @dblclick="openEntry(entry)"
      >
        <span class="remote-file-manager-name">
          <span class="remote-file-manager-icon">{{ entry.isDir ? "📁" : entry.kind === "symlink" ? "🔗" : "📄" }}</span>
          <span class="remote-file-manager-name-text">{{ entry.name }}</span>
          <span class="remote-file-manager-permissions">{{ entry.permissions }}</span>
        </span>
        <span class="remote-file-manager-meta">{{ entry.isDir ? "-" : formatSize(entry.size) }}</span>
        <span class="remote-file-manager-meta">{{ formatDate(entry.modifiedAt) }}</span>
      </button>
    </div>

    <div v-else class="remote-file-editor">
      <div v-if="editorLoading" class="remote-file-manager-empty">{{ $t('remoteFiles.loadingText') }}</div>
      <textarea
        v-else
        v-model="editorContent"
        class="remote-file-editor-textarea"
        :aria-label="$t('remoteFiles.editAria', { name: editorName })"
        autocapitalize="none"
        autocorrect="off"
        spellcheck="false"
        @keydown="handleEditorKeydown"
      />
    </div>

    <div class="remote-file-manager-footer">
      <div v-if="transfer" class="remote-file-manager-transfer" :class="transfer.status">
        <div class="remote-file-manager-transfer-header">
          <div>
            <div class="remote-file-manager-transfer-title">{{ transferSummary }}</div>
            <div class="remote-file-manager-transfer-subtitle">{{ transfer.mode.toUpperCase() }} · {{ transfer.fileName }}</div>
          </div>
          <div class="remote-file-manager-transfer-actions">
            <div class="remote-file-manager-transfer-percent">{{ transferProgressLabel }}</div>
            <button
              v-if="transferActive"
              type="button"
              class="remote-file-manager-transfer-cancel"
              @click="void cancelTransfer()"
            >{{ $t('remoteFiles.cancelTransfer') }}</button>
          </div>
        </div>

        <div class="remote-file-manager-progress-track">
          <div class="remote-file-manager-progress-fill" :style="{ width: `${transferBarWidth}%` }"></div>
        </div>

        <div class="remote-file-manager-transfer-bytes">{{ transferBytesLabel }}</div>

        <div class="remote-file-manager-transfer-paths">
          <div class="remote-file-manager-transfer-path">
            <span>{{ transferSourceLabel }}</span>
            <strong>{{ transferSourcePath }}</strong>
          </div>
          <div class="remote-file-manager-transfer-path">
            <span>{{ transferDestinationLabel }}</span>
            <strong>{{ transferDestinationPath }}</strong>
          </div>
        </div>

        <div v-if="transfer.message" class="remote-file-manager-transfer-note">{{ transfer.message }}</div>
      </div>

      <div v-if="uploadQueue.length > 1" class="remote-file-manager-queue">
        <div class="remote-file-manager-queue-title">{{ $t('remoteFiles.uploadQueue') }}</div>
        <div v-for="item in uploadQueue" :key="item.id" class="remote-file-manager-queue-item" :class="item.status">
          <span>{{ item.name }}</span><span>{{ $t(`remoteFiles.queueStatus.${item.status}`) }}</span>
        </div>
      </div>

      <label class="remote-file-manager-download-dir">
        <span>{{ $t('remoteFiles.downloadTo') }}</span>
        <input
          v-model="downloadDirectory"
          type="text"
          :placeholder="`${defaultFilesDir}/downloads`"
          autocapitalize="none"
          autocorrect="off"
          spellcheck="false"
        >
      </label>

      <div v-if="statusMessage" class="remote-file-manager-status success">{{ statusMessage }}</div>
      <div v-if="errorMessage" class="remote-file-manager-status error">{{ errorMessage }}</div>
    </div>
  </aside>
</template>
