/* What protector_fw.c calls, without source in the proofs. */
void layoutDialog(const char *a, const char *b) { (void)a; (void)b; }
void shutdown(void) { for (;;); }
unsigned random32(void) { return 4; }
void fill(char *p, int n) { p[0] = (char)n; }
int ext(int x) { return x; }
void _start(void) { for (;;); }
