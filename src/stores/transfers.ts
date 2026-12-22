// Transfer queue: real byte progress from Rust (`transfer://progress`), 8 concurrent jobs.
// ponytail: one global queue, no per-profile lanes; add lanes only if a slow profile starves a fast one.
import { computed, reactive, ref } from "vue";
import { listen } from "@tauri-apps/api/event";
import {
  ProgressBarStatus,
  getCurrentWindow,
  type ProgressBarState,
} from "@tauri-apps/api/window";
import * as api from "../api";
import type { TransferProgress } from "../types";

export type TransferStatus = "queued" | "active" | "done" | "skipped" | "failed" | "canceled";

export interface Transfer {
  id: string;
  kind: "upload" | "download";
  profileId: string;
  bucket: string;
  key: string;
  name: string;
  localPath: string;
  total: number;
  transferred: number;
  status: TransferStatus;
  error?: string;
  speed: number;
  eta: number;
  replace: boolean;
  conflict?: boolean;
  netRetries?: number;
  startedAt?: number;
}

// What is saved to disk so transfers can be restored.
type Saved = Pick<
  Transfer,
  "kind" | "profileId" | "bucket" | "key" | "name" | "localPath" | "replace"
>;

const MAX_PARALLEL = 8;
const NET_RETRY_MS = 10_000;
const MAX_NET_RETRIES = 60;
const SAVE_MS = 1500;

const items = reactive<Transfer[]>([]);
const queuePaused = ref(false);
const restored = ref(0);
const offline = ref(false);
const pendingByTarget = new Map<string, Transfer>();
const uploadListeners = new Set<(t: Transfer) => void>();
let saveTimer: ReturnType<typeof setTimeout> | undefined;
let seq = 0;
let running = 0;
let listening = false;
let lastBar = "";
const last = new Map<string, { at: number; bytes: number }>();
const moved = { upload: 0, download: 0 };
const rate = reactive({ upload: 0, download: 0 });
let measuredAt = performance.now();

function progress(p: TransferProgress) {
  const t = items.find((x) => x.id === p.id);
  if (!t) return;
  const now = performance.now();
  const prev = last.get(p.id);
  if (prev && now > prev.at) {
    const bytes = Math.max(0, p.transferred - prev.bytes);
    moved[t.kind] += bytes;
    const instant = (bytes * 1000) / (now - prev.at);
    t.speed = t.speed ? t.speed * 0.7 + instant * 0.3 : instant;
  }
  last.set(p.id, { at: now, bytes: p.transferred });
  t.transferred = p.transferred;
  if (p.total) t.total = p.total;
  t.eta = t.speed > 0 ? Math.max(0, (t.total - t.transferred) / t.speed) : 0;
}

const targetOf = (t: Saved) => `${t.kind}|${t.profileId}|${t.bucket}|${t.key}|${t.localPath}`;

// Errors worth retrying when the connection returns.
const isNetworkError = (error: string) =>
  !/^cannot (read|write)/i.test(error) &&
  /dispatch failure|timed out|timeout|connection (reset|closed|dropped|refused)/i.test(error);

function unfinished(): Saved[] {
  return items
    .filter((t) => t.status === "queued" || t.status === "active" || (t.status === "failed" && !t.conflict))
    .map(({ kind, profileId, bucket, key, name, localPath, replace }) => ({
      kind, profileId, bucket, key, name, localPath, replace,
    }));
}

// Saves the unfinished transfers after a short delay.
function saveSoon() {
  if (saveTimer !== undefined) return;
  saveTimer = setTimeout(() => {
    saveTimer = undefined;
    void api.saveState("transfers", unfinished()).catch(() => {});
  }, SAVE_MS);
}

// Sets the new status and resets speed and time left.
function settle(t: Transfer, status: TransferStatus) {
  t.status = status;
  t.speed = 0;
  t.eta = 0;
  if (status !== "queued") pendingByTarget.delete(targetOf(t));
  saveSoon();
}

// Pauses the queue for a moment, then tries again.
function waitForNetwork() {
  if (offline.value) return;
  offline.value = true;
  setTimeout(() => {
    offline.value = false;
    pump();
  }, NET_RETRY_MS);
}

