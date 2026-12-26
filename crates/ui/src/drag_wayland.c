#define _GNU_SOURCE
// Uses winit's existing display. Never read its socket or dispatch its event
// queue.
#include <fcntl.h>
#include <linux/input-event-codes.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <wayland-client.h>

struct bridge {
  struct wl_display *display;
  struct wl_surface *origin, *icon;
  struct wl_compositor *compositor;
  struct wl_shm *shm;
  struct wl_buffer *buffer;
  struct wl_event_queue *queue;
  struct wl_registry *registry;
  struct wl_seat *seat;
  struct wl_pointer *pointer;
  struct wl_data_device_manager *manager;
  struct wl_data_device *device;
  struct wl_data_source *source;
  struct wl_data_offer *incoming, *reading;
  uint32_t enter_serial;
  float rects[8];
  int hover, target, read_fd;
  int focused, pressed, row_press;
  uint32_t serial;
  double x, y;
  void *payload;
  void (*send)(void *, int);
};

#include "drag_icon.h"
static void enter(void *ctx, struct wl_pointer *p, uint32_t serial,
                  struct wl_surface *s, wl_fixed_t x, wl_fixed_t y) {
  struct bridge *b = ctx;
  b->focused = s == b->origin;
  b->pressed = 0;
  b->x = wl_fixed_to_double(x);
  b->y = wl_fixed_to_double(y);
}
static void leave(void *ctx, struct wl_pointer *p, uint32_t serial,
                  struct wl_surface *s) {
  struct bridge *b = ctx;
  b->focused = b->pressed = 0;
}
static void motion(void *ctx, struct wl_pointer *p, uint32_t time, wl_fixed_t x,
                   wl_fixed_t y) {
  struct bridge *b = ctx;
  b->x = wl_fixed_to_double(x);
  b->y = wl_fixed_to_double(y);
}
static void button(void *ctx, struct wl_pointer *p, uint32_t serial,
                   uint32_t time, uint32_t key, uint32_t state) {
  struct bridge *b = ctx;
  if (key == BTN_LEFT) {
    b->pressed = b->focused && state == WL_POINTER_BUTTON_STATE_PRESSED;
    b->row_press = 0;
    b->serial = serial;
  }
}
static void axis(void *ctx, struct wl_pointer *p, uint32_t t, uint32_t a,
                 wl_fixed_t v) {}
static const struct wl_pointer_listener pointer_events = {.enter = enter,
                                                          .leave = leave,
                                                          .motion = motion,
                                                          .button = button,
                                                          .axis = axis};
static void caps(void *ctx, struct wl_seat *seat, uint32_t flags) {
  struct bridge *b = ctx;
  if ((flags & WL_SEAT_CAPABILITY_POINTER) && !b->pointer) {
    b->pointer = wl_seat_get_pointer(seat);
    wl_pointer_add_listener(b->pointer, &pointer_events, b);
  } else if (!(flags & WL_SEAT_CAPABILITY_POINTER) && b->pointer) {
    wl_pointer_destroy(b->pointer);
    b->pointer = NULL;
    b->pressed = b->focused = 0;
  }
}
static const struct wl_seat_listener seat_events = {.capabilities = caps};

// Offer user data is a presence flag for text/uri-list. Selection offers
// belong to the clipboard and must never be treated as file drops.
static void mime_offered(void *ctx, struct wl_data_offer *o, const char *mime) {
  if (!strcmp(mime, "text/uri-list"))
    wl_data_offer_set_user_data(o, o);
}
static char copy_agreed;
static void negotiated(void *ctx, struct wl_data_offer *o, uint32_t a) {
  if (ctx)
    wl_data_offer_set_user_data(o, a == WL_DATA_DEVICE_MANAGER_DND_ACTION_COPY
                                       ? (void *)&copy_agreed
                                       : (void *)o);
}
static void ignore_action(void *ctx, struct wl_data_offer *o, uint32_t a) {}
static const struct wl_data_offer_listener offer_events = {
    mime_offered, ignore_action, negotiated};
