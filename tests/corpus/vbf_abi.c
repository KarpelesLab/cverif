/* Volatile bit-fields at the edges of the AAPCS rule ("Volatile bit-fields - preserving
 * number and width of container accesses"); see tests/e2e.rs `volatile_bitfield_abi`.
 *
 *   vf_*  ordinary fields: one container read; a write reads and writes the container.
 *   vw_*  a field that fills its container: the ABI still requires the read before the write
 *         ("the read must always occur even if the entire contents of the container will be
 *         replaced"), which GCC omits, and Clang omits unless -faapcs-bitfield-load is given.
 *   vu_*  containers the ABI places no constraint on (overlapping a non-bit-field member or a
 *         zero-length bit-field), or that are not naturally aligned (packed, straddling):
 *         the access width is the compiler's choice, so these are unsupported. */
#include <stdint.h>

typedef struct {
    volatile uint32_t EN : 1, MODE : 3, : 28;
} CTRL_t;

typedef struct {
    volatile uint8_t A : 2, B : 6;
    volatile uint8_t C : 4;
} B8_t;

typedef struct {
    volatile uint16_t LO : 4, MID : 8, HI : 4;
} H16_t;

typedef struct {
    volatile uint32_t ALL : 32;
} FULL_t;

typedef struct __attribute__((packed)) {
    volatile uint8_t pad;
    volatile uint32_t X : 12, Y : 20;
} PK_t;

typedef struct {
    volatile uint32_t F : 8;
    volatile uint8_t NEXT;
} OV_t;

typedef struct {
    volatile uint32_t P : 4;
    uint8_t : 0;
    volatile uint8_t Q : 4;
} ZW_t;

#define CTRL ((CTRL_t *)0x40001000)
#define B8 ((B8_t *)0x40001010)
#define H16 ((H16_t *)0x40001020)
#define FULL ((FULL_t *)0x40001030)
#define PK ((PK_t *)0x40001040)
#define OV ((OV_t *)0x40001050)
#define ZW ((ZW_t *)0x40001060)

unsigned vf_rd_mode(void) { return CTRL->MODE; }
void vf_wr_mode(unsigned m) { CTRL->MODE = m; }
void vf_inc_mode(void) { CTRL->MODE++; }
unsigned vf_rd_b8(void) { return B8->B; }
void vf_wr_b8(unsigned v) { B8->A = v; }
void vf_wr_c8(unsigned v) { B8->C = v; }
unsigned vf_rd_h16(void) { return H16->MID; }
void vf_wr_h16(unsigned v) { H16->MID = v; }
unsigned vf_rd_full(void) { return FULL->ALL; }

void vw_wr_full(unsigned v) { FULL->ALL = v; }

unsigned vu_rd_packed(void) { return PK->X; }
void vu_wr_straddle(unsigned v) { PK->Y = v; }
void vu_wr_overlap(unsigned v) { OV->F = v; }
void vu_wr_zero_width(unsigned v) { ZW->P = v; }
