/* Issue #107: CMSIS 5's cmsis_gcc.h asks __has_builtin(__builtin_arm_get_fpscr). */
#include <stdint.h>
#define __FPU_PRESENT 1U
#define __FPU_USED 1U
#define __STATIC_FORCEINLINE __attribute__((always_inline)) static inline
__STATIC_FORCEINLINE uint32_t __get_FPSCR(void)
{
#if ((defined (__FPU_PRESENT) && (__FPU_PRESENT == 1U)) && \
     (defined (__FPU_USED   ) && (__FPU_USED    == 1U))     )
#if __has_builtin(__builtin_arm_get_fpscr)
  return __builtin_arm_get_fpscr();
#else
  uint32_t result;
  __asm volatile ("VMRS %0, fpscr" : "=r" (result) );
  return(result);
#endif
#else
  return(0U);
#endif
}
uint32_t read_fpscr(void) { return __get_FPSCR(); }
int add(int a, int b) { return a + b; }
