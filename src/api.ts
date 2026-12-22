// Thin typed wrappers over the Tauri command surface. No business logic here.
import { invoke } from "@tauri-apps/api/core";
import type {
  FolderEntry,
  FolderStats,
  ListPage,
  ObjectInfo,
  PasteReport,
  PasteRequest,
  Profile,
  SearchResult,
  TextPreview,
  UploadOutcome,
} from "./types";

export const listProfiles = () => invoke<Profile[]>("list_profiles");

export const saveProfile = (profile: Profile, secret?: string) =>
  invoke<void>("save_profile", { profile, secret: secret ?? null });

export const deleteProfile = (id: string) => invoke<void>("delete_profile", { id });

export const listBuckets = (profileId: string) =>
  invoke<string[]>("list_buckets", { profileId });

export const listObjects = (profileId: string, bucket: string, prefix: string, token?: string) =>
  invoke<ListPage>("list_objects", { profileId, bucket, prefix, token: token ?? null });

// Gets all folders, page by page.
export async function listFolders(profileId: string, bucket: string, prefix: string): Promise<FolderEntry[]> {
  const found: FolderEntry[] = [];
  let token: string | undefined;
  do {
    const page = await listObjects(profileId, bucket, prefix, token);
    found.push(...page.folders);
    token = page.nextToken ?? undefined;
  } while (token);
  return found;
}

export const headObject = (profileId: string, bucket: string, key: string) =>
  invoke<ObjectInfo>("head_object", { profileId, bucket, key });

export const readText = (profileId: string, bucket: string, key: string, maxBytes = 2_000_000) =>
  invoke<TextPreview>("read_text", { profileId, bucket, key, maxBytes });

export const readImage = (profileId: string, bucket: string, key: string) =>
  invoke<string>("read_image", { profileId, bucket, key });

export const readThumb = (profileId: string, bucket: string, key: string, etag: string) =>
  invoke<string>("read_thumb", { profileId, bucket, key, etag });

export const pasteObjects = (job: PasteRequest) => invoke<PasteReport>("paste_objects", { job });

export type StateFile = "transfers" | "session";

export const loadState = async (file: StateFile): Promise<unknown> =>
  JSON.parse(await invoke<string>("load_state", { file }));

export const saveState = (file: StateFile, value: unknown) =>
  invoke<void>("save_state", { file, json: JSON.stringify(value) });

export const presignGet = (profileId: string, bucket: string, key: string, expiresSecs: number) =>
  invoke<string>("presign_get", { profileId, bucket, key, expiresSecs });

export const listTree = (profileId: string, bucket: string, prefix: string) =>
  invoke<string[]>("list_tree", { profileId, bucket, prefix });

export const folderStats = (profileId: string, bucket: string, prefix: string) =>
  invoke<FolderStats>("folder_stats", { profileId, bucket, prefix });

export const searchObjects = (
  profileId: string,
  bucket: string,
  prefix: string,
  query: string,
  limit = 500,
) => invoke<SearchResult>("search_objects", { profileId, bucket, prefix, query, limit });

export const testConnection = (profileId: string) =>
  invoke<string>("test_connection", { profileId });

export const revealInExplorer = (path: string) =>
  invoke<void>("reveal_in_explorer", { path });

export const uploadObject = (
  profileId: string,
  bucket: string,
  key: string,
  path: string,
  transferId: string,
  replace = false,
) => invoke<UploadOutcome>("upload_object", { profileId, bucket, key, path, transferId, replace });

export const downloadObject = (
  profileId: string,
  bucket: string,
  key: string,
  destPath: string,
  transferId: string,
) => invoke<void>("download_object", { profileId, bucket, key, destPath, transferId });

export const cancelTransfer = (transferId: string) =>
  invoke<void>("cancel_transfer", { transferId });

export const deleteObjects = (profileId: string, bucket: string, keys: string[]) =>
  invoke<void>("delete_objects", { profileId, bucket, keys });

export const deletePrefix = (profileId: string, bucket: string, prefix: string) =>
  invoke<number>("delete_prefix", { profileId, bucket, prefix });

export const copyObject = (
  profileId: string,
  bucket: string,
  fromKey: string,
  toKey: string,
  replace = false,
) => invoke<void>("copy_object", { profileId, bucket, fromKey, toKey, replace });

export const createFolder = (profileId: string, bucket: string, prefix: string) =>
  invoke<void>("create_folder", { profileId, bucket, prefix });

export const createFile = (profileId: string, bucket: string, key: string) =>
  invoke<void>("create_file", { profileId, bucket, key });

/** Dropped/picked paths → upload candidates; folders come back as one entry per file. */
export const expandUploadPaths = (paths: string[]) =>
  invoke<{ path: string; rel: string }[]>("expand_upload_paths", { paths });
