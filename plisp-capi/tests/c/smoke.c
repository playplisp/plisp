/* LIB1-C1: plisp.h from C. Each CHECK prints its line on failure; the program exits 1 if any failed. */
#include "plisp.h"
#include <stdio.h>
#include <string.h>

static int failed = 0;
#define CHECK(cond)                                                       \
    do {                                                                  \
        if (!(cond)) {                                                    \
            fprintf(stderr, "FAIL line %d: %s\n", __LINE__, #cond);       \
            failed = 1;                                                   \
        }                                                                 \
    } while (0)
#define EVAL(p, s, out) plisp_eval((p), (s), strlen(s), (out))

static int calls = 0;

/* (demo/add a b) -> a + b; any other kind is an error with a message. */
static plisp_status add(plisp *p, const plisp_val *args, size_t n, plisp_val *out, void *ud) {
    int64_t a, b;
    calls += *(int *)ud;
    if (n != 2 || plisp_to_int(p, args[0], &a) != PLISP_OK || plisp_to_int(p, args[1], &b) != PLISP_OK) {
        const char *m = "demo/add wants two integers";
        plisp_set_error(p, m, strlen(m));
        return PLISP_ERROR;
    }
    plisp_free(p); /* does nothing inside a host function */
    return plisp_int(p, a + b, out);
}

static plisp_status loader(plisp *p, void *ud, const char *ns, size_t len, plisp_val *out) {
    (void)ud;
    if (len == 8 && memcmp(ns, "game.vec", 8) == 0) {
        const char *src = "(ns game.vec) (defn twice [x] (* 2 x))";
        return plisp_string(p, src, strlen(src), out);
    }
    return PLISP_OK; /* *out stays nil: no such namespace */
}

int main(void) {
    plisp *p = NULL;
    plisp_val v = 0;
    int64_t i = 0;
    char buf[64];
    size_t len = 0;

    plisp_config cfg = {100000, 0};
    CHECK(plisp_open(&cfg, &p) == PLISP_OK && p != NULL);

    CHECK(EVAL(p, "(def x 40) (+ x 2)", &v) == PLISP_OK);
    CHECK(plisp_to_int(p, v, &i) == PLISP_OK && i == 42);
    CHECK(strcmp(plisp_error(p), "") == 0);

    /* Host function, an error from it, and the call count. */
    int one = 1;
    CHECK(plisp_register(p, "demo", "add", add, &one) == PLISP_OK);
    CHECK(EVAL(p, "(inc (demo/add 20 21))", &v) == PLISP_OK);
    CHECK(plisp_to_int(p, v, &i) == PLISP_OK && i == 42);
    CHECK(EVAL(p, "(demo/add 1 :a)", &v) == PLISP_ERROR);
    CHECK(strstr(plisp_error(p), "two integers") != NULL);
    CHECK(calls == 2);

    /* The step budget stops a loop; the instance stays usable. */
    CHECK(EVAL(p, "(loop [n 0] (recur (inc n)))", &v) == PLISP_STEPS);
    CHECK(EVAL(p, "(* 6 7)", &v) == PLISP_OK);

    /* An interrupt while idle stops the next call once. */
    plisp_interrupter *in = plisp_interrupter_get(p);
    CHECK(in != NULL);
    plisp_interrupter_fire(in);
    CHECK(EVAL(p, "1", &v) == PLISP_INTERRUPTED);
    CHECK(EVAL(p, "1", &v) == PLISP_OK);

    /* Strings copy out with a cut on a code point and the full length. */
    CHECK(plisp_string(p, "h\xc3\xa9llo", 6, &v) == PLISP_OK);
    CHECK(plisp_to_string(p, v, buf, 3, &len) == PLISP_OK && len == 6 && strcmp(buf, "h") == 0);
    CHECK(plisp_to_string(p, v, buf, sizeof buf, &len) == PLISP_OK && strcmp(buf, "h\xc3\xa9llo") == 0);
    CHECK(plisp_to_string(p, v, NULL, 0, &len) == PLISP_OK && len == 6);

    /* Call a p'lisp function with a map; read a value back by key. */
    plisp_frame f = plisp_frame_push(p);
    plisp_val fn, k, m, args[1], got;
    CHECK(EVAL(p, "(fn [m] (update m :hp dec))", &fn) == PLISP_OK);
    CHECK(plisp_keyword(p, "hp", 2, &k) == PLISP_OK);
    CHECK(plisp_int(p, 10, &v) == PLISP_OK);
    plisp_val kv[2] = {k, v};
    CHECK(plisp_map(p, kv, 1, &m) == PLISP_OK);
    args[0] = m;
    CHECK(plisp_call(p, fn, args, 1, &got) == PLISP_OK);
    CHECK(plisp_get(p, got, k, &v) == PLISP_OK && plisp_to_int(p, v, &i) == PLISP_OK && i == 9);
    CHECK(plisp_print_edn(p, got, buf, sizeof buf, &len) == PLISP_OK && strcmp(buf, "{:hp 9}") == 0);
    CHECK(plisp_frame_pop(p, f) == PLISP_OK);
    CHECK(plisp_to_int(p, v, &i) == PLISP_BAD_HANDLE); /* released with the frame */

    /* Wrong kinds and NULLs are PLISP_BAD_HANDLE, never a crash. */
    plisp_kind kind = -1;
    CHECK(plisp_keyword(p, "a", 1, &v) == PLISP_OK);
    CHECK(plisp_to_int(p, v, &i) == PLISP_BAD_HANDLE);
    CHECK(plisp_kind_of(p, v, &kind) == PLISP_OK && kind == PLISP_K_KEYWORD);
    CHECK(plisp_to_int(p, 123456, &i) == PLISP_BAD_HANDLE);
    CHECK(plisp_eval(NULL, "1", 1, &v) == PLISP_BAD_HANDLE);

    /* A Vector3 in and out in one call each way (CADR-0243). */
    {
        const double pos[3] = {1.0, 2.5, -3.0};
        double back[3] = {0};
        size_t n = 0;
        plisp_val vec, scale, out3, a2[2];
        CHECK(EVAL(p, "(fn [v k] (mapv #(* k %) v))", &scale) == PLISP_OK);
        CHECK(plisp_doubles(p, pos, 3, &vec) == PLISP_OK);
        CHECK(plisp_double(p, 2.0, &a2[1]) == PLISP_OK);
        a2[0] = vec;
        CHECK(plisp_call(p, scale, a2, 2, &out3) == PLISP_OK);
        CHECK(plisp_to_doubles(p, out3, back, 3, &n) == PLISP_OK && n == 3);
        CHECK(back[0] == 2.0 && back[1] == 5.0 && back[2] == -6.0);
        CHECK(plisp_to_doubles(p, out3, back, 2, &n) == PLISP_ERROR && n == 3);
        CHECK(plisp_kind_of(p, a2[1], &kind) == PLISP_OK && kind == PLISP_K_DOUBLE);
        plisp_val amap;
        n = 77;
        CHECK(EVAL(p, "{:a 1}", &amap) == PLISP_OK);
        CHECK(plisp_to_doubles(p, amap, NULL, 0, &n) == PLISP_BAD_HANDLE && n == 77);
        double d = 0;
        CHECK(EVAL(p, "(/ 1 (double 4))", &v) == PLISP_OK && plisp_to_double(p, v, &d) == PLISP_OK && d == 0.25);
        CHECK(plisp_print_edn(p, out3, buf, sizeof buf, &len) == PLISP_OK && strcmp(buf, "[2.0 5.0 -6.0]") == 0);
    }

    /* The package loader. */
    CHECK(plisp_set_loader(p, loader, NULL) == PLISP_OK);
    CHECK(EVAL(p, "(require 'game.vec) (game.vec/twice 21)", &v) == PLISP_OK);
    CHECK(plisp_to_int(p, v, &i) == PLISP_OK && i == 42);
    CHECK(EVAL(p, "(require 'game.nope)", &v) == PLISP_ERROR);

    plisp_free(p);
    plisp_interrupter_fire(in); /* after free: does nothing */
    plisp_interrupter_release(in);

    /* A refused open: heap_cap without the meter. */
    plisp_config capped = {0, 1 << 20};
    plisp *q = (plisp *)1;
    CHECK(plisp_open(&capped, &q) == PLISP_ERROR && q == NULL);
    CHECK(plisp_open_error(buf, sizeof buf, &len) == PLISP_OK && len > 0);

    if (!failed) printf("plisp.h smoke: ok\n");
    return failed;
}
