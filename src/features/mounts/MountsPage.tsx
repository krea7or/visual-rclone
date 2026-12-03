import { useCallback, useEffect, useState } from "react";
import { ExternalLink, FolderOpen, HardDrive, Pencil, Plus, Trash2 } from "lucide-react";
import { call, errorText, inTauri } from "../../api/backend";
import { fullPath } from "../../api/rclone";
import type { MountPrereqs, SavedMount } from "../../api/types";
import { useApp } from "../../app/store";
import { Modal } from "../../components/Modal";
import { usePoll } from "../../hooks/usePoll";

const CACHE_HELP: Record<SavedMount["cacheMode"], string> = {
  off: "Sin caché. Solo lectura y escritura secuencial; muchas apps fallarán al guardar.",
  minimal: "Caché mínima. Permite abrir archivos para leer y escribir a la vez.",
  writes: "Guarda en caché lo que escribes. Recomendado para casi todo.",
  full: "Caché completa de lecturas y escrituras. Ideal para vídeo y apps exigentes; usa más disco.",
};

function emptyMount(): SavedMount {
  return { id: "", src: { fs: "", path: "" }, mountPoint: "", mountType: "", cacheMode: "writes", readOnly: false, autoMount: false };
}

function MountEditor({ initial, prereqs, onClose, onSaved }: { initial: SavedMount; prereqs: MountPrereqs | null; onClose: () => void; onSaved: () => void }) {
  const { remotes, toast } = useApp();
  const [m, setM] = useState<SavedMount>(initial);
  const [error, setError] = useState<string | null>(null);
  const isWindows = prereqs?.os === "windows";

  const pickRemote = async (fs: string) => {
    const next = { ...m, src: { fs, path: "" } };
    if (!m.mountPoint || m.mountPoint === (await suggestion(m.src.fs))) {
      next.mountPoint = await suggestion(fs);
    }
    setM(next);
  };

  const pickFolder = async () => {
    if (!inTauri) return;
    const { open } = await import("@tauri-apps/plugin-dialog");
    const r = await open({ directory: true, title: "Carpeta donde aparecerá el remoto" });
    if (typeof r === "string") setM({ ...m, mountPoint: r });
  };

  const save = async () => {
    setError(null);
    try {
      await call("mount_save", { mount: m });
      toast("Montaje guardado", "ok");
      onSaved();
    } catch (e) {
      setError(errorText(e));
    }
  };

  return (
    <Modal
      title={initial.id ? "Editar montaje" : "Nuevo montaje"}
      onClose={onClose}
      footer={
        <>
          {error && <span className="field-error footer-error">{error}</span>}
          <span className="spacer" />
          <button className="btn" onClick={onClose}>Cancelar</button>
          <button className="btn btn-primary" onClick={save}>Guardar</button>
        </>
      }
    >
      <div className="form">
        <div className="field">
          <span className="field-label">Remoto</span>
          <div className="input-group">
            <select value={m.src.fs} onChange={(e) => pickRemote(e.target.value)} aria-label="Remoto">
              <option value="" disabled>Elegir…</option>
              {remotes.map((r) => (
                <option key={r.name} value={`${r.name}:`}>{r.name}</option>
              ))}
            </select>
            <input value={m.src.path} placeholder="Subcarpeta (opcional)" onChange={(e) => setM({ ...m, src: { ...m.src, path: e.target.value.replace(/^\/+/, "") } })} aria-label="Subcarpeta" />
          </div>
        </div>
        <label className="field">
          <span className="field-label">{isWindows ? "Letra de unidad o carpeta" : "Carpeta donde aparecerá"}</span>
          <div className="input-group">
            <input value={m.mountPoint} spellCheck={false} placeholder={isWindows ? "X:" : "~/rclone/drive"} onChange={(e) => setM({ ...m, mountPoint: e.target.value })} />
            {inTauri && !isWindows && (
              <button type="button" className="btn" onClick={pickFolder}>
                <FolderOpen size={15} /> Elegir
              </button>
            )}
          </div>
          <span className="field-help">
            {isWindows
              ? "Una letra libre como X: (o * para la primera libre). Si usas una carpeta, no debe existir todavía."
              : "Se crea si no existe. Debe estar vacía."}
          </span>
        </label>
        <label className="field">
          <span className="field-label">Caché</span>
          <select value={m.cacheMode} onChange={(e) => setM({ ...m, cacheMode: e.target.value as SavedMount["cacheMode"] })}>
            <option value="off">Sin caché</option>
            <option value="minimal">Mínima</option>
            <option value="writes">Escrituras (recomendada)</option>
            <option value="full">Completa</option>
          </select>
          <span className="field-help">{CACHE_HELP[m.cacheMode]}</span>
        </label>
        {prereqs && prereqs.types.length > 1 && (
          <label className="field">
            <span className="field-label">Método</span>
            <select value={m.mountType} onChange={(e) => setM({ ...m, mountType: e.target.value })}>
              <option value="">Automático{prereqs.autoType ? ` (${prereqs.autoType})` : ""}</option>
              {prereqs.types.map((t) => <option key={t} value={t}>{t}</option>)}
            </select>
          </label>
        )}
        <label className="check">
          <input type="checkbox" checked={m.readOnly} onChange={(e) => setM({ ...m, readOnly: e.target.checked })} />
          <span>Solo lectura</span>
        </label>
        <label className="check">
          <input type="checkbox" checked={m.autoMount} onChange={(e) => setM({ ...m, autoMount: e.target.checked })} />
          <span>Montar al abrir la app</span>
        </label>
      </div>
    </Modal>
  );
}

