<script setup lang="ts">
import { onMounted, onUnmounted, ref } from "vue";
import type { MenuItem } from "../rows";

const { x, y, items } = defineProps<{ x: number; y: number; items: MenuItem[] }>();
const emit = defineEmits<{ pick: [item: MenuItem]; close: [] }>();

const menu = ref<HTMLUListElement | null>(null);
const spot = ref({ x, y });
const EDGE = 8;

function onPointerDown(event: MouseEvent) {
  if (!(event.target as HTMLElement).closest(".ctx")) emit("close");
}

function onKey(event: KeyboardEvent) {
  if (event.key === "Escape") emit("close");
}

onMounted(() => {
  // Keep the menu inside the window.
  const box = menu.value?.getBoundingClientRect();
  if (box) {
    spot.value = {
      x: Math.max(EDGE, Math.min(x, window.innerWidth - box.width - EDGE)),
      y: Math.max(EDGE, Math.min(y, window.innerHeight - box.height - EDGE)),
    };
  }
  window.addEventListener("mousedown", onPointerDown, true);
  window.addEventListener("keydown", onKey);
});
onUnmounted(() => {
  window.removeEventListener("mousedown", onPointerDown, true);
  window.removeEventListener("keydown", onKey);
});
</script>

<template>
  <ul ref="menu" class="ctx" :style="{ left: spot.x + 'px', top: spot.y + 'px' }">
    <li v-for="item in items" :key="item.id" :class="{ divider: item.divider }">
      <button
        type="button"
        :class="{ danger: item.danger }"
        :disabled="item.disabled"
        @click="emit('pick', item)"
      >
        <span>{{ item.label }}</span>
        <kbd v-if="item.hint">{{ item.hint }}</kbd>
      </button>
    </li>
  </ul>
</template>

<style scoped>
.ctx {
  position: fixed;
  z-index: 60;
  min-width: 240px;
  max-height: calc(100vh - 16px);
  margin: 0;
  overflow: auto;
  padding: 4px;
  list-style: none;
  background: var(--color-raised);
  border: 1px solid var(--color-line-strong);
  border-radius: 6px;
  box-shadow: 0 10px 28px var(--color-backdrop);
}
.ctx button {
  display: flex;
  justify-content: space-between;
  gap: 24px;
  width: 100%;
  padding: 5px 10px;
  border: 0;
  border-radius: 4px;
  background: none;
  color: var(--color-text);
  font: inherit;
  text-align: left;
  cursor: pointer;
}
.ctx .divider {
  margin-top: 4px;
  padding-top: 4px;
  border-top: 1px solid var(--color-line);
}
.ctx button:hover:not(:disabled) {
  background: var(--color-line);
}
.ctx button:disabled {
  color: var(--color-disabled);
  cursor: default;
}
.ctx button.danger {
  color: var(--color-danger);
}
</style>
