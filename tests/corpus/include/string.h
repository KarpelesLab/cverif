/* Minimal <string.h> for compilers that ship no C library headers (clang --target=...-none-eabi). */
#ifndef CVERIF_TEST_STRING_H
#define CVERIF_TEST_STRING_H
#include <stddef.h>
void *memcpy(void *, const void *, size_t);
void *memmove(void *, const void *, size_t);
void *memset(void *, int, size_t);
int memcmp(const void *, const void *, size_t);
size_t strlen(const char *);
int strcmp(const char *, const char *);
char *strcpy(char *, const char *);
#endif
