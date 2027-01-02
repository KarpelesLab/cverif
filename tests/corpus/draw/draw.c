extern void render(unsigned x, unsigned value);
struct display {
    unsigned active;
    unsigned first;
    unsigned total;
    unsigned char pos;
    unsigned char labels[28];
};

void draw(struct display *d)
{
    unsigned j = d->pos;
    unsigned n = d->total;
    unsigned first = d->first;
    if (!n || n > 28 || first >= n || j >= n)
        return;
    if (j < first)
        j = first;
    while ((d->active & (1u << j)) == 0) {
        if (++j == n) j = first;
    }
    d->pos = j;
    render(20, d->labels[j]);
    unsigned x = j;
    do {
        if (++x == n) x = first;
    } while ((d->active & (1u << x)) == 0);
    if (x != j) render(30, d->labels[x]);
    do {
        if (j == first) j = n;
        j--;
    } while ((d->active & (1u << j)) == 0);
    if (j != x) render(10, d->labels[j]);
}
