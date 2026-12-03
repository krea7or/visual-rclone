import { useEffect, useState } from "react";
import { FolderOpen } from "lucide-react";
import { call, errorText, inTauri } from "../../api/backend";
import type { Settings } from "../../api/types";
import { useApp } from "../../app/store";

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

  useEffect(() => {
    call<Settings>("settings_get").then(setSettings, (e) => toast(errorText(e), "error"));
  }, [toast]);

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
    </section>
  );
}
