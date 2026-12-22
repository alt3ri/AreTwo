// Gallery thumbnails: loads only the tiles on screen and retries failed ones.
import { reactive } from "vue";
import * as api from "../api";

export interface ThumbTarget {
  key: string;
  etag: string;
}

const MAX_ENTRIES = 600;
const MAX_PARALLEL = 6;
const MAX_ATTEMPTS = 3;
const RETRY_MS = 1500;

const cache = reactive<Record<string, string>>({});
const errors = reactive<Record<string, string>>({});
const order: string[] = [];
const pending = new Set<string>();
const attempts = new Map<string, number>();
let wanted: { id: string; profileId: string; bucket: string; target: ThumbTarget }[] = [];

const idOf = (profileId: string, bucket: string, target: ThumbTarget) =>
  `${profileId}|${bucket}|${target.etag}|${target.key}`;

export function peek(profileId: string, bucket: string, target: ThumbTarget): string | undefined {
  return cache[idOf(profileId, bucket, target)];
}

export function errorFor(profileId: string, bucket: string, target: ThumbTarget): string | undefined {
  return errors[idOf(profileId, bucket, target)];
}

// Errors that retrying will not fix.
const permanent = (error: string) =>
  /too large|cannot read this image|cannot render|not an image format|NoSuchKey|NotFound/i.test(error);

async function load(job: (typeof wanted)[number]) {
  const { id, profileId, bucket, target } = job;
  pending.add(id);
  try {
    cache[id] = await api.readThumb(profileId, bucket, target.key, target.etag);
    attempts.delete(id);
    order.push(id);
    while (order.length > MAX_ENTRIES) {
      const old = order.shift();
      if (old && old !== id) delete cache[old];
    }
  } catch (e) {
    const text = String(e);
    const tried = (attempts.get(id) ?? 0) + 1;
    attempts.set(id, tried);
    if (permanent(text) || tried >= MAX_ATTEMPTS) errors[id] = text;
    else await new Promise((resolve) => setTimeout(resolve, RETRY_MS * tried));
  } finally {
    pending.delete(id);
    pump();
  }
}

// Loads a few thumbnails at a time.
function pump() {
  for (const job of wanted) {
    if (pending.size >= MAX_PARALLEL) return;
    if (cache[job.id] || errors[job.id] || pending.has(job.id)) continue;
    void load(job);
  }
}

// Sets which tiles are on screen.
export function show(profileId: string, bucket: string, targets: ThumbTarget[]) {
  wanted =
    profileId && bucket
      ? targets.map((target) => ({ id: idOf(profileId, bucket, target), profileId, bucket, target }))
      : [];
  pump();
}

export function retryFailed() {
  for (const id of Object.keys(errors)) {
    delete errors[id];
    attempts.delete(id);
  }
  pump();
}