const suggestionCache = new Map<string, string>();
async function suggestion(fs: string): Promise<string> {
  if (!fs) return "";
  if (!suggestionCache.has(fs)) suggestionCache.set(fs, await call<string>("mount_suggest", { remote: fs }).catch(() => ""));
  return suggestionCache.get(fs)!;
}

export function MountsPage() {
  const { toast, confirm, status } = useApp();
  const [mounts, setMounts] = useState<SavedMount[]>([]);
  const [prereqs, setPrereqs] = useState<MountPrereqs | null>(null);
  const [editing, setEditing] = useState<SavedMount | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const running = status?.state === "running";

  const load = useCallback(async () => {
    if (!running) return;
    try {
      const r = await call<{ mounts: SavedMount[]; prereqs: MountPrereqs }>("mounts_list");
      setMounts(r.mounts);
      setPrereqs(r.prereqs);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }, [running, toast]);

  usePoll(load, 5000, running);
  useEffect(() => {
    load();
  }, [load]);

  const act = async (m: SavedMount, cmd: "mount_start" | "mount_stop") => {
    setBusy(m.id);
    try {
      await call(cmd, { id: m.id });
      toast(cmd === "mount_start" ? `Montado en ${m.mountPoint}` : `Desmontado ${m.mountPoint}`, "ok");
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      setBusy(null);
      load();
    }
  };

  const remove = async (m: SavedMount) => {
    const ok = await confirm({
      title: "¿Eliminar este montaje?",
      body: <p>Se desmonta si está activo y se olvida la configuración. Los archivos del remoto no se tocan.</p>,
      confirmLabel: "Eliminar montaje",
      danger: true,
    });
    if (!ok) return;
    try {
      await call("mount_delete", { id: m.id });
      load();
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const canMount = !!prereqs?.autoType || (prereqs?.types.length ?? 0) > 0;

  return (
    <section className="page">
      <header className="page-head">
        <h1>Montajes</h1>
        <div className="row">
          <button className="btn btn-primary" onClick={() => setEditing(emptyMount())} disabled={!running}>
            <Plus size={15} /> Nuevo montaje
          </button>
        </div>
      </header>
      <p className="lead">Usa un remoto como si fuera una carpeta o una unidad más del sistema, desde Finder, el Explorador de Windows o cualquier app.</p>

      {prereqs?.message && (
        <div className={`callout ${prereqs.autoType ? "callout-info" : "callout-warn"} mb`}>
          <p>{prereqs.message}</p>
          {prereqs.link && (
            <button className="btn btn-sm" onClick={() => call("open_url", { url: prereqs.link })}>
              <ExternalLink size={13} /> Ver cómo instalarlo
            </button>
          )}
        </div>
      )}

      {mounts.length === 0 ? (
        <div className="empty">
          <p>No hay montajes guardados.</p>
          <button className="btn btn-primary" onClick={() => setEditing(emptyMount())} disabled={!running}>
            <Plus size={15} /> Nuevo montaje
          </button>
        </div>
      ) : (
        <table className="table">
          <thead>
            <tr>
              <th>Remoto</th>
              <th>Aparece en</th>
              <th>Estado</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {mounts.map((m) => (
              <tr key={m.id}>
                <td>
                  <HardDrive size={15} className="ico-dir inline-ico" /> <strong>{fullPath(m.src.fs, m.src.path)}</strong>
                  <div className="muted small">
                    Caché {m.cacheMode}
                    {m.readOnly && " · solo lectura"}
                    {m.autoMount && " · al abrir la app"}
                  </div>
                </td>
                <td className="mono small">{m.mountPoint}</td>
                <td>{m.active ? <span className="tag tag-ok">Montado</span> : <span className="tag">Desmontado</span>}</td>
                <td className="actions">
                  {m.active ? (
                    <>
                      <button className="btn btn-sm btn-ghost" onClick={() => call("open_path", { path: m.mountPoint }).catch((e) => toast(errorText(e), "error"))}>
                        <FolderOpen size={14} /> Abrir
                      </button>
                      <button className="btn btn-sm" onClick={() => act(m, "mount_stop")} disabled={busy === m.id}>
                        {busy === m.id ? "Desmontando…" : "Desmontar"}
                      </button>
                    </>
                  ) : (
                    <button className="btn btn-sm" onClick={() => act(m, "mount_start")} disabled={busy === m.id || !canMount}>
                      {busy === m.id ? "Montando…" : "Montar"}
                    </button>
                  )}
                  <button className="icon-btn" title="Editar" aria-label="Editar montaje" onClick={() => setEditing(m)} disabled={m.active}>
                    <Pencil size={15} />
                  </button>
                  <button className="icon-btn" title="Eliminar" aria-label="Eliminar montaje" onClick={() => remove(m)}>
                    <Trash2 size={15} />
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}

      {editing && (
        <MountEditor
          initial={editing}
          prereqs={prereqs}
          onClose={() => setEditing(null)}
          onSaved={() => {
            setEditing(null);
            load();
          }}
        />
      )}
    </section>
  );
}