static void offer(void *ctx, struct wl_data_device *dev,
                  struct wl_data_offer *o) {
  wl_data_offer_add_listener(o, &offer_events, NULL);
}
void sc_drag_targets(struct bridge *b, const float *rects) {
  memcpy(b->rects, rects, sizeof(b->rects));
}
int sc_drag_hover(struct bridge *b) { return b->hover; }
static int hit(struct bridge *b, double x, double y) {
  for (int i = 0; i < 2; i++) {
    float *r = b->rects + 4 * i;
    if (x >= r[0] && y >= r[1] && x < r[2] && y < r[3])
      return i + 1;
  }
  return 0;
}
static void device_motion(void *ctx, struct wl_data_device *dev, uint32_t t,
                          wl_fixed_t x, wl_fixed_t y) {
  struct bridge *b = ctx;
  if (!b->incoming)
    return;
  int next = hit(b, wl_fixed_to_double(x), wl_fixed_to_double(y));
  if (next == b->hover)
    return;
  b->hover = next;
  wl_data_offer_accept(b->incoming, b->enter_serial,
                       next ? "text/uri-list" : NULL);
}
static void device_leave(void *ctx, struct wl_data_device *dev) {
  struct bridge *b = ctx;
  if (b->incoming)
    wl_data_offer_destroy(b->incoming);
  b->incoming = NULL;
  b->hover = 0;
}
static void device_enter(void *ctx, struct wl_data_device *dev, uint32_t serial,
                         struct wl_surface *s, wl_fixed_t x, wl_fixed_t y,
                         struct wl_data_offer *o) {
  struct bridge *b = ctx;
  device_leave(b, dev);
  if (!o)
    return;
  if (s != b->origin || b->source || b->reading ||
      !wl_data_offer_get_user_data(o)) {
    wl_data_offer_destroy(o);
    return;
  }
  b->incoming = o;
  b->enter_serial = serial;
  wl_data_offer_set_actions(o, WL_DATA_DEVICE_MANAGER_DND_ACTION_COPY,
                            WL_DATA_DEVICE_MANAGER_DND_ACTION_COPY);
  device_motion(ctx, dev, 0, x, y);
}
static void device_drop(void *ctx, struct wl_data_device *dev) {
  struct bridge *b = ctx;
  int fds[2];
  if (!b->incoming || !b->hover || pipe2(fds, O_CLOEXEC) < 0) {
    device_leave(b, dev);
    return;
  }
  if (fcntl(fds[0], F_SETFL, O_NONBLOCK) < 0) {
    close(fds[0]);
    close(fds[1]);
    device_leave(b, dev);
    return;
  }
  b->reading = b->incoming;
  b->incoming = NULL;
  b->target = b->hover;
  b->hover = 0;
  b->read_fd = fds[0];
  wl_data_offer_receive(b->reading, "text/uri-list", fds[1]);
  close(fds[1]);
}
int sc_drag_take(struct bridge *b, int *target) {
  if (!b->reading || b->read_fd < 0)
    return -1;
  int fd = b->read_fd;
  b->read_fd = -1;
  *target = b->target - 1;
  return fd;
}
void sc_drag_done(struct bridge *b, int ok) {
  if (!b->reading)
    return;
  if (b->read_fd >= 0)
    close(b->read_fd);
  if (ok && wl_data_offer_get_user_data(b->reading) == &copy_agreed)
    wl_data_offer_finish(b->reading);
  wl_data_offer_destroy(b->reading);
  b->reading = NULL;
  wl_display_flush(b->display);
}
static void selection(void *ctx, struct wl_data_device *dev,
                      struct wl_data_offer *o) {
  if (o)
    wl_data_offer_destroy(o);
}
static const struct wl_data_device_listener device_events = {
    offer, device_enter, device_leave, device_motion, device_drop, selection};
static void global(void *ctx, struct wl_registry *reg, uint32_t name,
                   const char *iface, uint32_t version) {
  struct bridge *b = ctx;
  if (!b->compositor && !strcmp(iface, "wl_compositor"))
    b->compositor = wl_registry_bind(reg, name, &wl_compositor_interface,
                                     version >= 3 ? 3 : 1);
  if (!b->shm && !strcmp(iface, "wl_shm"))
    b->shm = wl_registry_bind(reg, name, &wl_shm_interface, 1);
  if (!b->seat && !strcmp(iface, "wl_seat")) {
    b->seat = wl_registry_bind(reg, name, &wl_seat_interface, 1);
    wl_seat_add_listener(b->seat, &seat_events, b);
  }
  if (!b->manager && !strcmp(iface, "wl_data_device_manager") && version >= 3)
    b->manager =
        wl_registry_bind(reg, name, &wl_data_device_manager_interface, 3);
  if (!b->device && b->manager && b->seat) {
    b->device = wl_data_device_manager_get_data_device(b->manager, b->seat);
    wl_data_device_add_listener(b->device, &device_events, b);
  }
}
static void removed(void *ctx, struct wl_registry *reg, uint32_t name) {}
static const struct wl_registry_listener registry_events = {global, removed};
static void target(void *ctx, struct wl_data_source *s, const char *mime) {}
static void send_data(void *ctx, struct wl_data_source *s, const char *mime,
                      int32_t fd) {
  struct bridge *b = ctx;
  if (mime && !strcmp(mime, "text/uri-list"))
    b->send(b->payload, fd);
  else
    close(fd);
}
static void finish(void *ctx, struct wl_data_source *s) {
  struct bridge *b = ctx;
  clear_icon(b);
  wl_data_source_destroy(s);
  b->source = NULL;
}
static void dropped(void *ctx, struct wl_data_source *s) { clear_icon(ctx); }
static void action(void *ctx, struct wl_data_source *s, uint32_t choice) {}
static const struct wl_data_source_listener source_events = {
    target, send_data, finish, dropped, finish, action};

