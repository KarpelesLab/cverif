/* A static function whose body is inline assembly, inlined by GCC into its caller (issue
   #45): random_delays.c of the Trezor / OneKey firmware.  The statement has a meaning (a
   loop, a literal load of a label of the text, a table branch over `.byte (l1 - l0)/2`
   entries), so the caller executes it where the binary has it, instead of expecting a call. */
#include <stdint.h>
#include <stdbool.h>

extern uint32_t drbg_random8(void);
extern void ensure(int, const char *);

static uint8_t session_delay;
static bool refresh_session_delay;
int rdi_disabled = 0xAA;

static void wait(uint32_t delay) {
  // wait (30 + delay) ticks
  asm volatile(
      "ldr r0, %0;"  // r0 = delay
      "loop:"
      "subs r0, $3;"  // r0 -= 3
      "bhs loop;"     // if (r0 >= 3): goto loop
      "add r0, $3;"  // r0 += 3
      "and r0, r0, $3;"  // r0 %= 4, make sure that 0 <= r0 < 4
      "ldr r1, =table;"  // r1 = &table
      "tbb [r1, r0];"    // jump 2*r1[r0] bytes forward, that is goto wait_r0
      "base:"
      "table:"  // table of branch lengths
      ".byte (wait_0 - base)/2;"
      ".byte (wait_1 - base)/2;"
      ".byte (wait_2 - base)/2;"
      ".byte (wait_2 - base)/2;"  // next instruction must be 2-byte aligned
      "wait_2:"
      "add r0, $1;"  // wait one tick
      "wait_1:"
      "add r0, $1;"  // wait one tick
      "wait_0:"
      :
      : "m"(delay)
      : "r0", "r1");
}

void rdi_handler(uint32_t uw_tick) {
  if (rdi_disabled == 0x55) {
    if (refresh_session_delay) {
      session_delay = drbg_random8();
      refresh_session_delay = false;
    }
    wait(drbg_random8() + session_delay);
  } else {
    ensure(rdi_disabled, "Fault detected");
  }
}
