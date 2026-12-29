/* A compound assignment to a bit-field whose other operand makes a side effect: the field
   is read and the other operand is evaluated in either order (C11 6.5.16p3). */
struct bits { unsigned a : 4, b : 12, c : 16; };
void add(struct bits *d, int *n) { d->b += (*n)++; }
