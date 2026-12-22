<script setup lang="ts">
import { computed } from "vue";
import * as api from "../api";
import { formatBytes } from "../rows";
import { useTransfers, type Transfer } from "../stores/transfers";

const emit = defineEmits<{ close: [] }>();

const {
  items,
  queuePaused,
  activeCount,
  queuedCount,
  failedCount,
  skippedCount,
  conflictCount,
  restored,
  offline,
  rate,
  retryFailed,
  replaceConflicts,
  discardQueued,
  cancel,
  retry,
  remove,
  clearCompleted,
  togglePause,
} = useTransfers();

// ponytail: renders at most LIMIT rows. A full v-for over a big folder upload re-diffed
// every row on each progress event and froze the window; virtualize if all rows must scroll.
const LIMIT = 200;
/** Active and failed first, then newest first. */
const shown = computed(() => {
  const pinned = items.filter((t) => t.status === "active" || t.status === "failed").slice(0, LIMIT);
  const rest: Transfer[] = [];
  for (let i = items.length - 1; i >= 0 && pinned.length + rest.length < LIMIT; i--) {
    if (items[i].status !== "active" && items[i].status !== "failed") rest.push(items[i]);
  }
  return pinned.concat(rest);
});

function percent(transferred: number, total: number): number {
  return total > 0 ? Math.min(100, Math.round((transferred / total) * 100)) : 0;
}

function left(total: number, transferred: number, speed: number): string {
  if (!speed) return "";
  const seconds = Math.round(Math.max(0, total - transferred) / speed);
  return seconds < 60 ? `${seconds}s left` : `${Math.floor(seconds / 60)}m ${seconds % 60}s left`;
}

function speed(bytes: number): string {
  return `${formatBytes(Math.round(bytes))}/s (${((bytes * 8) / 1e6).toFixed(1)} Mbps)`;
}

async function reveal(path: string) {
  try {
    await api.revealInExplorer(path);
  } catch {
    /* the file was moved or deleted since the transfer finished */
  }
}
</script>

<template>
  <section class="panel">
    <header class="thead">
      <strong>Transfers</strong>
      <span class="counts">{{ activeCount }} active · {{ queuedCount }} queued · {{ failedCount }} failed<template v-if="skippedCount"> · {{ skippedCount }} already uploaded, skipped</template></span>
      <span v-if="rate.upload" class="rate" title="Total upload speed of all transfers">↑ {{ speed(rate.upload) }}</span>
      <span v-if="rate.download" class="rate" title="Total download speed of all transfers">↓ {{ speed(rate.download) }}</span>
      <button v-if="conflictCount" type="button" @click="replaceConflicts">Replace {{ conflictCount }} existing</button>
      <button v-if="failedCount > conflictCount" type="button" @click="retryFailed">Retry failed</button>
      <button type="button" :class="{ on: queuePaused }" @click="togglePause">
        {{ queuePaused ? "Resume" : "Pause" }}
      </button>
      <button type="button" @click="clearCompleted">Clear finished</button>
      <button type="button" class="x" @click="emit('close')">✕</button>
    </header>

    <p v-if="restored" class="resume">
      <span>{{ restored }} transfer{{ restored === 1 ? "" : "s" }} did not finish last time. Anything already uploaded will be skipped.</span>
      <button type="button" class="on" @click="togglePause">Resume</button>
      <button type="button" @click="discardQueued">Discard</button>
    </p>
    <p v-else-if="offline" class="resume">No connection. Transfers continue by themselves when it returns.</p>

    <p v-if="!items.length" class="none">No transfers yet.</p>

    <ul class="list">
      <li v-for="t in shown" :key="t.id" :class="t.status">
        <div class="line">
          <span class="arrow">{{ t.kind === "upload" ? "↑" : "↓" }}</span>
          <span class="name">{{ t.name }}</span>
          <span class="status">{{ t.status === "skipped" ? "already uploaded" : t.status }}</span>
        </div>
        <div class="bar">
          <div class="fill" :style="{ width: percent(t.transferred, t.total) + '%' }"></div>
        </div>
        <div class="line sub">
          <span>
            {{ formatBytes(t.transferred) }}<template v-if="t.total"> / {{ formatBytes(t.total) }}</template>
          </span>
          <span v-if="t.speed">{{ formatBytes(Math.round(t.speed)) }}/s</span>
          <span v-if="t.eta">{{ left(t.total, t.transferred, t.speed) }}</span>
          <span class="spacer"></span>
          <button v-if="t.status === 'active' || t.status === 'queued'" type="button" @click="cancel(t.id)">
            Cancel
          </button>
          <button v-if="t.conflict" type="button" @click="retry(t.id, true)">Replace</button>
          <button v-else-if="t.status === 'failed' || t.status === 'canceled'" type="button" @click="retry(t.id)">
            Retry
          </button>
          <button
            v-if="t.kind === 'download' && t.status === 'done'"
            type="button"
            @click="reveal(t.localPath)"
          >
            Reveal
          </button>
          <button v-if="t.status !== 'active'" type="button" @click="remove(t.id)">Remove</button>
        </div>
        <p v-if="t.error" class="err">{{ t.error }}</p>
      </li>
    </ul>
    <p v-if="items.length > shown.length" class="none">{{ items.length - shown.length }} more not shown</p>
  </section>
</template>

<style scoped>
.panel {
  display: flex;
  flex-direction: column;
  max-height: 45vh;
  border-top: 1px solid var(--color-line);
  background: var(--color-panel);
}
.thead {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 8px 10px;
  border-bottom: 1px solid var(--color-line);
  font-size: 13px;
}
.counts {
  flex: 1;
  color: var(--color-text-faint);
  font-size: 12px;
}
.rate {
  font-size: 12px;
  font-variant-numeric: tabular-nums;
}
.resume {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 0;
  padding: 8px 10px;
  border-bottom: 1px solid var(--color-line);
  background: var(--color-accent-soft);
  font-size: 12px;
}
.resume span {
  flex: 1;
}
.resume button,
.thead button,
.list button {
  padding: 3px 8px;
  border: 1px solid var(--color-line-strong);
  border-radius: 4px;
  background: var(--color-raised);
  color: var(--color-text);
  font: inherit;
  font-size: 12px;
  cursor: pointer;
}
.thead button.on {
  border-color: var(--color-accent);
  background: var(--color-accent-soft);
}
.none {
  margin: 10px;
  color: var(--color-text-faint);
  font-size: 13px;
}
.list {
  margin: 0;
  padding: 0;
  overflow: auto;
  list-style: none;
}
.list li {
  padding: 8px 10px;
  border-bottom: 1px solid var(--color-raised);
}
.line {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 13px;
}
.line.sub {
  margin-top: 4px;
  color: var(--color-text-faint);
  font-size: 12px;
}
.spacer {
  flex: 1;
}
.arrow {
  color: var(--color-focus);
}
.name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.status {
  margin-left: auto;
  color: var(--color-text-faint);
  font-size: 12px;
}
.bar {
  height: 4px;
  margin-top: 6px;
  border-radius: 2px;
  background: var(--color-line);
  overflow: hidden;
}
.fill {
  height: 100%;
  background: var(--color-accent);
  transition: width 0.2s linear;
}
.list li.done .fill,
.list li.skipped .fill {
  background: var(--color-ok);
}
.list li.failed .fill,
.list li.canceled .fill {
  background: var(--color-danger);
}
.err {
  margin: 4px 0 0;
  color: var(--color-danger);
  font-size: 12px;
}
</style>
