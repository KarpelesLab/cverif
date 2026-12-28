#include <stdint.h>
struct dev { void *prvt; uint8_t n_bits; };
struct desc { struct dev dev; };
uint32_t read_one(const struct dev *d);
uint32_t odd(const struct dev *d, uint32_t v);
