import { useEffect, useState } from "react";
import { FileText, Square } from "lucide-react";
import { call, errorText, inTauri } from "../../api/backend";
import type { CompareList, CompareResult } from "../../api/types";
import { useApp } from "../../app/store";
import { Modal } from "../../components/Modal";
import { formatDuration, plural } from "../../lib/format";
import { checkProgressText, jobPercent } from "../transfers/progress";

type Problem = "missingOnDst" | "differ" | "missingOnSrc" | "failed";
type Tab = Problem | "sharepoint";

const TAB_LABELS: Record<Tab, string> = {
  missingOnDst: "Faltan en el destino",
  differ: "Distintos",
  missingOnSrc: "Solo en el destino",
  failed: "No comprobados",
  sharepoint: "Modificados por SharePoint",
};

const EMPTY: CompareList = { items: [], count: 0 };
const listOf = (r: CompareResult, t: Tab): CompareList => (t === "sharepoint" ? (r.sharepoint ?? EMPTY) : r[t]);

function ItemList({ list }: { list: CompareList }) {
  return (
    <>
      <ul className="preview-list">
        {list.items.map((i) => (
          <li key={i.path}>
            <span className="mono ellipsis">{i.path}</span>
            <span className="muted small">{i.reason ?? ""}</span>
          </li>
        ))}
      </ul>
      {list.count > list.items.length && <p className="muted small pad">Se muestran {list.items.length} de {list.count}.</p>}
    </>
  );
}

function problemTabs(r: CompareResult): Problem[] {
  const tabs: Problem[] = ["missingOnDst", "differ", "missingOnSrc", "failed"];
  return tabs.filter((t) => r[t].count > 0 && !(t === "missingOnSrc" && r.oneWay));
}

function Result({ result, src, dst }: { result: CompareResult; src: string; dst: string }) {
  const rewritten = result.sharepoint?.count ?? 0;
  const tabs: Tab[] = [...problemTabs(result), ...(rewritten > 0 ? (["sharepoint"] as const) : [])];
  const [tab, setTab] = useState<Tab | undefined>(tabs[0]);
  const problems = problemTabs(result).reduce((n, t) => n + result[t].count, 0);
  const clean = problems === 0 && result.errors.length === 0;

  return (
    <div className="compare-result">
      {clean && result.matchCount + rewritten === 0 && (
        <div className="callout callout-info">{result.oneWay ? "El origen no tiene archivos." : "No hay archivos en ninguna de las dos carpetas."}</div>
      )}
      {clean && result.matchCount + rewritten > 0 && (
        <div className="callout callout-ok">
          <strong>{result.oneWay ? "Todo lo del origen ya está en el destino." : "Las dos carpetas tienen los mismos archivos."}</strong>
          <div className="muted small">
            {plural(result.matchCount, "archivo comprobado", "archivos comprobados")}: iguales en <span className="mono">{src}</span> y <span className="mono">{dst}</span>.
          </div>
        </div>
      )}
      {problems > 0 && (
        <div className="preview-summary">
          <strong>{result.oneWay ? "No todo lo del origen está en el destino." : "Las carpetas no son iguales."}</strong>
          {result.missingOnDst.count > 0 && (
            <div className="text-danger"><strong className="num">{plural(result.missingOnDst.count, "archivo falta", "archivos faltan")}</strong> en el destino</div>
          )}
          {result.differ.count > 0 && (
            <div className="text-warn"><strong className="num">{plural(result.differ.count, "archivo es distinto", "archivos son distintos")}</strong> en cada lado</div>
          )}
          {!result.oneWay && result.missingOnSrc.count > 0 && (
            <div><strong className="num">{plural(result.missingOnSrc.count, "archivo está", "archivos están")}</strong> solo en el destino</div>
          )}
          {result.failed.count > 0 && (
            <div className="text-danger"><strong className="num">{plural(result.failed.count, "archivo no se pudo", "archivos no se pudieron")}</strong> comprobar</div>
          )}
          <div className="muted">{plural(result.matchCount, "archivo es igual", "archivos son iguales")}</div>
        </div>
      )}
      {rewritten > 0 && (
        <div className="callout callout-info">
          <strong>{plural(rewritten, "archivo de Office tiene", "archivos de Office tienen")} otro tamaño o hash, como es de esperar.</strong>{" "}
          SharePoint añade sus propios metadatos a los documentos de Office al recibirlos, así que nunca coinciden con el original aunque el documento sea el mismo. Están en los dos lados y no cuentan como diferencias.
        </div>
      )}
      {result.sizeOnly && (
        <div className="callout callout-warn">
          Estas dos ubicaciones no tienen ninguna suma de comprobación en común, así que solo se compararon los tamaños. Dos archivos con el mismo tamaño pero distinto contenido aparecerían como iguales.
        </div>
      )}
      {result.errors.length > 0 && (
        <div className="callout callout-error compare-errors">
          {result.errors.slice(0, 3).map((e, k) => <div key={k}>{e}</div>)}
          {result.errors.length > 3 && (
            <details>
              <summary>{plural(result.errors.length - 3, "error más", "errores más")}</summary>
              {result.errors.slice(3).map((e, k) => <div key={k}>{e}</div>)}
            </details>
          )}
        </div>
      )}
      {tab && (
        <div>
          <div className="tabs" role="tablist">
            {tabs.map((t) => (
              <button key={t} role="tab" aria-selected={tab === t} className={tab === t ? "on" : ""} onClick={() => setTab(t)}>
                {TAB_LABELS[t]} <span className="num muted">{listOf(result, t).count}</span>
              </button>
            ))}
          </div>
          <ItemList list={listOf(result, tab)} />
        </div>
      )}
    </div>
  );
}

