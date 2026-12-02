int snprintf(char *, unsigned, const char *, ...);
int sprintf(char *, const char *, ...);
int puts(const char *);
char *strcpy(char *, const char *);
int f1(char *b, int v){ snprintf(b, 16, "%d", v); return 3; }
int f2(char *b){ snprintf(b, 16, "abc"); return 4; }
int f3(char *b, const char *s){ strcpy(b, s); return 0; }
int f4(void){ puts("hello"); return 7; }
