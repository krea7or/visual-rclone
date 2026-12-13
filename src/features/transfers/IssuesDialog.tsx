import { useCallback, useEffect, useMemo, useState } from "react";
import { ClipboardCopy, FileText } from "lucide-react";
import { call, errorText, inTauri } from "../../api/backend";
import type { IssueAction, IssueCategory, IssueItem, IssueSet, IssueStatus, JobRecord } from "../../api/types";
import { useApp } from "../../app/store";
import { Modal } from "../../components/Modal";
import { plural } from "../../lib/format";

const PAGE = 100;
/** Files per verification run (the backend's limit). */
const VERIFY_BATCH = 5000;

interface CategoryInfo {
  title: string;
  /** What happened, in plain words. */
  what: string;
  /** What to do about it, in order. */
  steps: string[];
  recommended: IssueAction;
}

/** In the order they are shown: the ones a retry usually fixes first. */
export const CATEGORY: Record<IssueCategory, CategoryInfo> = {
  integrity: {
    title: "No llegaron íntegros (hash o tamaño distinto)",
    what: "Al terminar de copiarlos, el hash o el tamaño del destino no coincidía con el del origen, así que rclone descartó la copia. Suele pasar con una conexión inestable, un disco o memoria USB con fallos, o un archivo que cambió durante la copia.",
    steps: [
      "Reintenta: casi siempre basta, y rclone vuelve a comprobar el hash al terminar.",
      "Si vuelve a fallar, revisa el disco o la conexión y verifica byte a byte.",
    ],
    recommended: "retry",
  },
  sharepoint: {
    title: "Archivos de Office modificados por SharePoint",
    what: "SharePoint (y OneDrive para empresas) añade sus propios metadatos a los documentos de Office al recibirlos, así que el archivo guardado ya no tiene el tamaño ni el hash del enviado, aunque el documento sea el mismo. rclone lo toma por una copia dañada y la descarta. No es un error de la copia ni se arregla copiando de nuevo.",
    steps: [
      "Reintenta: se copian otra vez sin comprobar el tamaño ni el hash, así que esta vez se quedan en el destino.",
      "Verificar solo comprueba que estén en el destino: SharePoint siempre los cambia, así que compararlos byte a byte no sirve.",
    ],
    recommended: "retry",
  },
  changed: {
    title: "Cambiaron mientras se copiaban",
    what: "Otra aplicación estaba escribiendo en ellos (una base de datos, una descarga, una máquina virtual…), así que la copia no sería fiable.",
    steps: ["Cierra la aplicación que los usa.", "Reintenta."],
    recommended: "retry",
  },
  permission: {
    title: "Sin permiso",
    what: "rclone no pudo leer el archivo del origen o escribir en el destino.",
    steps: [
      "En macOS, da a Visual Rclone «Acceso total al disco» en Ajustes del Sistema › Privacidad y seguridad. En un remoto, revisa los permisos de la cuenta o de la carpeta compartida.",
      "Reintenta.",
    ],
    recommended: "retry",
  },
  space: {
    title: "Destino lleno o cuota superada",
    what: "No queda espacio en el disco de destino o se superó la cuota del servicio.",
    steps: ["Libera espacio o amplía la cuota.", "Reintenta."],
    recommended: "retry",
  },
  unsupported: {
    title: "El destino no admite el nombre o el tamaño",
    what: "El nombre es demasiado largo o lleva caracteres no permitidos, o el archivo supera el tamaño máximo del destino (por ejemplo, 4 GB en discos FAT32).",
    steps: ["Renombra el archivo en el origen, o cambia el formato del disco de destino, y reintenta.", "Si no lo necesitas en el destino, ignóralo."],
    recommended: "ignore",
  },
  notfound: {
    title: "Ya no están en el origen",
    what: "Se borraron, movieron o renombraron después de que rclone los listara.",
    steps: ["Si fue a propósito, ignóralos.", "Si no, búscalos y vuelve a ejecutar la tarea."],
    recommended: "ignore",
  },
  network: {
    title: "Errores de red o del servicio",
    what: "Se agotó el tiempo de espera, se cortó la conexión o el proveedor limitó las peticiones.",
    steps: ["Comprueba la conexión y reintenta, mejor un poco más tarde.", "Si se repite, pon un límite de ancho de banda en Transferencias."],
    recommended: "retry",
  },
  delete: {
    title: "No se pudieron borrar del destino",
    what: "Al sincronizar o mover, rclone tenía que borrar estos archivos y no pudo. Copiar desde el origen no lo arregla.",
    steps: ["Revisa los permisos del destino.", "Vuelve a ejecutar la tarea, o ignóralos si pueden quedarse."],
    recommended: "ignore",
  },
  differ: {
    title: "Distintos en el origen y en el destino",
    what: "El contenido (hash) o el tamaño no coincide: la copia del destino está desactualizada o dañada.",
    steps: ["Copia desde el origen para reemplazar la versión del destino.", "Si crees que es un falso positivo, verifica byte a byte antes de decidir."],
    recommended: "retry",
  },
  missing: {
    title: "Faltan en el destino",
    what: "Están en el origen pero no en el destino.",
    steps: ["Cópialos desde el origen."],
    recommended: "retry",
  },
  unchecked: {
    title: "No se pudieron comprobar",
    what: "rclone no pudo leer alguno de los dos lados para compararlos.",
    steps: ["Verifica otra vez.", "Si se repite, revisa los permisos o la conexión."],
    recommended: "verify",
  },
  other: {
    title: "Otros errores",
    what: "rclone no dio una causa conocida: mira el mensaje de cada archivo.",
    steps: ["Reintenta.", "Si se repite, abre el registro para ver el detalle."],
    recommended: "retry",
  },
};

