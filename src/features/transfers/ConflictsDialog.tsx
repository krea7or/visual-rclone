import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { FileText } from "lucide-react";
import { call, errorText, inTauri, rc } from "../../api/backend";
import type { ListItem } from "../../api/rclone";
import type { ConflictAction, ConflictItem, ConflictSet, JobRecord } from "../../api/types";
import { useApp } from "../../app/store";
import { Modal } from "../../components/Modal";
import { formatBytes, formatDate, plural } from "../../lib/format";

const PAGE = 200;
const STAT_CONCURRENCY = 6;

export const ACTION_LABEL: Record<ConflictAction, string> = {
  overwrite: "Sobrescribir",
  keep: "Conservar destino",
  both: "Conservar ambos",
};

const ACTION_DONE: Record<ConflictAction, string> = {
  overwrite: "Sobrescrito",
  keep: "Se conservó el destino",
  both: "Se conservaron ambos",
};

/** Size and date of one conflict on each side; null when rclone can't find it. */
interface Sides {
  src: ListItem | null;
  dst: ListItem | null;
}

async function stat(fs: string, remote: string): Promise<ListItem | null> {
  const r = await rc<{ item: ListItem | null }>("operations/stat", { fs, remote });
  return r.item;
}

/** Runs `fn` over `items` with a few calls at a time. */
async function pool<T>(items: T[], fn: (t: T) => Promise<void>, onDone?: (n: number) => void) {
  let next = 0;
  let done = 0;
  const worker = async () => {
    while (next < items.length) {
      const t = items[next++];
      await fn(t).catch(() => {});
      onDone?.(++done);
    }
  };
  await Promise.all(Array.from({ length: Math.min(STAT_CONCURRENCY, items.length) }, worker));
}

export const time = (i: ListItem | null | undefined) => (i ? new Date(i.ModTime).getTime() : NaN);

export function Side({ label, item, newer }: { label: string; item: ListItem | null | undefined; newer: boolean }) {
  return (
    <span className={`conflict-side${newer ? " newer" : ""}`}>
      <span className="muted">{label}</span>{" "}
      {item === undefined ? (
        <span className="muted">…</span>
      ) : item === null ? (
        <span className="muted">no encontrado</span>
      ) : (
        <>
          {formatBytes(item.Size)} · {formatDate(item.ModTime)}
          {newer && <span className="newer-mark" title="Más reciente"> ★</span>}
        </>
      )}
    </span>
  );
}

function Row({
  item,
  sides,
  choice,
  onChoose,
}: {
  item: ConflictItem;
  sides: Sides | undefined;
  choice: ConflictAction | undefined;
  onChoose: (a: ConflictAction | undefined) => void;
}) {
  const ts = time(sides?.src);
  const td = time(sides?.dst);
  return (
    <li className={`conflict-row${item.decision ? " resolved" : ""}`}>
      <div className="conflict-main">
        <span className="mono ellipsis" title={item.path}>{item.path}</span>
        <div className="conflict-sides small num">
          <Side label="Origen" item={sides?.src} newer={ts > td} />
          <Side label="Destino" item={sides?.dst} newer={td > ts} />
          {item.reason && <span className="muted">{item.reason}</span>}
        </div>
      </div>
      {item.decision ? (
        <span className="tag">{ACTION_DONE[item.decision]}</span>
      ) : (
        <div className="segmented seg-sm" role="group" aria-label={`Qué hacer con ${item.path}`}>
          {(Object.keys(ACTION_LABEL) as ConflictAction[]).map((a) => (
            <button key={a} type="button" className={choice === a ? "on" : ""} aria-pressed={choice === a} onClick={() => onChoose(choice === a ? undefined : a)}>
              {ACTION_LABEL[a]}
            </button>
          ))}
        </div>
      )}
    </li>
  );
}

