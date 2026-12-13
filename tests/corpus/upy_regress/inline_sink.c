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
    output(s, n);
}
const struct sink console = { 0, callback };
void render(const struct sink *out, const char *s) {
    for (;;) {
        const char *p = s;
        while (*p && *p != '%') ++p;
        if (p > s) {
#ifdef EXPANDED
            // Model GCC's guarded inline expansion even on versions
            // that leave the indirect call intact.
            if (out->send == callback) {
                output(s, p - s + (EXPANDED == 2));
            } else
#endif
            {
                out->send(out->data, s, p - s);
            }
            s = p;
        }
        if (!*s) break;
        ++s;
    }
}
