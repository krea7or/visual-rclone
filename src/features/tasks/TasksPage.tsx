import { useCallback, useEffect, useState } from "react";
import { CalendarClock, Eye, FileText, Pencil, Play, Plus, Trash2 } from "lucide-react";
import { call, errorText, inTauri } from "../../api/backend";
import { fullPath } from "../../api/rclone";
import type { JobRecord, Task } from "../../api/types";
import { useApp } from "../../app/store";
import { formatDate } from "../../lib/format";
import { ConflictsBadge } from "../transfers/ConflictsDialog";
import { IssuesBadge } from "../transfers/IssuesDialog";
import { CompareDialog } from "./CompareDialog";
import { PreviewDialog } from "./PreviewDialog";
import { EXISTING_INFO, MODE_INFO, TaskEditor, emptyTask } from "./TaskEditor";

export function TasksPage() {
  const { toast, confirm, refreshJobs, go, jobs, status } = useApp();
  const [tasks, setTasks] = useState<Task[]>([]);
  const [editing, setEditing] = useState<Task | null>(null);
  const [preview, setPreview] = useState<{ task: Task; run: boolean } | null>(null);
  /** Uid of the comparison job whose window is open. */
  const [comparing, setComparing] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setTasks(await call<Task[]>("tasks_list"));
    } catch (e) {
      toast(errorText(e), "error");
    }
  }, [toast]);

  useEffect(() => {
    load();
  }, [load]);

  // Refresh "last run" when a task job finishes.
  const finishedTaskJobs = jobs.filter((j) => j.taskId && j.finished).length;
  useEffect(() => {
    load();
  }, [finishedTaskJobs, load]);

  // The tray menu asks to preview sync/move tasks before running them.
  useEffect(() => {
    if (!inTauri) return;
    let unlisten: (() => void) | undefined;
    import("@tauri-apps/api/event").then(({ listen }) =>
      listen<string>("open-task-preview", async (e) => {
        const list = await call<Task[]>("tasks_list");
        const t = list.find((x) => x.id === e.payload);
        if (t) setPreview({ task: t, run: true });
      }).then((u) => (unlisten = u)),
    );
    return () => unlisten?.();
  }, []);

  const runningTaskIds = new Set(jobs.filter((j) => !j.finished && j.taskId).map((j) => j.taskId));

  const execute = async (t: Task) => {
    setPreview(null);
    try {
      await call("task_run", { id: t.id });
      toast(`«${t.name}» en marcha`, "ok");
      refreshJobs();
      go("transfers");
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  // Sync and move can delete files: always show what will happen first.
  // A comparison changes nothing, so it runs right away in the background and its window follows it.
  const compare = async (t: Task) => {
    try {
      const job = await call<JobRecord>("task_run", { id: t.id });
      refreshJobs();
      setComparing(job.uid);
    } catch (e) {
      toast(errorText(e), "error");
    }
  };
  const run = (t: Task) => (t.mode === "copy" ? execute(t) : t.mode === "check" ? compare(t) : setPreview({ task: t, run: true }));

  const openLog = async (t: Task) => {
    try {
      await call("open_path", { path: t.logPath });
    } catch {
      toast("Esta tarea aún no tiene registro: se crea la primera vez que se ejecuta.", "info");
    }
  };

  const remove = async (t: Task) => {
    const ok = await confirm({
      title: `¿Eliminar la tarea «${t.name}»?`,
      body: <p>Solo se borra la tarea guardada; los archivos no se tocan.</p>,
      confirmLabel: "Eliminar tarea",
      danger: true,
    });
    if (!ok) return;
    try {
      await call("task_delete", { id: t.id });
      load();
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const disabled = status?.state !== "running";

  return (
    <section className="page">
      <header className="page-head">
        <h1>Tareas</h1>
        <div className="row">
          <button className="btn btn-primary" onClick={() => setEditing(emptyTask())}>
            <Plus size={15} /> Nueva tarea
          </button>
        </div>
      </header>
      <p className="lead">Guarda copias y sincronizaciones que repites a menudo y ejecútalas con un clic. Antes de sincronizar o mover verás qué se va a cambiar.</p>

      {tasks.length === 0 ? (
        <div className="empty">
          <p>Aún no hay tareas. Por ejemplo: «Fotos del Mac a Google Drive», copiando cada día lo nuevo.</p>
          <button className="btn btn-primary" onClick={() => setEditing(emptyTask())}>
            <Plus size={15} /> Nueva tarea
          </button>
        </div>
      ) : (
        <table className="table">
          <thead>
            <tr>
              <th>Tarea</th>
              <th>Origen y destino</th>
              <th>Última ejecución</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {tasks.map((t) => (
              <tr key={t.id}>
                <td>
                  <strong>{t.name}</strong>
                  <div>
                    <span className={`tag ${t.mode === "copy" || t.mode === "check" ? "tag-accent" : "tag-warn"}`}>{MODE_INFO[t.mode].label}</span>
                    {t.mode === "check" && t.oneWay && <span className="tag">Un sentido</span>}
                    {(t.mode === "copy" || t.mode === "move") && t.onExisting && t.onExisting !== "overwrite" && (
                      <span className="tag" title={EXISTING_INFO[t.onExisting].help}>{EXISTING_INFO[t.onExisting].short}</span>
                    )}
                    {t.filters.length > 0 && <span className="tag">{t.filters.length} filtros</span>}
                  </div>
                  {t.schedule?.enabled && t.nextRun && (
                    <div className="muted small next-run">
                      <CalendarClock size={13} /> Próxima: {formatDate(new Date(t.nextRun).toISOString())}
                    </div>
                  )}
                </td>
                <td className="mono small">
                  <div>{fullPath(t.src.fs, t.src.path)}</div>
                  <div className="muted">⟶ {fullPath(t.dst.fs, t.dst.path)}</div>
                </td>
                <td>
                  {runningTaskIds.has(t.id) ? (
                    <>
                      <span className="tag tag-run">En curso</span>
                      <div className="history-action">
                        <ConflictsBadge job={jobs.find((j) => !j.finished && j.taskId === t.id)} />
                      </div>
                    </>
                  ) : t.lastRun ? (
                    <>
                      <span className={`tag ${t.lastRun.success ? "tag-ok" : "tag-error"}`}>{t.lastRun.success ? "Correcta" : "Con error"}</span>
                      <div className="muted small">{formatDate(new Date(t.lastRun.at).toISOString())}</div>
                      {!t.lastRun.success && <div className="text-danger small error-line">{t.lastRun.error}</div>}
                      <div className="history-action">
                        <ConflictsBadge job={jobs.find((j) => j.uid === t.lastRun?.jobUid)} />
                        <IssuesBadge job={jobs.find((j) => j.uid === t.lastRun?.jobUid)} />
                      </div>
                    </>
                  ) : (
                    <span className="muted">Nunca</span>
                  )}
                </td>
                <td className="actions">
                  <button className="btn btn-sm" onClick={() => run(t)} disabled={disabled || runningTaskIds.has(t.id)}>
                    <Play size={13} /> Ejecutar
                  </button>
                  {t.mode !== "check" ? (
                    <button className="btn btn-sm btn-ghost" onClick={() => setPreview({ task: t, run: false })} disabled={disabled}>
                      <Eye size={14} /> Vista previa
                    </button>
                  ) : runningTaskIds.has(t.id) ? (
                    <button className="btn btn-sm btn-ghost" onClick={() => setComparing(jobs.find((j) => !j.finished && j.taskId === t.id)?.uid ?? null)}>
                      <Eye size={14} /> Ver progreso
                    </button>
                  ) : null}
                  {inTauri && t.logPath && (
                    <button className="icon-btn" aria-label={`Abrir el registro de ${t.name}`} title={t.logPath} onClick={() => openLog(t)}>
                      <FileText size={15} />
                    </button>
                  )}
                  <button className="icon-btn" aria-label={`Editar ${t.name}`} title="Editar" onClick={() => setEditing(t)}>
                    <Pencil size={15} />
                  </button>
                  <button className="icon-btn" aria-label={`Eliminar ${t.name}`} title="Eliminar" onClick={() => remove(t)}>
                    <Trash2 size={15} />
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}

      {editing && (
        <TaskEditor
          initial={editing}
          onClose={() => setEditing(null)}
          onSaved={() => {
            setEditing(null);
            load();
          }}
        />
      )}
      {comparing && <CompareDialog jobUid={comparing} onClose={() => setComparing(null)} />}
      {preview && (
        <PreviewDialog task={preview.task} onClose={() => setPreview(null)} onRun={preview.run ? () => execute(preview.task) : undefined} />
      )}
    </section>
  );
}
