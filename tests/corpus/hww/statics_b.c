/* The other unit's erase_sector (see statics_a.c), which keeps a symbol.  Built with
   -DMUTANT=1, its binary erases the wrong sector; the source stays as below. */
typedef unsigned int uint32_t;
int flash_erase(uint32_t sector);
int flash_erase(uint32_t sector) { return (int)sector - 8; }
unsigned norcow_active;

static __attribute__((noinline)) int erase_sector(uint32_t sector, int set_magic) {
#if MUTANT == 1
  int r = flash_erase(sector + 1);
#else
  int r = flash_erase(sector);
#endif
  if (r == 0 && set_magic) norcow_active = sector;
  return r;
}

int norcow_wipe(uint32_t a, uint32_t b) {
  if (erase_sector(a, 1) != 0) return 1;
  return erase_sector(b, 0);
}