struct bridge *sc_drag_new(struct wl_display *display,
                           struct wl_surface *origin,
                           void (*send)(void *, int)) {
  struct bridge *b = calloc(1, sizeof(*b));
  if (!b)
    return NULL;
  b->display = display;
  b->origin = origin;
  b->send = send;
  b->queue = wl_display_create_queue(display);
  if (!b->queue) {
    free(b);
    return NULL;
  }
  struct wl_display *wrapper = wl_proxy_create_wrapper(display);
  if (!wrapper) {
    wl_event_queue_destroy(b->queue);
    free(b);
    return NULL;
  }
  wl_proxy_set_queue((struct wl_proxy *)wrapper, b->queue);
  b->registry = wl_display_get_registry(wrapper);
  wl_proxy_wrapper_destroy(wrapper);
  wl_registry_add_listener(b->registry, &registry_events, b);
  wl_display_flush(display);
  return b;
}
int sc_drag_poll(struct bridge *b, double width, double height, int armed,
                 void *payload) {
  b->payload = payload;
  int dispatched = wl_display_dispatch_queue_pending(b->display, b->queue);
  b->payload = NULL;
  if (dispatched < 0)
    return 0;
  wl_display_flush(b->display);
  if (b->source)
    return 2;
  // A row callback may precede Slint's movement threshold. Bind it only
  // to this physical press, never a later click on the toolbar or background.
  if (armed == -1) {
    b->row_press = b->pressed;
    return 0;
  }
  if (armed == 2 && !b->row_press)
    return 0;
  if (!armed || !b->pressed || !b->device || width <= 0 || height <= 0)
    return 0;
  if (armed != 2 && b->x >= 0 && b->y >= 0 && b->x < width && b->y < height)
    return 0;
  b->pressed = 0;
  b->source = wl_data_device_manager_create_data_source(b->manager);
  wl_data_source_add_listener(b->source, &source_events, b);
  wl_data_source_offer(b->source, "text/uri-list");
  wl_data_source_set_actions(b->source, WL_DATA_DEVICE_MANAGER_DND_ACTION_COPY);
  if (b->compositor && b->shm)
    b->icon = wl_compositor_create_surface(b->compositor);
  wl_data_device_start_drag(b->device, b->source, b->origin, b->icon,
                            b->serial);
  wl_display_flush(b->display);
  return 1;
}
void sc_drag_free(struct bridge *b) {
  clear_icon(b);
  if (b->compositor)
    wl_compositor_destroy(b->compositor);
  if (b->shm)
    wl_shm_destroy(b->shm);
  device_leave(b, b->device);
  sc_drag_done(b, 0);
  if (b->source)
    wl_data_source_destroy(b->source);
  if (b->pointer)
    wl_pointer_destroy(b->pointer);
  if (b->device)
    wl_data_device_release(b->device);
  if (b->manager)
    wl_data_device_manager_destroy(b->manager);
  if (b->seat)
    wl_seat_destroy(b->seat);
  wl_registry_destroy(b->registry);
  wl_event_queue_destroy(b->queue);
  free(b);
}

// The X11 overlay uses the same renderer and theme, with a shaped RGB window.
int sc_drag_pixels(unsigned char *pixels, size_t capacity, const char *label,
                   uint32_t bg, uint32_t text, uint32_t accent) {
  return capacity >= ICON_W * ICON_H * 4 &&
         paint_icon(pixels, 1, label, bg, text, accent);
}
