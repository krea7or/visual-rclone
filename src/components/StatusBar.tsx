import type { ReactNode } from "react";
import { useApp } from "../app/store";

const STATE_LABEL = {
  running: "rclone en marcha",
  starting: "Iniciando rclone…",
  stopped: "rclone detenido",
  error: "rclone con error",
} as const;

/** Bottom strip. Shows daemon health on the left; `children` fill the transfer area. */
export function StatusBar({ children, active }: { children?: ReactNode; active?: boolean }) {
  const { status, go } = useApp();
  const state = status?.state ?? "starting";
  return (
    <footer className={`statusbar${active ? " is-moving" : ""}`}>
      <button className="status-daemon" onClick={() => go(state === "running" ? "home" : "settings")}>
        <span className={`dot dot-${state}`} aria-hidden="true" />
        <span>{STATE_LABEL[state]}</span>
        {status?.version && <span className="muted">{status.version}</span>}
      </button>
      <div className="status-flow">{children}</div>
    </footer>
  );
}
