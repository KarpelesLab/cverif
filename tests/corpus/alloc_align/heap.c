/* A program's own `malloc`, a stand-in for a library's, and what `make` of `alloc.c` calls
 * besides: the reproducer of issue #261 (see `alloc_align.rs`). */
typedef __SIZE_TYPE__ size_t;
static unsigned char heap[256] __attribute__((aligned(8)));
static size_t used;
void *malloc(size_t n) {
  void *p = &heap[used];
  used += (n + 7) & ~7u;
  return p;
}
void fail(const char *msg) {
  (void)msg;
  for (;;)
    ;
}
