import { useState } from "react";
import type { ListItem, TransferKind } from "../../api/rclone";
import type { ConflictAction } from "../../api/types";
import { Modal } from "../../components/Modal";
import { plural } from "../../lib/format";
import { ACTION_LABEL, Side, time } from "../transfers/ConflictsDialog";

/** A file being copied or moved whose name is already taken in the destination. */
export interface Clash {
  item: ListItem;
  existing: ListItem;
}

/**
 * Whether two files with the same name look different, as rclone would see it
 * (size, then date). Up to a second apart counts as the same date: rclone then
 * checks the content itself and never asks about identical files.
 */
export function looksDifferent(a: ListItem, b: ListItem): boolean {
  return a.Size !== b.Size || Math.abs(time(a) - time(b)) > 1000;
}

/**
 * "Preguntarme" in the explorer: before starting, what to do with each file whose
 * name already exists in the destination. Resolves with a decision per item path,
 * or null to cancel the whole transfer.
 */
export function ExistingPrompt({ kind, clashes, onDone }: { kind: TransferKind; clashes: Clash[]; onDone: (r: Record<string, ConflictAction> | null) => void }) {
  const [choice, setChoice] = useState<Record<string, ConflictAction>>({});
  const all = (a: ConflictAction) => setChoice(Object.fromEntries(clashes.map((c) => [c.item.Path, a])));
  const newerWins = () =>
    setChoice(Object.fromEntries(clashes.map((c) => [c.item.Path, time(c.item) > time(c.existing) ? "overwrite" : "keep"])));
  const missing = clashes.filter((c) => !choice[c.item.Path]).length;
  const verb = kind === "copy" ? "Copiar" : "Mover";

  return (
    <Modal
      title={clashes.length === 1 ? `«${clashes[0].item.Name}» ya existe en el destino` : `${clashes.length} archivos ya existen en el destino`}
      onClose={() => onDone(null)}
      wide
      footer={
        <>
          {missing > 0 && <span className="muted small">Falta decidir {plural(missing, "archivo", "archivos")}</span>}
          <span className="spacer" />
          <button className="btn" onClick={() => onDone(null)}>Cancelar</button>
          <button className="btn btn-primary" disabled={missing > 0} onClick={() => onDone(choice)}>
            {verb}
          </button>
        </>
      }
    >
      <div className="conflicts">
        <p className="small">
          Tienen el mismo nombre pero son distintos. El resto de lo seleccionado se {kind === "copy" ? "copia" : "mueve"} sin preguntar.
          {kind === "move" && " «Conservar destino» deja el archivo en el origen."}
          {" «Conservar ambos» renombra el del destino añadiendo «(anterior …)»."}
        </p>
        {clashes.length > 1 && (
          <div className="conflict-bulk">
            <span className="muted small">Para todos:</span>
            {(Object.keys(ACTION_LABEL) as ConflictAction[]).map((a) => (
              <button key={a} className="btn btn-sm" onClick={() => all(a)}>
                {ACTION_LABEL[a]}
              </button>
            ))}
            <button className="btn btn-sm" onClick={newerWins} title="Sobrescribe si el origen es más reciente; si no, conserva el destino">
              El más reciente gana
            </button>
          </div>
        )}
        <ul className="conflict-list">
          {clashes.map(({ item, existing }) => {
            const ts = time(item);
            const td = time(existing);
            const c = choice[item.Path];
            return (
              <li key={item.Path} className="conflict-row">
                <div className="conflict-main">
                  <span className="mono ellipsis" title={item.Name}>{item.Name}</span>
                  <div className="conflict-sides small num">
                    <Side label="Origen" item={item} newer={ts > td} />
                    <Side label="Destino" item={existing} newer={td > ts} />
                  </div>
                </div>
                <div className="segmented seg-sm" role="group" aria-label={`Qué hacer con ${item.Name}`}>
                  {(Object.keys(ACTION_LABEL) as ConflictAction[]).map((a) => (
                    <button key={a} type="button" className={c === a ? "on" : ""} aria-pressed={c === a} onClick={() => setChoice({ ...choice, [item.Path]: a })}>
                      {ACTION_LABEL[a]}
                    </button>
                  ))}
                </div>
              </li>
            );
          })}
        </ul>
      </div>
    </Modal>
  );
}
