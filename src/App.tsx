import { Gauge, Settings as SettingsIcon } from "lucide-react";
import { AppProvider, useApp, type Page } from "./app/store";
import { Sidebar, type NavItem } from "./components/Sidebar";
import { StatusBar } from "./components/StatusBar";
import { ConfirmDialog, Toasts } from "./components/Overlays";
import { HomePage } from "./features/home/HomePage";
import { SettingsPage } from "./features/settings/SettingsPage";

const NAV: NavItem[] = [
  { page: "home", label: "Resumen", icon: Gauge },
  { page: "settings", label: "Ajustes", icon: SettingsIcon },
];

function CurrentPage({ page }: { page: Page }) {
  switch (page) {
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
