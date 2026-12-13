import { ArrowLeftRight, Cloud, Columns2, Gauge, HardDrive, ListChecks, ScrollText, Settings as SettingsIcon } from "lucide-react";
import { AppProvider, useApp, type Page } from "./app/store";
import { Sidebar, type NavItem } from "./components/Sidebar";
import { StatusBar } from "./components/StatusBar";
import { ConfirmDialog, Toasts } from "./components/Overlays";
import { ConflictsHost } from "./features/transfers/ConflictsDialog";
import { IssuesHost } from "./features/transfers/IssuesDialog";
import { ExplorerPage } from "./features/explorer/ExplorerPage";
import { HomePage } from "./features/home/HomePage";
import { LogsPage } from "./features/logs/LogsPage";
import { MountsPage } from "./features/mounts/MountsPage";
import { RemotesPage } from "./features/remotes/RemotesPage";
import { TasksPage } from "./features/tasks/TasksPage";
import { TransfersPage } from "./features/transfers/TransfersPage";
import { SettingsPage } from "./features/settings/SettingsPage";

function useNav(): NavItem[] {
  const { summary } = useApp();
  return [
    { page: "home", label: "Resumen", icon: Gauge },
    { page: "explorer", label: "Explorador", icon: Columns2 },
    { page: "tasks", label: "Tareas", icon: ListChecks },
    { page: "transfers", label: "Transferencias", icon: ArrowLeftRight, badge: summary?.running },
    { page: "mounts", label: "Montajes", icon: HardDrive },
    { page: "remotes", label: "Remotos", icon: Cloud },
    { page: "logs", label: "Registro", icon: ScrollText },
    { page: "settings", label: "Ajustes", icon: SettingsIcon },
  ];
}

function CurrentPage({ page }: { page: Page }) {
  switch (page) {
    case "explorer":
      return <ExplorerPage />;
    case "remotes":
      return <RemotesPage />;
    case "tasks":
      return <TasksPage />;
    case "transfers":
      return <TransfersPage />;
    case "mounts":
      return <MountsPage />;
    case "logs":
      return <LogsPage />;
    case "settings":
      return <SettingsPage />;
    default:
      return <HomePage />;
  }
}

function Shell() {
  const { page } = useApp();
  const nav = useNav();
  return (
    <div className="shell">
      <Sidebar items={nav} />
      <main className="content">
        <CurrentPage page={page} />
      </main>
      <StatusBar />
      <Toasts />
      <ConflictsHost />
      <IssuesHost />
      <ConfirmDialog />
    </div>
  );
}

export default function App() {
  return (
    <AppProvider>
      <Shell />
    </AppProvider>
  );
}