async function ensureListener() {
  if (listening) return;
  listening = true;
  await listen<TransferProgress>("transfer://progress", (e) => progress(e.payload));
}

/** Windows taskbar progress for the whole queue (§23). Progress is 0..100. */
function taskbar() {
  // `getCurrentWindow()` throws outside the shell (plain `pnpm dev` in a browser).
  if (!("__TAURI_INTERNALS__" in window)) return;
  const active = items.some((t) => t.status === "active");
  const done = items.reduce((sum, t) => sum + t.transferred, 0);
  const total = items.reduce((sum, t) => sum + (t.total || 0), 0);
  const percent = total ? Math.min(100, (done / total) * 100) : 0;

  let state: ProgressBarState;
  if (!active) state = { status: ProgressBarStatus.None, progress: 0 };
  else if (queuePaused.value) state = { status: ProgressBarStatus.Paused, progress: percent };
  else if (!total) state = { status: ProgressBarStatus.Indeterminate, progress: 0 };
  else state = { status: ProgressBarStatus.Normal, progress: percent };

  const key = JSON.stringify(state);
  if (key === lastBar) return;
  lastBar = key;
  void getCurrentWindow()
    .setProgressBar(state)
    .catch(() => {});
}

// ponytail: polled, not watched. A watch re-summed every item on each progress event,
// which stalled the UI once a folder upload queued thousands of files.
setInterval(taskbar, 1000);

// Total speed of all transfers, updated every second.
setInterval(() => {
  const now = performance.now();
  const seconds = (now - measuredAt) / 1000;
  measuredAt = now;
  for (const kind of ["upload", "download"] as const) {
    const busy = items.some((t) => t.status === "active" && t.kind === kind);
    const current = moved[kind] / seconds;
    moved[kind] = 0;
    rate[kind] = !busy ? 0 : rate[kind] ? rate[kind] * 0.85 + current * 0.15 : current;
  }
}, 1000);

async function run(t: Transfer) {
  running++;
  t.status = "active";
  t.startedAt = Date.now();
  t.error = undefined;
  t.conflict = false;
  t.transferred = 0;
  last.delete(t.id);
  try {
    if (t.kind === "upload") {
      const outcome = await api.uploadObject(t.profileId, t.bucket, t.key, t.localPath, t.id, t.replace);
      if (outcome === "conflict") {
        t.transferred = 0;
        t.conflict = true;
        t.error = "A different file with this name is already there.";
        settle(t, "failed");
      } else {
        t.transferred = t.total;
        settle(t, outcome === "skipped" ? "skipped" : "done");
        if (outcome === "uploaded") for (const listener of uploadListeners) listener(t);
      }
    } else {
      await api.downloadObject(t.profileId, t.bucket, t.key, t.localPath, t.id);
      if (t.total) t.transferred = t.total;
      settle(t, "done");
    }
  } catch (e) {
    const msg = String(e);
    if (/cancel/i.test(msg)) settle(t, "canceled");
    else if (isNetworkError(msg) && (t.netRetries ?? 0) < MAX_NET_RETRIES) {
      t.netRetries = (t.netRetries ?? 0) + 1;
      t.error = `Waiting for the connection: ${msg}`;
      settle(t, "queued");
      waitForNetwork();
    } else {
      t.error = msg;
      settle(t, "failed");
    }
  }
  running--;
  pump();
}

function pump() {
  if (queuePaused.value || offline.value) return;
  // `running` instead of counting `active` items: enqueue calls pump once per file,
  // and an O(n) count there made queueing a big folder O(n²).
  let slots = MAX_PARALLEL - running;
  for (const t of items) {
    if (slots <= 0) break;
    if (t.status !== "queued") continue;
    slots--;
    void run(t);
  }
}

