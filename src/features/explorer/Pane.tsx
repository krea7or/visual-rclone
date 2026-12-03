import { useMemo, useRef, useState, type DragEvent, type KeyboardEvent, type MouseEvent } from "react";
import { ArrowUp, ChevronRight, File, Folder, FolderPlus, Pencil, RefreshCw, Trash2 } from "lucide-react";
import { joinPath, parentPath, type ListItem, type Location } from "../../api/rclone";
import type { LocalRoot, RemoteSummary } from "../../api/types";
import { formatBytes, formatDate, plural } from "../../lib/format";
import type { PaneState, SortKey } from "./usePane";

export interface DragPayload {
  side: PaneState["side"];
  items: ListItem[];
}

interface Props {
  pane: PaneState;
  roots: LocalRoot[];
  remotes: RemoteSummary[];
  active: boolean;
  onFocus: () => void;
  onMkdir: () => void;
  onRename: (item: ListItem) => void;
  onDelete: (items: ListItem[]) => void;
  dragRef: React.MutableRefObject<DragPayload | null>;
  /** Items dropped onto this pane; `target` is a folder row or null for the current folder. */
  onDrop: (payload: DragPayload, target: ListItem | null, move: boolean) => void;
}

const encode = (l: Location) => JSON.stringify([l.fs, l.path]);

