"use strict";
// Runs the KWin scripts that kwin_dbus.rs generates against a fake KWin,
// in Node. The Rust test defines SCRIPT_LIVE, SCRIPT_ONCE, PLUGIN, and
// UNANSWERED above this file. Exits 1 if any check fails.

function Signal() {
  const handlers = [];
  return {
    connect(f) { handlers.push(f); },
    emit(...args) { handlers.slice().forEach((f) => f(...args)); },
    count() { return handlers.length; },
  };
}

const WINDOW_SIGNALS = [
  "captionChanged", "desktopsChanged", "outputChanged", "fullScreenChanged",
  "minimizedChanged", "maximizedChanged", "frameGeometryChanged",
  "interactiveMoveResizeFinished",
];

function makeWindow(id, caption) {
  const w = {
    internalId: id, caption, resourceClass: "app." + id, desktopFileName: "", pid: 100,
    frameGeometry: { x: 0, y: 0, width: 800, height: 600 },
    fullScreen: false, maximized: false, minimized: false, move: false, resize: false,
    desktops: [{ name: "Desktop 1" }], output: { name: "HDMI-A-1" },
  };
  for (const name of WINDOW_SIGNALS) w[name] = Signal();
  return w;
}

// A Plasma 6 workspace, and a callDBus that records every call. With
// answer off, our process "is gone": report callbacks never run.
function makeKWin(windows) {
  const k = {
    ws: {
      list: windows.slice(), activeWindow: windows[0],
      windowList() { return this.list; },
      windowAdded: Signal(), windowRemoved: Signal(), windowActivated: Signal(),
    },
    calls: [],
    answer: true,
  };
  k.callDBus = (service, path, iface, method, ...rest) => {
    const cb = typeof rest[rest.length - 1] === "function" ? rest.pop() : null;
    k.calls.push({ service, path, iface, method, args: rest, cb });
    if (cb && k.answer) cb();
  };
  k.reports = () => k.calls.filter((c) => c.method === "Report").map((c) => JSON.parse(c.args[0]));
  k.last = () => { const r = k.reports(); return r[r.length - 1]; };
  return k;
}

function run(script, k) {
  new Function("workspace", "callDBus", script)(k.ws, k.callDBus);
}

let failed = 0;
function check(name, ok, detail) {
  if (ok) {
    console.log("ok   " + name);
  } else {
    failed++;
    console.log("FAIL " + name + (detail === undefined ? "" : ": " + JSON.stringify(detail)));
  }
}

// -- one-shot script ---------------------------------------------------
{
  const a = makeWindow("a", "Alpha"), b = makeWindow("b", "Beta");
  const k = makeKWin([a, b]);
  run(SCRIPT_ONCE, k);
  const r = k.reports();
  check("once: one report", r.length === 1, r.length);
  check("once: both windows, the first active", r[0].length === 2 && r[0][0].active && !r[0][1].active, r[0]);
  const w = r[0][0];
  check("once: every field", w.id === "a" && w.title === "Alpha" && w.app_id === "app.a" && w.wm_class === "app.a" && w.pid === 100 &&
    w.x === 0 && w.width === 800 && w.workspace === "Desktop 1" && w.monitor === "HDMI-A-1" &&
    w.fullscreen === false && w.maximized === false && w.minimized === false, w);
  a.desktopFileName = "org.example.a";
  a.resourceClass = "AppA";
  run(SCRIPT_ONCE, k);
  const w2 = k.last()[0];
  check("once: desktopFileName vs resourceClass", w2.app_id === "org.example.a" && w2.wm_class === "AppA", w2);
  a.desktopFileName = "";
  a.resourceClass = "app.a";
  check("once: no answer callback", k.calls[0].cb === null);
  check("once: attaches no handlers", a.captionChanged.count() === 0 && k.ws.windowActivated.count() === 0);
}

