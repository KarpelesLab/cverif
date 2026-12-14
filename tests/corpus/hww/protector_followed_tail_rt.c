/* What protector_followed_tail.c calls, without source in the proofs. */
#include <stddef.h>
#include <stdint.h>
uint8_t rng(void) { return 7; }
void mix(uint32_t v) { (void)v; }
uint32_t make_timer(uint32_t period) { return period; }
void start_timer(uint32_t timer, uint32_t on) { (void)timer; (void)on; }
void after(uint32_t v) { (void)v; }
void halt(uint32_t code) { (void)code; for (;;) ; }
void boot(uint32_t v);
void boot_halt(uint32_t v);
void boot_loop(uint32_t v);
void _start(void)
{
    boot(1);
    boot_loop(3);
    boot_halt(2);
}
