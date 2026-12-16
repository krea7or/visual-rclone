import { useEffect, useState } from "react";
import { FolderOpen } from "lucide-react";
import { call, errorText, inTauri } from "../../api/backend";
import type { AskWhen, ExistingPolicy, LogLevel, Schedule, ScheduleKind, Task, TaskLog, TaskMode } from "../../api/types";
import { useApp } from "../../app/store";
import { LocationPicker } from "../../components/LocationPicker";
import { Modal } from "../../components/Modal";

export const MODE_INFO: Record<TaskMode, { label: string; help: string }> = {
  copy: { label: "Copiar", help: "Copia al destino lo nuevo o cambiado. Nunca borra nada en el destino." },
  sync: { label: "Sincronizar", help: "Deja el destino idéntico al origen: también borra en el destino lo que no está en el origen." },
  move: { label: "Mover", help: "Copia al destino y después borra los archivos del origen." },
  check: { label: "Comparar", help: "Comprueba si el origen y el destino tienen los mismos archivos. No cambia nada en ninguno de los dos." },
};

/** Choices for files that already exist in the destination, shared with Ajustes (explorer). */
export const EXISTING_INFO: Record<ExistingPolicy, { label: string; short: string; help: string }> = {
  overwrite: {
    label: "Sobrescribir si cambió",
    short: "Sobrescribe",
    help: "Si un archivo ya está en el destino y es distinto, se reemplaza por el del origen. Lo que es igual no se vuelve a copiar.",
  },
  skip: {
    label: "No sobrescribir",
    short: "No sobrescribe",
    help: "Solo se copia lo que no existe en el destino; lo que ya está ahí no se toca nunca, aunque sea distinto.",
  },
  newer: {
    label: "Solo si el origen es más reciente",
    short: "Solo más recientes",
    help: "Un archivo del destino solo se reemplaza si el del origen tiene una fecha de modificación más reciente. Respeta lo que se haya editado en el destino.",
  },
  ask: {
    label: "Preguntarme",
    short: "Pregunta",
    help: "Se copia todo lo nuevo. Los archivos que ya existen y son distintos no se tocan: quedan como conflictos para que decidas si sobrescribirlos, conservar el del destino o conservar ambos, mientras se copia el resto o al terminar.",
  },
};

export const ASK_WHEN_LABEL: Record<AskWhen, string> = {
  live: "En cuanto aparezca el primero",
  end: "Al terminar",
};

/** Policies that make sense for a mode: moving with --update would delete sources it didn't copy. */
export function existingChoices(mode: TaskMode): ExistingPolicy[] {
  return mode === "move" ? ["overwrite", "skip", "ask"] : ["overwrite", "skip", "newer", "ask"];
}

/** The verb used in default log names, e.g. "Fotos-sincronizar.log". */
const MODE_WORD: Record<TaskMode, string> = { copy: "copiar", sync: "sincronizar", move: "mover", check: "comparar" };

const LOG_LEVELS: { value: LogLevel; label: string }[] = [
  { value: "ERROR", label: "Solo errores" },
  { value: "NOTICE", label: "Avisos y errores" },
  { value: "INFO", label: "Información" },
  { value: "DEBUG", label: "Depuración (muy detallado)" },
];

/** How often the log gets a progress block (like rclone's --stats) while the task runs. */
const PROGRESS_EVERY: { value: number; label: string }[] = [
  { value: 0, label: "Solo al final" },
  { value: 10, label: "Cada 10 segundos" },
  { value: 60, label: "Cada minuto" },
  { value: 300, label: "Cada 5 minutos" },
];

