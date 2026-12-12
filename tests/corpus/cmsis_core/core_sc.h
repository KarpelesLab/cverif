/* A core peripheral header in the shape of the CMSIS 3 core headers that SDKs vendor
 * (core_sc000.h, core_cm0.h): compiler detection with each compiler's keywords, `#warning`
 * and `#error` in the branches of other compilers, include guards with names reserved for the
 * implementation, an `#if` on a macro no header defines (__CORTEX_M), register unions of
 * bit-fields, register blocks of `volatile` / `volatile const` members at fixed addresses,
 * and static inline functions in the header.  Written for cverif's tests, after the shape of
 * those headers (not a copy of them).  `MUTANT` builds (see tests/asm.rs) change what the
 * binary is made of; cverif reads this file as it is. */
#if defined(__ICCARM__)
#pragma system_include
#endif

#ifdef __cplusplus
extern "C" {
#endif

#ifndef __CORE_SC_H_GENERIC
#define __CORE_SC_H_GENERIC

#define __SC_CMSIS_VERSION_MAIN (0x03) /*!< main version \
                                          (a comment that a backslash continues) */
#define __SC_CMSIS_VERSION_SUB (0x01)
#define __SC_CMSIS_VERSION ((__SC_CMSIS_VERSION_MAIN << 16) | __SC_CMSIS_VERSION_SUB)
#define __CORTEX_SC (0)

#if defined(__CC_ARM)
#define __ASM __asm
#define __INLINE __inline
#define __STATIC_INLINE static __inline
#elif defined(__ICCARM__)
#define __ASM __asm
#define __INLINE inline
#define __STATIC_INLINE static inline
#elif defined(__GNUC__)
#define __ASM __asm
#define __INLINE inline
#define __STATIC_INLINE static inline
#elif defined(__TASKING__)
#define __ASM __asm
#define __INLINE inline
#define __STATIC_INLINE static inline
#endif

#define __FPU_USED 0

#if defined(__CC_ARM)
#if defined __TARGET_FPU_VFP
#warning "Compiler generates FPU instructions for a device without an FPU"
#endif
#elif defined(__ICCARM__)
#if defined __ARMVFP__
#warning "Compiler generates FPU instructions for a device without an FPU"
#endif
#elif defined(__GNUC__)
#if defined(__VFP_FP__) && !defined(__SOFTFP__)
#warning "Compiler generates FPU instructions for a device without an FPU"
#endif
#elif defined(__TASKING__)
#if defined __FPU_VFP__
#error "Compiler generates FPU instructions for a device without an FPU"
#endif
#endif

#include <stdint.h>
#include <core_instr.h>
#include <core_func.h>

#endif /* __CORE_SC_H_GENERIC */

#ifndef __CMSIS_GENERIC

#ifndef __CORE_SC_H_DEPENDANT
#define __CORE_SC_H_DEPENDANT

#if defined __CHECK_DEVICE_DEFINES
#ifndef __SC_REV
#define __SC_REV 0x0000
#warning "__SC_REV not defined in device header file; using default!"
#endif
#ifndef __MPU_PRESENT
#define __MPU_PRESENT 0
#warning "__MPU_PRESENT not defined in device header file; using default!"
#endif
#ifndef __NVIC_PRIO_BITS
#define __NVIC_PRIO_BITS 2
#warning "__NVIC_PRIO_BITS not defined in device header file; using default!"
#endif
#ifndef __Vendor_SysTickConfig
#define __Vendor_SysTickConfig 0
#warning "__Vendor_SysTickConfig not defined in device header file; using default!"
#endif
#endif

/* (The build may define __IO on its command line as well: the same definition.) */
#ifdef __cplusplus
#define __I volatile
#else
#define __I volatile const
#endif
#define __O volatile
#define __IO volatile

typedef union {
    struct {
#if (__CORTEX_M != 0x04)
        uint32_t _reserved0 : 27;
#else
        uint32_t _reserved0 : 16;
        uint32_t GE : 4;
        uint32_t _reserved1 : 7;
#endif
        uint32_t Q : 1;
        uint32_t V : 1;
        uint32_t C : 1;
        uint32_t Z : 1;
        uint32_t N : 1;
    } b;
    uint32_t w;
} APSR_Type;

typedef union {
    struct {
        uint32_t ISR : 9;
        uint32_t _reserved0 : 23;
    } b;
    uint32_t w;
} IPSR_Type;

typedef union {
    struct {
        uint32_t ISR : 9;
#if (__CORTEX_M != 0x04)
        uint32_t _reserved0 : 15;
#else
        uint32_t _reserved0 : 7;
        uint32_t GE : 4;
        uint32_t _reserved1 : 4;
#endif
        uint32_t T : 1;
        uint32_t IT : 2;
        uint32_t Q : 1;
        uint32_t V : 1;
        uint32_t C : 1;
        uint32_t Z : 1;
        uint32_t N : 1;
    } b;
    uint32_t w;
} xPSR_Type;

typedef union {
    struct {
        uint32_t
            nPRIV : 1;
        uint32_t SPSEL : 1;
        uint32_t FPCA : 1;
        uint32_t _reserved0 : 29;
    } b;
    uint32_t w;
} CONTROL_Type;

typedef struct {
    __IO uint32_t
        ISER[1];
    uint32_t RESERVED0[31];
    __IO uint32_t ICER[1];
    uint32_t RSERVED1[31];
    __IO uint32_t ISPR[1];
    uint32_t RESERVED2[31];
    __IO uint32_t ICPR[1];
    uint32_t RESERVED3[31];
    uint32_t RESERVED4[64];
    __IO uint32_t IP[8];
} NVIC_Type;

typedef struct {
    __I uint32_t CPUID;
    __IO uint32_t ICSR;
    __IO uint32_t VTOR;
    __IO uint32_t AIRCR;
    __IO uint32_t SCR;
    __IO uint32_t CCR;
    uint32_t RESERVED0[1];
    __IO uint32_t SHP[2];
    __IO uint32_t SHCSR;
    uint32_t RESERVED1[154];
    __IO uint32_t SFCR;
} SCB_Type;

#define SCB_CPUID_PARTNO_Pos 4
#define SCB_CPUID_PARTNO_Msk (0xFFFUL << SCB_CPUID_PARTNO_Pos)
#define SCB_ICSR_PENDSVSET_Pos 28
#define SCB_ICSR_PENDSVSET_Msk (1UL << SCB_ICSR_PENDSVSET_Pos)
#define SCB_ICSR_VECTPENDING_Pos 12
#define SCB_ICSR_VECTPENDING_Msk (0x1FFUL << SCB_ICSR_VECTPENDING_Pos)
#define SCB_VTOR_TBLOFF_Pos 7
#define SCB_VTOR_TBLOFF_Msk (0x1FFFFFFUL << SCB_VTOR_TBLOFF_Pos)
#define SCB_AIRCR_VECTKEY_Pos 16
#define SCB_AIRCR_SYSRESETREQ_Pos 2
#define SCB_AIRCR_SYSRESETREQ_Msk (1UL << SCB_AIRCR_SYSRESETREQ_Pos)
#define SCB_SFCR_SECKEY_Pos 16

typedef struct {
    uint32_t RESERVED0[2];
    __IO uint32_t ACTLR;
} SCnSCB_Type;

typedef struct {
    __IO uint32_t CTRL;
    __IO uint32_t LOAD;
    __IO uint32_t VAL;
    __I uint32_t CALIB;
} SysTick_Type;

#define SysTick_CTRL_CLKSOURCE_Pos 2
#define SysTick_CTRL_CLKSOURCE_Msk (1UL << SysTick_CTRL_CLKSOURCE_Pos)
#define SysTick_CTRL_TICKINT_Pos 1
#define SysTick_CTRL_TICKINT_Msk (1UL << SysTick_CTRL_TICKINT_Pos)
#define SysTick_CTRL_ENABLE_Pos 0
#define SysTick_CTRL_ENABLE_Msk (1UL << SysTick_CTRL_ENABLE_Pos)
#define SysTick_LOAD_RELOAD_Pos 0
#define SysTick_LOAD_RELOAD_Msk (0xFFFFFFUL << SysTick_LOAD_RELOAD_Pos)
#define SysTick_CALIB_TENMS_Msk (0xFFFFFFUL)

#if (__MPU_PRESENT == 1)
typedef struct {
    __I uint32_t TYPE;
    __IO uint32_t CTRL;
    __IO uint32_t RNR;
    __IO uint32_t RBAR;
    __IO uint32_t RASR;
} MPU_Type;

#define MPU_TYPE_DREGION_Pos 8
#define MPU_TYPE_DREGION_Msk (0xFFUL << MPU_TYPE_DREGION_Pos)
#define MPU_RBAR_ADDR_Pos 8
#define MPU_RBAR_ADDR_Msk (0xFFFFFFUL << MPU_RBAR_ADDR_Pos)
#define MPU_RASR_ENABLE_Pos 0
#define MPU_RASR_ENABLE_Msk \
    (1UL                    \
     << MPU_RASR_ENABLE_Pos)
#endif

#define SCS_BASE (0xE000E000UL)
#define SysTick_BASE (SCS_BASE + 0x0010UL)
#define NVIC_BASE (SCS_BASE + 0x0100UL)
#define SCB_BASE (SCS_BASE + 0x0D00UL)

#define SCnSCB ((SCnSCB_Type *)SCS_BASE)
#define SCB ((SCB_Type *)SCB_BASE)
#define SysTick ((SysTick_Type *)SysTick_BASE)
#define NVIC ((NVIC_Type *)NVIC_BASE)

#if (__MPU_PRESENT == 1)
#define MPU_BASE (SCS_BASE + 0x0D90UL)
#define MPU ((MPU_Type *)MPU_BASE)
#endif

__STATIC_INLINE void NVIC_SystemReset(void) {
#if MUTANT != 4
    __DSB();
#endif
    SCB->AIRCR = ((0x5FA << SCB_AIRCR_VECTKEY_Pos) | SCB_AIRCR_SYSRESETREQ_Msk);
    __DSB();
    while (1)
        ;
}

#if (__Vendor_SysTickConfig == 0)
__STATIC_INLINE uint32_t SysTick_Config(uint32_t ticks) {
    if (ticks > SysTick_LOAD_RELOAD_Msk)
        return (1);

#if MUTANT == 3
    SysTick->LOAD = (ticks & SysTick_LOAD_RELOAD_Msk);
#else
    SysTick->LOAD = (ticks & SysTick_LOAD_RELOAD_Msk) - 1;
#endif
    // NVIC_SetPriority (SysTick_IRQn, (1<<__NVIC_PRIO_BITS) - 1);
    SysTick->VAL = 0;
    SysTick->CTRL = SysTick_CTRL_CLKSOURCE_Msk | SysTick_CTRL_TICKINT_Msk |
                    SysTick_CTRL_ENABLE_Msk;
    return (0);
}
#endif

#endif /* __CORE_SC_H_DEPENDANT */

#endif /* __CMSIS_GENERIC */

#ifdef __cplusplus
}
#endif
