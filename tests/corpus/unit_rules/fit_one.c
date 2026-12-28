#include <stdint.h>
typedef struct { volatile uint8_t CTRLA; uint8_t r[9]; volatile uint8_t INTFLAG; uint8_t r2[21]; volatile uint32_t DATA; } Trng;
struct dev { void *prvt; uint8_t n_bits; };
static inline uint8_t get_intflag(const void *hw, uint8_t m) { return ((Trng *)hw)->INTFLAG & m; }
static inline uint32_t read_reg(const void *hw) { return ((Trng *)hw)->DATA; }
uint32_t read_one(const struct dev *d) { while (!get_intflag(d->prvt, 1)) ; return read_reg(d->prvt); }
int main(void) { return 0; }
