#define _GNU_SOURCE
// Exercise the production callbacks with a fake compositor and real transfer
// pipe.
#include <assert.h>
#include <wayland-client.h>
static int starts, removed_icons;
static char icon_token;
#define wl_compositor_create_surface(c) ((struct wl_surface *)&icon_token)
#define wl_surface_destroy(s)                                                  \
  do {                                                                         \
    assert((s) == (struct wl_surface *)&icon_token);                           \
    removed_icons++;                                                           \
  } while (0)
static char surface_token, source_token, device_token;
#define wl_display_dispatch_queue_pending(d, q) (0)
#define wl_display_flush(d) ((void)0)
#define wl_data_device_manager_create_data_source(m)                           \
  ((struct wl_data_source *)&source_token)
#define wl_data_source_add_listener(s, l, b) ((void)(l))
#define wl_data_source_offer(s, m) assert(!strcmp(m, "text/uri-list"))
#define wl_data_source_set_actions(s, a)                                       \
  assert((a) == WL_DATA_DEVICE_MANAGER_DND_ACTION_COPY)
#define wl_data_device_start_drag(d, s, o, i, n)                               \
  do {                                                                         \
    assert((n) == 42 && (i) == (struct wl_surface *)&icon_token);              \
    ++starts;                                                                  \
  } while (0)
#define wl_data_source_destroy(s) ((void)0)
static void *offer_state;
static int accepted, finished;
#define wl_data_offer_set_user_data(o, val) (offer_state = (val))
#define wl_data_offer_get_user_data(o) offer_state
#define wl_data_offer_accept(o, s, m) (accepted = ((m) != NULL))
#define wl_data_offer_set_actions(o, a, p)                                     \
  assert((a) == WL_DATA_DEVICE_MANAGER_DND_ACTION_COPY && (a) == (p))
#define wl_data_offer_destroy(o) ((void)0)
#define wl_data_offer_receive(o, m, fd)                                        \
  assert(write(fd, "file:///tmp/t", 13) == 13)
#define wl_data_offer_finish(o) (++finished)
#include "../src/drag_wayland.c"
static void output(void *data, int fd) {
  assert(write(fd, data, strlen(data)) == (ssize_t)strlen(data));
  close(fd);
}
int main(void) {
  struct bridge b = {.compositor = (struct wl_compositor *)&device_token,
                     .shm = (struct wl_shm *)&device_token,
                     .origin = (struct wl_surface *)&surface_token,
                     .device = (struct wl_data_device *)&device_token,
                     .send = output};
  enter(&b, NULL, 1, b.origin, 0, 0);
  button(&b, NULL, 42, 0, BTN_LEFT, WL_POINTER_BUTTON_STATE_PRESSED);
  motion(&b, NULL, 0, wl_fixed_from_int(80), 0);
  assert(!sc_drag_poll(&b, 100, 100, 1, NULL));
  motion(&b, NULL, 0, wl_fixed_from_int(100), 0);
  assert(!sc_drag_poll(&b, 100, 100, 0, NULL));
  assert(sc_drag_poll(&b, 100, 100, 1, NULL) == 1);
  assert(sc_drag_poll(&b, 100, 100, 1, NULL) == 2 && starts == 1);
  int fds[2];
  assert(pipe(fds) == 0);
  char data[] = "file:///tmp/drag%20me\r\n", readback[128] = {0};
  b.payload = data;
  source_events.send(&b, b.source, "text/uri-list", fds[1]);
  assert(read(fds[0], readback, sizeof(readback)) == (ssize_t)strlen(data));
  assert(!strcmp(data, readback));
  close(fds[0]);
  source_events.dnd_finished(&b, b.source);
  assert(!sc_drag_poll(&b, 100, 100, 1, NULL));
  button(&b, NULL, 42, 0, BTN_LEFT, WL_POINTER_BUTTON_STATE_PRESSED);
  assert(sc_drag_poll(&b, 100, 100, 1, NULL) == 1);
  source_events.cancelled(&b, b.source);
  assert(!b.source && starts == 2);
  leave(&b, NULL, 2, b.origin);
  button(&b, NULL, 43, 0, BTN_LEFT, WL_POINTER_BUTTON_STATE_PRESSED);
  assert(!sc_drag_poll(&b, 100, 100, 1, NULL));

  assert(!b.icon && removed_icons == 2);
  for (int scale = 1; scale <= 2; scale++) {
    unsigned char *pixels = calloc(ICON_W * ICON_H * scale * scale, 4);
    assert(pixels && paint_icon(pixels, scale, "Čitaj me.txt", 0x27272a,
                                0xe4e4e7, 0x3b82f6));
    assert(((uint32_t *)pixels)[0] == 0);
    assert(((uint32_t *)pixels)[35 * scale * ICON_W * scale + 22 * scale] >>
           24 > 230);
    free(pixels);
  }
  // A held file can be handed off with Alt even without any motion.
  enter(&b, NULL, 1, b.origin, 0, 0);
  button(&b, NULL, 42, 0, BTN_LEFT, WL_POINTER_BUTTON_STATE_PRESSED);
  assert(!sc_drag_poll(&b, 100, 100, 2, NULL));
  assert(!sc_drag_poll(&b, 100, 100, -1, NULL));
  assert(sc_drag_poll(&b, 100, 100, 2, NULL) == 1);
  source_events.cancelled(&b, b.source);
  button(&b, NULL, 42, 0, BTN_LEFT, WL_POINTER_BUTTON_STATE_PRESSED);
  sc_drag_poll(&b, 100, 100, -1, NULL);
  button(&b, NULL, 43, 0, BTN_LEFT, WL_POINTER_BUTTON_STATE_RELEASED);
  assert(!sc_drag_poll(&b, 100, 100, 2, NULL) && starts == 3);

  float rects[] = {10, 10, 49, 90, 51, 10, 90, 90};
  sc_drag_targets(&b, rects);
  struct wl_data_offer *o = (struct wl_data_offer *)&source_token;
  mime_offered(NULL, o, "text/plain");
  device_enter(&b, NULL, 10, b.origin, wl_fixed_from_int(30),
               wl_fixed_from_int(20), o);
  assert(!b.incoming);
  mime_offered(NULL, o, "text/uri-list");
  device_enter(&b, NULL, 11, b.origin, wl_fixed_from_int(30),
               wl_fixed_from_int(20), o);
  assert(accepted && sc_drag_hover(&b) == 1);
  device_motion(&b, NULL, 0, 0, 0);
  assert(!accepted && !sc_drag_hover(&b));
  device_motion(&b, NULL, 0, wl_fixed_from_int(60), wl_fixed_from_int(20));
  assert(accepted && sc_drag_hover(&b) == 2);
  negotiated(offer_state, o, WL_DATA_DEVICE_MANAGER_DND_ACTION_COPY);
  device_drop(&b, NULL);
  device_leave(&b, NULL);
  int pane = -1, fd = sc_drag_take(&b, &pane);
  assert(pane == 1 && fd >= 0);
  assert(read(fd, readback, sizeof(readback)) == 13);
  assert(!memcmp(readback, "file:///tmp/t", 13));
  close(fd);
  sc_drag_done(&b, 1);
  assert(finished == 1 && !b.reading);
}
