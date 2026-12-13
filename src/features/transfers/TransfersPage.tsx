import { useEffect, useState } from "react";
import { Eye, Gauge, Square } from "lucide-react";
import { call, errorText, rc } from "../../api/backend";
import type { JobRecord } from "../../api/types";
import { useApp } from "../../app/store";
import { formatBytes, formatDuration, formatSpeed, plural } from "../../lib/format";
import { CompareDialog } from "../tasks/CompareDialog";
import { ConflictsBadge } from "./ConflictsDialog";
import { IssuesBadge } from "./IssuesDialog";
import { checkProgressText, jobPercent } from "./progress";

const KIND_LABEL: Record<string, string> = { copy: "Copia", move: "Movimiento", sync: "Sincronización", check: "Comparación" };
const ORIGIN_LABEL: Record<string, string> = { explorer: "Explorador", task: "Tarea", schedule: "Programada" };

function RunningJob({ job, onStop, onView }: { job: JobRecord; onStop: () => void; onView: () => void }) {
  const s = job.stats;
  const p = jobPercent(job);
  const isCheck = job.kind === "check";
  return (
    <article className="job">
      <header className="job-head">
        <div>
          <h3>{job.label}</h3>
          <p className="muted job-route">
            {job.src && <span className="mono">{job.src}</span>}
            {job.dst && (
              <>
                <span aria-hidden="true"> ⟶ </span>
                <span className="mono">{job.dst}</span>
              </>
            )}
          </p>
        </div>
        <span className="tag tag-run">{KIND_LABEL[job.kind] ?? job.kind}</span>
        <div className="job-actions">
          <ConflictsBadge job={job} />
          {isCheck && (
            <button className="btn btn-sm btn-ghost" onClick={onView}>
              <Eye size={13} /> Ver
            </button>
          )}
          <button className="btn btn-sm" onClick={onStop}>
            <Square size={12} /> Detener
          </button>
        </div>
      </header>
      <div className={`progress${isCheck && p == null ? " indeterminate" : ""}`} role="progressbar" aria-valuenow={p ?? undefined} aria-valuemin={0} aria-valuemax={100}>
        <span style={isCheck && p == null ? undefined : { width: `${p ?? 0}%` }} />
      </div>
      {isCheck ? (
        <div className="job-stats num">
          <span>
            {checkProgressText(job)}
            {p != null && ` · ${p.toFixed(0)} %`}
          </span>
          {s?.errors ? <span className="text-warn">{plural(s.errors, "diferencia o error", "diferencias o errores")}</span> : null}
          <span className="spacer" />
          {s && <span className="muted">{formatDuration(s.elapsedTime)}</span>}
        </div>
      ) : (
        <div className="job-stats num">
          <span>
            {formatBytes(s?.bytes ?? 0)}
            {s?.totalBytes ? ` de ${formatBytes(s.totalBytes)}` : ""}
            {p != null && ` · ${p.toFixed(0)} %`}
          </span>
          <span>{s ? `${s.transfers} de ${s.totalTransfers} archivos` : "Preparando…"}</span>
          {s?.checks ? <span>{s.checks} comprobados</span> : null}
          {s?.errors ? <span className="text-danger">{plural(s.errors, "error", "errores")}</span> : null}
          <span className="spacer" />
          {s?.eta != null && <span className="muted">quedan {formatDuration(s.eta)}</span>}
          <span className="flow-speed">{formatSpeed(s?.speed)}</span>
        </div>
      )}
      {s?.transferring && s.transferring.length > 0 && (
        <ul className="job-files" aria-label="Archivos en curso">
          {s.transferring.map((f) => (
            <li key={f.name} className="file-row">
              <span className="mono ellipsis" title={f.name}>{f.name}</span>
              <span className="progress mini" role="progressbar" aria-valuenow={f.percentage ?? 0} aria-valuemin={0} aria-valuemax={100}>
                <span style={{ width: `${f.percentage ?? 0}%` }} />
              </span>
              <span className="num muted">{f.percentage ?? 0} %</span>
              <span className="num muted">{formatSpeed(f.speedAvg ?? f.speed)}</span>
              <span className="num muted">{f.eta != null ? formatDuration(f.eta) : ""}</span>
            </li>
          ))}
        </ul>
      )}
    </article>
  );
}

const PRESETS = ["off", "1M", "5M", "20M"];
/** rclone reports "1Mi" for "1M". */
const normRate = (r: string) => r.replace(/i$/, "");

