import { useState } from "react";
import { call, errorText } from "../../api/backend";
import type { Task, TaskMode } from "../../api/types";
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
    lastRun: null,
  };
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
