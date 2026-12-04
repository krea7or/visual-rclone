import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowLeft, ArrowRight } from "lucide-react";
import { call, errorText } from "../../api/backend";
import { deleteItem, localRoots, mkdir, renameItem, type ListItem, type Location, type TransferKind } from "../../api/rclone";
import type { LocalRoot, Settings } from "../../api/types";
import { useApp } from "../../app/store";
import { TextPrompt } from "../../components/TextPrompt";
import { plural } from "../../lib/format";
import type { Side } from "./explorerNav";
import { Pane, type DragPayload } from "./Pane";
import { runTransfers } from "./transfer";
import { usePane, type PaneState } from "./usePane";

type Prompt =
  | { kind: "mkdir"; side: Side }
  | { kind: "rename"; side: Side; item: ListItem };

const validName = (v: string) => (/[/\\]/.test(v) ? "El nombre no puede contener / ni \\." : null);

export function ExplorerPage() {
  const { remotes, toast, confirm, status } = useApp();
  const [roots, setRoots] = useState<LocalRoot[]>([]);
  const [active, setActive] = useState<Side>("left");
  const [prompt, setPrompt] = useState<Prompt | null>(null);
  const [running, setRunning] = useState(0);
  const dragRef = useRef<DragPayload | null>(null);

  useEffect(() => {
    localRoots().then(setRoots, (e) => toast(errorText(e), "error"));
  }, [toast]);

  const leftFallback = useMemo<Location | null>(() => (roots[0] ? { fs: roots[0].path, path: "" } : null), [roots]);
  const rightFallback = useMemo<Location | null>(
    () => (remotes[0] ? { fs: `${remotes[0].name}:`, path: "" } : leftFallback),
    [remotes, leftFallback],
  );
  const left = usePane("left", leftFallback);
  const right = usePane("right", rightFallback);
  const paneOf = (s: Side): PaneState => (s === "left" ? left : right);
  const other = (s: Side): Side => (s === "left" ? "right" : "left");

  if (status?.state !== "running") {
    return (
      <section className="page">
        <h1>Explorador</h1>
        <p className="muted">El explorador estará disponible cuando rclone esté en marcha.</p>
      </section>
    );
  }

  const transfer = async (kind: TransferKind, from: Side, items: ListItem[], to: Side, target: ListItem | null) => {
    const src = paneOf(from).loc;
    const dstPane = paneOf(to).loc;
    if (!src || !dstPane || !items.length) return;
    const dst: Location = target ? { fs: dstPane.fs, path: target.Path } : dstPane;
    const verb = kind === "copy" ? "Copiando" : "Moviendo";
    toast(`${verb} ${plural(items.length, "elemento", "elementos")}…`);
    setRunning((n) => n + 1);
    try {
      // Read at each transfer so a change in Ajustes applies right away.
      const policy = await call<Settings>("settings_get").then((s) => s.explorerOnExisting, () => undefined);
      const r = await runTransfers(kind, src, items, dst, policy);
      if (r.failed.length === 0) toast(`${kind === "copy" ? "Copiado" : "Movido"}: ${plural(r.ok, "elemento", "elementos")}`, "ok");
      else toast(`${r.failed.length} con error. ${r.failed[0].name}: ${r.failed[0].error}`, "error");
    } finally {
      setRunning((n) => n - 1);
      left.refresh();
      right.refresh();
    }
  };

  const sendSelection = (kind: TransferKind, from: Side) => {
    const p = paneOf(from);
    const items = p.items.filter((i) => p.selected.has(i.Path));
    if (!items.length) return toast("Selecciona primero archivos o carpetas en el panel de origen.");
    transfer(kind, from, items, other(from), null);
  };

  const remove = async (side: Side, items: ListItem[]) => {
    const p = paneOf(side);
    if (!p.loc || !items.length) return;
    const dirs = items.filter((i) => i.IsDir).length;
    const ok = await confirm({
      title: items.length === 1 ? `¿Eliminar «${items[0].Name}»?` : `¿Eliminar ${items.length} elementos?`,
      body: (
        <>
          <p>
            Se eliminarán de forma permanente{dirs ? `, incluidas ${plural(dirs, "carpeta", "carpetas")} con todo su contenido` : ""}. No se mueven a la papelera.
          </p>
          {items.length > 1 && (
            <ul className="confirm-list">
              {items.slice(0, 8).map((i) => <li key={i.Path}>{i.Name}</li>)}
              {items.length > 8 && <li className="muted">y {items.length - 8} más</li>}
            </ul>
          )}
        </>
      ),
      confirmLabel: "Eliminar",
      danger: true,
    });
    if (!ok) return;
    const errors: string[] = [];
    for (const it of items) {
      try {
        await deleteItem(p.loc.fs, it);
      } catch (e) {
        errors.push(`${it.Name}: ${errorText(e)}`);
      }
    }
    if (errors.length) toast(errors[0], "error");
    else toast(`Eliminado: ${plural(items.length, "elemento", "elementos")}`, "ok");
    p.refresh();
  };

  const onDrop = (side: Side) => (payload: DragPayload, target: ListItem | null, move: boolean) =>
    transfer(move ? "move" : "copy", payload.side, payload.items, side, target);

  return (
    <section className="page page-full">
      <header className="page-head compact">
        <h1>Explorador</h1>
        <span className="muted hint">Arrastra entre paneles para copiar; mantén Alt (⌥) para mover.</span>
        {running > 0 && <span className="tag tag-run">{plural(running, "operación", "operaciones")} en curso</span>}
      </header>
      <div className="explorer">
        <Pane
          pane={left}
          roots={roots}
          remotes={remotes}
          active={active === "left"}
          onFocus={() => setActive("left")}
          onMkdir={() => setPrompt({ kind: "mkdir", side: "left" })}
          onRename={(item) => setPrompt({ kind: "rename", side: "left", item })}
          onDelete={(items) => remove("left", items)}
          dragRef={dragRef}
          onDrop={onDrop("left")}
        />
        <div className="rail" aria-label="Transferir entre paneles">
          <button className="rail-btn" onClick={() => sendSelection("copy", "left")} title="Copiar la selección del panel izquierdo al derecho">
            <ArrowRight size={16} /> Copiar
          </button>
          <button className="rail-btn" onClick={() => sendSelection("move", "left")} title="Mover la selección del panel izquierdo al derecho">
            <ArrowRight size={16} /> Mover
          </button>
          <hr />
          <button className="rail-btn" onClick={() => sendSelection("copy", "right")} title="Copiar la selección del panel derecho al izquierdo">
            <ArrowLeft size={16} /> Copiar
          </button>
          <button className="rail-btn" onClick={() => sendSelection("move", "right")} title="Mover la selección del panel derecho al izquierdo">
            <ArrowLeft size={16} /> Mover
          </button>
        </div>
        <Pane
          pane={right}
          roots={roots}
          remotes={remotes}
          active={active === "right"}
          onFocus={() => setActive("right")}
          onMkdir={() => setPrompt({ kind: "mkdir", side: "right" })}
          onRename={(item) => setPrompt({ kind: "rename", side: "right", item })}
          onDelete={(items) => remove("right", items)}
          dragRef={dragRef}
          onDrop={onDrop("right")}
        />
      </div>

      {prompt?.kind === "mkdir" && (
        <TextPrompt
          title="Nueva carpeta"
          label="Nombre"
          confirmLabel="Crear carpeta"
          validate={validName}
          onClose={() => setPrompt(null)}
          onSubmit={async (name) => {
            const p = paneOf(prompt.side);
            if (!p.loc) return;
            await mkdir(p.loc, name);
            toast(`Carpeta «${name}» creada`, "ok");
            p.refresh();
          }}
        />
      )}
      {prompt?.kind === "rename" && (
        <TextPrompt
          title={`Renombrar «${prompt.item.Name}»`}
          label="Nuevo nombre"
          initial={prompt.item.Name}
          confirmLabel="Renombrar"
          validate={validName}
          onClose={() => setPrompt(null)}
          onSubmit={async (name) => {
            const p = paneOf(prompt.side);
            if (!p.loc || name === prompt.item.Name) return;
            await renameItem(p.loc.fs, prompt.item, name);
            toast(`Renombrado a «${name}»`, "ok");
            p.refresh();
          }}
        />
      )}
    </section>
  );
}
