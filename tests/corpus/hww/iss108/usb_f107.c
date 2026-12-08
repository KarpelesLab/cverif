#include "usbd.h"
static struct usbd_device usbd_dev;
#if defined(MUTANT) && !defined(LIB_DEV)
extern char f107_object[sizeof usbd_dev] __attribute__((alias("usbd_dev")));
#endif
static usbd_device *f107_init(void) {
  usbd_dev.driver = &f107_driver;
  return &usbd_dev;
}
static void f107_poll(usbd_device *dev) { (void)dev; }
const struct usbd_driver f107_driver = {f107_init, f107_poll};
