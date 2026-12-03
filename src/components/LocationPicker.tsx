import { useEffect, useState } from "react";
import { ArrowUp, ChevronRight, Folder, FolderSearch } from "lucide-react";
import { errorText } from "../api/backend";
import { joinPath, listDir, localRoots, parentPath, type ListItem } from "../api/rclone";
import type { LocalRoot, TaskLocation } from "../api/types";
import { useApp } from "../app/store";
import { Modal } from "./Modal";

const enc = (fs: string) => fs;

/** Remote/local selector plus a folder path, with a folder browser. */
export function LocationPicker({ value, onChange, label }: { value: TaskLocation; onChange: (v: TaskLocation) => void; label: string }) {
  const { remotes } = useApp();
  const [roots, setRoots] = useState<LocalRoot[]>([]);
  const [browsing, setBrowsing] = useState(false);

  useEffect(() => {
    localRoots().then(setRoots, () => {});
  }, []);

  const known = roots.some((r) => r.path === value.fs) || remotes.some((r) => `${r.name}:` === value.fs);

  return (
    <div className="field">
      <span className="field-label">{label}</span>
      <div className="location-picker">
        <select value={enc(value.fs)} onChange={(e) => onChange({ fs: e.target.value, path: "" })} aria-label={`${label}: ubicación`}>
          <option value="" disabled>
            Elegir…
          </option>
          <optgroup label="Este equipo">
            {roots.map((r) => (
              <option key={r.path} value={r.path}>
                {r.label}
              </option>
            ))}
          </optgroup>
          <optgroup label="Remotos">
            {remotes.map((r) => (
              <option key={r.name} value={`${r.name}:`}>
                {r.name}
              </option>
            ))}
          </optgroup>
          {value.fs && !known && <option value={value.fs}>{value.fs}</option>}
        </select>
        <input
          value={value.path}
          placeholder="Carpeta (vacío = raíz)"
          spellCheck={false}
          onChange={(e) => onChange({ ...value, path: e.target.value.replace(/^\/+/, "") })}
          aria-label={`${label}: carpeta`}
        />
        <button type="button" className="btn" disabled={!value.fs} onClick={() => setBrowsing(true)}>
          <FolderSearch size={15} /> Examinar
        </button>
      </div>
      {browsing && <FolderBrowser start={value} onPick={(v) => { onChange(v); setBrowsing(false); }} onClose={() => setBrowsing(false)} />}
    </div>
  );
}

function FolderBrowser({ start, onPick, onClose }: { start: TaskLocation; onPick: (v: TaskLocation) => void; onClose: () => void }) {
  const [path, setPath] = useState(start.path);
  const [dirs, setDirs] = useState<ListItem[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  useEffect(() => {
    let live = true;
    setLoading(true);
    setError(null);
    listDir({ fs: start.fs, path })
      .then((items) => live && setDirs(items.filter((i) => i.IsDir).sort((a, b) => a.Name.localeCompare(b.Name))))
      .catch((e) => live && (setDirs([]), setError(errorText(e))))
      .finally(() => live && setLoading(false));
    return () => {
      live = false;
    };
  }, [start.fs, path]);

  const crumbs = path ? path.split("/") : [];

  return (
    <Modal
      title="Elegir carpeta"
      onClose={onClose}
      footer={
        <>
          <span className="mono muted ellipsis footer-path">{start.fs}{path}</span>
          <span className="spacer" />
          <button className="btn" onClick={onClose}>Cancelar</button>
          <button className="btn btn-primary" onClick={() => onPick({ fs: start.fs, path })}>
            Elegir esta carpeta
          </button>
        </>
      }
    >
      <nav className="crumbs plain">
        <button onClick={() => setPath("")}>{start.fs}</button>
        {crumbs.map((c, i) => (
          <span key={i} className="crumb">
            <ChevronRight size={13} aria-hidden="true" />
            <button onClick={() => setPath(joinPath(...crumbs.slice(0, i + 1)))}>{c}</button>
          </span>
        ))}
        <span className="spacer" />
        <button className="icon-btn" onClick={() => setPath(parentPath(path))} disabled={!path} aria-label="Subir un nivel">
          <ArrowUp size={15} />
        </button>
      </nav>
      <ul className="folder-list">
        {loading && <li className="muted pad">Cargando…</li>}
        {error && <li className="text-danger pad">{error}</li>}
        {!loading && !error && dirs.length === 0 && <li className="muted pad">No hay subcarpetas.</li>}
        {!loading &&
          dirs.map((d) => (
            <li key={d.Path}>
              <button onClick={() => setPath(d.Path)}>
                <Folder size={15} className="ico-dir" /> {d.Name}
              </button>
            </li>
          ))}
      </ul>
    </Modal>
  );
}
