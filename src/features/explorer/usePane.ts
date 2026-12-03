import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { errorText } from "../../api/backend";
import { about, listDir, type About, type ListItem, type Location } from "../../api/rclone";
import { saveLocation, savedLocation, type Side } from "./explorerNav";

export type SortKey = "name" | "size" | "date";

export interface PaneState {
  side: Side;
  loc: Location | null;
  setLoc: (loc: Location) => void;
  items: ListItem[];
  loading: boolean;
  error: string | null;
  selected: Set<string>;
  setSelected: (s: Set<string>) => void;
  refresh: () => Promise<void>;
  quota: About | null;
  sort: { key: SortKey; asc: boolean };
  setSort: (s: { key: SortKey; asc: boolean }) => void;
}

function sortItems(items: ListItem[], sort: { key: SortKey; asc: boolean }): ListItem[] {
  const dir = sort.asc ? 1 : -1;
  return [...items].sort((a, b) => {
    if (a.IsDir !== b.IsDir) return a.IsDir ? -1 : 1;
    let c = 0;
    if (sort.key === "size") c = a.Size - b.Size;
    else if (sort.key === "date") c = new Date(a.ModTime).getTime() - new Date(b.ModTime).getTime();
    if (c === 0) c = a.Name.localeCompare(b.Name, undefined, { numeric: true, sensitivity: "base" });
    return c * dir;
  });
}

export function usePane(side: Side, fallback: Location | null): PaneState {
  const [loc, setLocState] = useState<Location | null>(() => savedLocation(side));
  const [raw, setRaw] = useState<ListItem[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [quota, setQuota] = useState<About | null>(null);
  const [sort, setSort] = useState<{ key: SortKey; asc: boolean }>({ key: "name", asc: true });
  const reqId = useRef(0);

  useEffect(() => {
    if (!loc && fallback) setLocState(fallback);
  }, [loc, fallback]);

  const setLoc = useCallback(
    (l: Location) => {
      saveLocation(side, l);
      setSelected(new Set());
      setLocState(l);
    },
    [side],
  );

  const refresh = useCallback(async () => {
    if (!loc) return;
    const id = ++reqId.current;
    setLoading(true);
    setError(null);
    try {
      const list = await listDir(loc);
      if (id !== reqId.current) return;
      setRaw(list);
      setSelected((sel) => new Set([...sel].filter((p) => list.some((i) => i.Path === p))));
    } catch (e) {
      if (id !== reqId.current) return;
      setRaw([]);
      setError(errorText(e));
    } finally {
      if (id === reqId.current) setLoading(false);
    }
  }, [loc]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  // Quota only changes per filesystem, and not every backend supports it.
  const fs = loc?.fs;
  useEffect(() => {
    setQuota(null);
    if (!fs) return;
    let live = true;
    about(fs).then((q) => live && setQuota(q), () => {});
    return () => {
      live = false;
    };
  }, [fs]);

  const items = useMemo(() => sortItems(raw, sort), [raw, sort]);

  return {
    side,
    loc,
    setLoc,
    items,
    loading,
    error,
    selected,
    setSelected,
    refresh,
    quota,
    sort,
    setSort,
  };
}
