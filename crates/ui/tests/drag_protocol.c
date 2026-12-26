#define _GNU_SOURCE
#include <stdio.h>
// A real Wayland connection to a minimal in-process compositor. No desktop
// needed.
#include "../src/drag_wayland.c"
#include <assert.h>
#include <poll.h>
#include <sys/socket.h>
#include <wayland-server.h>
static struct wl_display *server, *client;
static struct wl_resource *surface, *mouse, *source;
static struct wl_compositor *compositor;
static int offered, copy_only, starts, pipefd[2];
static void destroy(struct wl_client *c, struct wl_resource *r) {
  wl_resource_destroy(r);
}
static void create_surface(struct wl_client *c, struct wl_resource *r,
                           uint32_t id) {
  surface = wl_resource_create(c, &wl_surface_interface, 1, id);
  static const struct wl_surface_interface impl = {.destroy = destroy};
  wl_resource_set_implementation(surface, &impl, NULL, NULL);
}
static const struct wl_compositor_interface comp_impl = {.create_surface =
                                                             create_surface};
static void get_pointer(struct wl_client *c, struct wl_resource *r,
                        uint32_t id) {
  mouse = wl_resource_create(c, &wl_pointer_interface, 1, id);
  wl_pointer_send_enter(mouse, 1, surface, 0, 0);
}
static const struct wl_seat_interface seat_impl = {.get_pointer = get_pointer};
static void mime(struct wl_client *c, struct wl_resource *r, const char *m) {
  assert(!strcmp(m, "text/uri-list"));
  offered++;
}
static void actions(struct wl_client *c, struct wl_resource *r, uint32_t a) {
  assert(a == WL_DATA_DEVICE_MANAGER_DND_ACTION_COPY);
  copy_only++;
}
static void create_source(struct wl_client *c, struct wl_resource *r,
                          uint32_t id) {
  source = wl_resource_create(c, &wl_data_source_interface, 3, id);
  static const struct wl_data_source_interface impl = {
      .offer = mime, .set_actions = actions, .destroy = destroy};
  wl_resource_set_implementation(source, &impl, NULL, NULL);
}
static void start(struct wl_client *c, struct wl_resource *r,
                  struct wl_resource *s, struct wl_resource *origin,
                  struct wl_resource *icon, uint32_t serial) {
  assert(s == source && origin == surface && serial == 42);
  ++starts;
  assert(copy_only == starts && offered == starts);
  if (starts == 1) {
    assert(pipe(pipefd) == 0);
    wl_data_source_send_send(source, "text/uri-list", pipefd[1]);
    close(pipefd[1]);
    wl_data_source_send_dnd_drop_performed(source);
    wl_data_source_send_dnd_finished(source);
  } else {
    wl_data_source_send_cancelled(source);
  }
}
static void get_device(struct wl_client *c, struct wl_resource *r, uint32_t id,
                       struct wl_resource *seat) {
  struct wl_resource *device =
      wl_resource_create(c, &wl_data_device_interface, 3, id);
  static const struct wl_data_device_interface impl = {.start_drag = start,
                                                       .release = destroy};
  wl_resource_set_implementation(device, &impl, NULL, NULL);
}
static const struct wl_data_device_manager_interface mgr_impl = {
    .create_data_source = create_source, .get_data_device = get_device};
static void bind_global(struct wl_client *c, void *data, uint32_t version,
                        uint32_t id) {
  const struct wl_interface *iface = data;
  struct wl_resource *r = wl_resource_create(c, iface, version, id);
  if (iface == &wl_seat_interface) {
    wl_resource_set_implementation(r, &seat_impl, NULL, NULL);
    wl_seat_send_capabilities(r, WL_SEAT_CAPABILITY_POINTER);
  } else if (iface == &wl_compositor_interface)
    wl_resource_set_implementation(r, &comp_impl, NULL, NULL);
  else
    wl_resource_set_implementation(r, &mgr_impl, NULL, NULL);
}
static void find_comp(void *ctx, struct wl_registry *reg, uint32_t name,
                      const char *iface, uint32_t version) {
  if (!strcmp(iface, "wl_compositor"))
    compositor = wl_registry_bind(reg, name, &wl_compositor_interface, 1);
}
static void pump(void) {
  wl_display_flush(client);
  assert(wl_event_loop_dispatch(wl_display_get_event_loop(server), 0) >= 0);
  wl_display_flush_clients(server);
  struct pollfd fd = {wl_display_get_fd(client), POLLIN, 0};
  if (poll(&fd, 1, 0) > 0) {
    assert(wl_display_prepare_read(client) == 0);
    assert(wl_display_read_events(client) == 0);
    assert(wl_display_dispatch_pending(client) >= 0);
  }
}
static void output(void *bytes, int fd) {
  assert(write(fd, bytes, strlen(bytes)) == (ssize_t)strlen(bytes));
  close(fd);
}
int main(void) {
  int pair[2];
  assert(socketpair(AF_UNIX, SOCK_STREAM, 0, pair) == 0);
  server = wl_display_create();
  assert(server);
  if (!wl_client_create(server, pair[0])) {
    perror("wl_client_create");
    return 1;
  }
  client = wl_display_connect_to_fd(pair[1]);
  assert(client);
  const struct wl_interface *globals[] = {&wl_compositor_interface,
                                          &wl_seat_interface,
                                          &wl_data_device_manager_interface};
  for (int i = 0; i < 3; i++)
    assert(wl_global_create(server, globals[i], i == 2 ? 3 : 1,
                            (void *)globals[i], bind_global));
  struct wl_registry *reg = wl_display_get_registry(client);
  static const struct wl_registry_listener listener = {find_comp, removed};
  wl_registry_add_listener(reg, &listener, NULL);
  pump();
  assert(compositor);
  struct wl_surface *origin = wl_compositor_create_surface(compositor);
  struct bridge *b = sc_drag_new(client, origin, output);
  char data[] = "file:///tmp/two%20words\r\n";
  for (int i = 0; i < 5; i++) {
    pump();
    assert(!sc_drag_poll(b, 100, 100, 0, data));
  }
  assert(mouse);
  for (int i = 0; i < 2; i++) {
    wl_pointer_send_button(mouse, 42, 0, BTN_LEFT,
                           WL_POINTER_BUTTON_STATE_PRESSED);
    wl_pointer_send_motion(mouse, 1, wl_fixed_from_int(50), 0);
    pump();
    assert(!sc_drag_poll(b, 100, 100, 1, data));
    wl_pointer_send_motion(mouse, 2, wl_fixed_from_int(110), 0);
    pump();
    assert(!sc_drag_poll(b, 100, 100, 0, data));
    assert(sc_drag_poll(b, 100, 100, 1, data) == 1);
    assert(sc_drag_poll(b, 100, 100, 1, data) == 2);
    pump();
    assert(!sc_drag_poll(b, 100, 100, 1, data));
    assert(starts == i + 1);
    if (i == 0) {
      char buf[128] = {0};
      assert(read(pipefd[0], buf, sizeof(buf)) == (ssize_t)strlen(data));
      assert(!strcmp(data, buf));
      close(pipefd[0]);
    }
  }
  sc_drag_free(b);
  wl_surface_destroy(origin);
  wl_compositor_destroy(compositor);
  wl_registry_destroy(reg);
  pump();
  wl_display_disconnect(client);
  wl_display_destroy_clients(server);
  wl_display_destroy(server);
}
