import { createContext, useCallback, useContext, useMemo, useRef, useState, type ReactNode } from "react";
import { call, errorText } from "../api/backend";
import type { DaemonStatus, JobRecord, JobsSummary, RemoteSummary } from "../api/types";
import { usePoll } from "../hooks/usePoll";

export type Page = "home" | "explorer" | "remotes" | "tasks" | "transfers" | "mounts" | "logs" | "settings";

export type ToastKind = "info" | "ok" | "error";
export interface Toast {
  id: number;
  kind: ToastKind;
  text: string;
}

export interface ConfirmOptions {
  title: string;
  body?: ReactNode;
  confirmLabel: string;
  danger?: boolean;
}

interface PendingConfirm extends ConfirmOptions {
  resolve: (ok: boolean) => void;
}

interface AppContextValue {
  status: DaemonStatus | null;
  refreshStatus: () => Promise<void>;
  remotes: RemoteSummary[];
  refreshRemotes: () => Promise<void>;
  page: Page;
  go: (page: Page) => void;
  toasts: Toast[];
  toast: (text: string, kind?: ToastKind) => void;
  dismissToast: (id: number) => void;
  jobs: JobRecord[];
  summary: JobsSummary | null;
  refreshJobs: () => Promise<void>;
  confirm: (opts: ConfirmOptions) => Promise<boolean>;
  pendingConfirm: PendingConfirm | null;
  closeConfirm: (ok: boolean) => void;
  /** Job whose conflicts window is open. */
  conflictsUid: string | null;
  openConflicts: (uid: string | null) => void;
  /** Job whose files-with-errors window is open. */
  issuesUid: string | null;
  openIssues: (uid: string | null) => void;
}

const AppContext = createContext<AppContextValue | null>(null);

export function AppProvider({ children }: { children: ReactNode }) {
  const [status, setStatus] = useState<DaemonStatus | null>(null);
  const [remotes, setRemotes] = useState<RemoteSummary[]>([]);
  const [page, setPage] = useState<Page>("home");
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [pendingConfirm, setPendingConfirm] = useState<PendingConfirm | null>(null);
  const [jobs, setJobs] = useState<JobRecord[]>([]);
  const [summary, setSummary] = useState<JobsSummary | null>(null);
  const [conflictsUid, setConflictsUid] = useState<string | null>(null);
  const [issuesUid, setIssuesUid] = useState<string | null>(null);
  const toastId = useRef(0);
  const lastState = useRef<string | null>(null);
  const jobsKey = useRef("");

  const toast = useCallback((text: string, kind: ToastKind = "info") => {
    const id = ++toastId.current;
    setToasts((t) => [...t.slice(-3), { id, kind, text }]);
    window.setTimeout(() => setToasts((t) => t.filter((x) => x.id !== id)), kind === "error" ? 8000 : 4000);
  }, []);

  const dismissToast = useCallback((id: number) => setToasts((t) => t.filter((x) => x.id !== id)), []);

  const refreshRemotes = useCallback(async () => {
    try {
      setRemotes(await call<RemoteSummary[]>("remotes"));
    } catch {
      setRemotes([]);
    }
  }, []);

  const refreshStatus = useCallback(async () => {
    try {
      const s = await call<DaemonStatus>("status");
      setStatus(s);
      if (s.state === "running" && lastState.current !== "running") refreshRemotes();
      lastState.current = s.state;
    } catch (e) {
      setStatus({ state: "error", binary: null, version: null, configPath: null, error: errorText(e) });
      lastState.current = "error";
    }
  }, [refreshRemotes]);

  usePoll(refreshStatus, 2000);

  const refreshJobs = useCallback(async () => {
    try {
      const r = await call<{ jobs: JobRecord[]; summary: JobsSummary }>("jobs_list");
      // Skip re-rendering the whole app when nothing changed.
      const key = JSON.stringify(r);
      if (key === jobsKey.current) return;
      jobsKey.current = key;
      setJobs(r.jobs);
      setSummary(r.summary);
    } catch {
      /* backend not ready yet */
    }
  }, []);
  usePoll(refreshJobs, summary?.running ? 1000 : 2500);

  const confirm = useCallback(
    (opts: ConfirmOptions) => new Promise<boolean>((resolve) => setPendingConfirm({ ...opts, resolve })),
    [],
  );
  const closeConfirm = useCallback(
    (ok: boolean) => {
      pendingConfirm?.resolve(ok);
      setPendingConfirm(null);
    },
    [pendingConfirm],
  );

  const value = useMemo<AppContextValue>(
    () => ({
      status,
      refreshStatus,
      remotes,
      refreshRemotes,
      page,
      go: setPage,
      toasts,
      toast,
      dismissToast,
      jobs,
      summary,
      refreshJobs,
      confirm,
      pendingConfirm,
      closeConfirm,
      conflictsUid,
      openConflicts: setConflictsUid,
      issuesUid,
      openIssues: setIssuesUid,
    }),
    [status, refreshStatus, remotes, refreshRemotes, page, toasts, toast, dismissToast, jobs, summary, refreshJobs, confirm, pendingConfirm, closeConfirm, conflictsUid, issuesUid],
  );

  return <AppContext.Provider value={value}>{children}</AppContext.Provider>;
}

export function useApp(): AppContextValue {
  const ctx = useContext(AppContext);
  if (!ctx) throw new Error("useApp fuera de AppProvider");
  return ctx;
}
