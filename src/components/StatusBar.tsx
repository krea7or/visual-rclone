import { useApp } from "../app/store";
import { formatBytes, formatDuration, formatSpeed, plural } from "../lib/format";

const STATE_LABEL = {
  running: "rclone en marcha",
  starting: "Iniciando rclone…",
  stopped: "rclone detenido",
  error: "rclone con error",
} as const;

/** Bottom strip: daemon health on the left, live transfer flow on the right. */
export function StatusBar() {
  const { status, go, summary } = useApp();
  const state = status?.state ?? "starting";
  const moving = (summary?.running ?? 0) > 0;
  return (
    <footer className={`statusbar${moving ? " is-moving" : ""}`}>
      <button className="status-daemon" onClick={() => go(state === "running" ? "home" : "settings")}>
        <span className={`dot dot-${state}`} aria-hidden="true" />
        <span>{STATE_LABEL[state]}</span>
        {status?.version && <span className="muted">{status.version}</span>}
      </button>
      <div className="status-flow">
        {moving && summary ? (
          <button onClick={() => go("transfers")} title="Ver transferencias">
            <span>{plural(summary.running, "trabajo", "trabajos")}</span>
            <span className="num">
              {formatBytes(summary.bytes)}
              {summary.totalBytes > 0 && ` de ${formatBytes(summary.totalBytes)}`}
            </span>
            {summary.eta != null && <span className="muted num">quedan {formatDuration(summary.eta)}</span>}
            <span className="flow-speed num">{formatSpeed(summary.speed)}</span>
          </button>
        ) : (
          <span className="muted">Sin transferencias</span>
        )}
      </div>
    </footer>
  );
}
