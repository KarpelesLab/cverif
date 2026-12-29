/* `*p = (*q)++` through two lvalues of scalar types of one size: which pairs are one scalar
   object where the pointers are equal (C11 6.5p2, 6.5p7). */

/* One type; the signed and unsigned versions of one type; two character types. */
void same(int *p, int *q) { *p = (*q)++; }
void sign(unsigned *p, int *q) { *p = (*q)++; }
void chars(signed char *p, unsigned char *q) { *p = (*q)++; }

/* Two types of one size that are neither: an `int` and a `long`, an `int` and a pointer. */
void wide(long *p, int *q) { *p = (*q)++; }
void ptr(int **p, int *q) { *p = (int *)(*q)++; }

/* A type that may alias any other (GCC's `may_alias`): of `int`, the one type `int`; of
   `long`, a type that an `int` may be accessed through under every rule. */
typedef int __attribute__((may_alias)) any_int;
typedef long __attribute__((may_alias)) any_long;
void alias(any_int *p, int *q) { *p = (*q)++; }
void lalias(any_long *p, int *q) { *p = (*q)++; }
