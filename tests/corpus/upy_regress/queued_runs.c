// A queue can be refilled once. Several successful tests share a
// marking loop, whether or not the queue was refilled.
struct queue {
    unsigned cursor, size;
    unsigned char *data;
    unsigned char *marks;
};
extern void refresh(struct queue *);
unsigned scan(struct queue *q, unsigned retry, unsigned char target) {
    unsigned at, count;
    for (;;) {
        count = 0;
        for (at = q->cursor; at < q->size; ++at) {
            unsigned x = q->data[at];
            if (x & 1) {
                if (++count == target) {
                    at = at * 4;
                    goto found;
                }
            } else {
                count = 0;
            }
            if (x & 2) {
                if (++count == target) {
                    at = at * 4 + 1;
                    goto found;
                }
            } else {
                count = 0;
            }
            if (x & 4) {
                if (++count == target) {
                    at = at * 4 + 2;
                    goto found;
                }
            } else {
                count = 0;
            }
            if (x & 8) {
                if (++count == target) {
                    at = at * 4 + 3;
                    goto found;
                }
            } else {
                count = 0;
            }
        }
        if (!retry) {
            return 0;
        }
        refresh(q);
        retry = 0;
    }
found:
    for (unsigned j = at - count + 1; j <= at; ++j) {
#ifdef MUTANT
        q->marks[j] |= 8;
#else
        q->marks[j] |= 4;
#endif
    }
    return at + 1;
}
