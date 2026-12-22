# AreTwo - R2 Explorer

A Windows desktop app for browsing and managing Cloudflare R2 buckets over the S3 API, built to behave like File Explorer rather than like a web dashboard. Tauri 2 shell, Rust backend (AWS S3 SDK), Vue 3 frontend. R2 credentials never reach the webview, and nothing sits between the app and R2.

## Feature previews

Screenshots use example connections, files, and generated placeholder images. No private R2 data is shown.

**File browsing and text preview** — inspect files beside the listing, with line numbers and wrapping.

![File browser with a text preview](public/assets/preview.png)

<details>
<summary>Gallery view</summary>

Browse files and folders as tiles.

![Gallery view with example files and folders](public/assets/gallery.png)

</details>

<details>
<summary>Image preview</summary>

View an image alongside the gallery.

![Gallery with a generated example image open in the preview pane](public/assets/gallery_preview.png)

</details>

<details>
<summary>Connection manager</summary>

Manage connections, credentials, and read-only access.

![Connection manager with example profile information](public/assets/1280.png)

</details>

---

## Requirements

| Piece | Version used here | Notes |
| --- | --- | --- |
| Windows | 10 / 11 x64 | WebView2 runtime ships with Edge; the installer expects it present |
| Node.js | 22.15.0 | 20+ should work |
| pnpm | 11.11.0 | npm/yarn work too, commands below are pnpm |
| Rust | stable, 1.89.0 | `x86_64-pc-windows-msvc` toolchain |
| Visual Studio Build Tools | 2022 | "Desktop development with C++" workload — needed to link the exe |
| NSIS + WiX | auto-downloaded | `tauri build` fetches these into `%LOCALAPPDATA%\tauri` on first bundle |

Check what you have:

```powershell
node -v; pnpm -v; rustc -V; cargo -V
```

---

## Quick start

```powershell
pnpm install
pnpm tauri dev
```

