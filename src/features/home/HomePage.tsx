import { useState } from "react";
import { RefreshCw } from "lucide-react";
import { call, errorText } from "../../api/backend";
import { useApp } from "../../app/store";
import { plural } from "../../lib/format";

export function HomePage() {
  const { status, refreshStatus, remotes, go, toast } = useApp();
  const [restarting, setRestarting] = useState(false);

  const restart = async () => {
    setRestarting(true);
    try {
      await call("restart");
      toast("rclone reiniciado", "ok");
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      setRestarting(false);
      refreshStatus();
    }
  };

  if (!status || status.state === "starting") {
    return (
      <section className="page">
        <h1>Resumen</h1>
        <p className="muted">Iniciando rclone…</p>
      </section>
    );
  }

  if (status.state !== "running") {
    return (
      <section className="page">
        <h1>Resumen</h1>
        <div className="callout callout-error">
          <h2>rclone no está en marcha</h2>
          <p>{status.error ?? "El proceso de rclone se detuvo."}</p>
          <div className="row">
            <button className="btn btn-primary" onClick={restart} disabled={restarting}>
              <RefreshCw size={15} /> {restarting ? "Reiniciando…" : "Reintentar"}
            </button>
            <button className="btn" onClick={() => go("settings")}>
              Revisar ajustes
            </button>
          </div>
        </div>
      </section>
    );
  }

  return (
    <section className="page">
      <header className="page-head">
        <h1>Resumen</h1>
        <button className="btn" onClick={restart} disabled={restarting}>
          <RefreshCw size={15} /> {restarting ? "Reiniciando…" : "Reiniciar rclone"}
        </button>
      </header>

      <dl className="facts">
        <div>
          <dt>Versión</dt>
          <dd>{status.version}</dd>
        </div>
        <div>
          <dt>Ejecutable</dt>
          <dd className="mono">{status.binary}</dd>
        </div>
        <div>
          <dt>Archivo de configuración</dt>
          <dd className="mono">{status.configPath ?? "—"}</dd>
        </div>
      </dl>

      <h2 className="section-title">{plural(remotes.length, "remoto configurado", "remotos configurados")}</h2>
      {remotes.length === 0 ? (
        <div className="empty">
          <p>Todavía no hay remotos. Un remoto es una conexión a un almacenamiento: Google Drive, S3, SFTP, OneDrive…</p>
          <button className="btn btn-primary" onClick={() => go("remotes")}>
            Añadir un remoto
          </button>
        </div>
      ) : (
        <ul className="remote-chips">
          {remotes.map((r) => (
            <li key={r.name}>
              <span className="remote-name">{r.name}</span>
              <span className="muted">{r.provider ? `${r.type} · ${r.provider}` : r.type}</span>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