function enqueue(t: Omit<Transfer, "id" | "status" | "transferred" | "total" | "speed" | "eta">) {
  void ensureListener();
  if (restored.value) {
    restored.value = 0;
    queuePaused.value = false;
  }
  const waiting = pendingByTarget.get(targetOf(t));
  if (waiting) {
    waiting.replace ||= t.replace;
    pump();
    return waiting;
  }
  const item: Transfer = {
    ...t,
    id: `t${++seq}-${Date.now()}`,
    status: "queued",
    transferred: 0,
    total: 0,
    speed: 0,
    eta: 0,
  };
  // push, not unshift: unshift on a reactive array rewrites every index (O(n) per file).
  // The panel shows newest first.
  items.push(item);
  pendingByTarget.set(targetOf(item), items[items.length - 1]);
  saveSoon();
  pump();
  return item;
}

// Puts a transfer back in the queue.
function requeue(t: Transfer, replace = t.replace) {
  t.replace = replace;
  t.status = "queued";
  t.error = undefined;
  t.conflict = false;
  t.netRetries = 0;
  pendingByTarget.set(targetOf(t), t);
}

// Loads unfinished transfers from last time. They wait until the user resumes.
async function restore(): Promise<number> {
  let saved: Saved[] = [];
  try {
    const parsed = await api.loadState("transfers");
    if (Array.isArray(parsed)) saved = parsed.filter((t) => t?.key && t?.localPath && t?.profileId);
  } catch {
    return 0;
  }
  if (!saved.length) return 0;
  queuePaused.value = true;
  for (const t of saved) enqueue({ ...t });
  restored.value = saved.length;
  return saved.length;
}

export function useTransfers() {
  return {
    items,
    queuePaused,
    restored,
    offline,
    rate,
    restore,
    onUploaded: (listener: (t: Transfer) => void) => {
      uploadListeners.add(listener);
      return () => uploadListeners.delete(listener);
    },
    skippedCount: computed(() => items.filter((t) => t.status === "skipped").length),
    conflictCount: computed(() => items.filter((t) => t.conflict).length),
    retryFailed: () => {
      for (const t of items) if (t.status === "failed" && !t.conflict) requeue(t);
      saveSoon();
      pump();
    },
    replaceConflicts: () => {
      for (const t of items) if (t.conflict) requeue(t, true);
      saveSoon();
      pump();
    },
    discardQueued: () => {
      for (const t of items) if (t.status === "queued") settle(t, "canceled");
      restored.value = 0;
      queuePaused.value = false;
      pump();
    },
    activeCount: computed(() => items.filter((t) => t.status === "active").length),
    queuedCount: computed(() => items.filter((t) => t.status === "queued").length),
    failedCount: computed(() => items.filter((t) => t.status === "failed").length),
    upload: (profileId: string, bucket: string, key: string, path: string, replace = false) =>
      enqueue({ kind: "upload", profileId, bucket, key, name: key.split("/").pop() || key, localPath: path, replace }),
    download: (profileId: string, bucket: string, key: string, destPath: string) =>
      enqueue({ kind: "download", profileId, bucket, key, name: key.split("/").pop() || key, localPath: destPath, replace: true }),
    cancel: async (id: string) => {
      const t = items.find((x) => x.id === id);
      if (!t) return;
      if (t.status === "active") {
        try {
          await api.cancelTransfer(id);
        } catch {
          /* already finished */
        }
      } else if (t.status === "queued") {
        settle(t, "canceled");
      }
    },
    retry: (id: string, replace?: boolean) => {
      const t = items.find((x) => x.id === id);
      if (!t) return;
      requeue(t, replace ?? t.replace);
      saveSoon();
      pump();
    },
    remove: (id: string) => {
      const i = items.findIndex((x) => x.id === id);
      if (i < 0 || items[i].status === "active") return;
      pendingByTarget.delete(targetOf(items[i]));
      items.splice(i, 1);
      saveSoon();
    },
    clearCompleted: () => {
      // Compact in place: one splice per finished item is O(n²) on a big queue.
      let kept = 0;
      for (const t of items) {
        if (t.status !== "done" && t.status !== "skipped" && t.status !== "canceled") items[kept++] = t;
      }
      items.length = kept;
    },
    togglePause: () => {
      queuePaused.value = !queuePaused.value;
      restored.value = 0;
      if (!queuePaused.value) pump();
    },
  };
}
