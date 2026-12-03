import { invoke, isTauri } from "@tauri-apps/api/core";

export const inTauri = isTauri();

/** URL of the debug-only HTTP bridge (see src-tauri/src/bridge.rs). */
const DEV_BRIDGE = "http://127.0.0.1:1430/call";

export class BackendError extends Error {}

/**
 * Calls the Rust backend. Inside the app this is a Tauri IPC call; in a plain
 * browser tab during development it goes through the dev bridge instead.
 */
export async function call<T = unknown>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (inTauri) {
    try {
      return await invoke<T>("call", { cmd, args: args ?? null });
    } catch (e) {
      throw new BackendError(typeof e === "string" ? e : String((e as Error)?.message ?? e));
    }
  }
  if (!import.meta.env.DEV) {
    throw new BackendError("Esta página solo funciona dentro de la app Visual Rclone.");
  }
  let res: Response;
  try {
    res = await fetch(DEV_BRIDGE, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ cmd, args: args ?? null }),
    });
  } catch {
    throw new BackendError("No hay conexión con el backend. Arranca la app con VR_DEV_BRIDGE=1 npm run tauri dev.");
  }
  const body = (await res.json()) as { ok: boolean; data?: T; error?: string };
  if (!body.ok) throw new BackendError(body.error ?? "Error desconocido");
  return body.data as T;
}

/** Calls an rclone rc method, e.g. rc("operations/list", { fs, remote }). */
export function rc<T = unknown>(method: string, params: Record<string, unknown> = {}): Promise<T> {
  return call<T>("rc", { method, params });
}

export function errorText(e: unknown): string {
  if (e instanceof Error) return e.message;
  return String(e);
}