export function ConflictsDialog({ uid, onClose }: { uid: string; onClose: () => void }) {
  const { jobs, toast, refreshJobs } = useApp();
  const job: JobRecord | undefined = jobs.find((j) => j.uid === uid);
  const [set, setSet] = useState<ConflictSet | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [draft, setDraft] = useState<Record<string, ConflictAction>>({});
  const [sides, setSides] = useState<Record<string, Sides>>({});
  const [limit, setLimit] = useState(PAGE);
  const [showResolved, setShowResolved] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const requested = useRef(new Set<string>());
  /** Same as `sides`, readable right after a fetch. */
  const known = useRef<Record<string, Sides>>({});

  const load = useCallback(async () => {
    try {
      setSet(await call<ConflictSet>("job_conflicts", { uid }));
    } catch (e) {
      setError(errorText(e));
    }
  }, [uid]);

  useEffect(() => {
    load();
  }, [load]);

  // New conflicts keep arriving while the search goes on.
  const detecting = set?.detecting ?? false;
  useEffect(() => {
    if (!detecting) return;
    const t = window.setInterval(load, 1500);
    return () => window.clearInterval(t);
  }, [detecting, load]);

  const pending = useMemo(() => set?.items.filter((i) => !i.decision) ?? [], [set]);
  const resolved = useMemo(() => set?.items.filter((i) => i.decision) ?? [], [set]);
  const rows = useMemo(() => (showResolved ? [...pending, ...resolved] : pending).slice(0, limit), [pending, resolved, showResolved, limit]);

  /** Reads size and date of each side. `all` also waits for the ones already being read. */
  const fetchSides = useCallback(
    async (items: ConflictItem[], all = false, onDone?: (n: number) => void) => {
      if (!set) return;
      const missing = items.filter((i) => (all ? !known.current[i.path] : !requested.current.has(i.path)));
      missing.forEach((i) => requested.current.add(i.path));
      await pool(
        missing,
        async (i) => {
          const [src, dst] = await Promise.all([stat(set.src, i.path).catch(() => null), stat(set.dst, i.path).catch(() => null)]);
          known.current[i.path] = { src, dst };
          setSides((s) => ({ ...s, [i.path]: { src, dst } }));
        },
        onDone,
      );
    },
    [set],
  );

  // Size and date of the rows on screen.
  useEffect(() => {
    fetchSides(rows);
  }, [rows, fetchSides]);

  const choose = (path: string, a: ConflictAction | undefined) =>
    setDraft((d) => {
      const next = { ...d };
      if (a) next[path] = a;
      else delete next[path];
      return next;
    });

  const chooseAll = (a: ConflictAction) => setDraft(Object.fromEntries(pending.map((i) => [i.path, a])));

  /** The newer file wins: overwrite when the source is newer, keep the destination otherwise. */
  const newerWins = async () => {
    setBusy(`Leyendo fechas… 0 de ${pending.length}`);
    await fetchSides(pending, true, (n) => setBusy(`Leyendo fechas… ${n} de ${pending.length}`));
    setBusy(null);
    let undecided = 0;
    const next: Record<string, ConflictAction> = {};
    for (const i of pending) {
      const s = known.current[i.path];
      const ts = time(s?.src);
      const td = time(s?.dst);
      if (Number.isNaN(ts) || Number.isNaN(td) || ts === td) undecided++;
      else next[i.path] = ts > td ? "overwrite" : "keep";
    }
    setDraft(next);
    if (undecided) toast(`${plural(undecided, "archivo tiene", "archivos tienen")} la misma fecha o no se pudo leer: decide a mano.`);
  };

  const decided = pending.filter((i) => draft[i.path]);

  const apply = async () => {
    setBusy("Aplicando…");
    try {
      const started = await call<JobRecord[]>("job_resolve", { uid, decisions: decided.map((i) => ({ path: i.path, action: draft[i.path] })) });
      const n = decided.length;
      toast(started.length ? `${plural(n, "decisión aplicada", "decisiones aplicadas")}: se está copiando en Transferencias` : `${plural(n, "decisión aplicada", "decisiones aplicadas")}`, "ok");
      setDraft({});
      await load();
      refreshJobs();
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      setBusy(null);
    }
  };

  const isMove = set?.kind === "move";
  const running = job ? !job.finished : false;

  return (
    <Modal
      title={`Conflictos: ${set?.label ?? job?.label ?? ""}`}
      onClose={onClose}
      wide
      footer={
        <>
          {inTauri && set?.logPath && (
            <button className="btn btn-ghost" onClick={() => call("open_path", { path: set.logPath }).catch((e) => toast(errorText(e), "error"))}>
              <FileText size={14} /> Registro
            </button>
          )}
          <span className="spacer" />
          {busy && <span className="muted small">{busy}</span>}
          <button className="btn" onClick={onClose}>{decided.length ? "Decidir más tarde" : "Cerrar"}</button>
          <button className="btn btn-primary" onClick={apply} disabled={!decided.length || !!busy}>
            {decided.length ? `Aplicar ${plural(decided.length, "decisión", "decisiones")}` : "Aplicar"}
          </button>
        </>
      }
    >
      {error && <div className="callout callout-error">{error}</div>}
      {set && (
        <div className="conflicts">
          <p className="muted small">
            <span className="mono">{set.src}</span> ⟶ <span className="mono">{set.dst}</span>
          </p>
          <p className="small">
            Estos archivos ya existían en el destino y son distintos. No se han tocado: decide qué hacer con cada uno, ahora o más tarde.
            {running && " La copia del resto sigue mientras tanto."}
            {isMove && " «Conservar destino» deja el archivo en el origen."}
            {" «Conservar ambos» renombra el del destino añadiendo «(anterior …)» y pone el del origen con el nombre original."}
          </p>
          {set.detecting && (
            <div className="busy-inline small">
              <span className="spinner" aria-hidden="true" /> Buscando más conflictos…
            </div>
          )}
          {set.error && <div className="callout callout-warn small">{set.error}</div>}

          {pending.length === 0 && !set.detecting ? (
            <div className="callout callout-ok">No quedan conflictos por resolver.</div>
          ) : (
            pending.length > 0 && (
              <div className="conflict-bulk">
                <span className="muted small">{plural(pending.length, "pendiente", "pendientes")}. Para todos:</span>
                {(Object.keys(ACTION_LABEL) as ConflictAction[]).map((a) => (
                  <button key={a} className="btn btn-sm" onClick={() => chooseAll(a)} disabled={!!busy}>
                    {ACTION_LABEL[a]}
                  </button>
                ))}
                <button className="btn btn-sm" onClick={newerWins} disabled={!!busy} title="Sobrescribe si el origen es más reciente; si no, conserva el destino">
                  El más reciente gana
                </button>
                {decided.length > 0 && (
                  <button className="btn btn-sm btn-ghost" onClick={() => setDraft({})} disabled={!!busy}>
                    Deshacer selección
                  </button>
                )}
              </div>
            )
          )}

          {rows.length > 0 && (
            <ul className="conflict-list">
              {rows.map((i) => (
                <Row key={i.path} item={i} sides={sides[i.path]} choice={draft[i.path]} onChoose={(a) => choose(i.path, a)} />
              ))}
            </ul>
          )}
          <div className="row conflict-more">
            {(showResolved ? set.items.length : pending.length) > limit && (
              <button className="btn btn-sm btn-ghost" onClick={() => setLimit((l) => l + PAGE)}>
                Mostrar {PAGE} más
              </button>
            )}
            {resolved.length > 0 && (
              <label className="check small">
                <input type="checkbox" checked={showResolved} onChange={(e) => setShowResolved(e.target.checked)} />
                <span>Ver también los ya resueltos ({resolved.length})</span>
              </label>
            )}
          </div>
        </div>
      )}
    </Modal>
  );
}