/** Same rule as the backend (tasks.rs): characters not allowed in file names become "_". */
function safeFileName(s: string): string {
  return s.replace(/[\u0000-\u001f/\\:*?"<>|]/g, "_").trim().replace(/^\.+|\.+$/g, "").trim();
}

/** Default log file name: source folder + task type. Must match Task::default_log_name. */
export function defaultLogName(t: Pick<Task, "src" | "mode">): string {
  const path = t.src.path.replace(/^\/+|\/+$/g, "");
  const folder = path ? path.split("/").pop()! : t.src.fs.replace(/[:/\\]+$/, "").split(/[/\\]/).pop()!;
  // No source chosen yet: a placeholder until there is one.
  const name = t.src.fs ? safeFileName(folder) || "disco" : "tarea";
  return `${name}-${MODE_WORD[t.mode]}.log`;
}

export function emptyTask(): Task {
  return {
    id: "",
    name: "",
    mode: "copy",
    src: { fs: "", path: "" },
    dst: { fs: "", path: "" },
    filters: [],
    checksum: false,
    createEmptyDirs: true,
    onExisting: "overwrite",
    askWhen: "end",
    schedule: null,
    lastRun: null,
    oneWay: false,
    officeLenient: false,
    log: { dir: "", file: "", level: "INFO", progressEvery: 60 },
  };
}

function LogEditor({ value, onChange, autoName, onAutoName }: { value: TaskLog; onChange: (l: TaskLog) => void; autoName: string; onAutoName: (auto: boolean) => void }) {
  const pickDir = async () => {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const r = await open({ directory: true, title: "Carpeta del registro", defaultPath: value.dir || undefined });
    if (typeof r === "string") onChange({ ...value, dir: r });
  };
  return (
    <fieldset className="form log-settings">
      <legend>Registro</legend>
      <div className="field">
        <span className="field-label">Carpeta</span>
        <div className="input-group">
          <input className="mono" value={value.dir} spellCheck={false} onChange={(e) => onChange({ ...value, dir: e.target.value })} aria-label="Carpeta del registro" />
          {inTauri && (
            <button type="button" className="btn" onClick={pickDir}>
              <FolderOpen size={15} /> Elegir…
            </button>
          )}
        </div>
      </div>
      <div className="grid3">
        <label className="field">
          <span className="field-label">Nombre del archivo</span>
          <input
            className="mono"
            value={value.file || autoName}
            spellCheck={false}
            onChange={(e) => {
              onAutoName(e.target.value === "");
              onChange({ ...value, file: e.target.value });
            }}
          />
        </label>
        <label className="field">
          <span className="field-label">Nivel</span>
          <select value={value.level} onChange={(e) => onChange({ ...value, level: e.target.value as LogLevel })}>
            {LOG_LEVELS.map((l) => (
              <option key={l.value} value={l.value}>{l.label}</option>
            ))}
          </select>
        </label>
        <label className="field">
          <span className="field-label">Progreso</span>
          <select value={value.progressEvery} onChange={(e) => onChange({ ...value, progressEvery: Number(e.target.value) })}>
            {PROGRESS_EVERY.map((o) => (
              <option key={o.value} value={o.value}>{o.label}</option>
            ))}
          </select>
        </label>
      </div>
      <span className="field-help">
        Cada ejecución se añade al final del archivo. Con «Información» se apunta cada archivo copiado, movido o borrado.
        «Progreso» es cada cuánto se escribe el resumen de avance (lo que muestra --progress); el resumen final siempre se escribe.
      </span>
    </fieldset>
  );
}

const DEFAULT_SCHEDULE: Schedule = { enabled: true, kind: "daily", everyMinutes: 60, time: "02:00", days: [1, 2, 3, 4, 5] };
const DAYS = ["D", "L", "M", "X", "J", "V", "S"];
const DAY_NAMES = ["domingo", "lunes", "martes", "miércoles", "jueves", "viernes", "sábado"];

function ScheduleEditor({ value, onChange }: { value: Schedule | null; onChange: (s: Schedule | null) => void }) {
  const s = value ?? { ...DEFAULT_SCHEDULE, enabled: false };
  const set = (patch: Partial<Schedule>) => onChange({ ...s, ...patch });
  const hours = s.everyMinutes % 60 === 0;
  return (
    <fieldset className="form schedule">
      <label className="check">
        <input type="checkbox" checked={s.enabled} onChange={(e) => onChange(e.target.checked ? { ...s, enabled: true } : value && { ...value, enabled: false })} />
        <span>Ejecutar automáticamente</span>
      </label>
      {s.enabled && (
        <>
          <div className="segmented">
            {(["interval", "daily", "weekly"] as ScheduleKind[]).map((k) => (
              <button key={k} type="button" className={s.kind === k ? "on" : ""} onClick={() => set({ kind: k })}>
                {k === "interval" ? "Cada cierto tiempo" : k === "daily" ? "Cada día" : "Algunos días"}
              </button>
            ))}
          </div>
          {s.kind === "interval" ? (
            <div className="row">
              <span>Cada</span>
              <input
                type="number"
                className="num-input"
                min={1}
                value={hours ? s.everyMinutes / 60 : s.everyMinutes}
                onChange={(e) => set({ everyMinutes: Math.max(1, Number(e.target.value) || 1) * (hours ? 60 : 1) })}
              />
              <select className="unit-select" value={hours ? "h" : "m"} onChange={(e) => set({ everyMinutes: e.target.value === "h" ? Math.max(1, Math.round(s.everyMinutes / 60)) * 60 : Math.max(5, s.everyMinutes) })}>
                <option value="m">minutos</option>
                <option value="h">horas</option>
              </select>
            </div>
          ) : (
            <div className="row">
              {s.kind === "weekly" && (
                <div className="days" role="group" aria-label="Días de la semana">
                  {[1, 2, 3, 4, 5, 6, 0].map((d) => (
                    <button
                      key={d}
                      type="button"
                      className={s.days.includes(d) ? "on" : ""}
                      aria-pressed={s.days.includes(d)}
                      title={DAY_NAMES[d]}
                      onClick={() => set({ days: s.days.includes(d) ? s.days.filter((x) => x !== d) : [...s.days, d] })}
                    >
                      {DAYS[d]}
                    </button>
                  ))}
                </div>
              )}
              <span>a las</span>
              <input type="time" className="time-input" value={s.time} onChange={(e) => set({ time: e.target.value })} />
            </div>
          )}
          <span className="field-help">
            La app tiene que estar abierta, aunque sea en la barra de menús o la bandeja. Si estaba cerrada a la hora prevista, la tarea se ejecuta al abrirla.
            Las tareas programadas se ejecutan sin vista previa.
          </span>
        </>
      )}
    </fieldset>
  );
}

export function AskWhenEditor({ value, onChange }: { value: AskWhen; onChange: (w: AskWhen) => void }) {
  return (
    <div className="field sub-field">
      <span className="field-label">Cuándo preguntar</span>
      <div className="segmented">
        {(Object.keys(ASK_WHEN_LABEL) as AskWhen[]).map((w) => (
          <button key={w} type="button" className={value === w ? "on" : ""} aria-pressed={value === w} onClick={() => onChange(w)}>
            {ASK_WHEN_LABEL[w]}
          </button>
        ))}
      </div>
      <span className="field-help">
        {value === "live"
          ? "La ventana de conflictos se abre (o llega un aviso) con el primero; puedes ir decidiendo mientras se copia el resto."
          : "Al terminar se abre la ventana de conflictos (o llega un aviso). Si nadie decide, como en las tareas programadas, esperan en Transferencias."}
      </span>
    </div>
  );
}

function ExistingEditor({ mode, value, onChange }: { mode: TaskMode; value: ExistingPolicy; onChange: (p: ExistingPolicy) => void }) {
  return (
    <div className="field">
      <span className="field-label">Si el archivo ya existe en el destino</span>
      <div className="segmented">
        {existingChoices(mode).map((p) => (
          <button key={p} type="button" className={value === p ? "on" : ""} aria-pressed={value === p} onClick={() => onChange(p)}>
            {EXISTING_INFO[p].label}
          </button>
        ))}
      </div>
      <span className="field-help">
        {EXISTING_INFO[value].help}
        {mode === "move" && value === "skip" && " Al mover, esos archivos se quedan en el origen."}
      </span>
    </div>
  );
}

/** The remote a location is on: "tenantA" for "tenantA:" (or "tenantA,opt=x:"); nothing for a local folder. */
function remoteName(fs: string): string | null {
  const m = /^([^:/\\,]+)(,[^:]*)?:/.exec(fs);
  return m ? m[1] : null;
}

export function TaskEditor({ initial, onClose, onSaved }: { initial: Task; onClose: () => void; onSaved: (t: Task) => void }) {
  const { toast, remotes } = useApp();
  // Tasks saved before this option existed have no value: they overwrite.
  const [task, setTask] = useState<Task>({ ...initial, onExisting: initial.onExisting || "overwrite", askWhen: initial.askWhen || "end" });
  const [filters, setFilters] = useState(initial.filters.join("\n"));
  // The log name follows the source folder and the task type until the user types their own.
  const [autoName, setAutoName] = useState(!initial.log.file || initial.log.file === defaultLogName(initial));
  const logFile = autoName ? defaultLogName(task) : task.log.file;

  // Preselect the app's log folder.
  useEffect(() => {
    if (initial.log.dir) return;
    call<string>("task_log_dir")
      .then((dir) => setTask((t) => (t.log.dir ? t : { ...t, log: { ...t.log, dir } })))
      .catch(() => {});
  }, [initial.log.dir]);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const onSharePoint = [task.src.fs, task.dst.fs].some((fs) => remotes.some((r) => r.sharepoint && r.name === remoteName(fs)));

  const save = async () => {
    setError(null);
    setSaving(true);
    try {
      const saved = await call<Task>("task_save", {
        task: { ...task, filters: filters.split("\n").map((l) => l.trim()).filter(Boolean), log: { ...task.log, file: logFile } },
      });
      toast(initial.id ? "Tarea guardada" : `Tarea «${saved.name}» creada`, "ok");
      onSaved(saved);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <Modal
      title={initial.id ? `Editar «${initial.name}»` : "Nueva tarea"}
      onClose={onClose}
      wide
      footer={
        <>
          {error && <span className="field-error footer-error">{error}</span>}
          <span className="spacer" />
          <button className="btn" onClick={onClose}>Cancelar</button>
          <button className="btn btn-primary" onClick={save} disabled={saving}>
            {initial.id ? "Guardar cambios" : "Crear tarea"}
          </button>
        </>
      }
    >
      <div className="form">
        <label className="field">
          <span className="field-label">Nombre</span>
          <input autoFocus value={task.name} placeholder="Fotos a Backblaze" onChange={(e) => setTask({ ...task, name: e.target.value })} />
        </label>

        <div className="field">
          <span className="field-label">Qué hacer</span>
          <div className="segmented">
            {(Object.keys(MODE_INFO) as TaskMode[]).map((m) => (
              <button
                key={m}
                type="button"
                className={task.mode === m ? "on" : ""}
                onClick={() => setTask({ ...task, mode: m, onExisting: existingChoices(m).includes(task.onExisting) ? task.onExisting : "skip" })}
              >
                {MODE_INFO[m].label}
              </button>
            ))}
          </div>
          <span className={`field-help${task.mode === "sync" || task.mode === "move" ? " text-warn" : ""}`}>{MODE_INFO[task.mode].help}</span>
        </div>

        <LocationPicker label="Origen" value={task.src} onChange={(src) => setTask({ ...task, src })} />
        <LocationPicker label="Destino" value={task.dst} onChange={(dst) => setTask({ ...task, dst })} />

        {task.mode === "check" && (
          <div className="field">
            <span className="field-label">Cómo comparar</span>
            <div className="segmented">
              {([false, true] as const).map((ow) => (
                <button key={String(ow)} type="button" className={task.oneWay === ow ? "on" : ""} aria-pressed={task.oneWay === ow} onClick={() => setTask({ ...task, oneWay: ow })}>
                  {ow ? "Solo en un sentido" : "En los dos sentidos"}
                </button>
              ))}
            </div>
            <span className="field-help">
              {task.oneWay
                ? "Comprueba solo que todo lo del origen ya está en el destino. Lo que haya de más en el destino no cuenta."
                : "Busca lo que falta en cada carpeta y los archivos que son distintos."}
            </span>
          </div>
        )}

        {(task.mode === "copy" || task.mode === "move") && (
          <ExistingEditor mode={task.mode} value={task.onExisting} onChange={(onExisting) => setTask({ ...task, onExisting })} />
        )}
        {(task.mode === "copy" || task.mode === "move") && task.onExisting === "ask" && (
          <AskWhenEditor value={task.askWhen} onChange={(askWhen) => setTask({ ...task, askWhen })} />
        )}

        <label className="field">
          <span className="field-label">Filtros</span>
          <textarea rows={4} value={filters} spellCheck={false} placeholder={"- .DS_Store\n- *.tmp\n+ *.jpg"} onChange={(e) => setFilters(e.target.value)} />
          <span className="field-help">
            Una regla por línea, en orden: «- patrón» excluye y «+ patrón» incluye. Ejemplo para copiar solo fotos: «+ *.jpg» y después «- **».
          </span>
        </label>

        <ScheduleEditor value={task.schedule} onChange={(schedule) => setTask({ ...task, schedule })} />

        <LogEditor value={{ ...task.log, file: logFile }} autoName={defaultLogName(task)} onAutoName={setAutoName} onChange={(log) => setTask({ ...task, log })} />

        {task.mode !== "check" && (
        <>
        <label className="check">
          <input type="checkbox" checked={task.createEmptyDirs} onChange={(e) => setTask({ ...task, createEmptyDirs: e.target.checked })} />
          <span>Crear también las carpetas vacías</span>
        </label>
        <label className="check">
          <input type="checkbox" checked={task.checksum} onChange={(e) => setTask({ ...task, checksum: e.target.checked })} />
          <span>
            Comparar por suma de comprobación en vez de por fecha y tamaño
            <span className="field-help block">Más fiable pero más lento; útil si las fechas no se conservan.</span>
          </span>
        </label>
        {(onSharePoint || task.officeLenient) && (
          <label className="check">
            <input type="checkbox" checked={!!task.officeLenient} onChange={(e) => setTask({ ...task, officeLenient: e.target.checked })} />
            <span>
              Copiar los archivos de Office sin comprobar el tamaño ni el hash{onSharePoint && !task.officeLenient ? " (recomendado con SharePoint)" : ""}
              <span className="field-help block">
                SharePoint y OneDrive para empresas modifican los documentos de Office (.docx, .xlsx, .pptx… y también los antiguos .doc, .xls, .ppt…, y los mensajes de Outlook .msg) al recibirlos, así que nunca coinciden con el original:
                rclone descartaría la copia y los volvería a subir en cada ejecución. Con esta opción, la tarea copia primero todo lo demás con todas las comprobaciones y
                después, en una segunda pasada, los archivos de Office comparando solo la fecha.
                {task.onExisting === "ask" && (task.mode === "copy" || task.mode === "move") && " Con «Preguntarme», los archivos de Office que ya existen en el destino se conservan sin preguntar."}
              </span>
            </span>
          </label>
        )}
        </>
        )}
      </div>
    </Modal>
  );
}
