import type { LucideIcon } from "lucide-react";
import { useApp, type Page } from "../app/store";

export interface NavItem {
  page: Page;
  label: string;
  icon: LucideIcon;
  badge?: number;
}

export function Sidebar({ items }: { items: NavItem[] }) {
  const { page, go } = useApp();
  return (
    <nav className="sidebar" aria-label="Secciones">
      <div className="brand">
        <svg viewBox="0 0 24 24" width="22" height="22" aria-hidden="true">
          <path d="M4 15a4 4 0 0 1 1.2-7.8A6 6 0 0 1 16.8 6 4.5 4.5 0 0 1 19 14.6" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
          <path d="M8 19h9m0 0-2.5-2.5M17 19l-2.5 2.5" fill="none" stroke="var(--signal)" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <span>Visual Rclone</span>
      </div>
      <ul>
        {items.map(({ page: p, label, icon: Icon, badge }) => (
          <li key={p}>
            <button className={`nav-item${p === page ? " active" : ""}`} onClick={() => go(p)} aria-current={p === page ? "page" : undefined}>
              <Icon size={17} strokeWidth={1.8} />
              <span>{label}</span>
              {badge ? <span className="nav-badge">{badge}</span> : null}
            </button>
          </li>
        ))}
      </ul>
    </nav>
  );
}
