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
 * cverif predefines __CVERIF__; compilers do not, so for them both macros expand to nothing
 * and the annotations cost nothing and warn about nothing.
 */
#ifndef CVERIF_H
#define CVERIF_H

#ifdef __CVERIF__
#define CT __attribute__((cverif_constant_time))
#define SECRET __attribute__((cverif_secret))
#else
#define CT
#define SECRET
#endif

#endif /* CVERIF_H */
