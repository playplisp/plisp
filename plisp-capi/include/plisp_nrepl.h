/*
 * plisp_nrepl.h -- live eval into an embedded p'lisp instance over nREPL on 127.0.0.1 (LIB1 batch 2).
 *
 * FROZEN TEXT (LIB1-C0). The nREPL core is plisp-nrepl (CADR-0224, CADR-0231). These calls serve one instance
 * in loopback mode only (CADR-0231: the transport must say the peer is on this machine), so CIDER and Calva
 * connect with no key. A host that wants a signed remote REPL uses the adapters batch, not this header.
 * Everything runs on the thread that calls plisp_nrepl_poll: there is no background thread.
 * Change it only by a new CADR.
 */
#ifndef PLISP_NREPL_H
#define PLISP_NREPL_H

#include "plisp.h"

#ifdef __cplusplus
extern "C" {
#endif

/* One nREPL listener bound to one instance. */
typedef struct plisp_nrepl plisp_nrepl;

/* Listen on 127.0.0.1:port; port 0 takes any free port (read it with plisp_nrepl_port). The listener must be
   stopped before plisp_free(p). */
plisp_status plisp_nrepl_start(plisp *p, uint16_t port, plisp_nrepl **out);
/* The port it listens on (write it to .nrepl-port so an editor finds it). */
plisp_status plisp_nrepl_port(const plisp_nrepl *n, uint16_t *port);
/* Accept connections and answer every message that has arrived, waiting at most wait_ms for the first one.
   Call it once per frame with 0. An eval runs here, on this thread, under the instance's step budget; an
   interrupt from the editor stops it. */
plisp_status plisp_nrepl_poll(plisp_nrepl *n, uint32_t wait_ms);
/* Close every connection and the listener, and free n. NULL does nothing. */
void plisp_nrepl_stop(plisp_nrepl *n);

#ifdef __cplusplus
}
#endif

#endif /* PLISP_NREPL_H */
