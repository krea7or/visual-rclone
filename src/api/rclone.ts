import { call, rc } from "./backend";
import type { ExistingPolicy, LocalRoot } from "./types";

// ---------- Providers / config ----------

export interface OptionExample {
  Value: string;
  Help: string;
  Provider?: string;
}

export interface ProviderOption {
  Name: string;
  Help: string;
  Provider?: string;
  Default: unknown;
  DefaultStr?: string;
  Value: unknown;
  ValueStr?: string;
  Examples?: OptionExample[] | null;
  Required: boolean;
  IsPassword: boolean;
  Advanced: boolean;
  Hide: number;
  Type: string;
  Exclusive: boolean;
  Sensitive?: boolean;
}

export interface Provider {
  Name: string;
  Description: string;
  Prefix: string;
  Options: ProviderOption[];
  Hide?: boolean;
}

/** One step of rclone's interactive config state machine. */
export interface ConfigOut {
  State: string;
  Option: ProviderOption | null;
  Error: string;
  Result: string;
}

let providersCache: Promise<Provider[]> | null = null;

export function getProviders(): Promise<Provider[]> {
  if (!providersCache) {
    providersCache = rc<{ providers: Provider[] }>("config/providers")
      .then((r) => r.providers.filter((p) => !p.Hide).sort((a, b) => a.Description.localeCompare(b.Description)))
      .catch((e) => {
        providersCache = null;
        throw e;
      });
  }
  return providersCache;
}

/** Applies rclone's per-provider filter ("AWS,Ceph" or "!AWS,Minio"). */
export function matchesProvider(filter: string | undefined, provider: string): boolean {
  if (!filter) return true;
  const negate = filter.startsWith("!");
  const list = (negate ? filter.slice(1) : filter).split(",").map((s) => s.trim());
  const hit = list.includes(provider);
  return negate ? !hit : hit;
}

export function defaultString(o: ProviderOption): string {
  if (o.DefaultStr !== undefined) return o.DefaultStr;
  if (o.Default == null) return "";
  return String(o.Default);
}

export async function createRemote(name: string, type: string, parameters: Record<string, string>): Promise<ConfigOut> {
  return rc<ConfigOut>("config/create", { name, type, parameters, opt: { nonInteractive: true, obscure: true } });
}

export async function updateRemote(name: string, parameters: Record<string, string>): Promise<ConfigOut> {
  return rc<ConfigOut>("config/update", { name, parameters, opt: { nonInteractive: true, obscure: true } });
}

export async function continueConfig(name: string, state: string, result: string): Promise<ConfigOut> {
  return rc<ConfigOut>("config/update", {
    name,
    parameters: {},
    opt: { nonInteractive: true, continue: true, state, result },
  });
}

export async function getRemoteConfig(name: string): Promise<Record<string, string>> {
  return rc<Record<string, string>>("config/get", { name });
}

export async function deleteRemote(name: string): Promise<void> {
  await rc("config/delete", { name });
}

// ---------- Files ----------

export interface ListItem {
  Path: string;
  Name: string;
  Size: number;
  MimeType: string;
  ModTime: string;
  IsDir: boolean;
}

/** A place rclone can address: `fs` is a remote ("drive:") or a local root ("/"), `path` is relative to it. */
export interface Location {
  fs: string;
  path: string;
}

export function joinPath(...parts: string[]): string {
  return parts
    .filter(Boolean)
    .join("/")
    .replace(/\/{2,}/g, "/")
    .replace(/^\/|\/$/g, "");
}

/** Full rclone path for a location, e.g. "drive:Fotos/2024" or "/Users/ana/Fotos". */
export function fullPath(fs: string, path: string): string {
  if (!path) return fs;
  if (fs.endsWith(":") || fs.endsWith("/") || fs.endsWith("\\")) return fs + path;
  return `${fs}/${path}`;
}

export function parentPath(path: string): string {
  const i = path.lastIndexOf("/");
  return i < 0 ? "" : path.slice(0, i);
}

export function baseName(path: string): string {
  const i = path.lastIndexOf("/");
  return i < 0 ? path : path.slice(i + 1);
}

export async function listDir(loc: Location): Promise<ListItem[]> {
  const r = await rc<{ list: ListItem[] }>("operations/list", { fs: loc.fs, remote: loc.path });
  return r.list ?? [];
}

export interface About {
  total?: number;
  used?: number;
  free?: number;
}

export function about(fs: string): Promise<About> {
  return rc<About>("operations/about", { fs });
}

export async function mkdir(loc: Location, name: string): Promise<void> {
  await rc("operations/mkdir", { fs: loc.fs, remote: joinPath(loc.path, name) });
}

export async function deleteItem(fs: string, item: ListItem): Promise<void> {
  if (item.IsDir) await rc("operations/purge", { fs, remote: item.Path });
  else await rc("operations/deletefile", { fs, remote: item.Path });
}

export async function renameItem(fs: string, item: ListItem, newName: string): Promise<void> {
  const target = joinPath(parentPath(item.Path), newName);
  if (item.IsDir) {
    await rc("sync/move", { srcFs: fullPath(fs, item.Path), dstFs: fullPath(fs, target), deleteEmptySrcDirs: true, createEmptySrcDirs: true });
  } else {
    await rc("operations/movefile", { srcFs: fs, srcRemote: item.Path, dstFs: fs, dstRemote: target });
  }
}

export type TransferKind = "copy" | "move";

/**
 * rclone options (`_config`) for files that already exist in the destination.
 * Moving with UpdateOlder would delete sources whose destination is newer, so a
 * move never overwrites instead: what isn't moved stays in the source.
 */
export function existingConfig(kind: TransferKind, policy: ExistingPolicy | undefined): Record<string, unknown> {
  if (policy === "skip" || policy === "ask" || (policy === "newer" && kind === "move")) return { IgnoreExisting: true };
  if (policy === "newer") return { UpdateOlder: true };
  return {};
}

/**
 * "Keep both": the destination's file is renamed to "name (anterior 2026-12-04 1530).ext"
 * and the source's takes its name. Same suffix as conflicts.rs (no ":" for Windows).
 */
export function keepBothConfig(): Record<string, unknown> {
  const d = new Date();
  const p = (n: number) => String(n).padStart(2, "0");
  const stamp = `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}${p(d.getMinutes())}`;
  return { Suffix: ` (anterior ${stamp})`, SuffixKeepExtension: true };
}

/** Destination path of an item copied or moved into `dst`. */
export function targetPath(item: ListItem, dst: Location): string {
  return joinPath(dst.path, item.Name);
}

/** rc method + params that copy or move one item into a destination directory. */
export function transferParams(kind: TransferKind, src: Location, item: ListItem, dst: Location, config: Record<string, unknown> = {}) {
  const dstPath = joinPath(dst.path, item.Name);
  const extra = Object.keys(config).length ? { _config: config } : {};
  if (item.IsDir) {
    return {
      method: kind === "copy" ? "sync/copy" : "sync/move",
      params: {
        srcFs: fullPath(src.fs, item.Path),
        dstFs: fullPath(dst.fs, dstPath),
        createEmptySrcDirs: true,
        ...(kind === "move" ? { deleteEmptySrcDirs: true } : {}),
        ...extra,
      },
    };
  }
  return {
    method: kind === "copy" ? "operations/copyfile" : "operations/movefile",
    params: { srcFs: src.fs, srcRemote: item.Path, dstFs: dst.fs, dstRemote: dstPath, ...extra },
  };
}

export function localRoots(): Promise<LocalRoot[]> {
  return call<LocalRoot[]>("local_roots");
}
