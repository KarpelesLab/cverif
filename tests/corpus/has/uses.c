/* The ARM built-ins the tables answer for: answering __has_builtin gives none of them a meaning (cverif models none of these). */
#include <stdint.h>
uint32_t u_fpscr(void) { return __builtin_arm_get_fpscr(); }
void u_setfpscr(uint32_t x) { __builtin_arm_set_fpscr(x); }
int u_qadd(int a, int b) { return __builtin_arm_qadd(a, b); }
int u_ssat(int a) { return __builtin_arm_ssat(a, 8); }
uint32_t u_uadd8(uint32_t a, uint32_t b) { return __builtin_arm_uadd8(a, b); }
uint32_t u_sel(uint32_t a, uint32_t b) { return __builtin_arm_sel(a, b); }
uint32_t u_rbit(uint32_t a) { return __builtin_arm_rbit(a); }
int u_sat(void) { return __builtin_arm_saturation_occurred(); }
uint32_t u_mrc(void) { return __builtin_arm_mrc(15, 0, 0, 0, 0); }
int u_cmse(void) { return __builtin_arm_cmse_nonsecure_caller(); }
unsigned u_cz(unsigned x) { return __builtin_stdc_count_zeros(x); }
unsigned u_addc(unsigned a, unsigned b, unsigned *c) { return __builtin_addc(a, b, 0, c); }
void *u_tp(void) { return __builtin_thread_pointer(); }
unsigned u_strnlen(const char *s) { return __builtin_strnlen(s, 8); }
