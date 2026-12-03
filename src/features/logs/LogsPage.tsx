import { useEffect, useMemo, useRef, useState } from "react";
import { Copy, Trash2 } from "lucide-react";
import { call } from "../../api/backend";
import type { LogLine } from "../../api/types";
import { useApp } from "../../app/store";
import { usePoll } from "../../hooks/usePoll";

type Level = "all" | "warn" | "error";

const LEVEL_RANK: Record<string, number> = { DEBUG: 0, INFO: 1, APP: 1, NOTICE: 2, WARNING: 3, ERROR: 4, CRITICAL: 5 };

export function LogsPage() {
  const { toast } = useApp();
  const [lines, setLines] = useState<LogLine[]>([]);
  const [level, setLevel] = useState<Level>("all");
  const [query, setQuery] = useState("");
  const [follow, setFollow] = useState(true);
  const lastSeq = useRef(0);
  const epoch = useRef("");
  const box = useRef<HTMLDivElement>(null);

  usePoll(async () => {
    let r = await call<{ epoch: string; lines: LogLine[] }>("logs", { since: lastSeq.current });
    if (r.epoch !== epoch.current) {
      // The backend restarted: its line numbers start over.
      const first = !epoch.current;
      epoch.current = r.epoch;
      lastSeq.current = 0;
      if (!first) setLines([]);
      if (lastSeq.current === 0 && !first) r = await call<{ epoch: string; lines: LogLine[] }>("logs", { since: 0 });
    }
    const fresh = r.lines;
    if (fresh.length) {
      lastSeq.current = Math.max(lastSeq.current, fresh[fresh.length - 1].seq);
      // Two overlapping polls can return the same lines; keep each seq once.
      setLines((l) => {
        const last = l.length ? l[l.length - 1].seq : 0;
        return [...l, ...fresh.filter((x) => x.seq > last)].slice(-5000);
      });
    }
  }, 1000);

  const shown = useMemo(() => {
    const min = level === "error" ? 4 : level === "warn" ? 2 : 0;
    const q = query.trim().toLowerCase();
    return lines.filter((l) => (LEVEL_RANK[l.level] ?? 1) >= min && (!q || l.text.toLowerCase().includes(q)));
  }, [lines, level, query]);

  useEffect(() => {
    if (follow && box.current) box.current.scrollTop = box.current.scrollHeight;
  }, [shown, follow]);

  const copyAll = async () => {
    await navigator.clipboard.writeText(shown.map((l) => `${l.time} ${l.level} ${l.text}`).join("\n"));
    toast(`${shown.length} líneas copiadas`, "ok");
  };

  return (
    <section className="page page-full">
      <header className="page-head compact">
        <h1>Registro</h1>
        <div className="row">
          <div className="segmented">
            {(["all", "warn", "error"] as Level[]).map((l) => (
              <button key={l} className={level === l ? "on" : ""} onClick={() => setLevel(l)}>
                {l === "all" ? "Todo" : l === "warn" ? "Avisos y errores" : "Solo errores"}
              </button>
            ))}
          </div>
          <input className="log-search" placeholder="Buscar en el registro" value={query} onChange={(e) => setQuery(e.target.value)} />
          <label className="check">
            <input type="checkbox" checked={follow} onChange={(e) => setFollow(e.target.checked)} />
            <span>Seguir</span>
          </label>
          <button className="icon-btn" title="Copiar lo visible" aria-label="Copiar lo visible" onClick={copyAll}>
            <Copy size={15} />
          </button>
          <button
            className="icon-btn"
            title="Vaciar"
            aria-label="Vaciar el registro"
            onClick={async () => {
              await call("logs_clear");
              setLines([]);
            }}
          >
            <Trash2 size={15} />
          </button>
        </div>
      </header>
      <div className="log" ref={box} onScroll={(e) => {
        const el = e.currentTarget;
        const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
        if (atBottom !== follow) setFollow(atBottom);
      }}>
        {shown.length === 0 ? (
          <p className="muted">{lines.length ? "Ninguna línea coincide con el filtro." : "Sin mensajes todavía."}</p>
        ) : (
          shown.map((l) => (
            <div key={l.seq} className={`log-line lvl-${l.level.toLowerCase()}`}>
              <span className="log-time">{l.time}</span>
              <span className="log-level">{l.level}</span>
              <span className="log-text">{l.text}</span>
            </div>
          ))
        )}
      </div>
    </section>
  );
}
