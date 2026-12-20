/* Issue #221: GCC may retain strcat, find the destination with strlen,
   or replace the whole call with stores at the known terminator. */
char *strcat(char *, const char *);
void use(char *);

void empty(void) {
  char temp[64] = "";
#if MUTANT == 1
  strcat(temp, "3");
#else
  strcat(temp, "2");
#endif
  use(temp);
}

void after_prefix(void) {
  char temp[16] = "pre";
  temp[5] = 'x';
#if MUTANT == 2
  temp[3] = 'o';
  temp[4] = 'k';  /* No NUL */
  use(temp);
#elif MUTANT == 3
  use(strcat(temp, "ok") + 3);  /* The return value is the original pointer. */
#elif MUTANT == 4
  temp[2] = 0;
  use(strcat(temp, "ok"));
#else
  use(strcat(temp, "ok"));
#endif
}

const char tail[] = "END";

void array_suffix(void) {
  char temp[32] = "start";
  use(strcat(temp, tail));
}
