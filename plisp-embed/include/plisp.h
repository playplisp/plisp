/*
 * plisp.h -- p'lisp embedded in a C program, the Lua way.
 *
 * FROZEN TEXT (LIB1-T0, CADR-0225 proposed; values per CADR-0223). This file is written by hand and is
 * the source of truth for the C API. Batch 2's extern "C" layer implements exactly these declarations;
 * cbindgen output is only checked against it. Change it only by a new CADR. CADR-0243 added doubles, double
 * arrays and the package loader (additive: nothing earlier changed).
 *
 * Rules that hold for every call:
 *   - A plisp* is used by one thread at a time. The cross-thread part is a plisp_interrupter.
 *   - Every fallible call returns a plisp_status. PLISP_OK is 0. On any other status, plisp_error(p)
 *     says why, and out-parameters are left unchanged.
 *   - Strings passed in are UTF-8 with an explicit length, except namespace and function names, which are
 *     NUL-terminated. Strings passed out are copied into a caller's buffer (see "Copy-out strings").
 *   - A wrong kind, a stale handle or a handle from another instance gives PLISP_BAD_HANDLE. It is never
 *     undefined behaviour.
 *   - After PLISP_PANIC the instance accepts only plisp_error and plisp_free.
 *
 * Copy-out strings: when cap > 0, the call writes the longest prefix of the UTF-8 text that fits in
 * cap - 1 bytes and ends on a code-point boundary, then a NUL. *len always gets the full length in bytes
 * (without the NUL), so a caller whose text was cut retries with cap = *len + 1. cap = 0 writes nothing
 * and only sets *len.
 *
 * Inside a host function (plisp_fn), on its own instance p:
 *   - the value calls (constructors, accessors, EDN, frames, plisp_set_error) work;
 *   - plisp_eval and plisp_call return PLISP_ERROR until LIB1-T4 decides re-entry (CADR-0225);
 *   - plisp_free(p) does nothing;
 *   - plisp_frame_pop of a frame made before the host function started returns PLISP_BAD_HANDLE.
 * Another instance may be used freely from inside a host function.
 */
#ifndef PLISP_H
#define PLISP_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* The text version of this header. 0 = frozen for LIB1, not yet a stable ABI (batch 4 makes it 1). */
#define PLISP_API_VERSION 0

/* ---- Types ------------------------------------------------------------------------------------------- */

/* One p'lisp instance: its own namespaces, step budget, heap cap, host functions and handle table. */
typedef struct plisp plisp;

/* Stops an instance's running call from any thread. Reference counted; it stays valid after plisp_free. */
typedef struct plisp_interrupter plisp_interrupter;

/* A handle to a value. Opaque: only 0 (nil) has a fixed meaning, and nil is always valid. */
typedef uint32_t plisp_val;
#define PLISP_NIL ((plisp_val)0)

/* A mark in the handle table (plisp_frame_push). Opaque. */
typedef uint32_t plisp_frame;

/* Why a call stopped. An int32_t, not a C enum, so a host function can never hand Rust a bad value. */
typedef int32_t plisp_status;
#define PLISP_OK          0 /* done */
#define PLISP_ERROR       1 /* the script, or a host function, raised an error; plisp_error says which */
#define PLISP_STEPS       2 /* the call used up its step budget; the instance stays usable */
#define PLISP_INTERRUPTED 3 /* an interrupter stopped the call; the instance stays usable */
#define PLISP_NOMEM       4 /* the instance's heap cap, or the heap, refused; the instance stays usable */
#define PLISP_BAD_HANDLE  5 /* a wrong kind, a stale or foreign handle, or a frame that is not live */
#define PLISP_PANIC       6 /* an internal fault was caught at the boundary; only plisp_free is left */

/* What a handle holds (plisp_kind_of). Everything not listed is PLISP_K_OTHER: use plisp_print_edn. */
typedef int32_t plisp_kind;
#define PLISP_K_NIL     0
#define PLISP_K_BOOL    1
#define PLISP_K_INT     2 /* an integer that fits int64_t; a larger one is PLISP_K_OTHER */
#define PLISP_K_STRING  3
#define PLISP_K_KEYWORD 4
#define PLISP_K_SYMBOL  5
#define PLISP_K_VECTOR  6
#define PLISP_K_MAP     7
#define PLISP_K_OTHER   8 /* lists, sets, ratios, decimals, big integers, functions, ... */
#define PLISP_K_DOUBLE  9 /* a Clojure double (CADR-0237, CADR-0243) */

