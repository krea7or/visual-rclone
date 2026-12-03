import { useEffect, useState } from "react";
import { call, errorText } from "../../api/backend";
import type { Preview, PreviewItem, Task } from "../../api/types";
import { Modal } from "../../components/Modal";
import { formatBytes, plural } from "../../lib/format";

type Tab = "copy" | "move" | "delete" | "errors";

interface Props {
  task: Task;
  /** When set, the dialog offers to run the task after reviewing. */
  onRun?: () => void;
  onClose: () => void;
}

function ItemList({ items, total }: { items: PreviewItem[]; total: number }) {
  if (!items.length) return <p className="muted pad">Nada en esta lista.</p>;
  return (
    <>
      <ul className="preview-list">
        {items.map((i, k) => (
          <li key={k}>
            <span className="mono ellipsis">{i.path}</span>
            <span className="num muted">{i.size != null ? formatBytes(i.size) : ""}</span>
          </li>
        ))}
      </ul>
      {total > items.length && <p className="muted small pad">Se muestran {items.length} de {total}.</p>}
    </>
  );
}

export function PreviewDialog({ task, onRun, onClose }: Props) {
  const [preview, setPreview] = useState<Preview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tab, setTab] = useState<Tab>("copy");

  useEffect(() => {
    let live = true;
    const token = Math.random().toString(36).slice(2);
    call<Preview>("task_preview", { task, token })
      .then((p) => {
        if (!live) return;
        setPreview(p);
        setTab(p.deleteCount ? "delete" : p.moveCount ? "move" : p.copyCount ? "copy" : p.errors.length ? "errors" : "copy");
      })
      .catch((e) => live && setError(errorText(e)));
    return () => {
      live = false;
      call("task_preview_cancel", { token }).catch(() => {});
    };
  }, [task]);

  const nothing = preview && !preview.copyCount && !preview.moveCount && !preview.deleteCount;
  const runLabel = task.mode === "sync" ? "Sincronizar ahora" : task.mode === "move" ? "Mover ahora" : "Copiar ahora";

  return (
    <Modal
      title={`Vista previa: ${task.name}`}
      onClose={onClose}
      wide
      footer={
        <>
          <span className="spacer" />
          <button className="btn" onClick={onClose}>{onRun ? "Cancelar" : "Cerrar"}</button>
          {onRun && preview && !nothing && (
            <button className={`btn ${preview.deleteCount ? "btn-danger" : "btn-primary"}`} onClick={onRun}>
              {runLabel}
            </button>
          )}
        </>
      }
    >
      {!preview && !error && (
        <div className="busy">
          <span className="spinner" aria-hidden="true" />
          <p>Comparando origen y destino sin cambiar nada (rclone --dry-run)…</p>
        </div>
      )}
      {error && <div className="callout callout-error">{error}</div>}
      {preview && (
        <>
          {nothing ? (
            <div className="callout callout-info">El destino ya está al día: no hay nada que copiar, mover ni borrar.</div>
          ) : (
            <div className="preview-summary">
              {preview.copyCount > 0 && (
                <div><strong className="num">{plural(preview.copyCount, "archivo", "archivos")}</strong> se copiarán ({formatBytes(preview.copyBytes)})</div>
              )}
              {preview.moveCount > 0 && (
                <div><strong className="num">{plural(preview.moveCount, "archivo", "archivos")}</strong> se moverán ({formatBytes(preview.moveBytes)})</div>
              )}
              {preview.deleteCount > 0 && (
                <div className="text-danger"><strong className="num">{plural(preview.deleteCount, "elemento", "elementos")}</strong> se borrarán del destino ({formatBytes(preview.deleteBytes)})</div>
              )}
            </div>
          )}
          {!nothing || preview.errors.length ? (
            <>
              <div className="tabs" role="tablist">
                {(["copy", "move", "delete", "errors"] as Tab[]).map((t) => {
                  const n = t === "copy" ? preview.copyCount : t === "move" ? preview.moveCount : t === "delete" ? preview.deleteCount : preview.errors.length;
                  if (!n && t !== "copy") return null;
                  const label = { copy: "Copiar", move: "Mover", delete: "Borrar", errors: "Errores" }[t];
                  return (
                    <button key={t} role="tab" aria-selected={tab === t} className={tab === t ? "on" : ""} onClick={() => setTab(t)}>
                      {label} <span className="num muted">{n}</span>
                    </button>
                  );
                })}
              </div>
              {tab === "copy" && <ItemList items={preview.copy} total={preview.copyCount} />}
              {tab === "move" && <ItemList items={preview.move} total={preview.moveCount} />}
              {tab === "delete" && <ItemList items={preview.delete} total={preview.deleteCount} />}
              {tab === "errors" && (
                <ul className="preview-list">
                  {preview.errors.map((e, k) => <li key={k} className="text-danger">{e}</li>)}
                </ul>
              )}
            </>
          ) : null}
        </>
      )}
    </Modal>
  );
}
