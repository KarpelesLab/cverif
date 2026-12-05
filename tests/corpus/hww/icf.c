/* GCC's identical code folding (-fipa-icf, Trezor Safe 3's bootloaders): two functions
   with the same body become one, and callers of the other call the one kept
   (system_exit_fatal where the source calls __fatal_error).  Built with -DMUTANT=n, the
   binary of function n calls a function whose body differs, or passes other arguments;
   the source stays as below. */
void display_fatal(const char *title, const char *msg, const char *file, int line);
void reboot_to_error(void);
int counter;

void __attribute__((noreturn)) system_exit_fatal(const char *msg, const char *file, int line) {
  for (int i = 0; i < line; i++) counter += msg[i & 3];
  display_fatal("FATAL ERROR", msg, file, line);
  reboot_to_error();
  while (1)
    ;
}

void __attribute__((noreturn)) __fatal_error(const char *msg, const char *file, int line) {
  for (int i = 0; i < line; i++) counter += msg[i & 3];
  display_fatal("FATAL ERROR", msg, file, line);
  reboot_to_error();
  while (1)
    ;
}

/* Another title. */
void __attribute__((noreturn)) fatal_titled(const char *msg, const char *file, int line) {
  for (int i = 0; i < line; i++) counter += msg[i & 3];
  display_fatal("FATAL ERR0R", msg, file, line);
  reboot_to_error();
  while (1)
    ;
}

/* Another step. */
void __attribute__((noreturn)) fatal_stepped(const char *msg, const char *file, int line) {
  for (int i = 0; i < line; i++) counter += msg[i & 7];
  display_fatal("FATAL ERROR", msg, file, line);
  reboot_to_error();
  while (1)
    ;
}

/* 3: the binary calls the function with another title. */
void __attribute__((noreturn)) __assert_impl(const char *expr, const char *file, int line, const char *func) {
#if MUTANT == 3
  fatal_titled(expr, file, line);
#else
  __fatal_error(expr, file, line);
#endif
}

/* 1: the binary calls the function with another step; 2: it passes another line. */
int check_value(int x) {
#if MUTANT == 1
  if (x > 10) fatal_stepped("too big", "f.c", 42);
#elif MUTANT == 2
  if (x > 10) __fatal_error("too big", "f.c", 43);
#else
  if (x > 10) __fatal_error("too big", "f.c", 42);
#endif
  return x * 2;
}