// -- live script: what it reports --------------------------------------
{
  const a = makeWindow("a", "Alpha"), b = makeWindow("b", "Beta");
  const k = makeKWin([a, b]);
  run(SCRIPT_LIVE, k);
  check("live: reports at once", k.reports().length === 1);

  a.caption = "Alpha 2";
  a.captionChanged.emit();
  check("live: title change", k.reports().length === 2 && k.last()[0].title === "Alpha 2");

  k.ws.activeWindow = b;
  k.ws.windowActivated.emit(b);
  check("live: focus change", k.last()[1].active && !k.last()[0].active, k.last());

  const c = makeWindow("c", "Gamma");
  k.ws.list.push(c);
  k.ws.windowAdded.emit(c);
  check("live: new window", k.last().length === 3);
  c.caption = "Gamma 2";
  c.captionChanged.emit();
  check("live: new window is tracked", k.last()[2].title === "Gamma 2");

  // KWin still lists a window while it announces its removal.
  k.ws.windowRemoved.emit(a);
  check("live: removed window left out", k.last().every((w) => w.id !== "a"), k.last());

  b.minimized = true;
  b.minimizedChanged.emit();
  check("live: state change", k.last().find((w) => w.id === "b").minimized === true);
}

// -- live script: geometry ---------------------------------------------
{
  const a = makeWindow("a", "Alpha"), b = makeWindow("b", "Beta");
  const k = makeKWin([a, b]);
  run(SCRIPT_LIVE, k);
  const n = k.reports().length;

  b.frameGeometryChanged.emit();
  check("geometry: inactive window ignored", k.reports().length === n);

  a.move = true;
  for (let i = 0; i < 60; i++) {
    a.frameGeometry = { x: i, y: 0, width: 800, height: 600 };
    a.frameGeometryChanged.emit();
  }
  check("geometry: nothing during a drag", k.reports().length === n, k.reports().length - n);

  a.move = false;
  a.interactiveMoveResizeFinished.emit();
  check("geometry: one report when the drag ends", k.reports().length === n + 1 && k.last()[0].x === 59);

  a.frameGeometry = { x: 5, y: 5, width: 400, height: 300 };
  a.frameGeometryChanged.emit();
  check("geometry: active window change not by hand", k.reports().length === n + 2 && k.last()[0].width === 400);
}

// -- live script: unloads itself when nobody answers --------------------
{
  const a = makeWindow("a", "Alpha");
  const k = makeKWin([a]);
  k.answer = false;
  run(SCRIPT_LIVE, k);
  for (let i = 0; i < 30; i++) {
    a.caption = "t" + i;
    a.captionChanged.emit();
  }
  const unloads = k.calls.filter((c) => c.method === "unloadScript");
  check("unanswered: stops after UNANSWERED reports", k.reports().length === UNANSWERED, k.reports().length);
  check("unanswered: asks KWin to unload it", unloads.length > 0 && unloads[0].service === "org.kde.KWin" &&
    unloads[0].path === "/Scripting" && unloads[0].args[0] === PLUGIN, unloads[0]);
}
{
  const a = makeWindow("a", "Alpha");
  const k = makeKWin([a]);
  run(SCRIPT_LIVE, k);
  for (let i = 0; i < 100; i++) {
    a.caption = "t" + i;
    a.captionChanged.emit();
  }
  check("answered: never unloads", k.calls.every((c) => c.method !== "unloadScript") && k.reports().length === 101);
}

// -- live script: Plasma 5 names ---------------------------------------
{
  const a = makeWindow("a", "Alpha"), b = makeWindow("b", "Beta");
  const k = makeKWin([]);
  k.ws = {
    list: [a, b], activeClient: a,
    clientList() { return this.list; },
    clientAdded: Signal(), clientRemoved: Signal(), clientActivated: Signal(),
  };
  run(SCRIPT_LIVE, k);
  k.ws.activeClient = b;
  k.ws.clientActivated.emit(b);
  check("plasma 5: focus change", k.reports().length === 2 && k.last()[1].active, k.reports());
}

process.exit(failed ? 1 : 0);
