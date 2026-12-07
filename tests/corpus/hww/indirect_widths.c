/* Calls through function pointers of different return types, one per path, as in ST's USB
 * device library (`USBD_StdDevReq`, issue #71): the class's `Setup` returns a `uint8_t`, the
 * descriptor callbacks a `uint8_t *`.  Each path's first event is a call through a pointer,
 * so the source names both results alike; they are values of different widths.  */
#include <stdint.h>

typedef struct {
  uint8_t (*setup)(void *dev, int req);
  uint8_t *(*desc)(uint16_t *len);
} Ops;

typedef struct {
  const Ops *ops;
  uint8_t *buf;
  uint8_t state;
} Dev;

void send(Dev *d, uint8_t *p, uint16_t n);

static void get_desc(Dev *d)
{
  uint16_t len;
  uint8_t *p = d->ops->desc(&len);
  d->buf = p;
  send(d, p, len);
}

void request(Dev *d, int req)
{
  if (req == 1)
    d->state = d->ops->setup(d, req);
  else
    get_desc(d);
}
