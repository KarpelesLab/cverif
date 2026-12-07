/* A loop over a string indexed by a uint8_t, which gcc -Os keeps in a register it increments
   without wrapping, taking its low byte (uxtb) where it indexes the string. */
typedef unsigned int uint32_t;
typedef unsigned char uint8_t;

uint32_t sum(const char *s) {
  uint32_t t = 0;
  for (uint8_t i = 0; s[i]; i++)
    t += s[i];
  return t;
}
