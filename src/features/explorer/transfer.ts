import { rc } from "../../api/backend";
import { transferParams, type ListItem, type Location, type TransferKind } from "../../api/rclone";

export interface TransferOutcome {
  ok: number;
  failed: { name: string; error: string }[];
}

interface JobStatus {
  finished: boolean;
  success: boolean;
  error: string;
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Starts one async rclone job per item and resolves when all of them have finished. */
export async function runTransfers(kind: TransferKind, src: Location, items: ListItem[], dst: Location): Promise<TransferOutcome> {
  const started: { name: string; jobid: number }[] = [];
  const failed: TransferOutcome["failed"] = [];
  for (const item of items) {
    const { method, params } = transferParams(kind, src, item, dst);
    try {
      const r = await rc<{ jobid: number }>(method, { ...params, _async: true });
      started.push({ name: item.Name, jobid: r.jobid });
    } catch (e) {
      failed.push({ name: item.Name, error: String((e as Error).message ?? e) });
    }
  }
  let ok = 0;
  let pending = started;
  while (pending.length) {
    await sleep(800);
    const still: typeof pending = [];
    for (const j of pending) {
      try {
        const s = await rc<JobStatus>("job/status", { jobid: j.jobid });
        if (!s.finished) still.push(j);
        else if (s.success) ok++;
        else failed.push({ name: j.name, error: s.error });
      } catch (e) {
        failed.push({ name: j.name, error: String((e as Error).message ?? e) });
      }
    }
    pending = still;
  }
  return { ok, failed };
}
