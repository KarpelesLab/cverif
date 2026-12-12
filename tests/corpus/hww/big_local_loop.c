/* Trezor's workflow_empty_device / handle_wait_for_host (Safe 3 bootloader): a loop calling
 * functions handed a local structure of more than 256 bytes.  The mutants differ only after
 * 100000 rounds: a call made, or a byte of the structure stored. */
#include <stdint.h>
typedef struct { uint8_t buf[600]; uint32_t n; } ios_t;
void ifaces_init(int on, ios_t *ios);
int welcome(uint32_t *ui);
int menu(ios_t *ios);
void notify(int what);

int empty_device(void)
{
    ios_t ios;
    ifaces_init(1, &ios);
    notify(1);
    int res = 1;
    uint32_t ui = 0;
    uint32_t k = 0;
    while (res == 1 || (res == 2 && ui == 0)) {
        res = welcome(&ui);
#if MUTANT == 1
        if (++k == 100000)
            notify(9);
#endif
        if (res == 2 && ui == 3) {
            do {
                res = menu(&ios);
            } while (res == 1);
            if (res == 0) {
#if MUTANT == 2
                if (++k == 100000)
                    ios.buf[599] = 1;
#endif
                res = 1;
                ui = 0;
                continue;
            }
            break;
        }
    }
    notify(2);
    return res;
}
