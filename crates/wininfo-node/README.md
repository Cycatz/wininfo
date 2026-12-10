# @cycatz/wininfo

wininfo is a cross-platform library for querying the active window and its foreground process on Linux (Wayland and X11), the BSDs, macOS, and Windows. Works in Node.js and Bun, with TypeScript types.

```sh
npm install @cycatz/wininfo
```

```js
const wininfo = require("@cycatz/wininfo");

const win = wininfo.active();
console.log(win.appId, win.title, win.pid);
if (win.pid != null) {
  console.log(wininfo.foreground(win.pid));
}

const wi = new wininfo.Wininfo();
for (const w of wi.list() ?? []) {
  console.log(w.active, w.appId, w.title);
}
const watcher = wi.watch((w) => {
  console.log(w.title);
});
// watcher.stop();
```

See the [repository README](https://github.com/Cycatz/wininfo) for desktop notes and backend details.
