"use strict";

const { existsSync } = require("node:fs");
const { join } = require("node:path");

function loadNative() {
  const candidates = [
    join(__dirname, "wininfo.node"),
    join(__dirname, `wininfo.${process.platform}-${process.arch}.node`),
    join(__dirname, `wininfo.${process.platform}-${process.arch}-gnu.node`),
    join(__dirname, `wininfo.${process.platform}-${process.arch}-musl.node`),
    join(__dirname, `wininfo.${process.platform}-${process.arch}-msvc.node`),
  ];

  // Fallback for running straight from a Cargo workspace build.
  const libName =
    process.platform === "win32"
      ? "wininfo_node.dll"
      : process.platform === "darwin"
        ? "libwininfo_node.dylib"
        : "libwininfo_node.so";
  candidates.push(
    join(__dirname, "..", "..", "target", "release", libName),
    join(__dirname, "..", "..", "target", "debug", libName),
  );

  for (const file of candidates) {
    if (existsSync(file)) {
      if (file.endsWith(".node")) {
        return require(file);
      }
      const mod = { exports: {} };
      process.dlopen(mod, file);
      return mod.exports;
    }
  }
  throw new Error(
    `wininfo native addon not found; build it with \`cargo build --release -p wininfo-node\` or \`npm run build\``,
  );
}

module.exports = loadNative();
