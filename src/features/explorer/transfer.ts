import { call } from "../../api/backend";
import { fullPath, targetPath, transferParams, type ListItem, type Location, type TransferKind } from "../../api/rclone";
import type { JobRecord } from "../../api/types";

export interface TransferOutcome {
  ok: number;
  failed: { name: string; error: string }[];
  /** Files that already existed in the destination and wait for a decision. */
  conflicts: number;
  /** Files that failed inside folders, to retry or verify from Transferencias. */
  issues: number;
}

/**
 * How one item is transferred: as an rc job of the shared rclone with these
 * options (`_config`), or, to look for conflicts inside a folder ("Preguntarme"),
 * as its own rclone process like a task.
 */
export type TransferPlan = { item: ListItem; config: Record<string, unknown> } | { item: ListItem; process: true };

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/**
 * Starts one tracked job per item (visible in Transferencias) and resolves
 * when all of them have finished.
 */
export async function runTransfers(kind: TransferKind, src: Location, plans: TransferPlan[], dst: Location): Promise<TransferOutcome> {
  const started: { name: string; uid: string }[] = [];
  const failed: TransferOutcome["failed"] = [];
  for (const plan of plans) {
    const { item } = plan;
    const label = `${kind === "copy" ? "Copiar" : "Mover"} ${item.Name}`;
    try {
      let job: JobRecord;
      if ("process" in plan) {
        job = await call<JobRecord>("explorer_transfer", {
          kind,
          label,
          src: fullPath(src.fs, item.Path),
          dst: fullPath(dst.fs, targetPath(item, dst)),
        });
      } else {
        const { method, params } = transferParams(kind, src, item, dst, plan.config);
        job = await call<JobRecord>("job_start", {
          label,
          kind,
          method,
          params,
          origin: "explorer",
          src: fullPath(src.fs, item.Path),
          dst: fullPath(dst.fs, dst.path),
        });
      }
      started.push({ name: item.Name, uid: job.uid });
    } catch (e) {
      failed.push({ name: item.Name, error: String((e as Error).message ?? e) });
    }
  }
  let ok = 0;
  let conflicts = 0;
  let issues = 0;
  let pending = started;
  while (pending.length) {
    await sleep(700);
    const still: typeof pending = [];
    for (const j of pending) {
      const rec = await call<JobRecord | null>("job_get", { uid: j.uid }).catch(() => null);
      if (!rec) failed.push({ name: j.name, error: "Trabajo desaparecido" });
      else if (!rec.finished) still.push(j);
      else {
        conflicts += rec.conflicts?.pending ?? 0;
        issues += rec.issues?.pending ?? 0;
        if (rec.success) ok++;
        else failed.push({ name: j.name, error: rec.error });
      }
    }
    pending = still;
  }
  return { ok, failed, conflicts, issues };
}
