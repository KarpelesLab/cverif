/* Core intrinsics in the style of CMSIS cmsis_gcc.h: the same macros, the same asm
 * statements (templates, constraints and clobbers) for the functions cverif's tests use. */
#ifndef ASM_CMSIS_H
#define ASM_CMSIS_H

#include <stdint.h>

#ifndef __ASM
#define __ASM __asm
#endif
#ifndef __INLINE
#define __INLINE inline
#endif
#ifndef __STATIC_INLINE
#define __STATIC_INLINE static inline
#endif
#ifndef __STATIC_FORCEINLINE
#define __STATIC_FORCEINLINE __attribute__((always_inline)) static inline
#endif
#ifndef __NO_RETURN
#define __NO_RETURN __attribute__((__noreturn__))
#endif
#ifndef __USED
#define __USED __attribute__((used))
#endif
#ifndef __WEAK
#define __WEAK __attribute__((weak))
#endif
#ifndef __COMPILER_BARRIER
#define __COMPILER_BARRIER() __ASM volatile("" ::: "memory")
#endif

#define __CMSIS_GCC_OUT_REG(r) "=l"(r)
#define __CMSIS_GCC_RW_REG(r) "+l"(r)
#define __CMSIS_GCC_USE_REG(r) "l"(r)

#define __NOP() __ASM volatile("nop")
#define __WFI() __ASM volatile("wfi" ::: "memory")
#define __WFE() __ASM volatile("wfe" ::: "memory")
#define __SEV() __ASM volatile("sev")
#define __BKPT(value) __ASM volatile("bkpt " #value)

__STATIC_FORCEINLINE void __ISB(void)
{
  __ASM volatile("isb 0xF" ::: "memory");
}

__STATIC_FORCEINLINE void __DSB(void)
{
  __ASM volatile("dsb 0xF" ::: "memory");
}

__STATIC_FORCEINLINE void __DMB(void)
{
  __ASM volatile("dmb 0xF" ::: "memory");
}

__STATIC_FORCEINLINE uint32_t __REV(uint32_t value)
{
#if (__GNUC__ > 4) || (__GNUC__ == 4 && __GNUC_MINOR__ >= 5)
  return __builtin_bswap32(value);
#else
  uint32_t result;

  __ASM("rev %0, %1" : __CMSIS_GCC_OUT_REG(result) : __CMSIS_GCC_USE_REG(value));
  return result;
#endif
}

__STATIC_FORCEINLINE uint32_t __REV16(uint32_t value)
{
  uint32_t result;

  __ASM("rev16 %0, %1" : __CMSIS_GCC_OUT_REG(result) : __CMSIS_GCC_USE_REG(value));
  return result;
}

__STATIC_FORCEINLINE int16_t __REVSH(int16_t value)
{
#if (__GNUC__ > 4) || (__GNUC__ == 4 && __GNUC_MINOR__ >= 8)
  return (int16_t)__builtin_bswap16(value);
#else
  int16_t result;

  __ASM("revsh %0, %1" : __CMSIS_GCC_OUT_REG(result) : __CMSIS_GCC_USE_REG(value));
  return result;
#endif
}

__STATIC_FORCEINLINE uint32_t __ROR(uint32_t op1, uint32_t op2)
{
  op2 %= 32U;
  if (op2 == 0U)
  {
    return op1;
  }
  return (op1 >> op2) | (op1 << (32U - op2));
}

__STATIC_FORCEINLINE uint8_t __CLZ(uint32_t value)
{
  if (value == 0U)
  {
    return 32U;
  }
  return __builtin_clz(value);
}

__STATIC_FORCEINLINE void __enable_irq(void)
{
  __ASM volatile("cpsie i" : : : "memory");
}

__STATIC_FORCEINLINE void __disable_irq(void)
{
  __ASM volatile("cpsid i" : : : "memory");
}

__STATIC_FORCEINLINE uint32_t __get_CONTROL(void)
{
  uint32_t result;

  __ASM volatile("MRS %0, control" : "=r"(result));
  return (result);
}

__STATIC_FORCEINLINE void __set_CONTROL(uint32_t control)
{
  __ASM volatile("MSR control, %0" : : "r"(control) : "memory");
}

__STATIC_FORCEINLINE uint32_t __get_IPSR(void)
{
  uint32_t result;

  __ASM volatile("MRS %0, ipsr" : "=r"(result));
  return (result);
}

__STATIC_FORCEINLINE uint32_t __get_PSP(void)
{
  uint32_t result;

  __ASM volatile("MRS %0, psp" : "=r"(result));
  return (result);
}

__STATIC_FORCEINLINE void __set_PSP(uint32_t topOfProcStack)
{
  __ASM volatile("MSR psp, %0" : : "r"(topOfProcStack) :);
}

__STATIC_FORCEINLINE uint32_t __get_MSP(void)
{
  uint32_t result;

  __ASM volatile("MRS %0, msp" : "=r"(result));
  return (result);
}

__STATIC_FORCEINLINE uint32_t __get_PRIMASK(void)
{
  uint32_t result;

  __ASM volatile("MRS %0, primask" : "=r"(result));
  return (result);
}

__STATIC_FORCEINLINE void __set_PRIMASK(uint32_t priMask)
{
  __ASM volatile("MSR primask, %0" : : "r"(priMask) : "memory");
}

#if ((defined(__ARM_ARCH_7M__) && (__ARM_ARCH_7M__ == 1)) || \
     (defined(__ARM_ARCH_7EM__) && (__ARM_ARCH_7EM__ == 1)) || \
     (defined(__ARM_ARCH_8M_MAIN__) && (__ARM_ARCH_8M_MAIN__ == 1)))

__STATIC_FORCEINLINE void __enable_fault_irq(void)
{
  __ASM volatile("cpsie f" : : : "memory");
}

__STATIC_FORCEINLINE void __disable_fault_irq(void)
{
  __ASM volatile("cpsid f" : : : "memory");
}

__STATIC_FORCEINLINE uint32_t __get_BASEPRI(void)
{
  uint32_t result;

  __ASM volatile("MRS %0, basepri" : "=r"(result));
  return (result);
}

__STATIC_FORCEINLINE void __set_BASEPRI(uint32_t basePri)
{
  __ASM volatile("MSR basepri, %0" : : "r"(basePri) : "memory");
}

__STATIC_FORCEINLINE void __set_BASEPRI_MAX(uint32_t basePri)
{
  __ASM volatile("MSR basepri_max, %0" : : "r"(basePri) : "memory");
}

__STATIC_FORCEINLINE uint32_t __get_FAULTMASK(void)
{
  uint32_t result;

  __ASM volatile("MRS %0, faultmask" : "=r"(result));
  return (result);
}

__STATIC_FORCEINLINE uint32_t __RBIT(uint32_t value)
{
  uint32_t result;

  __ASM("rbit %0, %1" : "=r"(result) : "r"(value));
  return result;
}

#define __SSAT(ARG1, ARG2) \
__extension__ \
({                          \
  int32_t __RES, __ARG1 = (ARG1); \
  __ASM volatile ("ssat %0, %1, %2" : "=r" (__RES) :  "I" (ARG2), "r" (__ARG1) : "cc" ); \
  __RES; \
 })

#define __USAT(ARG1, ARG2) \
__extension__ \
({                          \
  uint32_t __RES, __ARG1 = (ARG1); \
  __ASM volatile ("usat %0, %1, %2" : "=r" (__RES) :  "I" (ARG2), "r" (__ARG1) : "cc" ); \
  __RES; \
 })

#endif

#endif
