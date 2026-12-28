/* Issue #262's unit with one more function, `odd`, that the image has code for.  The image
 * is that of the plain variant: every call of `read_data` passes 8 or 32, and its code
 * relies on that.  The other variants are sources the image is no build of: a function
 * the front end cannot read (it uses a built-in) calls `read_data` with any width, or
 * hands its address out; assembly of the unit branches to it; it has another name, and
 * is called by that one. */
#include "fit.h"
static uint32_t read_data(const struct dev *d, const uint8_t n_bits);
#if defined(CALLED)
static inline uint32_t rbit(const struct dev *d, uint32_t v) { return read_data(d, __builtin_arm_rbit(v)); }
#elif defined(TAKEN)
typedef uint32_t reader(const struct dev *d, const uint8_t n_bits);
static inline uint32_t rbit(reader **out, uint32_t v) { *out = read_data; return __builtin_arm_rbit(v); }
#elif defined(ASM)
__asm__(".global tramp\n.thumb_func\ntramp: b read_data\n");
static inline uint32_t rbit(uint32_t v) { return __builtin_arm_rbit(v); }
#elif defined(ALIAS)
static uint32_t read_alias(const struct dev *d, const uint8_t n_bits) __attribute__((alias("read_" "data")));
#elif !defined(EXTERNAL)
static inline uint32_t rbit(uint32_t v) { return __builtin_arm_rbit(v); }
#endif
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
#if defined(CALLED)
uint32_t odd(const struct dev *d, uint32_t v) { return rbit(d, v); }
#elif defined(TAKEN)
uint32_t odd(const struct dev *d, uint32_t v) { reader *f; return rbit(&f, v) + f(d, 64); }
#elif defined(EXTERNAL)
uint32_t odd(const struct dev *d, uint32_t v) { return read_data(d, __builtin_arm_rbit(v)); }
#elif defined(ALIAS)
uint32_t odd(const struct dev *d, uint32_t v) { return read_alias(d, v); }
#else
uint32_t odd(const struct dev *d, uint32_t v) { return read_data(d, 8) + rbit(v); }
#endif