export function Pane({ pane, roots, remotes, active, onFocus, onMkdir, onRename, onDelete, dragRef, onDrop }: Props) {
  const { loc, items, selected, setSelected } = pane;
  const anchor = useRef<string | null>(null);
  const [dropTarget, setDropTarget] = useState<string | null>(null); // "" = whole pane

  const rootLabel = useMemo(() => {
    if (!loc) return "";
    if (loc.fs.endsWith(":")) return loc.fs.slice(0, -1);
    return roots.find((r) => r.path === loc.fs)?.label ?? loc.fs;
  }, [loc, roots]);

  const selectedItems = items.filter((i) => selected.has(i.Path));
  const selectedBytes = selectedItems.reduce((n, i) => n + (i.IsDir ? 0 : Math.max(0, i.Size)), 0);

  if (!loc) return <div className="pane" />;

  const open = (item: ListItem) => item.IsDir && pane.setLoc({ fs: loc.fs, path: item.Path });
  const up = () => loc.path && pane.setLoc({ fs: loc.fs, path: parentPath(loc.path) });

  const click = (e: MouseEvent, item: ListItem) => {
    onFocus();
    const next = new Set(selected);
    if (e.shiftKey && anchor.current) {
      const a = items.findIndex((i) => i.Path === anchor.current);
      const b = items.findIndex((i) => i.Path === item.Path);
      const [from, to] = a < b ? [a, b] : [b, a];
      for (let k = from; k <= to; k++) next.add(items[k].Path);
    } else if (e.metaKey || e.ctrlKey) {
      if (next.has(item.Path)) next.delete(item.Path);
      else next.add(item.Path);
      anchor.current = item.Path;
    } else {
      next.clear();
      next.add(item.Path);
      anchor.current = item.Path;
    }
    setSelected(next);
  };

  const onKey = (e: KeyboardEvent) => {
    if ((e.target as HTMLElement).tagName === "SELECT") return;
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "a") {
      e.preventDefault();
      setSelected(new Set(items.map((i) => i.Path)));
    } else if (e.key === "Enter" && selectedItems.length === 1) {
      open(selectedItems[0]);
    } else if (e.key === "Backspace" && !(e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      up();
    } else if ((e.key === "Delete" || (e.key === "Backspace" && e.metaKey)) && selectedItems.length) {
      onDelete(selectedItems);
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const cur = items.findIndex((i) => i.Path === anchor.current);
      const nextIdx = Math.min(items.length - 1, Math.max(0, cur + (e.key === "ArrowDown" ? 1 : -1)));
      const it = items[nextIdx];
      if (it) {
        anchor.current = it.Path;
        setSelected(new Set([it.Path]));
        document.getElementById(`row-${pane.side}-${nextIdx}`)?.scrollIntoView({ block: "nearest" });
      }
    }
  };

  const dragStart = (e: DragEvent, item: ListItem) => {
    const dragged = selected.has(item.Path) ? selectedItems : [item];
    if (!selected.has(item.Path)) setSelected(new Set([item.Path]));
    dragRef.current = { side: pane.side, items: dragged };
    e.dataTransfer.effectAllowed = "copyMove";
    e.dataTransfer.setData("text/plain", dragged.map((i) => i.Name).join("\n"));
  };

  const canDropOn = (target: ListItem | null) => {
    const p = dragRef.current;
    if (!p) return false;
    if (target === null) return p.side !== pane.side;
    if (!target.IsDir) return false;
    return !p.items.some((i) => i.Path === target.Path || (p.side === pane.side && target.Path.startsWith(i.Path + "/")));
  };

  const dragOver = (e: DragEvent, target: ListItem | null) => {
    if (!canDropOn(target)) return;
    e.preventDefault();
    e.stopPropagation();
    const sameSide = dragRef.current?.side === pane.side;
    e.dataTransfer.dropEffect = sameSide || e.altKey ? "move" : "copy";
    setDropTarget(target ? target.Path : "");
  };

  const drop = (e: DragEvent, target: ListItem | null) => {
    e.preventDefault();
    e.stopPropagation();
    setDropTarget(null);
    const p = dragRef.current;
    // Dropping on a file row means "this folder".
    const effective = target && canDropOn(target) ? target : null;
    const ok = canDropOn(effective);
    dragRef.current = null;
    if (!p || !ok) return;
    onDrop(p, effective, p.side === pane.side || e.altKey);
  };

  const header = (key: SortKey, label: string, className?: string) => (
    <th className={className}>
      <button className="th-btn" onClick={() => pane.setSort({ key, asc: pane.sort.key === key ? !pane.sort.asc : true })}>
        {label}
        {pane.sort.key === key && <span aria-hidden="true">{pane.sort.asc ? " ▲" : " ▼"}</span>}
      </button>
    </th>
  );

  const crumbs = loc.path ? loc.path.split("/") : [];

  return (
    <div className={`pane${active ? " pane-active" : ""}`} onMouseDown={onFocus}>
      <div className="pane-toolbar">
        <select
          className="pane-source"
          aria-label="Ubicación"
          value={encode({ fs: loc.fs, path: "" })}
          onChange={(e) => {
            const [fs, path] = JSON.parse(e.target.value) as [string, string];
            pane.setLoc({ fs, path });
          }}
        >
          <optgroup label="Este equipo">
            {roots.map((r) => (
              <option key={r.path} value={encode({ fs: r.path, path: "" })}>
                {r.label}
              </option>
            ))}
            {!loc.fs.endsWith(":") && !roots.some((r) => r.path === loc.fs) && <option value={encode({ fs: loc.fs, path: "" })}>{loc.fs}</option>}
          </optgroup>
          <optgroup label="Remotos">
            {remotes.map((r) => (
              <option key={r.name} value={encode({ fs: `${r.name}:`, path: "" })}>
                {r.name}
              </option>
            ))}
            {loc.fs.endsWith(":") && !remotes.some((r) => `${r.name}:` === loc.fs) && <option value={encode({ fs: loc.fs, path: "" })}>{loc.fs}</option>}
          </optgroup>
        </select>
        <span className="spacer" />
        <button className="icon-btn" title="Subir un nivel" aria-label="Subir un nivel" onClick={up} disabled={!loc.path}>
          <ArrowUp size={16} />
        </button>
        <button className="icon-btn" title="Actualizar" aria-label="Actualizar" onClick={() => pane.refresh()}>
          <RefreshCw size={15} className={pane.loading ? "spin" : undefined} />
        </button>
        <button className="icon-btn" title="Nueva carpeta" aria-label="Nueva carpeta" onClick={onMkdir}>
          <FolderPlus size={16} />
        </button>
        <button className="icon-btn" title="Renombrar" aria-label="Renombrar" disabled={selectedItems.length !== 1} onClick={() => onRename(selectedItems[0])}>
          <Pencil size={15} />
        </button>
        <button className="icon-btn" title="Eliminar" aria-label="Eliminar" disabled={!selectedItems.length} onClick={() => onDelete(selectedItems)}>
          <Trash2 size={15} />
        </button>
      </div>

      <nav className="crumbs" aria-label="Ruta">
        <button onClick={() => pane.setLoc({ fs: loc.fs, path: "" })}>{rootLabel}</button>
        {crumbs.map((c, i) => (
          <span key={i} className="crumb">
            <ChevronRight size={13} aria-hidden="true" />
            <button onClick={() => pane.setLoc({ fs: loc.fs, path: joinPath(...crumbs.slice(0, i + 1)) })}>{c}</button>
          </span>
        ))}
      </nav>

      <div
        className={`pane-list${dropTarget === "" ? " drop-here" : ""}`}
        tabIndex={0}
        onKeyDown={onKey}
        onDragOver={(e) => dragOver(e, null)}
        onDragLeave={(e) => {
          if (!e.currentTarget.contains(e.relatedTarget as Node)) setDropTarget(null);
        }}
        onDrop={(e) => drop(e, null)}
        onClick={(e) => e.target === e.currentTarget && setSelected(new Set())}
      >
        {pane.error ? (
          <div className="pane-msg callout-error">
            <strong>No se pudo abrir esta carpeta.</strong>
            <span>{pane.error}</span>
            <button className="btn btn-sm" onClick={() => pane.refresh()}>Reintentar</button>
          </div>
        ) : items.length === 0 && !pane.loading ? (
          <div className="pane-msg muted">Carpeta vacía. Arrastra aquí archivos desde el otro panel.</div>
        ) : (
          <table className="files">
            <thead>
              <tr>
                {header("name", "Nombre")}
                {header("size", "Tamaño", "col-size")}
                {header("date", "Modificado", "col-date")}
              </tr>
            </thead>
            <tbody>
              {items.map((item, idx) => (
                <tr
                  key={item.Path}
                  id={`row-${pane.side}-${idx}`}
                  className={`${selected.has(item.Path) ? "selected" : ""}${dropTarget === item.Path ? " drop-here" : ""}`}
                  draggable
                  onDragStart={(e) => dragStart(e, item)}
                  onDragEnd={() => { dragRef.current = null; setDropTarget(null); }}
                  onDragOver={(e) => dragOver(e, item)}
                  onDrop={(e) => drop(e, item)}
                  onClick={(e) => click(e, item)}
                  onDoubleClick={() => open(item)}
                >
                  <td className="col-name">
                    {item.IsDir ? <Folder size={15} className="ico-dir" /> : <File size={15} className="ico-file" />}
                    <span>{item.Name}</span>
                  </td>
                  <td className="col-size num">{item.IsDir ? "" : formatBytes(item.Size)}</td>
                  <td className="col-date num">{formatDate(item.ModTime)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>

      <div className="pane-foot">
        <span>{plural(items.length, "elemento", "elementos")}</span>
        {selectedItems.length > 0 && (
          <span>
            {plural(selectedItems.length, "seleccionado", "seleccionados")}
            {selectedBytes > 0 && ` (${formatBytes(selectedBytes)})`}
          </span>
        )}
        <span className="spacer" />
        {pane.quota?.free != null && (
          <span className="muted">
            {formatBytes(pane.quota.free)} libres{pane.quota.total ? ` de ${formatBytes(pane.quota.total)}` : ""}
          </span>
        )}
      </div>
    </div>
  );
}