/**
 * The conflicts window, wherever it is opened from. It also opens by itself for
 * runs started in this session: at the first conflict ("live") or when the run
 * ends ("end"), once per run.
 */
export function ConflictsHost() {
  const { jobs, conflictsUid, openConflicts } = useApp();
  // Runs from earlier sessions wait in Transferencias; they don't open by themselves.
  // (A short run can finish between two refreshes, so "seen running" isn't enough.)
  const sessionStart = useRef(Date.now());
  const seenRunning = useRef(new Set<string>());
  const opened = useRef(new Set<string>());

  useEffect(() => {
    if (conflictsUid) opened.current.add(conflictsUid);
  }, [conflictsUid]);

  useEffect(() => {
    for (const j of jobs) if (!j.finished) seenRunning.current.add(j.uid);
    if (conflictsUid) return;
    const due = jobs.find((j) => {
      const c = j.conflicts;
      const thisSession = seenRunning.current.has(j.uid) || j.startedAt >= sessionStart.current;
      if (!c || c.pending === 0 || opened.current.has(j.uid) || !thisSession) return false;
      return c.askWhen === "live" || (j.finished && !c.detecting);
    });
    if (due) openConflicts(due.uid);
  }, [jobs, conflictsUid, openConflicts]);

  if (!conflictsUid) return null;
  return <ConflictsDialog uid={conflictsUid} onClose={() => openConflicts(null)} />;
}

/** A small button that opens a run's conflicts, for job and task lists. */
export function ConflictsBadge({ job }: { job: JobRecord | undefined }) {
  const { openConflicts } = useApp();
  const c = job?.conflicts;
  if (!job || !c || (c.pending === 0 && !c.detecting)) return null;
  return (
    <button className="btn btn-sm conflict-badge" onClick={() => openConflicts(job.uid)} title="Archivos que ya existían en el destino y esperan una decisión">
      {c.pending ? plural(c.pending, "conflicto", "conflictos") : "Buscando conflictos…"}
    </button>
  );
}
