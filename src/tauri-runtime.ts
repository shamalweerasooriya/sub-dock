import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen } from "@tauri-apps/api/event";

/** True only inside the Tauri webview (not a plain browser tab). */
export function isTauri(): boolean {
  if (typeof window === "undefined") return false;
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__?: { invoke?: (...args: unknown[]) => unknown };
    }
  ).__TAURI_INTERNALS__;
  return Boolean(internals && typeof internals.invoke === "function");
}

export function invoke<T>(
  cmd: string,
  args?: Record<string, unknown>,
): Promise<T> {
  if (!isTauri()) {
    return Promise.reject(
      new Error(
        "Not running inside Tauri. Use `npm run tauri dev` — do not open the Vite URL in a normal browser.",
      ),
    );
  }
  return tauriInvoke<T>(cmd, args);
}

export function listen<T>(
  event: string,
  handler: (event: { payload: T }) => void,
): Promise<() => void> {
  if (!isTauri()) {
    return Promise.resolve(() => {});
  }
  return tauriListen<T>(event, handler);
}
