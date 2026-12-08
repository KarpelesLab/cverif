/* The other program of `blob_app.c`'s image (Trezor's kernel, which the application's link
   takes in whole, as one input section): it has a literal with the same bytes. */
void __attribute__((noreturn)) kfatal(const char *msg, const char *file, int line);

void __attribute__((noreturn)) __assert_impl(const char *file, int line) {
  kfatal("Assert", file, line);
}

void _start(void) { __assert_impl("kernel.c", 3); }

volatile const char *last;

void __attribute__((noreturn)) kfatal(const char *msg, const char *file, int line) {
  last = msg;
  for (;;)
    ;
}
