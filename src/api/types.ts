export type DaemonState = "stopped" | "starting" | "running" | "error";

export interface DaemonStatus {
  state: DaemonState;
  binary: string | null;
  version: string | null;
  configPath: string | null;
  error: string | null;
}

export interface Settings {
  rclonePath: string;
  configPath: string;
  extraFlags: string;
  closeToTray: boolean;
  notifyOnFinish: boolean;
}

export interface LogLine {
  seq: number;
  time: string;
  level: string;
  text: string;
}

export interface LocalRoot {
  label: string;
  path: string;
}

export interface RemoteSummary {
  name: string;
  type: string;
  provider: string | null;
}
