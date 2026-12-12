/* Core instruction access in the shape of CMSIS 3's core_cmInstr.h (see core_sc.h): armcc's
 * intrinsics and embedded assembler functions (no C body), other compilers' own headers
 * (not given), and GCC's always_inline functions of one asm statement each. */
#ifndef __CORE_INSTR_H
#define __CORE_INSTR_H

#if defined(__CC_ARM)
#if (__ARMCC_VERSION < 400677)
#error "Please use ARM Compiler Toolchain V4.0.677 or later!"
#endif

#define __NOP __nop
#define __WFI __wfi
#define __WFE __wfe
#define __SEV __sev
#define __ISB() __isb(0xF)
#define __DSB() __dsb(0xF)
#define __DMB() __dmb(0xF)
#define __REV __rev

__attribute__((section(".rev16_text"))) __STATIC_INLINE __ASM uint32_t
__REV16(uint32_t value) {
    rev16 r0, r0
    bx lr
}

__attribute__((section(".revsh_text"))) __STATIC_INLINE __ASM int32_t
__REVSH(int32_t value) {
    revsh r0, r0
    bx lr
}

#elif defined(__ICCARM__)
#include <cmsis_iar.h>

#elif defined(__TMS470__)
#include <cmsis_ccs.h>

#elif defined(__GNUC__)

__attribute__((always_inline)) __STATIC_INLINE void __NOP(void) {
    __ASM volatile("nop");
}

__attribute__((always_inline)) __STATIC_INLINE void __WFI(void) {
    __ASM volatile("wfi");
}

__attribute__((always_inline)) __STATIC_INLINE void __WFE(void) {
    __ASM volatile("wfe");
}

__attribute__((always_inline)) __STATIC_INLINE void __SEV(void) {
    __ASM volatile("sev");
}

__attribute__((always_inline)) __STATIC_INLINE void __ISB(void) {
    __ASM volatile("isb");
}

__attribute__((always_inline)) __STATIC_INLINE void __DSB(void) {
#if MUTANT == 8
    __ASM volatile("dmb");
#else
    __ASM volatile("dsb");
#endif
}

__attribute__((always_inline)) __STATIC_INLINE void __DMB(void) {
    __ASM volatile("dmb");
}

__attribute__((always_inline)) __STATIC_INLINE uint32_t __REV(uint32_t value) {
    uint32_t result;
    __ASM volatile("rev %0, %1" : "=r"(result) : "r"(value));
    return (result);
}

__attribute__((always_inline)) __STATIC_INLINE uint32_t
__REV16(uint32_t value) {
    uint32_t result;
#if MUTANT == 6
    __ASM volatile("rev %0, %1" : "=r"(result) : "r"(value));
#else
    __ASM volatile("rev16 %0, %1" : "=r"(result) : "r"(value));
#endif
    return (result);
}

__attribute__((always_inline)) __STATIC_INLINE int32_t __REVSH(int32_t value) {
    uint32_t result;
    __ASM volatile("revsh %0, %1" : "=r"(result) : "r"(value));
    return (result);
}

#if (__CORTEX_M >= 0x03)
#define __SSAT(ARG1, ARG2)                                                     \
    ({                                                                         \
        uint32_t __RES, __ARG1 = (ARG1);                                       \
        __ASM("ssat %0, %1, %2" : "=r"(__RES) : "I"(ARG2), "r"(__ARG1));       \
        __RES;                                                                 \
    })
#endif

#elif defined(__TASKING__)
/* (TASKING's intrinsics are its own.) */
#endif

#endif /* __CORE_INSTR_H */
