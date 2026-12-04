import { call } from "../../api/backend";
import { fullPath, transferParams, type ListItem, type Location, type TransferKind } from "../../api/rclone";
import type { ExistingPolicy, JobRecord } from "../../api/types";

export interface TransferOutcome {
  ok: number;
  failed: { name: string; error: string }[];
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/**
 * Starts one tracked job per item (visible in Transferencias) and resolves
 * when all of them have finished.
 */
export async function runTransfers(kind: TransferKind, src: Location, items: ListItem[], dst: Location, policy?: ExistingPolicy): Promise<TransferOutcome> {
  const started: { name: string; uid: string }[] = [];
  const failed: TransferOutcome["failed"] = [];
  for (const item of items) {
    const { method, params } = transferParams(kind, src, item, dst, policy);
    try {
      const job = await call<JobRecord>("job_start", {
        label: `${kind === "copy" ? "Copiar" : "Mover"} ${item.Name}`,
        kind,
        method,
        params,
        origin: "explorer",
        src: fullPath(src.fs, item.Path),
        dst: fullPath(dst.fs, dst.path),
      });
      started.push({ name: item.Name, uid: job.uid });
    } catch (e) {
      failed.push({ name: item.Name, error: String((e as Error).message ?? e) });
    }
  }
  let ok = 0;
  let pending = started;
  while (pending.length) {
    await sleep(700);
    const still: typeof pending = [];
    for (const j of pending) {
      const rec = await call<JobRecord | null>("job_get", { uid: j.uid }).catch(() => null);
      if (!rec) failed.push({ name: j.name, error: "Trabajo desaparecido" });
      else if (!rec.finished) still.push(j);
      else if (rec.success) ok++;
      else failed.push({ name: j.name, error: rec.error });
    }
    pending = still;
  }
  return { ok, failed };
}
