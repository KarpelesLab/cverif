/* The source of the hand-written code in vla_import.S, the shape of MicroPython's
 * do_import_name: the length of a dotted name summed in a first loop, the pieces joined with
 * dots in an alloca block in a second, and a third loop, past the block's last use, with the
 * block still live at its head. */
typedef unsigned int u32;
typedef unsigned char u8;
void *memcpy(void *, const void *, u32);
struct pn { u32 src_line; u32 kind_num; u32 nodes[]; };
extern u32 qlen(u32 q);
extern const u8 *qdata(u32 q, u32 *len);
extern u32 qfrom(const char *s, u32 len);
extern void emit_import(void *e, u32 q, u32 x);
extern void emit_attr(void *e, u32 q, u32 x);
struct comp { u32 pad[9]; void *emit; };

#define IS_STRUCT(pn) ((pn) != 0 && ((pn) & 3) == 0)
#define KIND(pns) ((pns)->kind_num & 0xff)

void import_name(struct comp *comp, u32 pn, u32 *q_base) {
    int is_as = 0;
    if (IS_STRUCT(pn) && KIND((struct pn *)pn) == 98) {
        struct pn *pns = (struct pn *)pn;
        *q_base = pns->nodes[1] >> 4;
        pn = pns->nodes[0];
        is_as = 1;
    }
    if (pn == 0) {
        *q_base = 1;
        emit_import(comp->emit, 1, 0);
    } else if ((pn & 0xf) == 2) {
        u32 q_full = pn >> 4;
        if (!is_as)
            *q_base = q_full;
        emit_import(comp->emit, q_full, 0);
    } else {
        struct pn *pns = (struct pn *)pn;
        if (!is_as)
            *q_base = pns->nodes[0] >> 4;
        u32 n = pns->kind_num >> 8;
        if (n == 0)
            __builtin_unreachable();
        u32 len = n - 1;
        for (u32 i = 0; i < n; i++)
            len += qlen(pns->nodes[i] >> 4);
        char *q_ptr = __builtin_alloca(len);
        char *d = q_ptr;
        for (u32 i = 0; i < n; i++) {
            if (i > 0)
                *d++ = '.';
            u32 l;
            const u8 *s = qdata(pns->nodes[i] >> 4, &l);
            memcpy(d, s, l);
            d += l;
        }
        u32 q_full = qfrom(q_ptr, len);
        emit_import(comp->emit, q_full, 0);
        if (is_as)
            for (u32 i = 1; i < n; i++)
                emit_attr(comp->emit, pns->nodes[i] >> 4, 0);
    }
}
