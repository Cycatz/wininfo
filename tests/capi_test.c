/* Links libwininfo the way the fcitx module does and checks the C API.
 * Built and run by tests/capi_test.py. */
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <wininfo.h>

#define CHECK(cond)                                                     \
    do {                                                                \
        if (!(cond)) {                                                  \
            fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #cond); \
            return 1;                                                   \
        }                                                               \
    } while (0)

int main(void) {
    wininfo_process p;
    CHECK(wininfo_process_info((int32_t)getpid(), &p) == 0);
    CHECK(p.pid == getpid());
    CHECK(strstr(p.name, "capi_test") != NULL);
    CHECK(p.argc > 0 && p.argv != NULL && p.argv[0] != NULL);
    CHECK(p.exe != NULL && p.exe[0] == '/');
    CHECK(p.cwd[0] == '/');
    wininfo_process_clear(&p);
    CHECK(p.name == NULL);
    CHECK(p.argv == NULL && p.argc == 0);
    CHECK(p.exe == NULL);
    CHECK(wininfo_process_info(-1, &p) == -1);

    wininfo *wi = wininfo_new_empty();
    CHECK(wi != NULL);
    CHECK(wininfo_attach_wayland(wi, NULL) == -1);
    wininfo_dispatch(wi);
    CHECK(wininfo_backends(wi) != NULL);
    wininfo_free(wi);

    /* With a desktop, the active window; without one, -1. */
    wi = wininfo_new();
    wininfo_window w;
    if (wininfo_active(wi, &w) == 0) {
        printf("active: %s|%s|%s\n", w.backend, w.app_id, w.title);
        CHECK(w.id != NULL && w.app_name != NULL);
        CHECK(w.workspace != NULL && w.monitor != NULL);
        wininfo_window_clear(&w);
        CHECK(w.title == NULL && w.id == NULL);
    } else {
        printf("no active window (no desktop?)\n");
    }
    wininfo_free(wi);
    puts("PASS (capi)");
    return 0;
}