function BandwidthControl() {
  const { toast } = useApp();
  const [rate, setRate] = useState<string>("");
  const [input, setInput] = useState("");

  useEffect(() => {
    rc<{ rate: string }>("core/bwlimit").then((r) => setRate(normRate(r.rate)), () => {});
  }, []);

  const apply = async (value: string) => {
    try {
      const r = await rc<{ rate: string }>("core/bwlimit", { rate: value || "off" });
      setRate(normRate(r.rate));
      setInput("");
      toast(r.rate === "off" ? "Sin límite de ancho de banda" : `Límite: ${normRate(r.rate)}B/s`, "ok");
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  return (
    <div className="bwlimit">
      <Gauge size={15} className="muted" />
      <span>Ancho de banda</span>
      <div className="segmented">
        {PRESETS.map((v) => (
          <button key={v} className={rate === v ? "on" : ""} onClick={() => apply(v)}>
            {v === "off" ? "Sin límite" : `${v}B/s`}
          </button>
        ))}
      </div>
      <input
        className="bw-input"
        placeholder={rate && !PRESETS.includes(rate) ? `${rate}B/s` : "Otro: 512k"}
        value={input}
        onChange={(e) => setInput(e.target.value)}
        onKeyDown={(e) => e.key === "Enter" && apply(input.trim())}
        aria-label="Límite personalizado, por ejemplo 512k o 2M"
      />
    </div>
  );
}

export function TransfersPage() {
  const { jobs, refreshJobs, toast, confirm } = useApp();
  const [viewing, setViewing] = useState<string | null>(null);
  const running = jobs.filter((j) => !j.finished);
  const finished = jobs.filter((j) => j.finished);

  const stop = async (j: JobRecord) => {
    const ok = await confirm({
      title: `¿Detener «${j.label}»?`,
      body:
        j.kind === "check" ? (
          <p>La comparación no ha cambiado nada; podrás repetirla cuando quieras.</p>
        ) : (
          <p>Lo ya transferido se queda en el destino. Podrás repetirlo más tarde; rclone solo copiará lo que falte.</p>
        ),
      confirmLabel: "Detener",
      danger: true,
    });
    if (!ok) return;
    try {
      await call("job_stop", { uid: j.uid });
      refreshJobs();
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  return (
    <section className="page">
      <header className="page-head">
        <h1>Transferencias</h1>
        <div className="row">
          <BandwidthControl />
        </div>
      </header>

      {running.length === 0 ? (
        <div className="empty">
          <p>No hay nada transfiriéndose. Copia archivos desde el Explorador o ejecuta una tarea.</p>
        </div>
      ) : (
        <div className="jobs">
          {running.map((j) => (
            <RunningJob key={j.uid} job={j} onStop={() => stop(j)} onView={() => setViewing(j.uid)} />
          ))}
        </div>
      )}

      {finished.length > 0 && (
        <>
          <div className="row section-row">
            <h2 className="section-title">Historial</h2>
            <span className="spacer" />
            <button className="btn btn-sm btn-ghost" onClick={async () => { await call("jobs_clear"); refreshJobs(); }}>
              Vaciar historial
            </button>
          </div>
          <table className="table">
            <thead>
              <tr>
                <th>Trabajo</th>
                <th>Origen</th>
                <th>Resultado</th>
                <th>Transferido</th>
                <th>Duración</th>
                <th>Terminó</th>
              </tr>
            </thead>
            <tbody>
              {finished.map((j) => (
                <tr key={j.uid}>
                  <td>
                    <strong>{j.label}</strong>
                    {j.dst && <div className="mono muted small">{j.src} ⟶ {j.dst}</div>}
                    {j.hasResult && (
                      <button className="btn btn-sm btn-ghost history-action" onClick={() => setViewing(j.uid)}>
                        <Eye size={13} /> Ver resultado
                      </button>
                    )}
                  </td>
                  <td className="muted">{ORIGIN_LABEL[j.origin] ?? j.origin}</td>
                  <td>
                    {j.success ? (
                      <span className="tag tag-ok">{j.kind === "check" ? "Todo coincide" : "Completado"}</span>
                    ) : j.hasResult ? (
                      <span className="tag tag-warn">Con diferencias</span>
                    ) : (
                      <span className="tag tag-error" title={j.error}>Error</span>
                    )}
                    {!j.success && j.error && <div className={`small error-line ${j.hasResult ? "text-warn" : "text-danger"}`}>{j.error}</div>}
                    {j.conflicts && j.conflicts.pending > 0 && (
                      <div className="history-action">
                        <ConflictsBadge job={j} />
                      </div>
                    )}
                    {j.conflicts && j.conflicts.total > 0 && j.conflicts.pending === 0 && (
                      <div className="muted small">{plural(j.conflicts.total, "conflicto resuelto", "conflictos resueltos")}</div>
                    )}
                    {j.issues && j.issues.pending + j.issues.fixing > 0 && (
                      <div className="history-action">
                        <IssuesBadge job={j} />
                      </div>
                    )}
                    {j.issues && j.issues.fixed > 0 && j.issues.pending + j.issues.fixing === 0 && (
                      <div className="muted small">
                        {j.kind === "check" ? plural(j.issues.fixed, "diferencia resuelta", "diferencias resueltas") : plural(j.issues.fixed, "archivo con error resuelto", "archivos con error resueltos")}
                      </div>
                    )}
                  </td>
                  <td className="num">
                    {j.kind === "check" ? (
                      <span className="muted">{plural(j.stats?.checks ?? 0, "comprobado", "comprobados")}</span>
                    ) : (
                      <>
                        {formatBytes(j.stats?.bytes ?? 0)}
                        {j.stats?.transfers ? <span className="muted"> · {plural(j.stats.transfers, "archivo", "archivos")}</span> : null}
                      </>
                    )}
                  </td>
                  <td className="num muted">{j.endedAt ? formatDuration((j.endedAt - j.startedAt) / 1000) : "—"}</td>
                  <td className="num muted">{j.endedAt ? new Date(j.endedAt).toLocaleString("es", { dateStyle: "short", timeStyle: "short" }) : "—"}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </>
      )}
      {viewing && <CompareDialog jobUid={viewing} onClose={() => setViewing(null)} />}
    </section>
  );
}