const ORDER = Object.keys(CATEGORY) as IssueCategory[];

const STATUS_LABEL: Record<Exclude<IssueStatus, "">, string> = {
  fixing: "En curso…",
  fixed: "Resuelto",
  ignored: "Ignorado",
  stale: "Sustituido",
};

const fixable = (c: IssueCategory) => c !== "delete";

function actionLabel(a: IssueAction, isCompare: boolean): string {
  if (a === "retry") return isCompare ? "Copiar del origen" : "Reintentar";
  return a === "verify" ? "Verificar" : "Ignorar";
}

function Row({
  item,
  choice,
  onChoose,
  isCompare,
}: {
  item: IssueItem;
  choice: IssueAction | undefined;
  onChoose: (a: IssueAction | undefined) => void;
  isCompare: boolean;
}) {
  const actions: IssueAction[] = fixable(item.category) ? ["retry", "verify", "ignore"] : ["ignore"];
  return (
    <li className={`conflict-row${item.status && item.status !== "fixing" ? " resolved" : ""}`}>
      <div className="conflict-main">
        <span className="mono ellipsis" title={item.path}>{item.path}</span>
        <span className="muted small issue-message" title={item.message}>{item.message}</span>
        {(item.note || item.attempts > 1) && (
          <span className="small">
            {item.attempts > 1 && <span className="text-warn">{item.attempts} intentos fallidos. </span>}
            {item.note}
          </span>
        )}
      </div>
      {item.status ? (
        <span className={`tag${item.status === "fixed" ? " tag-ok" : item.status === "fixing" ? " tag-run" : ""}`}>{STATUS_LABEL[item.status]}</span>
      ) : (
        <div className="segmented seg-sm" role="group" aria-label={`Qué hacer con ${item.path}`}>
          {actions.map((a) => (
            <button key={a} type="button" className={choice === a ? "on" : ""} aria-pressed={choice === a} onClick={() => onChoose(choice === a ? undefined : a)}>
              {actionLabel(a, isCompare)}
            </button>
          ))}
        </div>
      )}
    </li>
  );
}

function Group({
  category,
  items,
  draft,
  choose,
  chooseAll,
  isCompare,
  busy,
}: {
  category: IssueCategory;
  items: IssueItem[];
  draft: Record<string, IssueAction>;
  choose: (path: string, a: IssueAction | undefined) => void;
  chooseAll: (items: IssueItem[], a: IssueAction) => void;
  isCompare: boolean;
  busy: boolean;
}) {
  const [limit, setLimit] = useState(PAGE);
  const info = CATEGORY[category];
  const pending = items.filter((i) => !i.status);
  const actions: IssueAction[] = fixable(category) ? ["retry", "verify", "ignore"] : ["ignore"];
  return (
    <section className="issue-group">
      <header className="issue-group-head">
        <h3>
          {info.title} <span className="num muted">{items.length}</span>
        </h3>
        <p className="small">{info.what}</p>
        <ol className="issue-steps small">
          {info.steps.map((s) => <li key={s}>{s}</li>)}
        </ol>
        {pending.length > 0 && (
          <div className="row">
            <span className="muted small">{plural(pending.length, "pendiente", "pendientes")}:</span>
            {actions.map((a) => (
              <button key={a} className={`btn btn-sm${a === info.recommended ? " btn-primary" : ""}`} onClick={() => chooseAll(pending, a)} disabled={busy}>
                {actionLabel(a, isCompare)} {pending.length === 1 ? "" : "todos"}
              </button>
            ))}
          </div>
        )}
      </header>
      <ul className="conflict-list">
        {items.slice(0, limit).map((i) => (
          <Row key={i.path} item={i} choice={draft[i.path]} onChoose={(a) => choose(i.path, a)} isCompare={isCompare} />
        ))}
      </ul>
      {items.length > limit && (
        <button className="btn btn-sm btn-ghost conflict-more" onClick={() => setLimit((l) => l + PAGE)}>
          Mostrar {Math.min(PAGE, items.length - limit)} más
        </button>
      )}
    </section>
  );
}

