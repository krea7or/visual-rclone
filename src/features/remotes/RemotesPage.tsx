import { useState } from "react";
import { FolderOpen, Pencil, Plus, PlugZap, Trash2 } from "lucide-react";
import { errorText } from "../../api/backend";
import { deleteRemote, listDir } from "../../api/rclone";
import type { RemoteSummary } from "../../api/types";
import { useApp } from "../../app/store";
import { openInExplorer } from "../explorer/explorerNav";
import { RemoteWizard } from "./RemoteWizard";

type WizardMode = { kind: "create" } | { kind: "edit"; name: string; type: string };

export function RemotesPage() {
  const { remotes, refreshRemotes, confirm, toast, go, status } = useApp();
  const [wizard, setWizard] = useState<WizardMode | null>(null);
  const [testing, setTesting] = useState<string | null>(null);

  const remove = async (r: RemoteSummary) => {
    const ok = await confirm({
      title: `¿Eliminar el remoto «${r.name}»?`,
      body: <p>Se borra solo la configuración de la conexión. Los archivos guardados en {r.type} no se tocan.</p>,
      confirmLabel: "Eliminar remoto",
      danger: true,
    });
    if (!ok) return;
    try {
      await deleteRemote(r.name);
      toast(`Remoto «${r.name}» eliminado`, "ok");
      refreshRemotes();
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const test = async (r: RemoteSummary) => {
    setTesting(r.name);
    try {
      const items = await listDir({ fs: `${r.name}:`, path: "" });
      toast(`«${r.name}» responde: ${items.length} elementos en la raíz`, "ok");
    } catch (e) {
      toast(`«${r.name}» no responde: ${errorText(e)}`, "error");
    } finally {
      setTesting(null);
    }
  };

  const running = status?.state === "running";

  return (
    <section className="page">
      <header className="page-head">
        <h1>Remotos</h1>
        <div className="row">
          <button className="btn btn-primary" onClick={() => setWizard({ kind: "create" })} disabled={!running}>
            <Plus size={15} /> Añadir remoto
          </button>
        </div>
      </header>

      {remotes.length === 0 ? (
        <div className="empty">
          <p>Conecta tu primer almacenamiento. rclone admite más de 60 tipos: Google Drive, OneDrive, Dropbox, S3, SFTP, WebDAV y muchos más.</p>
          <button className="btn btn-primary" onClick={() => setWizard({ kind: "create" })} disabled={!running}>
            <Plus size={15} /> Añadir remoto
          </button>
        </div>
      ) : (
        <table className="table">
          <thead>
            <tr>
              <th>Nombre</th>
              <th>Tipo</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {remotes.map((r) => (
              <tr key={r.name}>
                <td>
                  <strong>{r.name}</strong>
                </td>
                <td className="muted">{r.provider ? `${r.type} (${r.provider})` : r.type}</td>
                <td className="actions">
                  <button className="btn btn-sm btn-ghost" onClick={() => { openInExplorer({ fs: `${r.name}:`, path: "" }); go("explorer"); }}>
                    <FolderOpen size={14} /> Explorar
                  </button>
                  <button className="btn btn-sm btn-ghost" onClick={() => test(r)} disabled={testing === r.name}>
                    <PlugZap size={14} /> {testing === r.name ? "Probando…" : "Probar"}
                  </button>
                  <button className="icon-btn" title="Editar" aria-label={`Editar ${r.name}`} onClick={() => setWizard({ kind: "edit", name: r.name, type: r.type })}>
                    <Pencil size={15} />
                  </button>
                  <button className="icon-btn" title="Eliminar" aria-label={`Eliminar ${r.name}`} onClick={() => remove(r)}>
                    <Trash2 size={15} />
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}

      {wizard && <RemoteWizard mode={wizard} onClose={() => setWizard(null)} />}
    </section>
  );
}
