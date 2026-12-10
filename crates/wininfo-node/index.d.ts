export interface Window {
  title: string;
  appId: string;
  pid?: number;
  backend: string;
  active: boolean;
}

export interface Process {
  pid: number;
  name: string;
  command: string[];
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