The first launch opens an "Add R2 Connection" form (see [Connecting to R2](#connecting-to-r2)).

---

## Development (debug)

```powershell
pnpm tauri dev          # full app: Vite dev server + debug Rust binary + HMR
```

* Frontend edits hot-reload. Rust edits rebuild and restart the window.
* The webview loads `http://localhost:1420` (fixed port — `strictPort` is on, so something else on 1420 makes dev fail loudly).
* Debug binary: `src-tauri\target\debug\aretwo.exe`. `cargo build` alone embeds whatever is currently in `dist\`, so run `pnpm build` first if you care about the assets inside it.

Other dev commands:

```powershell
pnpm dev                                            # Vite only, in a browser — see the note below
pnpm build                                          # vue-tsc --noEmit && vite build (typecheck + dist)
cargo test --manifest-path src-tauri/Cargo.toml     # 10 unit tests, offline
node --experimental-strip-types scripts/rows.check.ts   # asserts on the pure frontend helpers
```

`pnpm dev` in a plain browser has no Tauri IPC, so the app cannot talk to R2. It now prints that in the window instead of throwing `Cannot read properties of undefined (reading 'invoke')`.

## Release build

```powershell
pnpm tauri build
```

Artifacts, all under `src-tauri\target\release\`:

| File | Size | Use |
| --- | --- | --- |
| `aretwo.exe` | ~11.6 MB | portable — run it directly, no install |
| `bundle\nsis\AreTwo - R2 Explorer_0.1.0_x64-setup.exe` | ~3.9 MB | installer (per-user, adds Start Menu entry) |
| `bundle\msi\AreTwo - R2 Explorer_0.1.0_x64_en-US.msi` | ~5.7 MB | MSI for managed deployment |

Useful variants:

```powershell
pnpm tauri build --no-bundle     # just the release exe, skips installer tooling
pnpm tauri build --debug         # release bundling with a debug binary (faster compile)
pnpm tauri build --bundles nsis   # NSIS installer only
```

Notes:

* The build embeds `dist\` — `beforeBuildCommand` runs `pnpm build` for you, so never ship a stale frontend.
* Builds are **unsigned**. Windows SmartScreen will warn on first launch of a downloaded copy; that needs a code-signing certificate (not configured yet).
* Installer names come from `productName` in `src-tauri\tauri.conf.json` (`"AreTwo - R2 Explorer"`). The executable is `aretwo.exe`.
* Config lives in `%APPDATA%\R2Explorer\`, thumbnails and the unfinished transfer list live there too — deleting that folder resets the app.

---

## Connecting to R2

You need four values from the Cloudflare dashboard (R2 → **Manage R2 API Tokens** → create a token with Object Read & Write, scoped to the bucket):

| Field in the app | Where it comes from |
| --- | --- |
| Profile name | Anything you like, e.g. `Development` |
| Account ID | 32 hex chars, shown in the R2 overview / dashboard URL |
| Access key ID | The token's Access Key ID |
| Secret access key | The token's Secret Access Key (shown once) |
| Endpoint | Leave blank — derived as `https://<account-id>.r2.cloudflarestorage.com` |
| Default bucket | Optional; the tab opens here |
| CDN address | Optional; the bucket's public address (`https://pub-xxxx.r2.dev` or a custom domain), used by "Copy CDN link" |

Two things that bite people:

1. **The endpoint is a bare host.** `https://<account-id>.r2.cloudflarestorage.com/example-bucket` is a *URL to a bucket*, not an S3 endpoint. The dialog strips a pasted `/bucket` tail automatically, and empty means "derive it from the account ID".
2. **A custom domain** (e.g. `assets.example.com`) is for public delivery. It is not the S3 API: put it in **CDN address**, which is what "Copy CDN link" uses, never in **Endpoint**.

Read-only connections: tick the box and every mutating command (upload, create, copy, rename, delete) is refused by a single guard in the Rust layer, not by UI checks.

---

## Features

**Browsing** — every saved connection opens in its own tab at startup and the last open folders are restored; a connection menu next to the tabs switches accounts; connections, buckets, prefixes-as-folders, tabs (`Ctrl+T`), per-tab back/forward history, breadcrumb + `r2://` address bar, filter, pagination over large prefixes, 26px density, virtualized table (only visible rows exist in the DOM).

**Columns** — Name, Type, Date Modified, Folders, Files, Size by default; ETag, Storage Class, Extension, Full Key via right-click on the header; drag to resize; sortable; layout persists.

**Folder statistics** — R2 has no folders, so Folders/Files/Size per row cost a paginated scan. They load lazily for visible rows only, three at a time, cached 30 minutes, with right-click → Calculate / Refresh folder statistics.

**Preview** — images (fit/100%, including TGA, DDS and TIFF textures, which are converted for display), text and code with a line-number gutter, wrapping, JSON pretty-print, line/size/type footer, Copy; folder preview shows the same stats as the columns; unknown types fall back to metadata.

**Gallery** — virtualized tile grid for image-heavy buckets; tiles load only when they scroll into view; images up to 64 MB are downscaled to small thumbnails that are cached on disk, and failed loads are retried.

**Transfers** — queue with up to eight parallel connections, real byte progress, files above 8 MiB are sent in parallel 8 MiB parts and continue from the last finished part after a dropped connection or power cut, speed/ETA and total speed, cancel, retry, pause, clear finished, files already in the bucket are recognised by content and skipped, unfinished transfers are offered again after a crash or power cut, transfers wait and continue when the connection drops, Windows taskbar progress, drag-and-drop upload from Explorer (folders are walked recursively, symlinks skipped), folder download with all sub-folders (characters Windows does not allow in names become `_`).

**File management** — upload, upload folder, download, download folder, new folder, new file, rename (implemented as copy + delete, since S3 has no rename; folders show progress, can be stopped and continued, and can merge into an existing folder), cut/copy/paste and Move to… / Copy to… across folders, buckets and connections, delete (batched 1000 keys per request), multi-select, confirmation dialog for destructive actions.

**Search** — filter the current listing instantly, or search the whole bucket with wildcards: `*.webp`, `manga/*/01.webp`, or plain substrings. Server-side scan, 50-page cap, reports how much it scanned.

**Sharing** — copy CDN links for one or many files, copy object key, copy `r2://` URI, create a presigned GET link (5 min / 1 h / 24 h / 7 days / custom, capped at R2's 7-day maximum).

**Properties** — size, content type, modified, ETag, storage class, cache-control, custom metadata, plus prefix stats for folders.

---

## Keyboard shortcuts

| Key | Action |
| --- | --- |
| `Enter` | Open folder / preview file |
| `Backspace`, `Alt+↑` | Parent folder |
| `Alt+←`, `Alt+→`, mouse side buttons | Back / forward |
| `Ctrl+C` / `Ctrl+X` / `Ctrl+V` | Copy / cut / paste files and folders |
| `Ctrl+Shift+C` | Copy CDN links of the selected files |
| `F5` | Refresh |
| `F2` | Rename |
| `Delete` | Delete selection (confirms) |
| `Ctrl+A` | Select all |
| `Ctrl+F`, `/` | Focus filter |
| `Ctrl+L` | Focus address bar |
| `Alt+Enter` | Properties |
| `Ctrl+T` / `Ctrl+W` | New tab / close tab |
| `Ctrl+Shift+T` | Reopen closed tab |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Cycle tabs |
| `↑` / `↓` | Move selection |
| `Esc` | Dismiss the context menu / close an open dialog |
| middle-click | Close tab |

---

## Testing

Offline (always safe):

```powershell
cargo test --manifest-path src-tauri/Cargo.toml        # unit tests incl. prefix maths, copy-source encoding, wildcard search, DPAPI round trip
node --experimental-strip-types scripts/rows.check.ts  # pure frontend logic
pnpm build                                             # types + bundle
pnpm test                                              # frontend helpers + file icon mappings/assets
```

Live smoke test against a real bucket (writes and then deletes objects):

```powershell
$env:R2_PROFILE_ID = "your-profile-id"  # a saved profile id from %APPDATA%\R2Explorer\profiles.json
$env:R2_BUCKET     = "your-test-bucket"
cargo test --manifest-path src-tauri/Cargo.toml -- --ignored --nocapture live_
```

It walks a bucket, scans one prefix, searches `*.webp`, uploads/downloads a small file and a 10 MiB file (multipart), fetches a presigned URL with `curl` and asserts HTTP 200, copies a key containing spaces and Japanese characters, and deletes everything it created under `_r2explorer-smoketest/`. It is skipped unless `--ignored` is passed.

Both environment variables are required; the test has no default account or bucket. Use a dedicated test bucket. UI checks use mocked R2 data; live operations require your own credentials.

## Troubleshooting

| Symptom | Cause | Fix |
| --- | --- | --- |
| `Cannot read properties of undefined (reading 'invoke')` | UI opened without the Tauri shell (browser tab, `dist/index.html`) | run `pnpm tauri dev` or the built exe |
| `403`, `SignatureDoesNotMatch`, `NoSuchBucket` on connect | endpoint includes a bucket path, wrong account ID, or a read-only token used for a write | blank the endpoint, re-check the 32-char account ID, check the read-only flag |
| Presigned link stops working | expired (max 7 days) or the object was renamed | create a new link |
| `pnpm tauri dev` fails: port in use | something else owns 1420 | stop it, or change `server.port` in `vite.config.ts` |
| Window is blank on a fresh machine | WebView2 runtime missing (rare on Win10/11) | install the Evergreen WebView2 runtime |
| First `cargo build` seems hung | it is compiling `aws-sdk-s3` + `tauri` | let it run (~13 min), later builds are incremental |
| SmartScreen warning on the installer | unsigned build | sign it (`pnpm tauri signer`) or run anyway |
| Rename/copy fails on keys with spaces or CJK | would be a bug in `encode_copy_source` | it is unit-tested and live-verified; report it |
| Uploads show 0% then 100% | files under 8 MiB go as a single PutObject | real byte progress starts at 8 MiB (multipart) |

---

## Known gaps

* No PDF / XLSX / DOCX / archive preview — images, text, code and metadata only.
* No SQLite metadata index; folder stats and search rescan R2 (cached in memory for 30 minutes).
* Pause is queue-level; a transfer in flight can only be cancelled and retried.
* No drag-out to Explorer, no code signing, no auto-update.
* UI is dark-only and English-only.

---

## Recommended editor setup

VS Code + [Vue - Official](https://marketplace.visualstudio.com/items?itemName=Vue.volar) + [Tauri](https://marketplace.visualstudio.com/items?itemName=tauri-apps.tauri-vscode) + [rust-analyzer](https://marketplace.visualstudio.com/items?itemName=rust-lang.rust-analyzer).

## License

AreTwo is licensed under the [MIT License](LICENSE).

### Third-party icons

File-type SVG icons are from [Material Icon Theme](https://github.com/material-extensions/vscode-material-icon-theme) by Material Extensions, used under the MIT license. The unmodified subset is included in [`public/icons/material`](public/icons/material), with the full [copyright and license notice](public/icons/material/LICENSE). App branding and toolbar icons are separate from this set.
