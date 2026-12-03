import type { Location } from "../../api/rclone";

export type Side = "left" | "right";

const key = (side: Side) => `explorer.${side}`;

export function savedLocation(side: Side): Location | null {
  try {
    const raw = localStorage.getItem(key(side));
    if (!raw) return null;
    const v = JSON.parse(raw) as Location;
    return typeof v.fs === "string" && typeof v.path === "string" ? v : null;
  } catch {
    return null;
  }
}

export function saveLocation(side: Side, loc: Location) {
  localStorage.setItem(key(side), JSON.stringify(loc));
}

/** Makes the explorer open `loc` in the right pane next time it mounts. */
export function openInExplorer(loc: Location) {
  saveLocation("right", loc);
}
