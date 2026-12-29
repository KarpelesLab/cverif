/* Two side effects made by two operands that the language does not sequence: on one
   scalar object, the behaviour is undefined (C11 6.5p2). */
void cp(unsigned char **d, unsigned char **s) { *(*d)++ = *(*s)++; }
void ar(int *a, unsigned *i, unsigned *j) { a[(*i)++] = a[(*j)++]; }
unsigned sum(unsigned *i, unsigned *j) { return (*i)++ + (*j)++; }
static unsigned add(unsigned a, unsigned b) { return a + b; }
unsigned args(unsigned *i, unsigned *j) { return add((*i)++, (*j)++); }

/* The last expression of a GNU statement expression is a subexpression like any other
   ("the value of this subexpression serves as the value of the entire construct", GCC's
   manual): GCC's code for this is its code for `cp`. */
void cp_braces(unsigned char **d, unsigned char **s) { *(*d)++ = ({ *(*s)++; }); }

/* Two types of one size that are not one type: nothing makes the two one object. */
void mix(int **d, int *n) { *(*d)++ = (*n)++; }

/* The same two side effects with a sequence point between them: a comma operator, `&&`,
   a call (the body of the called function is made before or after the other operand,
   C11 6.5.2.2p10).  With `d == s` every one of these is defined. */
void cp_comma(unsigned char **d, unsigned char **s) { unsigned char c; c = *(*s)++, *(*d)++ = c; }
int both(unsigned *i, unsigned *j) { return (*i)++ && (*j)++; }
static unsigned char next(unsigned char **s) { return *(*s)++; }
void cp_call(unsigned char **d, unsigned char **s) { *(*d)++ = next(s); }
