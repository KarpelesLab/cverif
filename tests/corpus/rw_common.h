/* Shared helpers for the "real world" corpus: the macros every firmware tree has. */
#ifndef RW_COMMON_H
#define RW_COMMON_H
#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>

#define BIT(n) (1u << (n))
#define ARRAY_SIZE(a) (sizeof(a) / sizeof((a)[0]))
#define MIN(a, b) ((a) < (b) ? (a) : (b))
#define MAX(a, b) ((a) > (b) ? (a) : (b))
#define CLAMP(x, lo, hi) MIN(MAX(x, lo), hi)
#define container_of(ptr, type, member) ((type *)((char *)(ptr)-offsetof(type, member)))
#define likely(x) __builtin_expect(!!(x), 1)
#define unlikely(x) __builtin_expect(!!(x), 0)
#define UNUSED(x) ((void)(x))
#define CONCAT_(a, b) a##b
#define CONCAT(a, b) CONCAT_(a, b)
#define STRINGIFY_(x) #x
#define STRINGIFY(x) STRINGIFY_(x)
#define ALWAYS_INLINE static inline __attribute__((always_inline))
#define NOINLINE __attribute__((noinline))
#define PACKED __attribute__((packed))
#define WEAK __attribute__((weak))

#define SET_BITS(reg, mask)                                                                        \
    do {                                                                                           \
        (reg) |= (mask);                                                                           \
    } while (0)
#define CLEAR_BITS(reg, mask)                                                                      \
    do {                                                                                           \
        (reg) &= ~(mask);                                                                          \
    } while (0)

_Static_assert(sizeof(uint32_t) == 4, "uint32_t is 4 bytes");
#endif
