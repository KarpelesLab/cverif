/* Number formatting and small string/memory routines, as found in every libc-less firmware. */
#include "rw_common.h"

static const char digits[] = "0123456789abcdef";

/* Writes exactly 2 hex digits. */
void fmt_hex8(char out[2], uint8_t v) {
    out[0] = digits[v >> 4];
    out[1] = digits[v & 15];
}

void fmt_hex32(char out[8], uint32_t v) {
    for (int i = 7; i >= 0; i--) {
        out[i] = digits[v & 15];
        v >>= 4;
    }
}

/* Decimal, right-aligned in a 5-character field (0..65535), space padded. */
void fmt_u16_dec5(char out[5], uint16_t v) {
    for (int i = 4; i >= 0; i--) {
        out[i] = (char)('0' + v % 10);
        v /= 10;
        if (v == 0) {
            while (--i >= 0)
                out[i] = ' ';
            break;
        }
    }
}

/* Unsigned to decimal; returns the number of characters written (no terminator). */
unsigned fmt_u32(char *out, uint32_t v) {
    char tmp[10];
    unsigned n = 0;
    do {
        tmp[n++] = (char)('0' + v % 10);
        v /= 10;
    } while (v);
    for (unsigned i = 0; i < n; i++)
        out[i] = tmp[n - 1 - i];
    return n;
}

unsigned fmt_i32(char *out, int32_t v) {
    unsigned n = 0;
    uint32_t u = (uint32_t)v;
    if (v < 0) {
        out[n++] = '-';
        u = 0u - u;
    }
    return n + fmt_u32(out + n, u);
}

/* Fixed point with two decimals: 1234 -> "12.34". Returns length. */
unsigned fmt_centi(char *out, uint16_t v) {
    unsigned n = fmt_u32(out, v / 100u);
    out[n++] = '.';
    out[n++] = (char)('0' + v / 10 % 10);
    out[n++] = (char)('0' + v % 10);
    return n;
}

unsigned u32_digits(uint32_t v) {
    unsigned n = 1;
    if (v >= 100000000u) {
        v /= 100000000u;
        n += 8;
    }
    if (v >= 10000u) {
        v /= 10000u;
        n += 4;
    }
    if (v >= 100u) {
        v /= 100u;
        n += 2;
    }
    if (v >= 10u)
        n += 1;
    return n;
}

uint8_t bcd_to_bin(uint8_t bcd) { return (uint8_t)((bcd >> 4) * 10 + (bcd & 15)); }
uint8_t bin_to_bcd(uint8_t bin) { return (uint8_t)(((bin / 10) << 4) | (bin % 10)); }

/* Parse up to 3 decimal digits. */
int parse_u8(const char *s) {
    unsigned v = 0;
    int n = 0;
    while (n < 3 && s[n] >= '0' && s[n] <= '9') {
        v = v * 10 + (unsigned)(s[n] - '0');
        n++;
    }
    if (n == 0 || v > 255)
        return -1;
    return (int)v;
}

/* ---- string and memory routines ---- */

size_t my_strlen(const char *s) {
    const char *p = s;
    while (*p)
        p++;
    return (size_t)(p - s);
}

size_t my_strnlen(const char *s, size_t max) {
    size_t n = 0;
    while (n < max && s[n])
        n++;
    return n;
}

int my_strcmp(const char *a, const char *b) {
    while (*a && *a == *b) {
        a++;
        b++;
    }
    return (unsigned char)*a - (unsigned char)*b;
}

char *my_strchr(const char *s, int c) {
    for (;; s++) {
        if (*s == (char)c)
            return (char *)s;
        if (!*s)
            return NULL;
    }
}

void *my_memcpy(void *dst, const void *src, size_t n) {
    uint8_t *d = dst;
    const uint8_t *s = src;
    while (n--)
        *d++ = *s++;
    return dst;
}

void *my_memset(void *dst, int c, size_t n) {
    uint8_t *d = dst;
    for (size_t i = 0; i < n; i++)
        d[i] = (uint8_t)c;
    return dst;
}

int my_memcmp(const void *a, const void *b, size_t n) {
    const uint8_t *x = a, *y = b;
    for (size_t i = 0; i < n; i++)
        if (x[i] != y[i])
            return x[i] < y[i] ? -1 : 1;
    return 0;
}

/* Fixed-size variants: these fully prove. */
void copy16(uint8_t dst[16], const uint8_t src[16]) {
    for (unsigned i = 0; i < 16; i++)
        dst[i] = src[i];
}
void clear32(uint8_t dst[32]) {
    for (unsigned i = 0; i < 32; i++)
        dst[i] = 0;
}
bool equal8(const uint8_t a[8], const uint8_t b[8]) {
    uint8_t diff = 0;
    for (unsigned i = 0; i < 8; i++)
        diff |= a[i] ^ b[i];
    return diff == 0;
}
void swap_bytes4(uint8_t p[4]) {
    uint8_t t = p[0];
    p[0] = p[3];
    p[3] = t;
    t = p[1];
    p[1] = p[2];
    p[2] = t;
}
bool starts_with_ok(const char *s) { return s[0] == 'O' && s[1] == 'K'; }
char tag_char(unsigned i) { return "RGBW"[i & 3]; }

typedef struct {
    char *buf;
    uint16_t cap;
    uint16_t len;
} strbuf_t;

bool sb_putc(strbuf_t *sb, char c) {
    if (sb->len + 1u >= sb->cap)
        return false;
    sb->buf[sb->len++] = c;
    sb->buf[sb->len] = '\0';
    return true;
}

bool sb_put_hex8(strbuf_t *sb, uint8_t v) { return sb_putc(sb, digits[v >> 4]) && sb_putc(sb, digits[v & 15]); }
