/*
 * cverif.h - annotations for cverif's constant-time verification.
 *
 *   #include "cverif.h"
 *
 *   CT int ct_compare(const unsigned char *SECRET a, const unsigned char *SECRET b, unsigned n);
 *   SECRET unsigned char device_key[16];
 *
 * CT marks a function whose machine code must run in constant time with respect to the
 * secrets: cverif proves that no branch, no memory address and no operand of a
 * variable-latency instruction depends on them.  SECRET marks a parameter (a pointer: the
 * bytes it points to; anything else: its value) or an object (its contents).  Everything
 * not marked is public.
 *
 * PUBLIC states that memory never holds a value that depends on the secrets, even where the
 * analysis would take it as secret (behind a pointer marked SECRET, after a call that may
 * have left secrets anywhere): a member of a structure (a hash's length, an algorithm tag),
 * an object (a clock, a handle), the memory a pointer parameter points to (a curve's
 * constants, a public key), or, after the `*` of a pointer member or object, the memory it
 * points to.  It is an assumption, which the results name; a store of a secret there that
 * the code shows is a violation.
 *
 *   typedef struct { uint32_t state[8]; PUBLIC uint64_t bitcount; uint8_t buffer[64]; } ctx_t;
 *   int validate(const curve_t *PUBLIC curve, const point_t *PUBLIC pub);
 *   typedef struct { const curve_t *PUBLIC curve; uint32_t flags; } info_t;
 *
 * DECLASSIFY(e) is the value of the integer expression e, and states that this value may be
 * revealed: the machine code may depend on it, and on nothing more of the secrets.  A branch
 * the source takes on a declassified condition is then allowed, but not one the compiler
 * makes on a part of it (BoringSSL's `if (constant_time_declassify_w(c))`).
 *
 * cverif predefines __CVERIF__; compilers do not, so for them the macros expand to nothing
 * (DECLASSIFY(e) to (e)) and the annotations cost nothing and warn about nothing.
 */
#ifndef CVERIF_H
#define CVERIF_H

#ifdef __CVERIF__
#define CT __attribute__((cverif_constant_time))
#define SECRET __attribute__((cverif_secret))
#define PUBLIC __attribute__((cverif_public))
#define DECLASSIFY(e) ((__typeof__(e))__cverif_declassify(e))
#else
#define CT
#define SECRET
#define PUBLIC
#define DECLASSIFY(e) (e)
#endif

#endif /* CVERIF_H */
