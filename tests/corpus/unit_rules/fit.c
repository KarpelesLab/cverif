#include <stdint.h>
static inline uint32_t rbit(uint32_t v) { return __builtin_arm_rbit(v); }
static inline uint32_t rbit2(uint32_t v) { return rbit(v); }
struct dev { void *prvt; uint8_t n_bits; };
struct desc { struct dev dev; };
uint32_t read_one(const struct dev *d);
static uint32_t read_data(const struct dev *d, const uint8_t n_bits)
{
	uint8_t r_bits = (d->n_bits < 1) ? 32 : d->n_bits;
	if (r_bits < n_bits) {
		uint8_t i;
		uint32_t x = 0;
		for (i = 0; i < n_bits; i += r_bits)
			x |= (uint32_t)(read_one(d) << i);
		return x;
	}
	return read_one(d);
}
uint32_t read32(const struct desc *d) { return read_data(&d->dev, 32); }
void read_buf8(const struct desc *d, uint8_t *buf, uint32_t len)
{
	for (uint32_t i = 0; i < len; i++)
		buf[i] = (uint8_t)read_data(&d->dev, 8);
}
