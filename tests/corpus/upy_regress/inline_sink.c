typedef void (*sink_t)(void *, const char *, unsigned);
struct sink {
    void *data;
    sink_t send;
};
__attribute__((noinline)) void output(const char *s, unsigned n) {
    extern void send(const char *, unsigned);
    send(s, n);
}
static void callback(void *unused, const char *s, unsigned n) {
    (void)unused;
#if MUTANT == 1
    output(s, n + 1);
#else
    output(s, n);
#endif
}
const struct sink console = { 0, callback };
void render(const struct sink *out, const char *s) {
    for (;;) {
        const char *p = s;
        while (*p && *p != '%') ++p;
        if (p > s) {
            out->send(out->data, s, p - s);
            s = p;
        }
        if (!*s) break;
        ++s;
    }
}
