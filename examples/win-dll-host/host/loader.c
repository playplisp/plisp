/* Stand-in for the game: LoadLibrary the mod DLL, run a script from disk, tick it, evaluate a REPL line. */
#include <windows.h>
#include <stdio.h>
#include <string.h>
typedef void (*logcb)(const char *, void *);
typedef int (*f_init)(logcb, void *);
typedef int (*f_load)(const char *, char *, size_t);
typedef int (*f_eval)(const char *, char *, size_t);
typedef int (*f_tick)(double, char *, size_t);
typedef void (*f_down)(void);
static int logs = 0;
static void on_log(const char *s, void *ud) { if (logs++ < 8) printf("[game] script says: %s\n", s); (void)ud; }
int main(int argc, char **argv) {
    char out[256]; int rc, fails = 0;
    HMODULE h = LoadLibraryA(argc > 1 ? argv[1] : "plisp_mod_dll.dll");
    if (!h) { printf("LoadLibrary failed: %lu\n", GetLastError()); return 2; }
    f_init init = (f_init)GetProcAddress(h, "mod_init");
    f_load load = (f_load)GetProcAddress(h, "mod_load_script");
    f_eval eval = (f_eval)GetProcAddress(h, "mod_eval");
    f_tick tick = (f_tick)GetProcAddress(h, "mod_tick");
    f_down down = (f_down)GetProcAddress(h, "mod_shutdown");
    if (!init || !load || !eval || !tick || !down) { printf("missing export\n"); return 2; }
    rc = init(on_log, NULL); printf("init -> %d\n", rc); fails += rc != 0;
    rc = load(argc > 2 ? argv[2] : "mod.clj", out, sizeof out); printf("load -> %d %s\n", rc, out); fails += rc != 0;
    for (int i = 0; i < 3; i++) { rc = tick(0.016, out, sizeof out); printf("tick -> %d %s\n", rc, out); fails += rc != 0 || strcmp(out, i==0?"1":i==1?"2":"3"); }
    /* Hot reload: load a second script that redefines on-tick; the ticks atom from the first one survives. */
    rc = load(argc > 3 ? argv[3] : "mod2.clj", out, sizeof out); printf("reload -> %d %s\n", rc, out); fails += rc != 0;
    rc = tick(0.016, out, sizeof out); printf("tick after reload -> %d %s\n", rc, out); fails += rc != 0 || strcmp(out, "40");
    rc = eval("(map inc [1 2 3])", out, sizeof out); printf("eval -> %d %s\n", rc, out); fails += rc != 0;
    rc = eval("(/ 1 0)", out, sizeof out); printf("eval error -> %d %s\n", rc, out); fails += rc != 1;
    rc = eval("(loop [] (recur))", out, sizeof out); printf("runaway loop -> %d %s\n", rc, out); fails += rc != 2;
    rc = eval("(count (vec (range 100000)))", out, sizeof out); printf("100000-item vector -> %d %s\n", rc, out); fails += rc != 0 || strcmp(out, "100000");
    rc = eval("(+ 1 2)", out, sizeof out); printf("still usable -> %d %s\n", rc, out); fails += rc != 0 || strcmp(out, "3");
    rc = eval(NULL, out, sizeof out); printf("NULL source -> %d\n", rc); fails += rc != -1;
    /* 70,000 ticks (20 min at 60 fps): handles must be released each call, or the table fills at about 20,000. */
    for (int i = 0; i < 70000; i++) { rc = tick(0.016, out, sizeof out); if (rc != 0) { printf("tick %d failed: %d [%s]\n", i, rc, out); fails++; break; } }
    printf("70000 ticks done, last result %s\n", out);
    down(); FreeLibrary(h);
    printf(fails ? "FAIL (%d)\n" : "PASS\n", fails);
    return fails != 0;
}