interface Props {
  /** The background job running (or that ran) the comparison. */
  jobUid: string;
  onClose: () => void;
}

/**
 * Shows a comparison while it runs and what it found. The comparison is a background
 * job: closing this window leaves it running, and Transferencias can reopen it.
 */
export function CompareDialog({ jobUid, onClose }: Props) {
  const { jobs, refreshJobs, toast, openIssues } = useApp();
  const job = jobs.find((j) => j.uid === jobUid);
  const [result, setResult] = useState<CompareResult | null>(null);
  const [resultError, setResultError] = useState<string | null>(null);

  // A job started a moment ago may not be in the list yet.
  useEffect(() => {
    if (!job) refreshJobs();
  }, [job, refreshJobs]);

  const finished = job?.finished ?? false;
  const hasResult = job?.hasResult ?? false;
  useEffect(() => {
    if (!finished || !hasResult) return;
    let live = true;
    call<CompareResult>("job_result", { uid: jobUid })
      .then((r) => live && setResult(r))
      .catch((e) => live && setResultError(errorText(e)));
    return () => {
      live = false;
    };
  }, [finished, hasResult, jobUid]);

  const stop = async () => {
    try {
      await call("job_stop", { uid: jobUid });
      refreshJobs();
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const s = job?.stats;
  const p = job ? jobPercent(job) : null;
  const src = job?.src ?? "";
  const dst = job?.dst ?? "";

  return (
    <Modal
      title={`Comparar: ${job?.label ?? ""}`}
      onClose={onClose}
      wide
      footer={
        <>
          {job?.logPath && inTauri && (
            <button className="btn btn-ghost" onClick={() => call("open_path", { path: job.logPath }).catch(() => {})}>
              <FileText size={14} /> Abrir registro
            </button>
          )}
          <span className="spacer" />
          {job?.issues && job.issues.pending > 0 && (
            <button
              className="btn btn-primary"
              onClick={() => {
                onClose();
                openIssues(jobUid);
              }}
              title="Copiar desde el origen, verificar o ignorar cada archivo"
            >
              Resolver {plural(job.issues.pending, "diferencia", "diferencias")}
            </button>
          )}
          {job && !finished && (
            <button className="btn btn-ghost" onClick={stop}>
              <Square size={12} /> Detener
            </button>
          )}
          <button className="btn" onClick={onClose}>Cerrar</button>
        </>
      }
    >
      {src && (
        <p className="muted small compare-paths">
          <span className="mono">{src}</span> ⟶ <span className="mono">{dst}</span>
          {result && (result.oneWay ? " · solo en un sentido" : " · en los dos sentidos")}
        </p>
      )}
      {!finished && (
        <div className="compare-running">
          <div className="busy">
            <span className="spinner" aria-hidden="true" />
            <p>Comparando sin cambiar nada (rclone check)…</p>
          </div>
          <div className={`progress${p == null ? " indeterminate" : ""}`} role="progressbar" aria-valuenow={p ?? undefined} aria-valuemin={0} aria-valuemax={100}>
            <span style={p == null ? undefined : { width: `${p}%` }} />
          </div>
          <div className="job-stats num">
            <span>{job ? checkProgressText(job) : "Preparando…"}</span>
            {s?.errors ? <span className="text-warn">{plural(s.errors, "diferencia o error", "diferencias o errores")} hasta ahora</span> : null}
            <span className="spacer" />
            {s && <span className="muted">{formatDuration(s.elapsedTime)}</span>}
          </div>
          <p className="field-help">Puedes cerrar esta ventana: la comparación sigue en segundo plano y el resultado queda en Transferencias.</p>
        </div>
      )}
      {finished && !hasResult && job && <div className="callout callout-error">{job.error || "La comparación no terminó."}</div>}
      {resultError && <div className="callout callout-error">{resultError}</div>}
      {result && <Result result={result} src={src} dst={dst} />}
    </Modal>
  );
}
