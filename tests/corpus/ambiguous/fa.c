/* First copy of `foo` in the image (the symbol table of the test calls it `foo`). */
int foo_a(int x) { return x * 3 + 1; }

/* `scale` as compiled for callers that pass 3. */
int scale_a(int x, int k) { return (x + 1) * k; }
