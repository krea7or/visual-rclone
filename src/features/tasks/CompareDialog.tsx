import { useEffect, useRef, useState } from "react";
import { FileText } from "lucide-react";
import { call, errorText, inTauri } from "../../api/backend";
import { fullPath } from "../../api/rclone";
import type { CompareList, CompareResult, Task } from "../../api/types";
import { Modal } from "../../components/Modal";
import { plural } from "../../lib/format";

type Tab = "missingOnDst" | "differ" | "missingOnSrc" | "failed";

const TAB_LABELS: Record<Tab, string> = {
  missingOnDst: "Faltan en el destino",
  differ: "Distintos",
  missingOnSrc: "Solo en el destino",
  failed: "No comprobados",
};

function ItemList({ list }: { list: CompareList }) {
  return (
    <>
      <ul className="preview-list">
        {list.items.map((i) => (
          <li key={i.path}>
            <span className="mono ellipsis">{i.path}</span>
            <span className="muted small">{i.reason ?? ""}</span>
          </li>
        ))}
      </ul>
      {list.count > list.items.length && <p className="muted small pad">Se muestran {list.items.length} de {list.count}.</p>}
    </>
  );
}

function tabsOf(r: CompareResult): Tab[] {
  const tabs: Tab[] = ["missingOnDst", "differ", "missingOnSrc", "failed"];
  return tabs.filter((t) => r[t].count > 0 && !(t === "missingOnSrc" && r.oneWay));
}

function Result({ result, src, dst }: { result: CompareResult; src: string; dst: string }) {
  const tabs = tabsOf(result);
  const [tab, setTab] = useState<Tab | undefined>(tabs[0]);
  const problems = tabs.reduce((n, t) => n + result[t].count, 0);
  const clean = problems === 0 && result.errors.length === 0;

  return (
    <div className="compare-result">
      {clean && result.matchCount === 0 && (
        <div className="callout callout-info">{result.oneWay ? "El origen no tiene archivos." : "No hay archivos en ninguna de las dos carpetas."}</div>
      )}
      {clean && result.matchCount > 0 && (
        <div className="callout callout-ok">
          <strong>{result.oneWay ? "Todo lo del origen ya está en el destino." : "Las dos carpetas tienen los mismos archivos."}</strong>
          <div className="muted small">
            {plural(result.matchCount, "archivo comprobado", "archivos comprobados")}: iguales en <span className="mono">{src}</span> y <span className="mono">{dst}</span>.
          </div>
        </div>
      )}
      {problems > 0 && (
        <div className="preview-summary">
          <strong>{result.oneWay ? "No todo lo del origen está en el destino." : "Las carpetas no son iguales."}</strong>
          {result.missingOnDst.count > 0 && (
            <div className="text-danger"><strong className="num">{plural(result.missingOnDst.count, "archivo falta", "archivos faltan")}</strong> en el destino</div>
          )}
          {result.differ.count > 0 && (
            <div className="text-warn"><strong className="num">{plural(result.differ.count, "archivo es distinto", "archivos son distintos")}</strong> en cada lado</div>
          )}
          {!result.oneWay && result.missingOnSrc.count > 0 && (
            <div><strong className="num">{plural(result.missingOnSrc.count, "archivo está", "archivos están")}</strong> solo en el destino</div>
          )}
          {result.failed.count > 0 && (
            <div className="text-danger"><strong className="num">{plural(result.failed.count, "archivo no se pudo", "archivos no se pudieron")}</strong> comprobar</div>
          )}
          <div className="muted">{plural(result.matchCount, "archivo es igual", "archivos son iguales")}</div>
        </div>
      )}
      {result.sizeOnly && (
        <div className="callout callout-warn">
          Estas dos ubicaciones no tienen ninguna suma de comprobación en común, así que solo se compararon los tamaños. Dos archivos con el mismo tamaño pero distinto contenido aparecerían como iguales.
        </div>
      )}
      {result.errors.length > 0 && (
        <div className="callout callout-error">
          {result.errors.map((e, k) => <div key={k}>{e}</div>)}
        </div>
      )}
      {tab && (
        <div>
          <div className="tabs" role="tablist">
            {tabs.map((t) => (
              <button key={t} role="tab" aria-selected={tab === t} className={tab === t ? "on" : ""} onClick={() => setTab(t)}>
                {TAB_LABELS[t]} <span className="num muted">{result[t].count}</span>
              </button>
            ))}
          </div>
          <ItemList list={result[tab]} />
        </div>
      )}
    </div>
  );
}

interface Props {
  task: Task;
  onClose: () => void;
  /** Called when the comparison ends, so the task list can show the new last run. */
  onDone?: () => void;
}

/** Runs a compare task and shows what it found. The run is also written to the task's log. */
export function CompareDialog({ task, onClose, onDone }: Props) {
  const [result, setResult] = useState<CompareResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const done = useRef(onDone);
  done.current = onDone;

  useEffect(() => {
    let live = true;
    const token = Math.random().toString(36).slice(2);
    call<CompareResult>("task_compare", { id: task.id, token })
      .then((r) => live && setResult(r))
      .catch((e) => live && setError(errorText(e)))
      .finally(() => live && done.current?.());
    return () => {
      live = false;
      call("compare_cancel", { token }).catch(() => {});
    };
  }, [task.id]);

  const src = fullPath(task.src.fs, task.src.path);
  const dst = fullPath(task.dst.fs, task.dst.path);

  return (
    <Modal
      title={`Comparar: ${task.name}`}
      onClose={onClose}
      wide
      footer={
        <>
          {task.logPath && inTauri && (
            <button className="btn btn-ghost" onClick={() => call("open_path", { path: task.logPath }).catch(() => {})}>
              <FileText size={14} /> Abrir registro
            </button>
          )}
          <span className="spacer" />
          <button className="btn" onClick={onClose}>{result || error ? "Cerrar" : "Cancelar"}</button>
        </>
      }
    >
      <p className="muted small compare-paths">
        <span className="mono">{src}</span> ⟶ <span className="mono">{dst}</span>
        {" · "}
        {task.oneWay ? "solo en un sentido" : "en los dos sentidos"}
      </p>
      {!result && !error && (
        <div className="busy">
          <span className="spinner" aria-hidden="true" />
          <p>Comparando sin cambiar nada (rclone check)… En carpetas grandes o remotas puede tardar un rato.</p>
        </div>
      )}
      {error && <div className="callout callout-error">{error}</div>}
      {result && <Result result={result} src={src} dst={dst} />}
    </Modal>
  );
}
