<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, reactive, ref, watch } from "vue";
import appIcon from "../src-tauri/icons/32x32.png";
import { confirm, message, open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import * as api from "./api";
import { listen } from "@tauri-apps/api/event";
import type { PasteItem, PasteReport, PasteRequest, Place, Profile } from "./types";
import {
  basename,
  bucketRows,
  cdnUrl,
  filterRows,
  formatBytes,
  joinPrefix,
  localName,
  localPaths,
  normalizeBase,
  pageRows,
  parentPrefix,
  sortRows,
  type MenuItem,
  type Row,
  type SortKey,
} from "./rows";
import { useTransfers } from "./stores/transfers";
import { forgetAround, refresh as refreshStats, request as requestStats } from "./stores/folderStats";
import { retryFailed as retryThumbs } from "./stores/thumbs";
import { useUploadDrop } from "./stores/dnd";
import UiIcon from "./components/UiIcon.vue";
import ContextMenu from "./components/ContextMenu.vue";
import ExplorerTable from "./components/ExplorerTable.vue";
import GalleryView from "./components/GalleryView.vue";
import PreviewPane from "./components/PreviewPane.vue";
import ProfilesDialog from "./components/ProfilesDialog.vue";
import PropertiesDialog from "./components/PropertiesDialog.vue";
import PresignDialog from "./components/PresignDialog.vue";
import TransfersPanel from "./components/TransfersPanel.vue";
import FolderPicker from "./components/FolderPicker.vue";

interface Tab {
  id: string;
  profileId: string;
  bucket: string;
  prefix: string;
  /** Back/forward trail of locations inside this tab. */
  history: Place[];
  historyIndex: number;
  /** Active bucket-wide search (§17); empty when showing a folder listing. */
  search: string;
  searchNote: string;
  /** Bumped per listing request so a slow response cannot overwrite a newer one. */
  seq: number;
  rows: Row[];
  selected: string[];
  cursor: number;
  filter: string;
  sortKey: SortKey;
  sortDir: 1 | -1;
  loading: boolean;
  error: string;
  nextToken: string | null;
  pages: number;
  folderCount: number;
  fileCount: number;
  totalSize: number;
}

const profiles = ref<Profile[]>([]);
const tabs = ref<Tab[]>([]);
const activeId = ref("");
const closedTabs: Place[] = [];
let tabSeq = 0;

const preview = ref<Row | null>(null);
const previewOpen = ref(false);
const transfersOpen = ref(false);
const propsRow = ref<Row | null>(null);
const propsOpen = ref(false);
const linkRow = ref<Row | null>(null);
const linkOpen = ref(false);
/** §19: details is the default; gallery is the one that matters for image buckets. */
const view = ref<"details" | "gallery">(
  localStorage.getItem("r2explorer.view") === "gallery" ? "gallery" : "details",
);

function setView(next: "details" | "gallery") {
  view.value = next;
  try {
    localStorage.setItem("r2explorer.view", next);
  } catch {
    /* private mode: the choice just does not stick */
  }
}
const menu = ref<{ x: number; y: number; row: Row | null } | null>(null);
const notice = ref("");

const promptState = reactive({ label: "", value: "" });
const pathFocused = ref(false);
const searchDraft = ref("");
const searchOpen = ref(false);
const promptDialog = ref<HTMLDialogElement | null>(null);
const promptInput = ref<HTMLInputElement | null>(null);
const filterInput = ref<HTMLInputElement | null>(null);
const pathInput = ref<HTMLInputElement | null>(null);
const profilesDialog = ref<{ open: () => void } | null>(null);
let promptResolve: ((value: string | null) => void) | null = null;
const folderPicker = ref<{
  open: (options: { title: string; action: string; start: Place }) => Promise<Place | null>;
} | null>(null);

// Files that were cut or copied.
interface Clip {
  profileId: string;
  bucket: string;
  items: PasteItem[];
  cut: boolean;
}

const clip = ref<Clip | null>(null);
// The copy or move that is running now.
const job = ref<{ id: string; cut: boolean; done: number; total: number } | null>(null);
let jobSeq = 0;
const connectionName = (id: string) => profiles.value.find((p) => p.id === id)?.name ?? "";

const transfers = useTransfers();
const transferBadge = computed(() => transfers.activeCount.value + transfers.queuedCount.value);

const activeTab = computed(() => tabs.value.find((t) => t.id === activeId.value) ?? null);
const viewRows = computed(() => {
  const tab = activeTab.value;
  return tab ? sortRows(filterRows(tab.rows, tab.filter), { key: tab.sortKey, dir: tab.sortDir }) : [];
});
const selectedRows = computed<Row[]>(() => {
  const tab = activeTab.value;
  if (!tab || !tab.selected.length) return [];
  const keys = new Set(tab.selected);
  return viewRows.value.filter((r) => keys.has(r.key));
});
const cutKeys = computed(() => {
  const tab = activeTab.value;
  const held = clip.value;
  return held?.cut && tab && held.profileId === tab.profileId && held.bucket === tab.bucket
    ? held.items.map((i) => i.key)
    : [];
});
const readOnly = computed(
  () => profiles.value.find((p) => p.id === activeTab.value?.profileId)?.readOnly === true,
);
const canWrite = computed(() => !!activeTab.value?.bucket && !readOnly.value);

// Drops arrive as native Tauri events (WebView2 gives HTML5 drags no paths), so the
// overlay is driven by the composable instead of DOM drag handlers. Spec §12.
const { dragging: uploadDragging, start: startUploadDrop, upload: uploadPaths } = useUploadDrop(() => {
  const tab = activeTab.value;
  if (!tab || !tab.bucket || readOnly.value) return null;
  return { profileId: tab.profileId, bucket: tab.bucket, prefix: tab.prefix };
}, (count, renamed) => {
  transfersOpen.value = true;
  notice.value = renamed.length
    ? `${count} files queued into the existing folder ${renamed.slice(0, 2).map((r) => `“${r}”`).join(", ")}`
    : `${count} files queued`;
}, (error) => {
  notice.value = `Upload could not start: ${error}`;
});

const crumbs = computed(() => {
  const tab = activeTab.value;
  if (!tab) return [];
  const out = [
    {
      label: profiles.value.find((p) => p.id === tab.profileId)?.name ?? "No profile",
      bucket: "",
      prefix: "",
    },
  ];
  if (!tab.bucket) return out;
  out.push({ label: tab.bucket, bucket: tab.bucket, prefix: "" });
  let prefix = "";
  for (const part of tab.prefix.split("/").filter(Boolean)) {
    prefix += `${part}/`;
    out.push({ label: part, bucket: tab.bucket, prefix });
  }
  return out;
});

const pathDraft = ref("");
watch(
  () => {
    const tab = activeTab.value;
    return tab ? `${tab.id}|${tab.bucket}|${tab.prefix}` : "";
  },
  () => {
    const tab = activeTab.value;
    pathDraft.value = tab ? `${tab.bucket}${tab.prefix ? `/${tab.prefix}` : ""}` : "";
  },
  { immediate: true },
);

/** §16: the address bar shows an r2:// URI for the current location. */
const pathDisplay = computed(() => {
  if (pathFocused.value) return pathDraft.value;
  const tab = activeTab.value;
  if (!tab) return "";
  const name = profiles.value.find((p) => p.id === tab.profileId)?.name ?? tab.profileId;
  return `r2://${name || "no-profile"}/${tab.bucket}${tab.prefix ? `/${tab.prefix}` : "/"}`;
});

const menuItems = computed<MenuItem[]>(() => {
  const tab = activeTab.value;
  const open = menu.value;
  if (!tab || !open) return [];
  const locked = readOnly.value || !tab.bucket;

  const held = clip.value;
  const pasteLabel = held
    ? `${held.cut ? "Move" : "Paste"} ${held.items.length} item${held.items.length === 1 ? "" : "s"} here`
    : "Paste";
  if (!open.row) {
    return [
      { id: "new-folder", label: "New folder…", disabled: locked },
      { id: "new-file", label: "New file…", disabled: locked },
      { id: "upload", label: "Upload…", disabled: locked },
      { id: "paste", label: pasteLabel, hint: "Ctrl+V", disabled: locked || !held, divider: true },
      { id: "refresh", label: "Refresh", hint: "F5", divider: true },
    ];
  }

  const inBucket = !!tab.bucket;
  const count = selectedRows.value.length;
  if (count > 1) {
    const files = selectedRows.value.filter((r) => r.kind === "file").length;
    return [
      { id: "copy-cdn", label: `Copy ${files} CDN link${files === 1 ? "" : "s"}`, hint: "Ctrl+Shift+C", disabled: !inBucket || !files },
      { id: "download", label: `Download ${count} items…`, disabled: !inBucket },
      { id: "cut", label: `Cut ${count} items`, hint: "Ctrl+X", disabled: locked, divider: true },
      { id: "copy", label: `Copy ${count} items`, hint: "Ctrl+C", disabled: !inBucket },
      { id: "move-to", label: `Move ${count} items to…`, disabled: locked },
      { id: "copy-to", label: `Copy ${count} items to…`, disabled: !inBucket },
      { id: "copy-key", label: `Copy ${count} object keys`, divider: true },
      { id: "delete", label: `Delete ${count} items`, hint: "Del", danger: true, disabled: locked, divider: true },
    ];
  }

  const folder = open.row.kind === "folder";
  const statsItems: MenuItem[] = folder && inBucket
    ? [
        { id: "calc-size", label: "Calculate folder size", divider: true },
        { id: "refresh-stats", label: "Refresh folder statistics" },
      ]
    : [];
  return [
    { id: "open", label: folder ? "Open" : "Preview", hint: "Enter" },
    ...(folder ? [] : [{ id: "copy-cdn", label: "Copy CDN link", hint: "Ctrl+Shift+C", disabled: !inBucket }]),
    { id: "download", label: folder ? "Download folder…" : "Download…", disabled: !inBucket },
    { id: "cut", label: "Cut", hint: "Ctrl+X", disabled: locked, divider: true },
    { id: "copy", label: "Copy", hint: "Ctrl+C", disabled: !inBucket },
    ...(folder && inBucket && held
      ? [{ id: "paste-into", label: pasteLabel.replace("here", "into this folder"), disabled: locked }]
      : []),
    { id: "move-to", label: "Move to…", disabled: locked },
    { id: "copy-to", label: "Copy to…", disabled: !inBucket },
    { id: "rename", label: "Rename…", hint: "F2", disabled: locked },
    { id: "copy-key", label: "Copy object key", divider: true },
    { id: "copy-uri", label: "Copy R2 URI" },
    ...(folder ? [] : [{ id: "temp-link", label: "Create temporary link…", disabled: !inBucket }]),
    ...statsItems,
    { id: "properties", label: "Properties", hint: "Alt+Enter", divider: true },
    { id: "delete", label: "Delete", hint: "Del", danger: true, disabled: locked },
  ];
});

async function loadProfiles() {
  try {
    profiles.value = await api.listProfiles();
  } catch (e) {
    notice.value = String(e);
  }
}

function addTab(profileId = "", bucket = "", prefix = ""): Tab {
  tabs.value.push({
    id: `tab${++tabSeq}`,
    profileId,
    bucket,
    prefix,
    history: [{ profileId, bucket, prefix }],
    historyIndex: 0,
    search: "",
    searchNote: "",
    seq: 0,
    rows: [],
    selected: [],
    cursor: -1,
    filter: "",
    sortKey: "name",
    sortDir: 1,
    loading: false,
    error: "",
    nextToken: null,
    pages: 1,
    folderCount: 0,
    fileCount: 0,
    totalSize: 0,
  });
  return tabs.value[tabs.value.length - 1];
}

function newTab(profileId = "", bucket = "", prefix = "") {
  show(addTab(profileId, bucket, prefix));
}

// Shows the connection's tab, or opens a new one.
function openConnection(profile: Profile) {
  const open = tabs.value.find((t) => t.profileId === profile.id);
  if (open) show(open);
  else newTab(profile.id, profile.defaultBucket ?? "");
}

interface Session {
  tabs: Place[];
  active: number;
}

// Reopens the last tabs, plus one for every other connection.
async function restoreTabs() {
  let saved: Session = { tabs: [], active: 0 };
  try {
    const stored = (await api.loadState("session")) as Session | null;
    if (Array.isArray(stored?.tabs)) saved = stored;
  } catch {
    notice.value = "The last open folders could not be restored.";
  }
  const wanted = saved.tabs[saved.active];
  let active: Tab | undefined;
  for (const place of saved.tabs) {
    if (!profiles.value.some((p) => p.id === place.profileId)) continue;
    const tab = addTab(place.profileId, place.bucket, place.prefix);
    if (place === wanted) active = tab;
  }
  for (const profile of profiles.value) {
    if (!tabs.value.some((t) => t.profileId === profile.id)) addTab(profile.id, profile.defaultBucket ?? "");
  }
  if (!tabs.value.length) addTab();
  show(active ?? tabs.value[0]);
}

// Updates the tabs after connections are added or removed.
async function connectionsChanged() {
  const before = new Set(profiles.value.map((p) => p.id));
  await loadProfiles();
  const added = profiles.value.filter((p) => !before.has(p.id));
  const known = new Set(profiles.value.map((p) => p.id));
  tabs.value = tabs.value.filter((t) => known.has(t.profileId));
  for (const profile of added) newTab(profile.id, profile.defaultBucket ?? "");
  if (added.length) return;
  if (!tabs.value.length) addTab(profiles.value[0]?.id ?? "", profiles.value[0]?.defaultBucket ?? "");
  show(activeTab.value ?? tabs.value[0]);
}

function show(tab: Tab) {
  activeId.value = tab.id;
  preview.value = null;
  notice.value = "";
  void refresh(tab);
}

function duplicateTab() {
  const tab = activeTab.value;
  newTab(tab?.profileId ?? "", tab?.bucket ?? "", tab?.prefix ?? "");
}

function closeTab(id: string) {
  const index = tabs.value.findIndex((t) => t.id === id);
  if (index < 0) return;
  const [gone] = tabs.value.splice(index, 1);
  if (gone) closedTabs.push({ profileId: gone.profileId, bucket: gone.bucket, prefix: gone.prefix });
  if (activeId.value === id) {
    const next = tabs.value[index] ?? tabs.value[index - 1];
    if (next) show(next);
    else activeId.value = "";
  }
}

function restoreTab() {
  const last = closedTabs.pop();
  if (last) newTab(last.profileId, last.bucket, last.prefix);
}

function cycleTab(delta: number) {
  if (tabs.value.length < 2) return;
  const index = tabs.value.findIndex((t) => t.id === activeId.value);
  const next = tabs.value[(index + delta + tabs.value.length) % tabs.value.length];
  if (next) show(next);
}

// Reloads a tab. Quiet mode does not show loading or errors.
async function refresh(tab: Tab, reset = true, quiet = false) {
  if (!quiet) tab.error = "";
  if (!tab.profileId) {
    tab.rows = [];
    return;
  }
  const seq = ++tab.seq;
  if (!quiet) tab.loading = true;
  if (reset) retryThumbs();
  try {
    if (tab.bucket) {
      const rows: Row[] = [];
      const pages = reset ? 1 : tab.pages;
      let token: string | undefined;
      let folderCount = 0;
      let fileCount = 0;
      let totalSize = 0;
      let loaded = 0;
      do {
        const page = await api.listObjects(tab.profileId, tab.bucket, tab.prefix, token);
        if (seq !== tab.seq) return;
        rows.push(...pageRows(page));
        folderCount += page.folderCount;
        fileCount += page.fileCount;
        totalSize += page.totalSize;
        token = page.nextToken ?? undefined;
        loaded++;
      } while (token && loaded < pages);
      tab.rows = rows;
      tab.nextToken = token ?? null;
      tab.pages = loaded;
      tab.folderCount = folderCount;
      tab.fileCount = fileCount;
      tab.totalSize = totalSize;
    } else {
      const buckets = await api.listBuckets(tab.profileId);
      if (seq !== tab.seq) return;
      tab.rows = bucketRows(buckets);
      tab.nextToken = null;
      tab.pages = 1;
      tab.folderCount = buckets.length;
      tab.fileCount = 0;
      tab.totalSize = 0;
    }
    tab.error = "";
    if (reset) {
      tab.selected = [];
      tab.cursor = -1;
      if (tab.id === activeId.value) preview.value = null;
    } else {
      const keys = new Set(tab.rows.map((r) => r.key));
      tab.selected = tab.selected.filter((k) => keys.has(k));
      if (tab.cursor >= tab.rows.length) tab.cursor = -1;
      if (tab.id === activeId.value && preview.value && !keys.has(preview.value.key)) preview.value = null;
    }
  } catch (e) {
    if (seq !== tab.seq || quiet) return;
    tab.error = String(e);
    tab.rows = [];
    tab.selected = [];
    tab.nextToken = null;
    tab.folderCount = 0;
    tab.fileCount = 0;
    tab.totalSize = 0;
  } finally {
    if (seq === tab.seq) tab.loading = false;
  }
}

async function more(tab: Tab) {
  if (!tab.bucket || !tab.nextToken || tab.loading) return;
  const seq = tab.seq;
  tab.loading = true;
  try {
    const page = await api.listObjects(tab.profileId, tab.bucket, tab.prefix, tab.nextToken);
    if (seq !== tab.seq) return;
    tab.rows.push(...pageRows(page));
    tab.nextToken = page.nextToken ?? null;
    tab.pages++;
    tab.folderCount += page.folderCount;
    tab.fileCount += page.fileCount;
    tab.totalSize += page.totalSize;
  } catch (e) {
    if (seq === tab.seq) notice.value = `Could not load more items: ${String(e)}`;
  } finally {
    if (seq === tab.seq) tab.loading = false;
  }
}

// Loads the remaining pages of a folder.
async function loadAll(tab: Tab): Promise<boolean> {
  const seq = tab.seq;
  while (tab.nextToken && seq === tab.seq) {
    const before = tab.nextToken;
    if (tab.loading) {
      await new Promise((resolve) => setTimeout(resolve, 100));
      continue;
    }
    await more(tab);
    if (tab.nextToken === before) return false;
  }
  return seq === tab.seq;
}

async function selectAll(tab: Tab) {
  if (!(await loadAll(tab)) || tab.id !== activeId.value) return;
  tab.selected = viewRows.value.map((r) => r.key);
}

/** Whole-bucket search (§17). Lists server-side; no local index yet. */
async function runSearch() {
  const tab = activeTab.value;
  const query = searchDraft.value.trim();
  if (!tab || !tab.bucket || !query) return;
  const seq = ++tab.seq;
  tab.error = "";
  tab.loading = true;
  try {
    const found = await api.searchObjects(tab.profileId, tab.bucket, "", query, 500);
    if (seq !== tab.seq) return;
    tab.search = query;
    tab.searchNote = found.truncated
      ? `${found.files.length} shown (scan stopped early)`
      : `${found.files.length} of ${found.scanned} objects`;
    tab.rows = pageRows({
      folders: [],
      files: found.files,
      nextToken: null,
      truncated: found.truncated,
      folderCount: 0,
      fileCount: found.files.length,
      totalSize: found.files.reduce((sum, f) => sum + f.size, 0),
    });
    tab.nextToken = null;
    tab.folderCount = 0;
    tab.fileCount = found.files.length;
    tab.totalSize = found.files.reduce((sum, f) => sum + f.size, 0);
    tab.selected = [];
    tab.cursor = -1;
    preview.value = null;
  } catch (e) {
    if (seq === tab.seq) tab.error = String(e);
  } finally {
    if (seq === tab.seq) tab.loading = false;
  }
}

function clearSearch() {
  const tab = activeTab.value;
  if (!tab) return;
  tab.search = "";
  tab.searchNote = "";
  searchDraft.value = "";
  void refresh(tab);
}

function navigate(tab: Tab, bucket: string, prefix: string, push = true) {
  tab.bucket = bucket;
  tab.prefix = prefix;
  tab.filter = "";
  tab.search = "";
  tab.searchNote = "";
  preview.value = null;
  notice.value = "";
  if (push) {
    tab.history.splice(tab.historyIndex + 1);
    tab.history.push({ profileId: tab.profileId, bucket, prefix });
    tab.historyIndex = tab.history.length - 1;
  }
  void refresh(tab);
}

function walk(tab: Tab, delta: number) {
  const next = tab.historyIndex + delta;
  if (next < 0 || next >= tab.history.length) return;
  tab.historyIndex = next;
  tab.profileId = tab.history[next].profileId;
  navigate(tab, tab.history[next].bucket, tab.history[next].prefix, false);
}

function goUp() {
  const tab = activeTab.value;
  if (!tab) return;
  if (tab.prefix) navigate(tab, tab.bucket, parentPrefix(tab.prefix));
  else if (tab.bucket) navigate(tab, "", "");
}

function gotoPath() {
  const tab = activeTab.value;
  if (!tab) return;
  const parts = pathDraft.value
    .trim()
    .replace(/^r2:\/\//i, "")
    .split("/")
    .filter(Boolean);
  // Accept `r2://profile-name/bucket/prefix` as well as `bucket/prefix`.
  const named = profiles.value.find((p) => p.name === parts[0] || p.id === parts[0]);
  if (named) {
    tab.profileId = named.id;
    parts.shift();
  }
  const bucket = parts.shift() ?? "";
  const rest = parts.join("/");
  navigate(tab, bucket, rest && !rest.endsWith("/") ? `${rest}/` : rest);
  pathFocused.value = false;
  (document.activeElement as HTMLElement | null)?.blur();
}

function openRow(row: Row) {
  const tab = activeTab.value;
  if (!tab) return;
  if (row.kind === "folder") {
    navigate(tab, row.bucketName ?? tab.bucket, row.bucketName ? "" : row.prefix);
    return;
  }
  preview.value = row;
  previewOpen.value = true;
}

function selectRow(row: Row, event: MouseEvent) {
  const tab = activeTab.value;
  if (!tab) return;
  const index = viewRows.value.findIndex((r) => r.key === row.key);

  if (event.shiftKey && tab.cursor >= 0 && index >= 0) {
    const [from, to] = tab.cursor < index ? [tab.cursor, index] : [index, tab.cursor];
    tab.selected = viewRows.value.slice(from, to + 1).map((r) => r.key);
  } else if (event.ctrlKey || event.metaKey) {
    tab.selected = tab.selected.includes(row.key)
      ? tab.selected.filter((k) => k !== row.key)
      : [...tab.selected, row.key];
    tab.cursor = index;
  } else {
    tab.selected = [row.key];
    tab.cursor = index;
  }
  preview.value = row;
}

function moveCursor(tab: Tab, delta: number) {
  const rows = viewRows.value;
  if (!rows.length) return;
  const from = tab.cursor < 0 ? (delta > 0 ? -1 : rows.length) : tab.cursor;
  const next = Math.max(0, Math.min(rows.length - 1, from + delta));
  tab.cursor = next;
  tab.selected = [rows[next].key];
  preview.value = rows[next];
}

function sortBy(key: SortKey) {
  const tab = activeTab.value;
  if (!tab) return;
  if (tab.sortKey === key) tab.sortDir = tab.sortDir === 1 ? -1 : 1;
  else {
    tab.sortKey = key;
    tab.sortDir = 1;
  }
}

async function guard(tab: Tab, work: () => Promise<unknown>) {
  tab.error = "";
  try {
    await work();
    await refresh(tab, false);
  } catch (e) {
    tab.error = String(e);
    await message(String(e), { title: "AreTwo - R2 Explorer", kind: "error" });
  }
}

async function askText(label: string, value = ""): Promise<string | null> {
  promptState.label = label;
  promptState.value = value;
  promptDialog.value?.showModal();
  await nextTick();
  promptInput.value?.focus();
  promptInput.value?.select();
  return new Promise((resolve) => {
    promptResolve = resolve;
  });
}

function submitPrompt() {
  const resolve = promptResolve;
  promptResolve = null;
  const value = promptState.value.trim();
  promptDialog.value?.close();
  resolve?.(value || null);
}

function cancelPrompt() {
  const resolve = promptResolve;
  promptResolve = null;
  promptDialog.value?.close();
  resolve?.(null);
}

async function makeFolder() {
  const tab = activeTab.value;
  if (!tab) return;
  const name = await askText("New folder name");
  if (!name) return;
  const key = joinPrefix(tab.prefix, name.replace(/\/+$/, ""));
  await guard(tab, () => api.createFolder(tab.profileId, tab.bucket, `${key}/`));
}

async function makeFile() {
  const tab = activeTab.value;
  if (!tab) return;
  const name = await askText("New file name");
  if (!name) return;
  await guard(tab, () => api.createFile(tab.profileId, tab.bucket, joinPrefix(tab.prefix, name)));
}

async function upload() {
  const tab = activeTab.value;
  if (!tab || !tab.bucket) return;
  const picked = await openDialog({
    multiple: true,
    directory: false,
    title: `Upload to ${tab.bucket}/${tab.prefix}`,
  });
  if (!picked) return;
  await queueUpload(Array.isArray(picked) ? picked : [picked]);
}

async function queueUpload(paths: string[]) {
  try {
    await uploadPaths(paths);
  } catch (e) {
    notice.value = `Upload could not start: ${String(e)}`;
  }
}

/** Spec §12 "Upload folder": the picked tree keeps its folder name as a key prefix. */
async function uploadFolder() {
  const tab = activeTab.value;
  if (!tab || !tab.bucket) return;
  const picked = await openDialog({
    multiple: true,
    directory: true,
    title: `Upload folders to ${tab.bucket}/${tab.prefix}`,
  });
  if (!picked) return;
  await queueUpload(Array.isArray(picked) ? picked : [picked]);
}

// Downloads files and whole folders.
async function download(targets: Row[]) {
  const tab = activeTab.value;
  if (!tab || !tab.bucket || !targets.length) return;
  const { profileId, bucket } = tab;
  const [only] = targets;
  if (targets.length === 1 && only.kind === "file") {
    const dest = await saveDialog({ defaultPath: localName(only.name) });
    if (!dest) return;
    transfers.download(profileId, bucket, only.key, dest);
    transfersOpen.value = true;
    return;
  }

  const what = targets.length === 1 ? `“${only.name}”` : `${targets.length} items`;
  const dir = await openDialog({ directory: true, title: `Download ${what} into…` });
  if (!dir || Array.isArray(dir)) return;
  const found: { key: string; path: string }[] = [];
  notice.value = `Reading ${what}…`;
  try {
    for (const row of targets) {
      if (row.kind === "file") {
        found.push({ key: row.key, path: row.name });
        continue;
      }
      for (const key of await api.listTree(profileId, bucket, row.key)) {
        found.push({ key, path: `${row.name}/${key.slice(row.key.length)}` });
      }
    }
  } catch (e) {
    notice.value = `Download could not start: ${String(e)}`;
    return;
  }
  notice.value = found.length ? "" : `${what} has no files to download`;
  if (!found.length) return;
  const paths = localPaths(found.map((f) => f.path));
  found.forEach((f, i) => transfers.download(profileId, bucket, f.key, joinPath(dir, paths[i])));
  transfersOpen.value = true;
}

function joinPath(dir: string, rest: string): string {
  const sep = dir.includes("\\") ? "\\" : "/";
  return `${dir.replace(/[\\/]+$/, "")}${sep}${rest.split("/").join(sep)}`;
}

async function copyText(value: string, what: string) {
  try {
    await navigator.clipboard.writeText(value);
    notice.value = `${what} copied`;
  } catch (e) {
    notice.value = `clipboard refused: ${String(e)}`;
  }
}

// Copies public links. Asks for the CDN address the first time.
async function copyCdn(targets: Row[]) {
  const files = targets.filter((r) => r.kind === "file");
  const profile = profiles.value.find((p) => p.id === activeTab.value?.profileId);
  if (!files.length || !profile || !activeTab.value?.bucket) return;
  let base = normalizeBase(profile.publicBaseUrl ?? "");
  if (!base) {
    const typed = await askText(`CDN address for ${profile.name} (saved for next time)`, "https://");
    base = normalizeBase(typed ?? "");
    if (!base || /^https?:\/*$/i.test(base)) return;
    try {
      await api.saveProfile({ ...profile, publicBaseUrl: base });
      await loadProfiles();
    } catch (e) {
      notice.value = String(e);
      return;
    }
  }
  const link = base;
  await copyText(
    files.map((r) => cdnUrl(link, r.key)).join("\r\n"),
    files.length > 1 ? `${files.length} CDN links` : "CDN link",
  );
}

function r2Uri(row: Row): string {
  const tab = activeTab.value;
  const name = profiles.value.find((p) => p.id === tab?.profileId)?.name ?? tab?.profileId ?? "";
  return `r2://${name}/${tab?.bucket ?? ""}/${row.key}`;
}

async function remove(targets: Row[]) {
  const tab = activeTab.value;
  if (!tab || !tab.bucket || !targets.length) return;
  const files = targets.filter((r) => r.kind === "file");
  const folders = targets.filter((r) => r.kind === "folder");
  const ok = await confirm(
    `Delete ${targets.length} item${targets.length === 1 ? "" : "s"}? Folders go recursively and this cannot be undone.`,
    { title: "Delete", kind: "warning" },
  );
  if (!ok) return;
  await guard(tab, async () => {
    if (files.length) await api.deleteObjects(tab.profileId, tab.bucket, files.map((f) => f.key));
    for (const folder of folders) {
      await api.deletePrefix(tab.profileId, tab.bucket, folder.prefix);
      forgetAround(tab.profileId, tab.bucket, folder.prefix);
    }
  });
}

async function rename(targets: Row[]) {
  const tab = activeTab.value;
  const row = targets[0];
  if (!tab || !tab.bucket || !row) return;
  const next = await askText(`Rename “${row.name}” to`, row.name);
  if (!next || next === row.name) return;
  const parent = parentPrefix(row.key);
  if (row.kind === "file") {
    await guard(tab, async () => {
      await api.copyObject(tab.profileId, tab.bucket, row.key, joinPrefix(parent, next), false);
      await api.deleteObjects(tab.profileId, tab.bucket, [row.key]);
    });
    return;
  }
  const name = next.replace(/^\/+|\/+$/g, "");
  if (!name || name === row.name) return;
  if (tab.rows.some((r) => r.kind === "folder" && r.name === name)) {
    const merge = await confirm(
      `A folder named “${name}” already exists here. Move everything from “${row.name}” into it?`,
      { title: "Rename", kind: "warning" },
    );
    if (!merge) return;
  }
  const source: Clip = {
    profileId: tab.profileId,
    bucket: tab.bucket,
    items: [{ key: row.prefix, folder: true }],
    cut: true,
  };
  await carry(source, { profileId: tab.profileId, bucket: tab.bucket, prefix: parent }, name);
}

function clipOf(targets: Row[], cut: boolean): Clip | null {
  const tab = activeTab.value;
  if (!tab?.bucket || !targets.length) return null;
  return {
    profileId: tab.profileId,
    bucket: tab.bucket,
    items: targets.map((r) => ({ key: r.key, folder: r.kind === "folder" })),
    cut,
  };
}

// Cut or copy: remembers the files until they are pasted.
function hold(targets: Row[], cut: boolean) {
  if (cut && readOnly.value) return;
  const next = clipOf(targets, cut);
  if (!next) return;
  clip.value = next;
  const count = `${next.items.length} item${next.items.length === 1 ? "" : "s"}`;
  notice.value = `${count} ${cut ? "cut" : "copied"}. Open a folder and press Ctrl+V to ${cut ? "move" : "paste"}.`;
}

function pasteInto(prefix?: string) {
  const tab = activeTab.value;
  if (!clip.value || !tab?.bucket || readOnly.value) return;
  void carry(clip.value, { profileId: tab.profileId, bucket: tab.bucket, prefix: prefix ?? tab.prefix });
}

// Move to / Copy to: lets the user pick a folder.
async function sendTo(targets: Row[], cut: boolean) {
  const tab = activeTab.value;
  const source = clipOf(targets, cut);
  if (!tab || !source) return;
  const what = targets.length === 1 ? `“${targets[0].name}”` : `${targets.length} items`;
  const place = await folderPicker.value?.open({
    title: `${cut ? "Move" : "Copy"} ${what} to`,
    action: cut ? "Move here" : "Copy here",
    start: { profileId: tab.profileId, bucket: tab.bucket, prefix: tab.prefix },
  });
  if (place) await carry(source, place);
}

// Runs a copy, move or folder rename.
async function carry(source: Clip, place: Place, newName?: string) {
  if (job.value) {
    notice.value = "Another copy or move is still running.";
    return;
  }
  const verb = newName ? "Rename" : source.cut ? "Move" : "Copy";
  const request: PasteRequest = {
    jobId: `paste${++jobSeq}-${Date.now()}`,
    fromProfile: source.profileId,
    fromBucket: source.bucket,
    items: source.items,
    toProfile: place.profileId,
    toBucket: place.bucket,
    toPrefix: place.prefix,
    removeSource: source.cut,
    onConflict: "ask",
    newName,
  };
  job.value = { id: request.jobId, cut: source.cut, done: 0, total: 0 };
  notice.value = "";
  try {
    let report = await api.pasteObjects(request);
    if (report.needsDecision) {
      const answer = await message(
        `${report.conflicts} of ${report.total} files already exist in that folder with different content.`,
        {
          title: verb,
          kind: "warning",
          buttons: { yes: "Replace them", no: "Skip them", cancel: "Cancel" },
        },
      );
      const choice = answer === "Replace them" ? "replace" : answer === "Skip them" ? "skip" : null;
      if (!choice) {
        notice.value = `${verb} canceled`;
        return;
      }
      report = await api.pasteObjects({ ...request, onConflict: choice });
    }
    if (source.cut && clip.value === source && !report.failed.length && !report.canceled) clip.value = null;
    notice.value = summary(report, source.cut);
    if (report.failed.length) {
      const shown = report.failed.slice(0, 5).map((f) => `${f.key}: ${f.error}`).join("\n");
      await message(`${report.failed.length} could not be ${source.cut ? "moved" : "copied"}:\n\n${shown}`, {
        title: verb,
        kind: "error",
      });
    }
  } catch (e) {
    notice.value = String(e);
    await message(String(e), { title: verb, kind: "error" });
  } finally {
    job.value = null;
    forgetAround(place.profileId, place.bucket, place.prefix);
    for (const item of source.items) forgetAround(source.profileId, source.bucket, item.key);
    const tab = activeTab.value;
    if (tab && !tab.search) void refresh(tab, false);
  }
}

// Short result text for the status bar.
function summary(report: PasteReport, cut: boolean): string {
  if (!report.total) return "Nothing to do: the items are already in that folder.";
  const parts = [`${cut ? report.removed : report.copied} ${cut ? "moved" : "copied"}`];
  if (!cut && report.alreadyThere) parts.push(`${report.alreadyThere} already there`);
  if (report.skipped) parts.push(`${report.skipped} skipped`);
  if (report.failed.length) parts.push(`${report.failed.length} failed`);
  if (report.canceled) parts.push("stopped");
  return parts.join(" · ");
}

function openMenu(row: Row | null, x: number, y: number) {
  const tab = activeTab.value;
  if (tab && row && !tab.selected.includes(row.key)) {
    tab.selected = [row.key];
    tab.cursor = viewRows.value.findIndex((r) => r.key === row.key);
  }
  menu.value = { row, x, y };
}

function pickMenu(item: MenuItem) {
  const open = menu.value;
  const tab = activeTab.value;
  menu.value = null;
  if (!open || !tab) return;

  const row = open.row;
  const targets = row ? (tab.selected.includes(row.key) ? selectedRows.value : [row]) : [];

  switch (item.id) {
    case "open": {
      const target = row ?? targets[0];
      if (target) openRow(target);
      break;
    }
    case "refresh":
      void refresh(tab);
      break;
    case "new-folder":
      void makeFolder();
      break;
    case "new-file":
      void makeFile();
      break;
    case "upload":
      void upload();
      break;
    case "download":
      void download(targets);
      break;
    case "copy-key":
      void copyText(
        targets.map((r) => r.key).join("\r\n"),
        targets.length > 1 ? `${targets.length} keys` : "Key",
      );
      break;
    case "copy-uri":
      if (targets[0]) void copyText(r2Uri(targets[0]), "R2 URI");
      break;
    case "copy-cdn":
      void copyCdn(targets);
      break;
    case "cut":
      hold(targets, true);
      break;
    case "copy":
      hold(targets, false);
      break;
    case "paste":
      pasteInto();
      break;
    case "paste-into":
      if (row) pasteInto(row.prefix);
      break;
    case "move-to":
      void sendTo(targets, true);
      break;
    case "calc-size":
      if (row) requestStats(tab.profileId, tab.bucket, row.prefix);
      break;
    case "refresh-stats":
      if (row) refreshStats(tab.profileId, tab.bucket, row.prefix);
      break;
    case "temp-link":
      linkRow.value = targets[0] ?? null;
      linkOpen.value = true;
      break;
    case "properties":
      propsRow.value = targets[0] ?? null;
      propsOpen.value = true;
      break;
    case "copy-to":
      void sendTo(targets, false);
      break;
    case "rename":
      void rename(targets);
      break;
    case "delete":
      void remove(targets);
      break;
    default:
      break;
  }
}

function closeActionMenus(event: MouseEvent) {
  const target = event.target as HTMLElement;
  if (target.closest("summary")) return;
  document.querySelectorAll("details.action-menu[open]").forEach((el) => el.removeAttribute("open"));
}

function onKeyDown(event: KeyboardEvent) {
  const target = event.target as HTMLElement | null;
  if (
    target &&
    (target.matches("input, textarea, select") || target.closest("dialog") || target.isContentEditable ||
      (target.matches("button, summary") && !event.ctrlKey && !event.metaKey && !event.altKey))
  ) {
    return;
  }
  const tab = activeTab.value;
  if (!tab) return;

  if (event.ctrlKey || event.metaKey) {
    const key = event.key.toLowerCase();
    if ((key === "c" || key === "x") && window.getSelection()?.toString()) return;
    switch (key) {
      case "c":
        event.preventDefault();
        if (event.shiftKey) void copyCdn(selectedRows.value);
        else hold(selectedRows.value, false);
        break;
      case "x":
        event.preventDefault();
        hold(selectedRows.value, true);
        break;
      case "v":
        event.preventDefault();
        pasteInto();
        break;
      case "t":
        event.preventDefault();
        if (event.shiftKey) restoreTab();
        else duplicateTab();
        break;
      case "w":
        event.preventDefault();
        closeTab(tab.id);
        break;
      case "tab":
        event.preventDefault();
        cycleTab(event.shiftKey ? -1 : 1);
        break;
      case "a":
        event.preventDefault();
        void selectAll(tab);
        break;
      case "f":
        event.preventDefault();
        filterInput.value?.focus();
        break;
      case "l":
        event.preventDefault();
        pathInput.value?.focus();
        pathInput.value?.select();
        break;
      default:
        break;
    }
    return;
  }

  if (event.altKey) {
    switch (event.key) {
      case "Enter": {
        event.preventDefault();
        const row = selectedRows.value[0];
        if (row) {
          propsRow.value = row;
          propsOpen.value = true;
        }
        break;
      }
      case "ArrowLeft":
        event.preventDefault();
        walk(tab, -1);
        break;
      case "ArrowRight":
        event.preventDefault();
        walk(tab, 1);
        break;
      case "ArrowUp":
        event.preventDefault();
        goUp();
        break;
      default:
        break;
    }
    return;
  }

  switch (event.key) {
    case "ArrowDown":
      event.preventDefault();
      moveCursor(tab, 1);
      break;
    case "ArrowUp":
      event.preventDefault();
      moveCursor(tab, -1);
      break;
    case "Enter": {
      event.preventDefault();
      const row = viewRows.value[tab.cursor] ?? selectedRows.value[0];
      if (row) openRow(row);
      break;
    }
    case "Backspace":
      event.preventDefault();
      goUp();
      break;
    case "Delete":
      event.preventDefault();
      void remove(selectedRows.value);
      break;
    case "F2":
      event.preventDefault();
      void rename(selectedRows.value);
      break;
    case "F5":
      event.preventDefault();
      void refresh(tab);
      break;
    case "/":
      event.preventDefault();
      filterInput.value?.focus();
      break;
    default:
      break;
  }
}

function setFilter(event: Event) {
  const tab = activeTab.value;
  if (!tab) return;
  tab.filter = (event.target as HTMLInputElement).value;
  if (tab.filter && !tab.search) void loadAll(tab);
}

// Mouse side buttons go back and forward.
const SIDE_BACK = 3;
const SIDE_FORWARD = 4;

function onSideButton(event: MouseEvent) {
  if (event.button !== SIDE_BACK && event.button !== SIDE_FORWARD) return;
  event.preventDefault();
  event.stopPropagation();
  if (event.type !== "mouseup" || document.querySelector("dialog[open]")) return;
  menu.value = null;
  const tab = activeTab.value;
  if (tab) walk(tab, event.button === SIDE_BACK ? -1 : 1);
}

function onOnline() {
  const tab = activeTab.value;
  if (tab?.error) void refresh(tab);
}

// Refreshes the open folder a few seconds after uploads.
const UPLOAD_REFRESH_MS = 4000;
const uploadedInto = new Map<string, Place>();
let uploadTimer: ReturnType<typeof setTimeout> | undefined;

function afterUpload(place: Place) {
  uploadedInto.set(`${place.profileId}|${place.bucket}|${place.prefix}`, place);
  if (uploadTimer !== undefined) return;
  uploadTimer = setTimeout(() => {
    uploadTimer = undefined;
    const places = [...uploadedInto.values()];
    uploadedInto.clear();
    for (const p of places) forgetAround(p.profileId, p.bucket, p.prefix);
    const tab = activeTab.value;
    if (!tab || tab.search || tab.loading) return;
    const visible = places.some(
      (p) => p.profileId === tab.profileId && p.bucket === tab.bucket && p.prefix.startsWith(tab.prefix),
    );
    if (visible) void refresh(tab, false, true);
  }, UPLOAD_REFRESH_MS);
}

const stopUploads = transfers.onUploaded((t) =>
  afterUpload({ profileId: t.profileId, bucket: t.bucket, prefix: parentPrefix(t.key) }),
);
let stopPasteProgress: (() => void) | undefined;

// Saves the open tabs so they come back next time.
const SESSION_SAVE_MS = 400;
let sessionTimer: ReturnType<typeof setTimeout> | undefined;

function saveSession() {
  sessionTimer = undefined;
  const session: Session = {
    tabs: tabs.value.map(({ profileId, bucket, prefix }) => ({ profileId, bucket, prefix })),
    active: tabs.value.findIndex((t) => t.id === activeId.value),
  };
  if (session.tabs.some((t) => t.profileId)) void api.saveState("session", session).catch(() => {});
}

watch(
  () => tabs.value.map((t) => `${t.profileId}|${t.bucket}|${t.prefix}`).join("\n") + activeId.value,
  () => {
    sessionTimer ??= setTimeout(saveSession, SESSION_SAVE_MS);
  },
);

onMounted(async () => {
  window.addEventListener("keydown", onKeyDown);
  window.addEventListener("mousedown", onSideButton, true);
  window.addEventListener("mouseup", onSideButton, true);
  window.addEventListener("online", onOnline);
  await startUploadDrop();
  await loadProfiles();
  await restoreTabs();
  stopPasteProgress = await listen<{ id: string; done: number; total: number }>("paste://progress", (e) => {
    if (job.value?.id === e.payload.id) job.value = { ...job.value, done: e.payload.done, total: e.payload.total };
  });
  if (await transfers.restore()) transfersOpen.value = true;
  // §3: first launch opens the "Add R2 Connection" form instead of an empty grid.
  if (!profiles.value.length) profilesDialog.value?.open();
});

onUnmounted(() => {
  window.removeEventListener("keydown", onKeyDown);
  window.removeEventListener("mousedown", onSideButton, true);
  window.removeEventListener("mouseup", onSideButton, true);
  window.removeEventListener("online", onOnline);
  stopUploads();
  stopPasteProgress?.();
});
</script>

<template>
  <div class="app" @click="closeActionMenus">
    <div v-if="uploadDragging" class="dropzone">Drop files or folders to upload</div>
    <header class="tabbar">
      <span class="app-name"><img :src="appIcon" alt="" width="24" height="24" /> AreTwo <span>- R2 Explorer</span></span>
      <div class="tabs" aria-label="Open locations">
        <div v-for="tab in tabs" :key="tab.id" class="tab" :class="{ on: tab.id === activeId }">
          <button type="button" class="tab-select" :aria-current="tab.id === activeId ? 'page' : undefined"
            :title="[profiles.find((p) => p.id === tab.profileId)?.name, tab.bucket, tab.prefix].filter(Boolean).join(' / ')"
            @click="show(tab)" @auxclick="$event.button === 1 && closeTab(tab.id)">
            <UiIcon name="bucket" />
            <span class="tlabel">{{ tab.prefix ? basename(tab.prefix.replace(/\/$/, '')) : tab.bucket || connectionName(tab.profileId) || 'Buckets' }}</span>
          </button>
          <button type="button" class="tclose" aria-label="Close tab" title="Close tab (Ctrl+W)" @click="closeTab(tab.id)"><UiIcon name="close" /></button>
        </div>
      </div>
      <button type="button" class="icon-button add" aria-label="New tab" title="New tab (Ctrl+T)" @click="duplicateTab"><UiIcon name="plus" /></button>
      <details v-if="profiles.length" class="action-menu connections" @keydown.esc="($event.currentTarget as HTMLElement).removeAttribute('open')">
        <summary title="Switch connection"><span>{{ connectionName(activeTab?.profileId ?? "") || "Open connection" }}</span> <UiIcon name="chevron" /></summary>
        <div class="action-options">
          <button v-for="profile in profiles" :key="profile.id" type="button" :class="{ on: profile.id === activeTab?.profileId }" @click="openConnection(profile)"><UiIcon name="bucket" /> {{ profile.name }}</button>
        </div>
      </details>
      <span class="grow"></span>
      <button type="button" @click="profilesDialog?.open()">Connections</button>
      <button type="button" :class="{ on: transfersOpen }" :aria-pressed="transfersOpen" @click="transfersOpen = !transfersOpen">
        Transfers<span v-if="transferBadge" class="count">{{ transferBadge }}</span>
      </button>
    </header>

    <div class="addr">
      <div class="navigation">
        <button type="button" class="icon-button" aria-label="Back" title="Back (Alt+Left)" :disabled="!activeTab || activeTab.historyIndex <= 0" @click="activeTab && walk(activeTab, -1)"><UiIcon name="back" /></button>
        <button type="button" class="icon-button" aria-label="Forward" title="Forward (Alt+Right)" :disabled="!activeTab || activeTab.historyIndex >= activeTab.history.length - 1" @click="activeTab && walk(activeTab, 1)"><UiIcon name="forward" /></button>
        <button type="button" class="icon-button" aria-label="Up one folder" title="Up (Alt+Up)" :disabled="!activeTab?.bucket" @click="goUp"><UiIcon name="up" /></button>
      </div>
      <div class="location" :class="{ editing: pathFocused }">
        <nav class="crumbs" aria-label="Current location">
          <button v-for="(crumb, i) in crumbs" :key="i" type="button" :title="crumb.label" @click="activeTab && navigate(activeTab, crumb.bucket, crumb.prefix)">{{ crumb.label }}</button>
        </nav>
        <input ref="pathInput" :value="pathDisplay" class="path" aria-label="Location" title="Edit location (Ctrl+L)" spellcheck="false" placeholder="Enter a bucket or path"
          @focus="pathFocused = true; pathDraft = (activeTab?.bucket ?? '') + (activeTab?.prefix ? '/' + activeTab.prefix : '')"
          @blur="pathFocused = false" @input="pathDraft = ($event.target as HTMLInputElement).value"
          @keydown.enter="gotoPath" @keydown.esc="pathFocused = false; ($event.target as HTMLInputElement).blur()" />
        <button type="button" class="icon-button refresh" aria-label="Refresh" title="Refresh (F5)" :disabled="!activeTab || activeTab.loading" @click="activeTab && refresh(activeTab)"><UiIcon name="refresh" /></button>
      </div>
      <label class="filter-field">
        <UiIcon name="search" />
        <input ref="filterInput" class="filter" aria-label="Filter this folder" spellcheck="false" placeholder="Filter this folder" :value="activeTab?.filter ?? ''" @input="setFilter" />
        <kbd>Ctrl F</kbd>
      </label>
    </div>

    <div class="tools">
      <div class="action-group">
        <details class="action-menu" @keydown.esc="($event.currentTarget as HTMLElement).removeAttribute('open')">
          <summary><UiIcon name="plus" /> New <UiIcon name="chevron" /></summary>
          <div class="action-options">
            <button type="button" :disabled="!canWrite" @click="makeFolder"><UiIcon name="folder" /> New folder</button>
            <button type="button" :disabled="!canWrite" @click="makeFile"><UiIcon name="file" /> New file</button>
          </div>
        </details>
        <details class="action-menu" @keydown.esc="($event.currentTarget as HTMLElement).removeAttribute('open')">
          <summary><UiIcon name="upload" /> Upload <UiIcon name="chevron" /></summary>
          <div class="action-options">
            <button type="button" :disabled="!canWrite" @click="upload">Upload files…</button>
            <button type="button" :disabled="!canWrite" @click="uploadFolder">Upload folder…</button>
          </div>
        </details>
        <span class="tool-divider"></span>
        <button type="button" class="download-action" aria-label="Download selected items" title="Download selected items" :disabled="!selectedRows.length" @click="download(selectedRows)"><UiIcon name="download" /><span>Download</span></button>
        <button type="button" class="icon-button delete-action" aria-label="Delete selected items" title="Delete selected items" :disabled="!canWrite || !selectedRows.length" @click="remove(selectedRows)"><UiIcon name="trash" /></button>
      </div>
      <div class="view-actions">
        <button type="button" class="search-toggle" :class="{ on: searchOpen || activeTab?.search }" :aria-expanded="searchOpen" :disabled="!activeTab?.bucket" @click="searchOpen = !searchOpen"><UiIcon name="search" /><span>Search bucket</span></button>
        <span class="tool-divider"></span>
        <span class="views" role="group" aria-label="File view">
          <button type="button" class="icon-button" :class="{ on: view === 'details' }" :aria-pressed="view === 'details'" aria-label="Details view" title="Details view" @click="setView('details')"><UiIcon name="list" /></button>
          <button type="button" class="icon-button" :class="{ on: view === 'gallery' }" :aria-pressed="view === 'gallery'" aria-label="Gallery view" title="Gallery view" @click="setView('gallery')"><UiIcon name="grid" /></button>
        </span>
        <button type="button" class="preview-toggle" :class="{ on: previewOpen }" :aria-pressed="previewOpen" title="Toggle preview" @click="previewOpen = !previewOpen"><UiIcon name="preview" /><span>Preview</span></button>
      </div>
    </div>
    <form v-if="searchOpen || activeTab?.search" class="bucket-search" @submit.prevent="runSearch">
      <label for="bucket-search">Search bucket</label>
      <input id="bucket-search" v-model="searchDraft" class="filter search" spellcheck="false" placeholder="Name or pattern, e.g. *.webp" :disabled="!activeTab?.bucket" />
      <button type="submit" :disabled="!activeTab?.bucket || activeTab.loading">Search</button>
      <button type="button" @click="clearSearch(); searchOpen = false">Close</button>
    </form>

    <main class="main">
      <ExplorerTable
        v-if="view === 'details'"
        :rows="viewRows"
        :selected="activeTab?.selected ?? []"
        :cursor="activeTab?.cursor ?? -1"
        :sort-key="activeTab?.sortKey ?? 'name'"
        :sort-dir="activeTab?.sortDir ?? 1"
        :loading="activeTab?.loading ?? false"
        :error="activeTab?.error ?? ''"
        :dimmed="cutKeys"
        @retry="activeTab && refresh(activeTab)"
        :has-more="!!activeTab?.nextToken"
        :profile-id="activeTab?.profileId ?? ''"
        :bucket="activeTab?.bucket ?? ''"
        @select="selectRow"
        @open="openRow"
        @menu="openMenu"
        @sort="sortBy"
        @more="activeTab && more(activeTab)"
      />
      <GalleryView
        v-else
        :rows="viewRows"
        :selected="activeTab?.selected ?? []"
        :profile-id="activeTab?.profileId ?? ''"
        :bucket="activeTab?.bucket ?? ''"
        :loading="activeTab?.loading ?? false"
        :error="activeTab?.error ?? ''"
        :dimmed="cutKeys"
        @retry="activeTab && refresh(activeTab)"
        :has-more="!!activeTab?.nextToken"
        @select="selectRow"
        @open="openRow"
        @menu="openMenu"
        @more="activeTab && more(activeTab)"
      />
      <PreviewPane
        v-if="previewOpen"
        :profile-id="activeTab?.profileId ?? ''"
        :bucket="activeTab?.bucket ?? ''"
        :row="preview"
        @close="previewOpen = false"
        @download="download([$event])"
      />
    </main>

    <TransfersPanel v-if="transfersOpen" @close="transfersOpen = false" />

    <footer class="status" role="status">
      <span v-if="activeTab?.error" class="err">{{ activeTab.error }}</span>
      <template v-else-if="job">
        <span>{{ job.cut ? "Moving" : "Copying" }}{{ job.total ? ` ${job.done} of ${job.total}` : "" }}…</span>
        <button type="button" class="stop" @click="api.cancelTransfer(job.id)">Stop</button>
      </template>
      <span v-else-if="notice">{{ notice }}</span>
      <span v-else-if="activeTab?.loading">Working…</span>
      <span v-else-if="activeTab?.search">
        Search “{{ activeTab.search }}” · {{ activeTab.searchNote }}
      </span>
      <span v-else-if="activeTab">
        {{ activeTab.folderCount }} folders · {{ activeTab.fileCount }}{{ activeTab.nextToken ? "+" : "" }} files ·
        {{ formatBytes(activeTab.totalSize) }}
      </span>
      <span v-else>No tab open.</span>
      <span class="grow"></span>
      <span v-if="activeTab?.selected.length">{{ activeTab.selected.length }} selected</span>
      <span v-if="transferBadge">{{ transferBadge }} transferring</span>
      <span v-if="readOnly" class="warn">read-only</span>
      <span class="connection-status">{{ profiles.find((p) => p.id === activeTab?.profileId)?.name || "No connection" }}</span>
    </footer>

    <ProfilesDialog ref="profilesDialog" :profiles="profiles" @saved="connectionsChanged" />
    <FolderPicker ref="folderPicker" :profiles="profiles" />
    <PropertiesDialog
      :profile-id="activeTab?.profileId ?? ''"
      :bucket="activeTab?.bucket ?? ''"
      :row="propsRow"
      :open="propsOpen"
      @close="propsOpen = false"
    />
    <PresignDialog
      :profile-id="activeTab?.profileId ?? ''"
      :bucket="activeTab?.bucket ?? ''"
      :row="linkRow"
      :open="linkOpen"
      @close="linkOpen = false"
    />
    <ContextMenu v-if="menu" :x="menu.x" :y="menu.y" :items="menuItems" @pick="pickMenu" @close="menu = null" />

    <dialog ref="promptDialog" class="prompt" @close="cancelPrompt">
      <form @submit.prevent="submitPrompt">
        <label>{{ promptState.label }}</label>
        <input ref="promptInput" v-model="promptState.value" spellcheck="false" />
        <div class="pactions">
          <button type="button" @click="cancelPrompt">Cancel</button>
          <button type="submit" class="primary">OK</button>
        </div>
      </form>
    </dialog>
  </div>
</template>

<style>
:root {
  --cols: minmax(0, 1fr) 92px 148px 76px;
  /* Hallmark · component scope · genre: utility/desktop · theme: existing dark shell.
     Tokens live here so the panes and dialogs stop re-deriving the same greys. */
  --color-bg: #16181c;
  --color-panel: #1b1d21;
  --color-raised: #23252b;
  --color-field: #14161a;
  --color-line: #34373f;
  --color-line-strong: #3a3d45;
  --color-text: #dfe1e6;
  --color-text-dim: #9aa0aa;
  --color-text-faint: #8a8f99;
  --color-accent: #4a6ea9;
  --color-accent-soft: #2c3a55;
  --color-danger: #ff8a8a;
  --color-ok: #8fd694;
  --color-focus: #7aa2f7;
  --space-1: 2px;
  --space-2: 4px;
  --space-3: 8px;
  --space-4: 12px;
  --radius-s: 3px;
  --radius-m: 5px;
  --text-xs: 11px;
  --text-s: 12px;
  --text-m: 13px;
  --font-ui: "Segoe UI", Inter, Avenir, Helvetica, Arial, sans-serif;
  --font-mono: ui-monospace, "Cascadia Mono", Consolas, monospace;
  --dur-fast: 90ms;
  --ease-out: cubic-bezier(0.2, 0.8, 0.3, 1);
  color: #dfe1e6;
  background: #16181c;
  font-family: "Segoe UI", Inter, Avenir, Helvetica, Arial, sans-serif;
  font-size: 14px;
  font-synthesis: none;
  text-rendering: optimizeLegibility;
}

html,
body,
#app {
  height: 100%;
  margin: 0;
}

button {
  font: inherit;
}

button:disabled {
  color: #6b6f78;
  cursor: default;
}

.app {
  display: flex;
  flex-direction: column;
  height: 100vh;
  overflow: hidden;
}

.dropzone {
  position: fixed;
  inset: 0;
  z-index: 80;
  display: grid;
  place-items: center;
  border: 2px dashed #4a6ea9;
  background: #16181cd9;
  color: #9dc0ff;
  font-size: 15px;
  pointer-events: none;
}

.tabbar,
.addr,
.tools,
.status {
  display: flex;
  flex: none;
  align-items: center;
  gap: 6px;
  padding: 5px 8px;
}

.tabbar {
  overflow-x: auto;
  border-bottom: 1px solid #34373f;
  background: #1b1d21;
}

.tabbar button,
.addr button,
.tools button {
  padding: 4px 9px;
  border: 1px solid #3a3d45;
  border-radius: 4px;
  background: #23252b;
  color: #dfe1e6;
  cursor: pointer;
}

.tabbar button:hover:not(:disabled),
.addr button:hover:not(:disabled),
.tools button:hover:not(:disabled) {
  border-color: #4a6ea9;
}

.tab {
  display: flex;
  flex: none;
  align-items: center;
  gap: 6px;
  max-width: 260px;
}

.tab.on {
  border-color: #4a6ea9;
  background: #2c3a55;
}

.tlabel {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.tclose {
  flex: none;
  color: #9aa0aa;
}

.tclose:hover {
  color: #ff8a8a;
}

.add {
  flex: none;
}

.grow {
  flex: 1;
}

.tools button.on,
.tabbar button.on {
  border-color: #4a6ea9;
  background: #2c3a55;
}

.addr {
  border-bottom: 1px solid #2a2d33;
}

.crumbs {
  display: flex;
  align-items: center;
  overflow: hidden;
}

.crumbs button {
  padding: 3px 6px;
  border: 0;
  background: none;
  color: #9dc0ff;
  cursor: pointer;
}

.crumbs button:hover {
  text-decoration: underline;
}

.crumbs button + button::before {
  padding-right: 6px;
  color: #6b6f78;
  content: "/";
}

.path,
.filter {
  padding: 4px 8px;
  border: 1px solid #3a3d45;
  border-radius: 4px;
  background: #14161a;
  color: #e6e8ec;
  font: inherit;
  font-size: 13px;
}

.path {
  flex: 1;
  min-width: 180px;
}

.filter {
  width: 200px;
}

.tools {
  border-bottom: 1px solid #34373f;
}

.main {
  display: flex;
  flex: 1;
  min-height: 0;
}

.status {
  border-top: 1px solid #34373f;
  background: #1b1d21;
  color: #8a8f99;
  font-size: 12px;
}

.err {
  color: #ff8a8a;
}

.warn {
  color: #e0b872;
}

.prompt {
  padding: 0;
  border: 1px solid #3a3d45;
  border-radius: 8px;
  background: #1b1d21;
  color: #dfe1e6;
}

.prompt::backdrop {
  background: #000a;
}

.prompt form {
  display: flex;
  flex-direction: column;
  gap: 10px;
  width: 380px;
  padding: 14px;
}

.prompt label {
  color: #9aa0aa;
  font-size: 12px;
}

.prompt input {
  padding: 6px 8px;
  border: 1px solid #3a3d45;
  border-radius: 4px;
  background: #14161a;
  color: #e6e8ec;
  font: inherit;
}

.pactions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}

.pactions button {
  padding: 6px 12px;
  border: 1px solid #3a3d45;
  border-radius: 4px;
  background: #23252b;
  color: #dfe1e6;
  cursor: pointer;
}

.pactions .primary {
  border-color: #4a6ea9;
  background: #2c3a55;
}
</style>
