# Sub Dock

Minimal Tauri 2 + React (Vite) desktop app: pick a folder, watch for new video files (`.mp4`, `.mkv`, `.avi`), and download a matching English `.srt` from OpenSubtitles when credentials are configured.

## Prerequisites

- [Rust](https://rustup.rs/) (stable) with `cargo`
- Node.js 20+ and npm

### Linux (Debian / Ubuntu)

Tauri needs **WebKitGTK 4.1** and related dev headers. If `cargo` fails on `javascriptcoregtk-4.1` / `javascriptcore-rs-sys`, install:

```bash
sudo apt update
sudo apt install -y pkg-config build-essential curl libssl-dev \
  libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev patchelf
```

If `javascriptcoregtk-4.1.pc` is still missing, add the JavaScriptCore package explicitly:

```bash
sudo apt install -y libjavascriptcoregtk-4.1-dev
```

Then run `npm run tauri dev` again. Other distros: see [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).

## OpenSubtitles

Create an API key at [OpenSubtitles](https://www.opensubtitles.com/en/consumers). Downloads require a user token, so set:

| Variable | Purpose |
|----------|---------|
| `OPENSUBTITLES_API_KEY` | Required for API calls |
| `OPENSUBTITLES_USERNAME` | Account username |
| `OPENSUBTITLES_PASSWORD` | Account password |
| `SUBDOCK_SUB_LANG` | Optional; default `en` |
| `OPENSUBTITLES_USER_AGENT` | Optional; default `SubDock v0.1` (register a distinct UA with OpenSubtitles if they require it) |

Example:

```bash
export OPENSUBTITLES_API_KEY="your-key"
export OPENSUBTITLES_USERNAME="your-user"
export OPENSUBTITLES_PASSWORD="your-password"
```

### `.env` file (recommended for local dev)

The **Rust** backend loads a `.env` file at startup (before logging). It tries, in order: `../.env` then `.env` relative to the process current directory (so a `.env` next to `package.json` works when `tauri dev` runs with `cwd` = `src-tauri`).

1. Copy `.env.example` to `.env` in the **project root**.
2. Fill in your OpenSubtitles values.

`.env` is gitignored. **Do not** put secrets in `VITE_*` variables — those are embedded in the frontend bundle.

## Development

```bash
npm install
npm run tauri dev
```

Do **not** rely on `npm run dev` alone and then open the Vite URL in Chrome/Firefox: the Tauri IPC bridge (`window.__TAURI_INTERNALS__`) exists only in the window that `tauri dev` opens, so `invoke` will fail in a normal browser tab.

## Production build

```bash
npm run tauri build
```

Installers or bundles appear under `src-tauri/target/release/bundle/`.

## Behavior notes

- The watch is **recursive** under the selected folder.
- Subtitles are written as `{same stem as video}.srt` next to the video.
- If a matching `.srt` already exists, the video is skipped.
- Logs stream to the UI and append to a log file under the OS app log directory (`sub-dock.log`).
- The last selected folder is stored under the app config directory as `sub-dock/config.json`.
