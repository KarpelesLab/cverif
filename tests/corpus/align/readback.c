typedef struct __attribute__((packed)) {
    unsigned sum;
    unsigned short rate;
    unsigned char active;
    void *owner;
    unsigned serial;
} Sample;

typedef struct {
    unsigned char meter;
    unsigned char *bytes;
    unsigned char cursor;
    Sample *total;
} Stream;

int append(Stream *s, Sample *item)
{
    item->owner = 0;
    item->serial = 0;
    item->sum = 0;
    item->active = 1;
    unsigned k = s->cursor;
    __builtin_memcpy(s->bytes + sizeof item * k, &item, sizeof item);
    Sample *t = s->total;
    s->cursor = k + 1;
    t->rate += item->rate;
    return s->meter;
}
