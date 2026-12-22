<script setup lang="ts">
// Dialog for choosing a folder to move or copy into.
import { computed, ref } from "vue";
import * as api from "../api";
import { parentPrefix } from "../rows";
import type { FolderEntry, Place, Profile } from "../types";
import UiIcon from "./UiIcon.vue";

const { profiles } = defineProps<{ profiles: Profile[] }>();

const dialog = ref<HTMLDialogElement | null>(null);
const title = ref("");
const action = ref("");
const place = ref<Place>({ profileId: "", bucket: "", prefix: "" });
const buckets = ref<string[]>([]);
const folders = ref<FolderEntry[]>([]);
const loading = ref(false);
const error = ref("");
const newName = ref("");
let seq = 0;
let resolve: ((place: Place | null) => void) | null = null;

const usable = computed(() => profiles.filter((p) => !p.readOnly));
const path = computed(() =>
  [place.value.bucket, ...place.value.prefix.split("/")].filter(Boolean).join(" / "),
);

async function load() {
  const mine = ++seq;
  const { profileId, bucket, prefix } = place.value;
  loading.value = true;
  error.value = "";
  buckets.value = [];
  folders.value = [];
  try {
    if (!bucket) {
      const found = await api.listBuckets(profileId);
      if (mine === seq) buckets.value = found;
      return;
    }
    const found = await api.listFolders(profileId, bucket, prefix);
    if (mine === seq) folders.value = found;
  } catch (e) {
    if (mine === seq) error.value = String(e);
  } finally {
    if (mine === seq) loading.value = false;
  }
}

function go(next: Partial<Place>) {
  place.value = { ...place.value, ...next };
  void load();
}

function changeProfile(event: Event) {
  const profileId = (event.target as HTMLSelectElement).value;
  const bucket = profiles.find((p) => p.id === profileId)?.defaultBucket ?? "";
  go({ profileId, bucket, prefix: "" });
}

function up() {
  if (place.value.prefix) go({ prefix: parentPrefix(place.value.prefix) });
  else go({ bucket: "" });
}

async function makeFolder() {
  const name = newName.value.trim().replace(/^\/+|\/+$/g, "");
  if (!name || !place.value.bucket) return;
  const prefix = `${place.value.prefix}${name}/`;
  error.value = "";
  try {
    await api.createFolder(place.value.profileId, place.value.bucket, prefix);
    newName.value = "";
    go({ prefix });
  } catch (e) {
    error.value = String(e);
  }
}

function finish(result: Place | null) {
  const done = resolve;
  resolve = null;
  seq++;
  dialog.value?.close();
  done?.(result);
}

function open(options: { title: string; action: string; start: Place }): Promise<Place | null> {
  title.value = options.title;
  action.value = options.action;
  newName.value = "";
  place.value = { ...options.start };
  if (!usable.value.some((p) => p.id === options.start.profileId) && usable.value.length) {
    place.value = {
      profileId: usable.value[0].id,
      bucket: usable.value[0].defaultBucket ?? "",
      prefix: "",
    };
  }
  dialog.value?.showModal();
  void load();
  return new Promise((r) => (resolve = r));
}

defineExpose({ open });
</script>

<template>
  <dialog ref="dialog" class="picker" @close="finish(null)">
    <header>{{ title }}</header>
    <div class="bar">
      <select aria-label="Connection" :value="place.profileId" @change="changeProfile">
        <option v-for="profile in usable" :key="profile.id" :value="profile.id">{{ profile.name }}</option>
      </select>
      <button type="button" aria-label="Up one folder" title="Up one folder" :disabled="!place.bucket" @click="up"><UiIcon name="up" /></button>
      <span class="where" :title="path">{{ path || "Buckets" }}</span>
    </div>
    <ul>
      <li v-for="bucket in buckets" :key="bucket">
        <button type="button" @click="go({ bucket, prefix: '' })"><UiIcon name="bucket" />{{ bucket }}</button>
      </li>
      <li v-for="folder in folders" :key="folder.prefix">
        <button type="button" @click="go({ prefix: folder.prefix })"><UiIcon name="folder" />{{ folder.name }}</button>
      </li>
      <li v-if="loading" class="note">Loading…</li>
      <li v-else-if="error" class="note bad">{{ error }}</li>
      <li v-else-if="!buckets.length && !folders.length" class="note">No folders in here.</li>
    </ul>
    <form class="bar" @submit.prevent="makeFolder">
      <input v-model="newName" aria-label="New folder name" placeholder="New folder name" spellcheck="false" :disabled="!place.bucket" />
      <button type="submit" :disabled="!place.bucket || !newName.trim()">Create folder</button>
    </form>
    <footer>
      <button type="button" @click="finish(null)">Cancel</button>
      <button type="button" class="primary" :disabled="!place.bucket || loading || !!error" @click="finish({ ...place })">{{ action }}</button>
    </footer>
  </dialog>
</template>

<style scoped>
.picker {
  width: 520px;
  max-width: calc(100vw - 32px);
  padding: 0;
  border: 1px solid var(--color-line-strong);
  border-radius: var(--radius-m);
  background: var(--color-panel);
  color: var(--color-text);
  font-size: var(--text-m);
}
.picker::backdrop {
  background: var(--color-backdrop);
}
header {
  padding: var(--space-4) var(--space-5);
  border-bottom: 1px solid var(--color-line);
  font-weight: 600;
}
.bar,
footer {
  display: flex;
  align-items: center;
  gap: var(--space-3);
  padding: var(--space-3) var(--space-5);
}
.where {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  color: var(--color-text-dim);
  text-overflow: ellipsis;
  white-space: nowrap;
}
ul {
  height: 300px;
  margin: 0;
  padding: var(--space-2) var(--space-3);
  border-block: 1px solid var(--color-line);
  background: var(--color-field);
  overflow: auto;
  list-style: none;
}
li button {
  display: flex;
  align-items: center;
  gap: var(--space-3);
  width: 100%;
  padding: var(--space-2) var(--space-3);
  border: 0;
  border-radius: var(--radius-s);
  background: none;
  color: var(--color-text);
  text-align: left;
  cursor: pointer;
}
li button:hover {
  background: var(--color-raised);
}
li .ui-icon {
  color: var(--color-folder);
}
.note {
  padding: var(--space-4);
  color: var(--color-text-faint);
}
.bad {
  color: var(--color-danger);
}
input,
select {
  padding: 5px 8px;
  border: 1px solid var(--color-line-strong);
  border-radius: var(--radius-s);
  background: var(--color-field);
  color: var(--color-text);
}
input {
  flex: 1;
  min-width: 0;
}
.bar button,
footer button {
  display: inline-flex;
  align-items: center;
  padding: 5px 12px;
  border: 1px solid var(--color-line-strong);
  border-radius: var(--radius-s);
  background: var(--color-raised);
  color: var(--color-text);
  cursor: pointer;
}
footer {
  justify-content: flex-end;
}
footer .primary {
  border-color: var(--color-accent);
  background: var(--color-accent-soft);
}
button:disabled {
  color: var(--color-disabled);
  cursor: not-allowed;
}
</style>
