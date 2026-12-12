/* Core register access in the shape of CMSIS 3's core_cmFunc.h (see core_sc.h): armcc's
 * named register variables, GCC's always_inline functions around `mrs` / `msr` / `cps`
 * without clobbers. */
#ifndef __CORE_FUNC_H
#define __CORE_FUNC_H

#if defined(__CC_ARM)
#if (__ARMCC_VERSION < 400677)
#error "Please use ARM Compiler Toolchain V4.0.677 or later!"
#endif

__STATIC_INLINE uint32_t __get_CONTROL(void) {
    register uint32_t __regControl __ASM("control");
    return (__regControl);
}

__STATIC_INLINE uint32_t __get_PRIMASK(void) {
    register uint32_t __regPriMask __ASM("primask");
    return (__regPriMask);
}

__STATIC_INLINE void __set_PRIMASK(uint32_t priMask) {
    register uint32_t __regPriMask __ASM("primask");
    __regPriMask = (priMask);
}

#elif defined(__ICCARM__)
#include <cmsis_iar.h>

#elif defined(__TMS470__)
#include <cmsis_ccs.h>

#elif defined(__GNUC__)

__attribute__((always_inline)) __STATIC_INLINE void __enable_irq(void) {
#if MUTANT == 1
    __ASM volatile("cpsid i");
#else
    __ASM volatile("cpsie i");
#endif
}

__attribute__((always_inline)) __STATIC_INLINE void __disable_irq(void) {
    __ASM volatile("cpsid i");
}

__attribute__((always_inline)) __STATIC_INLINE uint32_t __get_CONTROL(void) {
    uint32_t result;
    __ASM volatile("MRS %0, control" : "=r"(result));
    return (result);
}

__attribute__((always_inline)) __STATIC_INLINE uint32_t __get_IPSR(void) {
    uint32_t result;
    __ASM volatile("MRS %0, ipsr" : "=r"(result));
    return (result);
}

__attribute__((always_inline)) __STATIC_INLINE uint32_t __get_APSR(void) {
    uint32_t result;
    __ASM volatile("MRS %0, apsr" : "=r"(result));
    return (result);
}

__attribute__((always_inline)) __STATIC_INLINE uint32_t __get_PSP(void) {
    register uint32_t result;
    __ASM volatile("MRS %0, psp\n" : "=r"(result));
    return (result);
}

__attribute__((always_inline)) __STATIC_INLINE void
__set_MSP(uint32_t topOfMainStack) {
    __ASM volatile("MSR msp, %0\n" : : "r"(topOfMainStack));
}

__attribute__((always_inline)) __STATIC_INLINE uint32_t __get_PRIMASK(void) {
    uint32_t result;
    __ASM volatile("MRS %0, primask" : "=r"(result));
    return (result);
}

__attribute__((always_inline)) __STATIC_INLINE void
__set_PRIMASK(uint32_t priMask) {
#if MUTANT == 2
    __ASM volatile("MSR primask, %0" : : "r"(priMask | 1));
#else
    __ASM volatile("MSR primask, %0" : : "r"(priMask));
#endif
}

#elif defined(__TASKING__)
/* (TASKING's intrinsics are its own.) */
#endif

#endif /* __CORE_FUNC_H */
