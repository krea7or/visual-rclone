import { useEffect, useState } from "react";
import { FolderOpen } from "lucide-react";
import { call, errorText, inTauri } from "../../api/backend";
import type { ExistingPolicy, Settings } from "../../api/types";
import { useApp } from "../../app/store";
import { AskWhenEditor, EXISTING_INFO } from "../tasks/TaskEditor";

async function pickFile(title: string): Promise<string | null> {
  if (!inTauri) return null;
  const { open } = await import("@tauri-apps/plugin-dialog");
  const r = await open({ title, multiple: false, directory: false });
  return typeof r === "string" ? r : null;
}

export function SettingsPage() {
  const { toast, refreshStatus, refreshRemotes, status } = useApp();
  const [settings, setSettings] = useState<Settings | null>(null);
  const [saving, setSaving] = useState(false);
  const [autostart, setAutostart] = useState<boolean | null>(null);

  useEffect(() => {
    call<Settings>("settings_get").then(setSettings, (e) => toast(errorText(e), "error"));
    call<boolean>("autostart_get").then(setAutostart, () => setAutostart(null));
  }, [toast]);

  const toggleAutostart = async (enabled: boolean) => {
    try {
      setAutostart(await call<boolean>("autostart_set", { enabled }));
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  /** App preferences apply at once; they don't need an rclone restart. */
  const setPref = async <K extends "closeToTray" | "notifyOnFinish" | "explorerOnExisting" | "explorerAskWhen">(k: K, v: Settings[K]) => {
    if (!settings) return;
    const next = { ...settings, [k]: v };
    setSettings(next);
    try {
      await call("settings_set", { settings: next });
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  if (!settings) return <section className="page"><h1>Ajustes</h1></section>;

  const set = <K extends keyof Settings>(k: K, v: Settings[K]) => setSettings({ ...settings, [k]: v });

  const save = async () => {
    setSaving(true);
    try {
      await call("settings_set", { settings });
      await call("restart");
      toast("Ajustes guardados y rclone reiniciado", "ok");
      refreshRemotes();
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      setSaving(false);
      refreshStatus();
    }
  };

  return (
    <section className="page page-narrow">
      <h1>Ajustes</h1>

      <fieldset className="form">
        <legend>rclone</legend>
        <label className="field">
          <span className="field-label">Ejecutable de rclone</span>
          <div className="input-group">
            <input
              value={settings.rclonePath}
              placeholder={status?.binary ? `Automático: ${status.binary}` : "Automático"}
              onChange={(e) => set("rclonePath", e.target.value)}
              spellCheck={false}
            />
            {inTauri && (
              <button className="btn" type="button" onClick={async () => { const p = await pickFile("Elegir el ejecutable de rclone"); if (p) set("rclonePath", p); }}>
                <FolderOpen size={15} /> Elegir
              </button>
            )}
          </div>
          <span className="field-help">Vacío: usa el rclone incluido con la app o el que esté instalado en el sistema.</span>
        </label>

        <label className="field">
          <span className="field-label">Archivo de configuración (rclone.conf)</span>
          <div className="input-group">
            <input
              value={settings.configPath}
              placeholder={status?.configPath ? `Automático: ${status.configPath}` : "Automático"}
              onChange={(e) => set("configPath", e.target.value)}
              spellCheck={false}
            />
            {inTauri && (
              <button className="btn" type="button" onClick={async () => { const p = await pickFile("Elegir rclone.conf"); if (p) set("configPath", p); }}>
                <FolderOpen size={15} /> Elegir
              </button>
            )}
          </div>
          <span className="field-help">Vacío: usa el mismo archivo que rclone en la terminal, así compartes los remotos.</span>
        </label>

        <label className="field">
          <span className="field-label">Flags globales adicionales</span>
          <input
            value={settings.extraFlags}
            placeholder="--transfers 8 --fast-list"
            onChange={(e) => set("extraFlags", e.target.value)}
            spellCheck={false}
          />
          <span className="field-help">Se añaden al arrancar rclone, separados por espacios. Sin comillas.</span>
        </label>
      </fieldset>

      <div className="row">
        <button className="btn btn-primary" onClick={save} disabled={saving}>
          {saving ? "Guardando…" : "Guardar y reiniciar rclone"}
        </button>
      </div>

      <fieldset className="form section-gap">
        <legend>Explorador</legend>
        <div className="field">
          <span className="field-label">Si un archivo ya existe en el destino</span>
          <div className="segmented">
            {(Object.keys(EXISTING_INFO) as ExistingPolicy[]).map((p) => (
              <button key={p} type="button" className={settings.explorerOnExisting === p ? "on" : ""} aria-pressed={settings.explorerOnExisting === p} onClick={() => setPref("explorerOnExisting", p)}>
                {EXISTING_INFO[p].label}
              </button>
            ))}
          </div>
          <span className="field-help">
            {EXISTING_INFO[settings.explorerOnExisting]?.help} Se aplica al copiar y mover con los botones o arrastrando.
            {settings.explorerOnExisting === "ask" && " Para los archivos que arrastras se pregunta antes de empezar; para lo que hay dentro de las carpetas, en la ventana de conflictos."}
            {settings.explorerOnExisting !== "overwrite" && " Al mover, lo que no se copia se queda en el origen."}
          </span>
        </div>
        {settings.explorerOnExisting === "ask" && (
          <AskWhenEditor value={settings.explorerAskWhen || "end"} onChange={(w) => setPref("explorerAskWhen", w)} />
        )}
      </fieldset>

      <fieldset className="form section-gap">
        <legend>Aplicación</legend>
        <label className="check">
          <input type="checkbox" checked={settings.closeToTray} onChange={(e) => setPref("closeToTray", e.target.checked)} />
          <span>
            Seguir en la barra de menús o la bandeja al cerrar la ventana
            <span className="field-help block">Necesario para que las tareas programadas y los montajes sigan funcionando.</span>
          </span>
        </label>
        <label className="check">
          <input type="checkbox" checked={settings.notifyOnFinish} onChange={(e) => setPref("notifyOnFinish", e.target.checked)} />
          <span>
            Avisar cuando termine una transferencia
            <span className="field-help block">Siempre para las tareas programadas; para el resto, solo si la ventana no está delante.</span>
          </span>
        </label>
        {autostart !== null && (
          <label className="check">
            <input type="checkbox" checked={autostart} onChange={(e) => toggleAutostart(e.target.checked)} />
            <span>
              Abrir al iniciar sesión
              <span className="field-help block">Arranca en segundo plano, sin abrir la ventana.</span>
            </span>
          </label>
        )}
      </fieldset>
    </section>
  );
}
