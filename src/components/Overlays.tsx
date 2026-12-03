import { X } from "lucide-react";
import { useApp } from "../app/store";
import { Modal } from "./Modal";

export function Toasts() {
  const { toasts, dismissToast } = useApp();
  return (
    <div className="toasts" role="status" aria-live="polite">
      {toasts.map((t) => (
        <div key={t.id} className={`toast toast-${t.kind}`}>
          <span>{t.text}</span>
          <button className="icon-btn" onClick={() => dismissToast(t.id)} aria-label="Cerrar aviso">
            <X size={14} />
          </button>
        </div>
      ))}
    </div>
  );
}

export function ConfirmDialog() {
  const { pendingConfirm: p, closeConfirm } = useApp();
  if (!p) return null;
  return (
    <Modal
      title={p.title}
      onClose={() => closeConfirm(false)}
      footer={
        <>
          <button className="btn" onClick={() => closeConfirm(false)}>
            Cancelar
          </button>
          <button className={`btn ${p.danger ? "btn-danger" : "btn-primary"}`} autoFocus onClick={() => closeConfirm(true)}>
            {p.confirmLabel}
          </button>
        </>
      }
    >
      {p.body}
    </Modal>
  );
}