/* Limits for one instance. Zero means "no limit" for each field. */
typedef struct plisp_config {
    uint32_t step_budget; /* evaluation steps per top-level plisp_eval or plisp_call */
    size_t heap_cap;      /* bytes of heap this instance may hold (needs the metered allocator, CADR-0225) */
} plisp_config;

/*
 * A host function. args[0..nargs) are handles that live until the function returns; every other handle
 * it makes is released when it returns, except the one it puts in *out (which starts as PLISP_NIL).
 * What it returns:
 *   PLISP_OK     -> *out is the result (a handle of p; anything else is a PLISP_BAD_HANDLE error);
 *   PLISP_ERROR  -> the script gets an error with the message from plisp_set_error;
 *   PLISP_NOMEM  -> passes through: the call stops with PLISP_NOMEM;
 *   anything else is treated as PLISP_ERROR, with a message that names the status.
 */
typedef plisp_status (*plisp_fn)(plisp *p, const plisp_val *args, size_t nargs, plisp_val *out,
                                 void *userdata);

/* ---- Instances --------------------------------------------------------------------------------------- */

/*
 * Open a new instance with the core library loaded. cfg may be NULL (no limits). On PLISP_OK *out is the
 * instance. On failure *out is NULL and the status says why: PLISP_NOMEM (no memory to start) or
 * PLISP_ERROR (the config was refused, for example heap_cap > 0 with no heap meter installed);
 * plisp_open_error gives the message.
 */
plisp_status plisp_open(const plisp_config *cfg, plisp **out);

/* Why this thread's last failed plisp_open failed, copied out. "" if it has not failed. */
plisp_status plisp_open_error(char *buf, size_t cap, size_t *len);

/* Free the instance and every handle in it. p may be NULL. No other thread may still use p (an
 * interrupter may outlive it). Inside one of p's own host functions it does nothing. */
void plisp_free(plisp *p);

/* Read and evaluate every form in src[0..len); *out gets the last value (nil for no forms). */
plisp_status plisp_eval(plisp *p, const char *src, size_t len, plisp_val *out);

/* Call the function fn with args[0..nargs); *out gets the result. */
plisp_status plisp_call(plisp *p, plisp_val fn, const plisp_val *args, size_t nargs, plisp_val *out);

/* Why the last call on p did not return PLISP_OK, as UTF-8 with a NUL. Never NULL ("" after PLISP_OK).
 * Valid until the next call on p. */
const char *plisp_error(const plisp *p);

/* From inside a host function: the message that goes with its PLISP_ERROR. */
void plisp_set_error(plisp *p, const char *msg, size_t len);

/* ---- Interrupting from another thread ---------------------------------------------------------------- */

/* A new reference to p's interrupter. NULL only when there is no memory. Thread-safe. */
plisp_interrupter *plisp_interrupter_get(plisp *p);

/*
 * Stop the instance's running plisp_eval or plisp_call with PLISP_INTERRUPTED, within 256 steps. If
 * nothing is running, the next call stops at once. The request is used up by the call it stops. Safe
 * from any thread and from a signal handler. After plisp_free it does nothing.
 */
void plisp_interrupter_fire(plisp_interrupter *i);

/* Drop one reference. i may be NULL. Thread-safe, not signal-safe. */
void plisp_interrupter_release(plisp_interrupter *i);

/* ---- Host functions ---------------------------------------------------------------------------------- */

/*
 * Define the var ns/name in this instance only. Scripts call it as (ns/name a b). ns and name are
 * NUL-terminated. userdata is passed back to fn on each call and is never freed by p'lisp. Registering
 * the same ns/name again replaces the function.
 */
plisp_status plisp_register(plisp *p, const char *ns, const char *name, plisp_fn fn, void *userdata);

/* ---- Frames ------------------------------------------------------------------------------------------ */

/* Mark the handle table. */
plisp_frame plisp_frame_push(plisp *p);

/* Release every handle made since f; f and later marks are no longer live. PLISP_NIL is never released.
 * PLISP_BAD_HANDLE if f is not live, or (inside a host function) was made before the function started. */
plisp_status plisp_frame_pop(plisp *p, plisp_frame f);

/* ---- Typed constructors (CADR-0223) ------------------------------------------------------------------ */

