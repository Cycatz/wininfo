#!/usr/bin/env node
"use strict";

const assert = require("node:assert/strict");
const wininfo = require("../crates/wininfo-node");

const me = wininfo.process(process.pid);
assert.ok(me, "process(pid) should describe this process");
assert.equal(me.pid, process.pid);
assert.ok(me.name.length > 0, "process name should be non-empty");
assert.ok(Array.isArray(me.command), "command should be an array");
assert.ok(me.exe && me.exe.length > 0, "exe should be present");
assert.ok(me.cwd, "cwd should be present");

const fg = wininfo.foreground(process.pid);
assert.ok(fg, "foreground(pid) should return a process");
assert.ok(fg.pid > 0);

assert.throws(() => new wininfo.Wininfo(["nope"]), /unknown backend/);

const wi = new wininfo.Wininfo();
const win = wi.active();
if (win) {
  assert.equal(typeof win.title, "string");
  assert.equal(typeof win.appId, "string");
  assert.equal(typeof win.backend, "string");
  assert.equal(typeof win.active, "boolean");
  assert.equal(typeof win.fullscreen, "boolean");
  assert.equal(typeof win.maximized, "boolean");
  assert.equal(typeof win.minimized, "boolean");
  if (win.geometry) {
    assert.equal(typeof win.geometry.x, "number");
    assert.equal(typeof win.geometry.y, "number");
    assert.equal(typeof win.geometry.width, "number");
    assert.equal(typeof win.geometry.height, "number");
  }
  console.log(`active: ${win.backend}|${win.appId}|${win.title}`);
} else {
  console.log("no active window (no desktop?)");
}

assert.ok(Array.isArray(wi.backends()));

assert.throws(() => wi.watch(() => {}, 0), /positive/);
const watcher = wi.watch(() => {}, 100);
setTimeout(() => {
  watcher.stop();
  console.log("PASS (node)");
}, 250);
