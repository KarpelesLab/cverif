/* Which declarators of a list an attribute is of.  Among the specifiers it is of every
   declarator; after a declarator, or before one that is not the first, of that one only
   (GCC 16.2 and clang 22 agree: see the test). */
#include "cverif.h"

void n1(void) __attribute__((naked)), n2(void);
void r1(void), __attribute__((returns_twice)) r2(void), r3(void);
__attribute__((naked)) void m1(void), m2(void);
void __attribute__((returns_twice)) q1(void), q2(void);

unsigned c1(unsigned) CT, c2(unsigned);
CT unsigned c3(unsigned), c4(unsigned);

unsigned s1 SECRET, s2 PUBLIC, s3;
SECRET unsigned t1, t2;
unsigned u1, u2 PUBLIC, u3;
