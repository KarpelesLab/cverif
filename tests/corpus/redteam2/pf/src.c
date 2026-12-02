int snprintf(char *, unsigned, const char *, ...);
int sprintf(char *, const char *, ...);
int printf(const char *, ...);
int f1(char *b, int v){ return snprintf(b, 16, "%d", v); }
int f2(char *b){ int n = snprintf(b, 16, "abc"); return n; }
int f3(char *b, const char *s){ return sprintf(b, "%s", s); }
int f4(void){ return printf("hello\n"); }
