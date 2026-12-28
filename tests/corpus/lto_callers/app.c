/* The callers of `copy` (see lib.c). */
typedef __SIZE_TYPE__ size_t;
int copy(char *dst, size_t dst_len, const char *src, size_t src_len);
char a[16], b[32];
int app(const char *s, size_t n) { return copy(a, sizeof(a), s, n) + copy(b, sizeof(b), s, n); }
int main(void) { return 0; }
