import { useState } from "react";
import { defaultString, matchesProvider, type ProviderOption } from "../../api/rclone";

interface Props {
  option: ProviderOption;
  value: string;
  onChange: (v: string) => void;
  /** Selected S3-style provider, used to filter examples. */
  provider?: string;
  /** In edit mode, passwords are write-only: empty means "keep the current one". */
  editing?: boolean;
}

function humanize(name: string): string {
  const s = name.replace(/_/g, " ");
  return s.charAt(0).toUpperCase() + s.slice(1);
}

/** First paragraph of rclone's help text, the rest behind a toggle. */
function Help({ text }: { text: string }) {
  const [open, setOpen] = useState(false);
  const trimmed = text.trim();
  if (!trimmed) return null;
  const [first, ...rest] = trimmed.split(/\n\s*\n/);
  return (
    <span className="field-help">
      {first}
      {rest.length > 0 && (
        <>
          {open && <>{"\n\n" + rest.join("\n\n")}</>}{" "}
          <button type="button" className="link-btn" onClick={() => setOpen(!open)}>
            {open ? "Menos" : "Más"}
          </button>
        </>
      )}
    </span>
  );
}

export function OptionField({ option: o, value, onChange, provider = "", editing }: Props) {
  const id = `opt-${o.Name}`;
  const def = defaultString(o);
  const examples = (o.Examples ?? []).filter((e) => matchesProvider(e.Provider, provider));
  const [custom, setCustom] = useState(() => examples.length > 0 && value !== "" && !examples.some((e) => e.Value === value));

  const label = (
    <span className="field-label">
      {humanize(o.Name)}
      {o.Required && <span className="req" aria-label="obligatorio">*</span>}
    </span>
  );

  if (o.Type === "bool") {
    const checked = value === "" ? def === "true" : value === "true";
    return (
      <div className="field">
        <label className="check" htmlFor={id}>
          <input id={id} type="checkbox" checked={checked} onChange={(e) => onChange(e.target.checked ? "true" : "false")} />
          {label}
        </label>
        <Help text={o.Help} />
      </div>
    );
  }

  let control;
  if (examples.length > 0 && !custom) {
    control = (
      <select
        id={id}
        value={value}
        onChange={(e) => {
          if (e.target.value === "__custom__") {
            setCustom(true);
            onChange("");
          } else onChange(e.target.value);
        }}
      >
        <option value="">{def ? `Predeterminado (${def})` : "Sin especificar"}</option>
        {examples.map((e) => (
          <option key={e.Value} value={e.Value}>
            {e.Value ? `${e.Value} — ${e.Help.split("\n")[0]}` : e.Help.split("\n")[0]}
          </option>
        ))}
        {!o.Exclusive && <option value="__custom__">Otro valor…</option>}
      </select>
    );
  } else {
    control = (
      <div className="input-group">
        <input
          id={id}
          type={o.IsPassword ? "password" : "text"}
          value={value}
          placeholder={o.IsPassword && editing ? "Sin cambios" : def ? `Predeterminado: ${def}` : ""}
          autoComplete="off"
          spellCheck={false}
          onChange={(e) => onChange(e.target.value)}
        />
        {custom && (
          <button type="button" className="btn" onClick={() => { setCustom(false); onChange(""); }}>
            Ver opciones
          </button>
        )}
      </div>
    );
  }

  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      {control}
      <Help text={o.Help} />
    </div>
  );
}
