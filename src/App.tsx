import { useCallback, useEffect, useState } from "react";
import { invoke, isTauri, listen } from "./tauri-runtime";

type AppStatus = {
  folder: string | null;
  watching: boolean;
};

type LogPayload = { message: string; level: string };

export default function App() {
  const [tauriOk] = useState(() => isTauri());
  const [status, setStatus] = useState<AppStatus>({
    folder: null,
    watching: false,
  });
  const [logs, setLogs] = useState<string[]>([]);

  const pushLog = useCallback((line: string, level?: string) => {
    const ts = new Date().toLocaleTimeString();
    const prefix = level && level !== "info" ? `[${level}] ` : "";
    setLogs((prev) => [...prev.slice(-400), `${ts} ${prefix}${line}`]);
  }, []);

  const refreshStatus = useCallback(async () => {
    try {
      const s = await invoke<AppStatus>("get_status");
      setStatus(s);
    } catch (e) {
      pushLog(`get_status failed: ${String(e)}`, "error");
    }
  }, [pushLog]);

  useEffect(() => {
    if (tauriOk) void refreshStatus();
  }, [refreshStatus, tauriOk]);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void listen<LogPayload>("app-log", (ev) => {
      const { message, level } = ev.payload;
      pushLog(message, level);
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      unlisten?.();
    };
  }, [pushLog]);

  return (
    <>
      <h1>Sub Dock</h1>
      {!tauriOk && (
        <p className="banner" role="alert">
          You are not inside the Tauri app window (e.g. this is a normal browser tab).
          Close this tab and run <code>npm run tauri dev</code> from the project root so
          IPC and Rust commands work.
        </p>
      )}
      <p className="meta">
        Watches a folder for new video files and downloads English subtitles
        (OpenSubtitles). Configure API credentials in a root <code>.env</code> file
        (see <code>.env.example</code>) or export the same variables in your shell.
      </p>
      <div className="row">
        <button
          type="button"
          disabled={!tauriOk}
          onClick={() => void invoke("select_folder").then(() => refreshStatus())}
        >
          Select folder
        </button>
        <button
          type="button"
          disabled={!tauriOk || !status.folder || status.watching}
          onClick={() => void invoke("start_watching").then(() => refreshStatus())}
        >
          Start watching
        </button>
        <button
          type="button"
          disabled={!tauriOk || !status.watching}
          onClick={() => void invoke("stop_watching").then(() => refreshStatus())}
        >
          Stop watching
        </button>
        <button type="button" disabled={!tauriOk} onClick={() => void refreshStatus()}>
          Refresh status
        </button>
      </div>
      <div className="meta">
        <strong>Folder:</strong> {status.folder ?? "(none)"}
        <br />
        <strong>Watching:</strong> {status.watching ? "yes" : "no"}
      </div>
      <div className="logs" aria-live="polite">
        {logs.length === 0 ? (
          <span className="log-line info">Logs will appear here.</span>
        ) : (
          logs.map((line, i) => {
            const cls =
              line.includes("[error]") || line.includes("[ERROR]")
                ? "error"
                : line.includes("[warn]") || line.includes("[WARN]")
                  ? "warn"
                  : "info";
            return (
              <div key={`${i}-${line.slice(0, 24)}`} className={`log-line ${cls}`}>
                {line}
              </div>
            );
          })
        )}
      </div>
    </>
  );
}
