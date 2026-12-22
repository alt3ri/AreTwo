// Wire contract with the Rust backend. Field names match #[serde(rename_all = "camelCase")].

export interface Profile {
  id: string;
  name: string;
  accountId: string;
  accessKeyId: string;
  endpoint?: string | null;
  defaultBucket?: string | null;
  /** Public delivery base, e.g. https://pub-xxxx.r2.dev or https://cdn.example.com */
  publicBaseUrl?: string | null;
  readOnly: boolean;
  createdAt: string;
  lastUsedAt?: string | null;
}

export interface FolderEntry {
  prefix: string;
  name: string;
}

export interface ObjectEntry {
  key: string;
  name: string;
  size: number;
  lastModified: string;
  etag: string;
  storageClass: string;
}

export interface ListPage {
  folders: FolderEntry[];
  files: ObjectEntry[];
  nextToken?: string | null;
  truncated: boolean;
  folderCount: number;
  fileCount: number;
  totalSize: number;
}

export interface ObjectInfo {
  size: number;
  contentType?: string | null;
  etag?: string | null;
  lastModified?: string | null;
  storageClass?: string | null;
  cacheControl?: string | null;
  metadata: Record<string, string>;
}

export interface TextPreview {
  text: string;
  size: number;
  truncated: boolean;
}

export interface FolderStats {
  files: number;
  folders: number;
  size: number;
  scannedAt: string;
}

export interface SearchResult {
  files: ObjectEntry[];
  truncated: boolean;
  scanned: number;
}

export type UploadOutcome = "uploaded" | "skipped" | "conflict";

// A folder in a bucket of one connection.
export interface Place {
  profileId: string;
  bucket: string;
  prefix: string;
}

export interface PasteItem {
  key: string;
  folder: boolean;
}

export interface PasteRequest {
  jobId: string;
  fromProfile: string;
  fromBucket: string;
  items: PasteItem[];
  toProfile: string;
  toBucket: string;
  toPrefix: string;
  removeSource: boolean;
  onConflict: "ask" | "skip" | "replace";
  newName?: string;
}

export interface PasteReport {
  needsDecision: boolean;
  conflicts: number;
  total: number;
  copied: number;
  alreadyThere: number;
  skipped: number;
  removed: number;
  canceled: boolean;
  failed: { key: string; error: string }[];
}

export interface TransferProgress {
  id: string;
  transferred: number;
  total: number;
}

/** One row of the explorer table: a folder (prefix) or an object (key). */
export type Entry =
  | { kind: "folder"; name: string; prefix: string; key: string; size: 0 }
  | { kind: "file"; name: string; key: string; prefix: string; size: number };
