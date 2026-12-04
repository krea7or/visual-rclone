import type { JobRecord } from "../../api/types";

/**
 * Percent done: by bytes for transfers, by files checked for comparisons (which move no data).
 * Null when there is nothing to measure yet, e.g. a comparison whose files are all missing on
 * one side: rclone only counts files present on both sides as checks.
 */
export function jobPercent(j: JobRecord): number | null {
  const s = j.stats;
  if (!s) return null;
  if (j.kind === "check") return s.totalChecks ? Math.min(100, (s.checks / s.totalChecks) * 100) : null;
  return s.totalBytes ? Math.min(100, (s.bytes / s.totalBytes) * 100) : null;
}

/** "459 340 revisados · 120 de 300 comparados": what a running comparison has done so far. */
export function checkProgressText(j: JobRecord): string {
  const s = j.stats;
  if (!s) return "Preparando…";
  const parts = [`${(s.listed ?? 0).toLocaleString("es")} listados`];
  if (s.totalChecks) parts.push(`${s.checks.toLocaleString("es")} de ${s.totalChecks.toLocaleString("es")} comparados`);
  return parts.join(" · ");
}
