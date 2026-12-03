import { useEffect, useMemo, useState } from "react";
import { ChevronLeft, Search } from "lucide-react";
import { errorText } from "../../api/backend";
import {
  continueConfig,
  createRemote,
  defaultString,
  getProviders,
  getRemoteConfig,
  matchesProvider,
  updateRemote,
  type ConfigOut,
  type Provider,
  type ProviderOption,
} from "../../api/rclone";
import { useApp } from "../../app/store";
import { Modal } from "../../components/Modal";
import { OptionField } from "./OptionField";

type Mode = { kind: "create" } | { kind: "edit"; name: string; type: string };

type Step =
  | { kind: "provider" }
  | { kind: "form" }
  | { kind: "question"; out: ConfigOut; answer: string }
  | { kind: "busy"; text: string };

/** "Amazon S3 Compliant Storage Providers including AWS, …" → "Amazon S3 Compliant Storage Providers". */
const shortDescription = (d: string) => d.split(/ including | \(|, /)[0];

const NAME_RE = /^[\w.+@-][\w.+@ -]*$/;

export function RemoteWizard({ mode, onClose }: { mode: Mode; onClose: () => void }) {
  const { remotes, refreshRemotes, toast } = useApp();
  const [providers, setProviders] = useState<Provider[]>([]);
  const [query, setQuery] = useState("");
  const [provider, setProvider] = useState<Provider | null>(null);
  const [name, setName] = useState(mode.kind === "edit" ? mode.name : "");
  const [values, setValues] = useState<Record<string, string>>({});
  const [original, setOriginal] = useState<Record<string, string>>({});
  const [advanced, setAdvanced] = useState(false);
  const [step, setStep] = useState<Step>(mode.kind === "edit" ? { kind: "busy", text: "Cargando…" } : { kind: "provider" });
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    getProviders().then(
      async (list) => {
        setProviders(list);
        if (mode.kind === "edit") {
          const p = list.find((x) => x.Name === mode.type) ?? null;
          setProvider(p);
          try {
            const conf = await getRemoteConfig(mode.name);
            const v: Record<string, string> = {};
            for (const [k, val] of Object.entries(conf)) if (k !== "type") v[k] = String(val);
            // Passwords are write-only in the form.
            for (const o of p?.Options ?? []) if (o.IsPassword) v[o.Name] = "";
            setOriginal(v);
            setValues(v);
            setStep({ kind: "form" });
          } catch (e) {
            setError(errorText(e));
            setStep({ kind: "form" });
          }
        }
      },
      (e) => setError(errorText(e)),
    );
  }, [mode]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return providers;
    return providers.filter((p) => p.Name.toLowerCase().includes(q) || p.Description.toLowerCase().includes(q));
  }, [providers, query]);

  const subProvider = values["provider"] ?? "";
  const visibleOptions = useMemo(() => {
    if (!provider) return [] as ProviderOption[];
    return provider.Options.filter((o) => (o.Hide & 3) !== 3 && (advanced || !o.Advanced) && matchesProvider(o.Provider, subProvider));
  }, [provider, advanced, subProvider]);
  const advancedCount = provider?.Options.filter((o) => o.Advanced && (o.Hide & 3) !== 3 && matchesProvider(o.Provider, subProvider)).length ?? 0;

  const setValue = (k: string, v: string) => setValues((prev) => ({ ...prev, [k]: v }));

  /** Walks rclone's config state machine until it finishes or needs an answer. */
  const handleOut = async (out: ConfigOut) => {
    if (!out.State) {
      await refreshRemotes();
      toast(mode.kind === "create" ? `Remoto «${name}» creado` : `Remoto «${name}» guardado`, "ok");
      onClose();
      return;
    }
    const o = out.Option;
    setStep({ kind: "question", out, answer: o ? (o.ValueStr ?? defaultString(o)) : "" });
  };

  const submitForm = async () => {
    setError(null);
    const n = name.trim();
    if (mode.kind === "create") {
      if (!n) return setError("Escribe un nombre para el remoto.");
      if (!NAME_RE.test(n)) return setError("El nombre solo puede llevar letras, números, espacios y _ - . + @, y no puede empezar por espacio.");
      if (remotes.some((r) => r.name === n)) return setError(`Ya existe un remoto llamado «${n}».`);
    }
    const missing = visibleOptions.filter((o) => o.Required && !defaultString(o) && !values[o.Name] && !(mode.kind === "edit" && o.IsPassword));
    if (missing.length) return setError(`Faltan campos obligatorios: ${missing.map((o) => o.Name).join(", ")}`);

    const params: Record<string, string> = {};
    for (const [k, v] of Object.entries(values)) {
      if (mode.kind === "create" ? v !== "" : v !== (original[k] ?? "") && !(v === "" && provider?.Options.find((o) => o.Name === k)?.IsPassword)) {
        params[k] = v;
      }
    }
    setStep({ kind: "busy", text: mode.kind === "create" ? "Creando el remoto…" : "Guardando…" });
    try {
      const out = mode.kind === "create" ? await createRemote(n, provider!.Name, params) : await updateRemote(n, params);
      await handleOut(out);
    } catch (e) {
      setError(errorText(e));
      setStep({ kind: "form" });
    }
  };

  const answer = async (out: ConfigOut, value: string) => {
    setError(null);
    const isBrowserAuth = out.Option?.Name === "config_is_local" && value === "true";
    setStep({
      kind: "busy",
      text: isBrowserAuth
        ? "Se ha abierto el navegador. Inicia sesión y autoriza a rclone; esta ventana seguirá sola cuando termines."
        : "Enviando respuesta…",
    });
    try {
      await handleOut(await continueConfig(name.trim(), out.State, value));
    } catch (e) {
      setError(errorText(e));
      setStep({ kind: "question", out, answer: value });
    }
  };

  const title = mode.kind === "edit" ? `Editar «${mode.name}»` : provider && step.kind !== "provider" ? `Nuevo remoto: ${shortDescription(provider.Description)}` : "Nuevo remoto";

  let body;
  let footer;
  if (step.kind === "provider") {
    body = (
      <>
        <div className="search">
          <Search size={15} />
          <input autoFocus placeholder="Buscar: drive, s3, sftp, onedrive…" value={query} onChange={(e) => setQuery(e.target.value)} />
        </div>
        {error && <p className="field-error">{error}</p>}
        <ul className="provider-list">
          {filtered.map((p) => (
            <li key={p.Name}>
              <button
                onClick={() => {
                  setProvider(p);
                  setValues({});
                  if (!name) setName(p.Prefix || p.Name);
                  setStep({ kind: "form" });
                }}
              >
                <span>{p.Description}</span>
                <code className="muted">{p.Name}</code>
              </button>
            </li>
          ))}
          {providers.length > 0 && filtered.length === 0 && <li className="muted pad">Ningún tipo coincide con «{query}».</li>}
        </ul>
      </>
    );
  } else if (step.kind === "form") {
    body = (
      <div className="form">
        <label className="field">
          <span className="field-label">Nombre del remoto<span className="req">*</span></span>
          <input value={name} disabled={mode.kind === "edit"} onChange={(e) => setName(e.target.value)} spellCheck={false} autoFocus={mode.kind === "create"} />
          <span className="field-help">Así lo verás en el explorador y en rclone: «{name || "nombre"}:carpeta».</span>
        </label>
        {visibleOptions.map((o) => (
          <OptionField key={o.Name} option={o} value={values[o.Name] ?? ""} onChange={(v) => setValue(o.Name, v)} provider={subProvider} editing={mode.kind === "edit"} />
        ))}
        {advancedCount > 0 && (
          <label className="check">
            <input type="checkbox" checked={advanced} onChange={(e) => setAdvanced(e.target.checked)} />
            <span>Mostrar opciones avanzadas ({advancedCount})</span>
          </label>
        )}
      </div>
    );
    footer = (
      <>
        {mode.kind === "create" && (
          <button className="btn btn-ghost" onClick={() => setStep({ kind: "provider" })}>
            <ChevronLeft size={15} /> Cambiar tipo
          </button>
        )}
        <span className="spacer" />
        {error && <span className="field-error footer-error">{error}</span>}
        <button className="btn" onClick={onClose}>Cancelar</button>
        <button className="btn btn-primary" onClick={submitForm}>
          {mode.kind === "create" ? "Crear remoto" : "Guardar cambios"}
        </button>
      </>
    );
  } else if (step.kind === "question") {
    const o = step.out.Option;
    body = (
      <div className="form">
        <p className="lead">rclone necesita un dato más para terminar de configurar «{name}».</p>
        {step.out.Error && <div className="callout callout-error">{step.out.Error}</div>}
        {o ? (
          <OptionField
            key={step.out.State}
            option={{ ...o, Advanced: false }}
            value={step.answer}
            onChange={(v) => setStep({ ...step, answer: v })}
            provider={subProvider}
          />
        ) : (
          <p className="muted">Pulsa Continuar para seguir.</p>
        )}
        {o?.Name === "config_is_local" && (
          <div className="callout callout-info">
            Deja la casilla marcada para iniciar sesión en el navegador de este equipo: rclone abrirá la página de autorización al pulsar Continuar.
          </div>
        )}
      </div>
    );
    footer = (
      <>
        {error && <span className="field-error footer-error">{error}</span>}
        <span className="spacer" />
        <button className="btn" onClick={onClose}>Terminar más tarde</button>
        <button className="btn btn-primary" onClick={() => answer(step.out, step.answer)}>Continuar</button>
      </>
    );
  } else {
    body = (
      <div className="busy">
        <span className="spinner" aria-hidden="true" />
        <p>{step.text}</p>
      </div>
    );
  }

  return (
    <Modal title={title} onClose={onClose} footer={footer} wide>
      {body}
    </Modal>
  );
}