/** Text for the clipboard: one line per file, tab-separated. */
function listText(set: IssueSet): string {
  const head = `${set.label}\n${set.src} ⟶ ${set.dst}\n\nArchivo\tCausa\tMensaje\tEstado\n`;
  const lines = set.items.map((i) => [i.path, CATEGORY[i.category]?.title ?? i.category, i.message, i.status ? STATUS_LABEL[i.status] : "Pendiente"].join("\t"));
  return head + lines.join("\n") + (set.more ? `\n… y ${set.more} más (${set.logPath ? "ver el registro" : "sin identificar"})` : "") + "\n";
}

export function IssuesDialog({ uid, onClose }: { uid: string; onClose: () => void }) {
  const { jobs, toast, refreshJobs } = useApp();
  const job: JobRecord | undefined = jobs.find((j) => j.uid === uid);
  const [set, setSet] = useState<IssueSet | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [draft, setDraft] = useState<Record<string, IssueAction>>({});
  const [download, setDownload] = useState(false);
  const [showDone, setShowDone] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setSet(await call<IssueSet>("job_issues", { uid }));
    } catch (e) {
      setError(errorText(e));
    }
  }, [uid]);

  // Reload whenever the job list says something changed (a retry finished…).
  const infoKey = JSON.stringify(job?.issues ?? null);
  useEffect(() => {
    load();
  }, [load, infoKey]);

  const isCompare = set?.kind === "check";
  const visible = useMemo(() => set?.items.filter((i) => showDone || !i.status || i.status === "fixing") ?? [], [set, showDone]);
  const groups = useMemo(() => {
    const by = new Map<IssueCategory, IssueItem[]>();
    for (const i of visible) {
      const c: IssueCategory = CATEGORY[i.category] ? i.category : "other";
      by.set(c, [...(by.get(c) ?? []), i]);
    }
    return ORDER.filter((c) => by.has(c)).map((c) => ({ category: c, items: by.get(c)! }));
  }, [visible]);

  const pending = set?.items.filter((i) => !i.status) ?? [];
  const fixing = set?.items.filter((i) => i.status === "fixing").length ?? 0;
  const done = (set?.items.length ?? 0) - pending.length - fixing;
  const decided = pending.filter((i) => draft[i.path]);
  const verifying = decided.some((i) => draft[i.path] === "verify");

  const choose = (path: string, a: IssueAction | undefined) =>
    setDraft((d) => {
      const next = { ...d };
      if (a) next[path] = a;
      else delete next[path];
      return next;
    });

  const chooseAll = (items: IssueItem[], a: IssueAction) =>
    setDraft((d) => ({ ...d, ...Object.fromEntries(items.filter((i) => a === "ignore" || fixable(i.category)).map((i) => [i.path, a])) }));

  const apply = async () => {
    setBusy("Aplicando…");
    let runs = 0;
    try {
      for (const action of ["ignore", "retry", "verify"] as IssueAction[]) {
        const chosen = decided.filter((i) => draft[i.path] === action);
        // Office files SharePoint rewrote are retried and verified with other checks: they go in runs of their own.
        const groups = action === "ignore" ? [chosen] : [chosen.filter((i) => i.category === "sharepoint"), chosen.filter((i) => i.category !== "sharepoint")];
        for (const group of groups) {
          const paths = group.map((i) => i.path);
          const batch = action === "verify" ? VERIFY_BATCH : paths.length;
          for (let k = 0; k < paths.length; k += batch) {
            const started = await call<JobRecord | null>("job_fix", { uid, action, paths: paths.slice(k, k + batch), download });
            if (started) runs++;
          }
        }
      }
      const n = decided.length;
      toast(runs ? `${plural(n, "archivo enviado", "archivos enviados")}: sigue el progreso en Transferencias` : `${plural(n, "archivo ignorado", "archivos ignorados")}`, "ok");
      setDraft({});
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      setBusy(null);
      await load();
      refreshJobs();
    }
  };

  const copyList = async () => {
    if (!set) return;
    try {
      await navigator.clipboard.writeText(listText(set));
      toast("Lista copiada al portapapeles", "ok");
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const noDeletes = set?.general.some((g) => g.includes("not deleting files as there were IO errors"));

  return (
    <Modal
      title={`${isCompare ? "Diferencias" : "Archivos con error"}: ${set?.label ?? job?.label ?? ""}`}
      onClose={onClose}
      wide
      footer={
        <>
          {inTauri && set?.logPath && (
            <button className="btn btn-ghost" onClick={() => call("open_path", { path: set.logPath }).catch((e) => toast(errorText(e), "error"))}>
              <FileText size={14} /> Registro
            </button>
          )}
          {set && set.items.length > 0 && (
            <button className="btn btn-ghost" onClick={copyList}>
              <ClipboardCopy size={14} /> Copiar lista
            </button>
          )}
          <span className="spacer" />
          {verifying && (
            <label className="check small" title="Descarga los dos lados y compara su contenido. Más lento, pero no depende de que tengan un hash en común.">
              <input type="checkbox" checked={download} onChange={(e) => setDownload(e.target.checked)} />
              <span>Verificar byte a byte</span>
            </label>
          )}
          {busy && <span className="muted small">{busy}</span>}
          <button className="btn" onClick={onClose}>{decided.length ? "Decidir más tarde" : "Cerrar"}</button>
          <button className="btn btn-primary" onClick={apply} disabled={!decided.length || !!busy}>
            {decided.length ? `Aplicar a ${plural(decided.length, "archivo", "archivos")}` : "Aplicar"}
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
            {isCompare
              ? "La comparación encontró estos archivos. «Copiar del origen» reemplaza lo que hay en el destino; «Verificar» los vuelve a comparar sin cambiar nada; «Ignorar» los deja como están."
              : "Estos archivos no llegaron bien al destino. Cada grupo explica la causa y los pasos recomendados. «Reintentar» los vuelve a transferir desde el origen y rclone comprueba el hash al terminar; «Verificar» los compara con el origen sin cambiar nada; «Ignorar» los deja como están."}
            {" "}Cada reintento o verificación aparece en Transferencias y su resultado vuelve aquí.
          </p>

          {set.general.length > 0 && (
            <div className="callout callout-warn small issue-general">
              <strong>Errores que no son de un archivo concreto</strong>
              {noDeletes && <p>Como hubo errores, rclone no borró nada del destino. Cuando resuelvas los archivos, vuelve a ejecutar la tarea para que lo haga.</p>}
              {set.general.slice(0, 5).map((g, k) => <div key={k} className="mono">{g}</div>)}
              {set.general.length > 5 && (
                <details>
                  <summary>{plural(set.general.length - 5, "error más", "errores más")}</summary>
                  {set.general.slice(5).map((g, k) => <div key={k} className="mono">{g}</div>)}
                </details>
              )}
            </div>
          )}
          {set.more > 0 && (
            <div className="callout callout-info small">
              {set.logPath
                ? <>Hay {plural(set.more, "archivo más", "archivos más")} con error que no caben en la lista: están en el registro. Resuelve estos y vuelve a ejecutar la tarea.</>
                : <>Hubo {plural(set.more, "error más", "errores más")} que rclone ya no recuerda de qué archivo eran. Resuelve estos y vuelve a copiar para reintentar el resto.</>}
            </div>
          )}

          {fixing > 0 && (
            <div className="busy-inline small">
              <span className="spinner" aria-hidden="true" /> {plural(fixing, "archivo en curso", "archivos en curso")}…
            </div>
          )}
          {pending.length === 0 && fixing === 0 && <div className="callout callout-ok">No quedan archivos pendientes.</div>}

          {groups.map((g) => (
            <Group key={g.category} {...g} draft={draft} choose={choose} chooseAll={chooseAll} isCompare={isCompare} busy={!!busy} />
          ))}

          <div className="row conflict-more">
            {/* Always takes its place, so the window doesn't shift under the pointer while choosing. */}
            <button className="btn btn-sm btn-ghost" onClick={() => setDraft({})} disabled={!!busy} style={decided.length ? undefined : { visibility: "hidden" }}>
              Deshacer selección
            </button>
            {done > 0 && (
              <label className="check small">
                <input type="checkbox" checked={showDone} onChange={(e) => setShowDone(e.target.checked)} />
                <span>Ver también los resueltos e ignorados ({done})</span>
              </label>
            )}
          </div>
        </div>
      )}
    </Modal>
  );
}

/** The files-with-errors window, wherever it is opened from. */
export function IssuesHost() {
  const { issuesUid, openIssues } = useApp();
  if (!issuesUid) return null;
  return <IssuesDialog uid={issuesUid} onClose={() => openIssues(null)} />;
}

/** A small button that opens a run's files with errors, for job and task lists. */
export function IssuesBadge({ job }: { job: JobRecord | undefined }) {
  const { openIssues } = useApp();
  const i = job?.issues;
  if (!job || !i || i.pending + i.fixing === 0) return null;
  const isCompare = job.kind === "check";
  const text = i.pending
    ? isCompare
      ? plural(i.pending, "diferencia por resolver", "diferencias por resolver")
      : plural(i.pending, "archivo con error", "archivos con error")
    : "Resolviendo…";
  return (
    <button className="btn btn-sm issue-badge" onClick={() => openIssues(job.uid)} title="Ver la causa y reintentar, verificar o ignorar">
      {text}
    </button>
  );
}