plisp_status plisp_bool(plisp *p, bool b, plisp_val *out);
plisp_status plisp_int(plisp *p, int64_t i, plisp_val *out);
plisp_status plisp_string(plisp *p, const char *s, size_t len, plisp_val *out);
/* The name without its colon; "ns/name" makes a qualified keyword. */
plisp_status plisp_keyword(plisp *p, const char *s, size_t len, plisp_val *out);
plisp_status plisp_symbol(plisp *p, const char *s, size_t len, plisp_val *out);
plisp_status plisp_vector(plisp *p, const plisp_val *items, size_t n, plisp_val *out);
/* kvs[2i] is a key and kvs[2i+1] its value, for i in 0..npairs. A later duplicate key wins. */
plisp_status plisp_map(plisp *p, const plisp_val *kvs, size_t npairs, plisp_val *out);
/* A Clojure double (CADR-0243). NaN and the infinities cross unchanged. */
plisp_status plisp_double(plisp *p, double d, plisp_val *out);
/* A vector of n doubles: a Vector2, Vector3, Quaternion or Color in one call (CADR-0243). */
plisp_status plisp_doubles(plisp *p, const double *xs, size_t n, plisp_val *out);

/* ---- Typed accessors (wrong kind = PLISP_BAD_HANDLE) ------------------------------------------------- */

plisp_status plisp_kind_of(const plisp *p, plisp_val v, plisp_kind *out);
plisp_status plisp_to_bool(const plisp *p, plisp_val v, bool *out);
plisp_status plisp_to_int(const plisp *p, plisp_val v, int64_t *out);
/* A double, or an integer that fits int64_t, as a double. A ratio or an exact decimal is PLISP_BAD_HANDLE:
   convert it with (double x) in p'lisp first (CADR-0243). */
plisp_status plisp_to_double(const plisp *p, plisp_val v, double *out);
/* A vector of numbers (doubles, or integers that fit) into buf; *n gets the count. cap < count gives
   PLISP_ERROR with *n set, so the caller can size buf. Any other item gives PLISP_BAD_HANDLE (CADR-0243). */
plisp_status plisp_to_doubles(const plisp *p, plisp_val v, double *buf, size_t cap, size_t *n);
/* A string's text, copied out. */
plisp_status plisp_to_string(const plisp *p, plisp_val v, char *buf, size_t cap, size_t *len);
/* A keyword's or a symbol's name, without the colon, namespace included ("ns/name"), copied out. */
plisp_status plisp_to_name(const plisp *p, plisp_val v, char *buf, size_t cap, size_t *len);
/* The number of items of a vector, or of entries of a map. */
plisp_status plisp_count(const plisp *p, plisp_val coll, size_t *n);

/* These make new handles, so they take a non-const p. */
/* Item i of a vector. PLISP_ERROR when i >= count. */
plisp_status plisp_nth(plisp *p, plisp_val vec, size_t i, plisp_val *out);
/* The value at key in a map; PLISP_NIL when absent. */
plisp_status plisp_get(plisp *p, plisp_val map, plisp_val key, plisp_val *out);
/* Entry i of a map in its own order. PLISP_ERROR when i >= count. */
plisp_status plisp_entry(plisp *p, plisp_val map, size_t i, plisp_val *key, plisp_val *val);

/* ---- EDN for every other kind ------------------------------------------------------------------------ */

/* Read one EDN form from s[0..len) as a value (it is not evaluated). */
plisp_status plisp_read_edn(plisp *p, const char *s, size_t len, plisp_val *out);
/* Print a value as EDN text, copied out. */
plisp_status plisp_print_edn(const plisp *p, plisp_val v, char *buf, size_t cap, size_t *len);

/* ---- Packages (S-503, CADR-0243) --------------------------------------------------------------------- */

/* require asks this for the source of namespace ns[0..len) (UTF-8, not NUL-terminated). Write a string handle
   to *out, or PLISP_NIL when the host has none (require then fails as it does without a loader). Return
   PLISP_OK, or PLISP_ERROR with plisp_set_error to make require fail with that message. */
typedef plisp_status (*plisp_loader)(plisp *p, void *userdata, const char *ns, size_t len, plisp_val *out);
/* Set this instance's loader; f = NULL clears it. userdata is passed back to f and never freed by p'lisp. */
plisp_status plisp_set_loader(plisp *p, plisp_loader f, void *userdata);

#ifdef __cplusplus
}
#endif

#endif /* PLISP_H */
