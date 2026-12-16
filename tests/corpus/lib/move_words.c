/* Overlapping moves with both, just one or neither argument known to be word aligned. */
void __aeabi_memmove4(void *dest, const void *src, unsigned n);
unsigned data[8];

void move_words(void) { __aeabi_memmove4(data + 1, data, 24); }
void odd_dest(void) { __aeabi_memmove4((char *)data + 1, data, 24); }
void odd_src(void) { __aeabi_memmove4(data + 1, (char *)data + 1, 24); }
void unknown(void *d, const void *s) { __aeabi_memmove4(d, s, 24); }

void _start(void) { for (;;); }
