import { Cloud, Columns2, Gauge, Settings as SettingsIcon } from "lucide-react";
import { AppProvider, useApp, type Page } from "./app/store";
import { Sidebar, type NavItem } from "./components/Sidebar";
import { StatusBar } from "./components/StatusBar";
import { ConfirmDialog, Toasts } from "./components/Overlays";
import { ExplorerPage } from "./features/explorer/ExplorerPage";
import { HomePage } from "./features/home/HomePage";
import { RemotesPage } from "./features/remotes/RemotesPage";
import { SettingsPage } from "./features/settings/SettingsPage";

const NAV: NavItem[] = [
  { page: "home", label: "Resumen", icon: Gauge },
  { page: "explorer", label: "Explorador", icon: Columns2 },
  { page: "remotes", label: "Remotos", icon: Cloud },
  { page: "settings", label: "Ajustes", icon: SettingsIcon },
];

function CurrentPage({ page }: { page: Page }) {
  switch (page) {
    case "explorer":
      return <ExplorerPage />;
    case "remotes":
      return <RemotesPage />;
    case "settings":
      return <SettingsPage />;
    default:
      return <HomePage />;
  }
}

function Shell() {
  const { page } = useApp();
  return (
    <div className="shell">
      <Sidebar items={NAV} />
      <main className="content">
        <CurrentPage page={page} />
      </main>
      <StatusBar>
        <span className="muted">Sin transferencias</span>
      </StatusBar>
      <Toasts />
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
