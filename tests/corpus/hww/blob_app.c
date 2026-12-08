/* An application whose image embeds another program (`blob_kernel.c`, linked in as one
   blob placed before the application's code) holding the same string literal, "Assert":
   the pointer handed to the supervisor call is to the application's own copy (#116). */
static inline void __attribute__((noreturn)) system_exit_fatal(const char *msg, const char *file, int line) {
  register const char *r0 __asm__("r0") = msg;
  register const char *r1 __asm__("r1") = file;
  register int r2 __asm__("r2") = line;
  __asm__ volatile("svc 0" ::"r"(r0), "r"(r1), "r"(r2) : "memory");
  for (;;)
    ;
}

void __attribute__((noreturn)) __assert_impl(const char *file, int line) {
  system_exit_fatal("Assert", file, line);
}

int check(int x, const char *file) {
  if (x < 0)
    __assert_impl(file, 12);
  return x + 1;
}

void _start(void) { check(1, "app.c"); }
