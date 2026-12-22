// Upload entry points: drag & drop plus folder-picker expansion.
//
// WebView2 gives HTML5 drag events no filesystem paths, so drops are read from
// Tauri's native drag-drop events instead of DOM handlers.
import { ref } from "vue";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import * as api from "../api";
import { basename, joinPrefix, matchFolders } from "../rows";
import { useTransfers } from "./transfers";

export interface UploadTarget {
  profileId: string;
  bucket: string;
  prefix: string;
}

/** Expands dropped/picked paths into upload candidates; folders are walked recursively. */
export const expandPaths = (paths: string[]) => api.expandUploadPaths(paths);

export function useUploadDrop(
  target: () => UploadTarget | null,
  onQueued: (count: number, renamed: string[]) => void,
  onError: (error: string) => void,
) {
  const dragging = ref(false);
  const transfers = useTransfers();
  let started = false;

  /** Enqueues every file under `paths`. Returns how many were queued. */
  async function upload(paths: string[]): Promise<number> {
    const dest = target();
    if (!dest || !paths.length) return 0;
    const files = await expandPaths(paths);
    // Upload into existing folders when the names match.
    const folders = await matchFolders(
      dest.prefix,
      files.map((f) => f.rel),
      async (prefix) => (await api.listFolders(dest.profileId, dest.bucket, prefix)).map((f) => f.name),
    );
    const renamed = new Set<string>();
    for (const file of files) {
      const cut = file.rel.lastIndexOf("/");
      const dir = cut < 0 ? "" : file.rel.slice(0, cut);
      const prefix = folders.get(dir) ?? dest.prefix;
      if (dir && prefix !== `${dest.prefix}${dir}/`) renamed.add(prefix);
      transfers.upload(dest.profileId, dest.bucket, joinPrefix(prefix, basename(file.rel)), file.path);
    }
    onQueued(files.length, [...renamed]);
    return files.length;
  }

  async function start() {
    if (started) return;
    started = true;
    try {
      await getCurrentWebview().onDragDropEvent((event) => {
        const payload = event.payload;
        if (payload.type === "enter" || payload.type === "over") {
          dragging.value = target() !== null;
        } else if (payload.type === "leave") {
          dragging.value = false;
        } else if (payload.type === "drop") {
          dragging.value = false;
          void upload(payload.paths).catch((e: unknown) => onError(String(e)));
        }
      });
    } catch {
      // Not inside a Tauri webview (plain `pnpm dev` in a browser): drops just never fire.
    }
  }

  return { dragging, start, upload };
}
