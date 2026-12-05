/* Two units with a static function of the same name (Trezor One's erase_sector in
   flash_area.c and norcow.c).  This unit's is inlined into its only caller and has no
   symbol of its own. */
typedef unsigned int uint32_t;
int flash_erase(uint32_t sector);
void _start(void) {}

static int erase_sector(uint32_t sector) {
  if (sector > 23) return -1;
  return flash_erase(sector);
}

int flash_area_erase_bulk(uint32_t first, uint32_t count) {
  for (uint32_t i = 0; i < count && i < 4; i++) {
    if (erase_sector(first + i) != 0) return -1;
  }
  return 0;
}
