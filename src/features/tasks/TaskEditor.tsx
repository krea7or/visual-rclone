import { useState } from "react";
import { call, errorText } from "../../api/backend";
import type { Schedule, ScheduleKind, Task, TaskMode } from "../../api/types";
import { useApp } from "../../app/store";
import { LocationPicker } from "../../components/LocationPicker";
import { Modal } from "../../components/Modal";

export const MODE_INFO: Record<TaskMode, { label: string; help: string }> = {
  copy: { label: "Copiar", help: "Copia al destino lo nuevo o cambiado. Nunca borra nada en el destino." },
  sync: { label: "Sincronizar", help: "Deja el destino idéntico al origen: también borra en el destino lo que no está en el origen." },
  move: { label: "Mover", help: "Copia al destino y después borra los archivos del origen." },
};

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
    schedule: null,
    lastRun: null,
  };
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

export function TaskEditor({ initial, onClose, onSaved }: { initial: Task; onClose: () => void; onSaved: (t: Task) => void }) {
  const { toast } = useApp();
  const [task, setTask] = useState<Task>(initial);
  const [filters, setFilters] = useState(initial.filters.join("\n"));
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const save = async () => {
    setError(null);
    setSaving(true);
    try {
      const saved = await call<Task>("task_save", {
        task: { ...task, filters: filters.split("\n").map((l) => l.trim()).filter(Boolean) },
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
              <button key={m} type="button" className={task.mode === m ? "on" : ""} onClick={() => setTask({ ...task, mode: m })}>
                {MODE_INFO[m].label}
              </button>
            ))}
          </div>
          <span className={`field-help${task.mode !== "copy" ? " text-warn" : ""}`}>{MODE_INFO[task.mode].help}</span>
        </div>

        <LocationPicker label="Origen" value={task.src} onChange={(src) => setTask({ ...task, src })} />
        <LocationPicker label="Destino" value={task.dst} onChange={(dst) => setTask({ ...task, dst })} />

        <label className="field">
          <span className="field-label">Filtros</span>
          <textarea rows={4} value={filters} spellCheck={false} placeholder={"- .DS_Store\n- *.tmp\n+ *.jpg"} onChange={(e) => setFilters(e.target.value)} />
          <span className="field-help">
            Una regla por línea, en orden: «- patrón» excluye y «+ patrón» incluye. Ejemplo para copiar solo fotos: «+ *.jpg» y después «- **».
          </span>
        </label>

        <ScheduleEditor value={task.schedule} onChange={(schedule) => setTask({ ...task, schedule })} />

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
      </div>
    </Modal>
  );
}
