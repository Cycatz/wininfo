export interface Geometry {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface Window {
  id?: string;
  title: string;
  appId: string;
  appName?: string;
  pid?: number;
  backend: string;
  active: boolean;
  geometry?: Geometry;
  workspace?: string;
  monitor?: string;
  fullscreen: boolean;
  maximized: boolean;
  minimized: boolean;
}

export interface Process {
  pid: number;
  name: string;
  command: string[];
  exe?: string;
  cwd?: string;
}

export class Watcher {
  stop(): void;
}

export class Wininfo {
  constructor(backends?: string[] | null);
  active(): Window | null;
  list(): Window[] | null;
  backends(): string[];
  watch(callback: (win: Window) => void, intervalMs?: number | null): Watcher;
}

export function active(): Window | null;
export function foreground(pid: number): Process | null;
export function process(pid: number): Process | null;
