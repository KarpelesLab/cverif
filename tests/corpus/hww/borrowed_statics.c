typedef __SIZE_TYPE__ size_t;
void *memcpy(void *, const void *, size_t);
void *memmove(void *, const void *, size_t);
void *memset(void *, int, size_t);
int memcmp(const void *, const void *, size_t);

typedef struct { _Bool flag, other, abort; } event;
static event status;

void set_flag(_Bool value) { status.flag = value; }

_Bool get_event(event *p) {
    if (!p) return 0;
    p->flag = p->other = p->abort = 0;
    _Bool occurred = status.flag;
    if (occurred) memcpy(p, &status, sizeof(status));
#if MUTANT == 1
    return !occurred;
#else
    return occurred;
#endif
}

static unsigned count;
void reset(void) { memset(&count, 0, sizeof(count)); }
void set_count(unsigned *p) { memmove(&count, p, sizeof(count)); }
int same(unsigned *p) { return memcmp(&count, p, sizeof(count)) == 0; }
unsigned get_count(unsigned *out) {
    *out = 0;
    return count;
}

/* The destination can escape via the return value. */
static unsigned escaped;
void *publish(unsigned *p) { return memcpy(&escaped, p, sizeof(escaped)); }
unsigned clear(unsigned *out) {
#if MUTANT == 2
    unsigned old = escaped;
    *out = 0;
    return old;
#else
    *out = 0;
    return escaped;
#endif
}
