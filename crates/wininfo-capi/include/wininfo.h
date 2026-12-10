/*
 * libwininfo: which window is active, on any desktop. The C API of the
 * wininfo Rust crate.
 *
 * Window part: the active window's title, app id, and pid, from
 *   - KDE Plasma (org_kde_plasma_window_management, or KWin D-Bus scripting),
 *   - wlroots compositors: Sway, Hyprland, niri, labwc, Wayfire, river
 *     (zwlr_foreign_toplevel_manager_v1, no pid),
 *   - GNOME, when the "Focused Window D-Bus" or "Window Calls" extension is
 *     installed,
 *   - X11 (EWMH properties), on Linux and the BSDs,
 *   - macOS (titles need the Screen Recording permission),
 *   - Windows.
 *
 * Process part: for any pid, the program in front (inside a terminal, the
 * program running in it), its command line, and its working folder.
 *
 * SPDX-License-Identifier: MIT
 */
#ifndef WININFO_H
#define WININFO_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

struct wl_display;
typedef struct wininfo wininfo;

typedef struct wininfo_geometry {
    int32_t x;
    int32_t y;
    uint32_t width;
    uint32_t height;
    int valid;           /* 1 when geometry is known, 0 otherwise */
} wininfo_geometry;

typedef struct wininfo_window {
    char *id;            /* stable window id, "" when unknown */
    char *title;         /* "" when unknown */
    char *app_id;        /* Wayland app id, or X11 WM_CLASS class */
    char *app_name;      /* friendly app name, "" when unknown */
    int32_t pid;         /* 0 when unknown (wlroots gives none) */
    const char *backend; /* "kde", "wlr", "gnome", "x11", "macos", "windows" */
    int active;          /* 1 for the active window */
    wininfo_geometry geometry;
    char *workspace;     /* workspace name or index, "" when unknown */
    char *monitor;       /* monitor/output name, "" when unknown */
    int fullscreen;      /* 1 when fullscreen */
    int maximized;       /* 1 when maximized */
    int minimized;       /* 1 when minimized */
} wininfo_window;

/* Backends, for wininfo_new_with(). */
enum {
    WININFO_KDE = 1 << 0,
    WININFO_WLR = 1 << 1,
    WININFO_GNOME = 1 << 2,
    WININFO_X11 = 1 << 3,
    WININFO_MACOS = 1 << 4,
    WININFO_WINDOWS = 1 << 5,
    WININFO_ALL = 0x3F,
};

/* Opens its own connections: Wayland (WAYLAND_DISPLAY), the session bus
 * for KDE/GNOME, and X11 (DISPLAY) on X11 sessions. Each wininfo_active()
 * call then asks them for updates, so it may block for a few milliseconds.
 *
 * A wininfo handle is not thread-safe: use each handle from one thread at
 * a time. Returns NULL only on an internal error. */
wininfo *wininfo_new(void);

/* Like wininfo_new(), with only the given backends (WININFO_KDE | ...).
 * Naming backends also skips the session checks: WININFO_X11 alone reads
 * X11 even under Wayland (where it sees only XWayland windows). */
wininfo *wininfo_new_with(unsigned backends);

/* For programs that already have a Wayland connection and dispatch it,
 * such as an input method: wininfo binds its objects on a queue of its
 * own on that display, and never reads or blocks on it. The host's reads
 * fill that queue; wininfo_dispatch() and wininfo_active() process it.
 * GNOME and X11 still use their own connections. Linux and the BSDs only;
 * elsewhere wininfo_attach_wayland() returns -1. Returns NULL only on an
 * internal error. */
wininfo *wininfo_new_empty(void);
int wininfo_attach_wayland(wininfo *wi, struct wl_display *display);
/* Call before the host disconnects the display, or after (the objects are
 * then only forgotten, not destroyed). */
void wininfo_detach_wayland(wininfo *wi, struct wl_display *display);

/* Applies window events that arrived since the last call, without
 * blocking. With a host's connection, call it now and then (on each key
 * event, say), so the window list is current when it is needed. */
void wininfo_dispatch(wininfo *wi);

/* Fills `out` with the active window. Returns 0, or -1 if no backend knows
 * it. Free the strings with wininfo_window_clear(). */
int wininfo_active(wininfo *wi, wininfo_window *out);
void wininfo_window_clear(wininfo_window *window);

/* Every window the first working backend knows, the active one marked.
 * Sets *windows to an array of *count items; free it with
 * wininfo_list_free(). GNOME lists all windows only with the Window Calls
 * extension; with Focused Window D-Bus it lists the active one.
 * Returns 0, or -1 if no backend answers. */
int wininfo_list(wininfo *wi, wininfo_window **windows, size_t *count);
void wininfo_list_free(wininfo_window *windows, size_t count);

/* Calls `fn` with the active window now, then each time it changes
 * (another window, or a new title), until `fn` returns nonzero. Waits on
 * the backends' own change events, and asks again every
 * `interval_ms` milliseconds as a fallback (0: 2000). Only for
 * wininfo_new() handles: with a host's Wayland connection, the host
 * dispatches and should call wininfo_active() itself.
 * Returns what `fn` returned, or -1 on error. */
typedef int (*wininfo_watch_fn)(const wininfo_window *window, void *data);
int wininfo_watch(wininfo *wi, int interval_ms, wininfo_watch_fn fn,
                  void *data);

/* Which backends answered so far, e.g. "kde,x11". For diagnostics. */
const char *wininfo_backends(wininfo *wi);

void wininfo_free(wininfo *wi);

/* ---- process part (works with a pid from anywhere) ---- */

typedef struct wininfo_process {
    int32_t pid;
    char *name;    /* short name, e.g. "nvim" */
    char *command; /* full command line, arguments joined by spaces */
    char **argv;   /* argument array of length argc (preserves boundaries) */
    size_t argc;
    char *exe;     /* executable path, "" if not readable */
    char *cwd;     /* working folder, "" if not readable */
} wininfo_process;

/* The process in front for a window's pid. For a terminal it is the
 * program running in the terminal's shell, such as nvim or claude: the
 * foreground process group of a terminal among the pid's children (on
 * Windows, the newest program under the pid). With several tabs, the
 * front program that started last wins. For any other pid it is that
 * process itself. Returns 0, or -1 if the pid cannot be read. */
int wininfo_foreground(int32_t pid, wininfo_process *out);

/* The same facts for exactly this pid. */
int wininfo_process_info(int32_t pid, wininfo_process *out);

void wininfo_process_clear(wininfo_process *process);

#ifdef __cplusplus
}
#endif

#endif
