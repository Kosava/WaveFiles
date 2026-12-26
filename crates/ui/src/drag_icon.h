// One immutable, compositor-owned image per gesture. Transparent padding keeps
// the filename clear of the cursor without relying on surface offset support.
#include <cairo/cairo.h>
#include <sys/mman.h>
static void tint(cairo_t *cr, uint32_t rgb, double alpha) {
  cairo_set_source_rgba(cr, ((rgb >> 16) & 255) / 255.,
                        ((rgb >> 8) & 255) / 255., (rgb & 255) / 255., alpha);
}
static void pill(cairo_t *cr, double x, double y, double width) {
  cairo_new_path(cr);
  cairo_arc(cr, x + width - 11, y + 11, 11, -1.570796, 0);
  cairo_arc(cr, x + width - 11, y + 25, 11, 0, 1.570796);
  cairo_arc(cr, x + 11, y + 25, 11, 1.570796, 3.141593);
  cairo_arc(cr, x + 11, y + 11, 11, 3.141593, 4.712389);
  cairo_close_path(cr);
}
enum { ICON_W = 340, ICON_H = 62 };
static int paint_icon(unsigned char *pixels, int scale, const char *label,
                      uint32_t bg, uint32_t text, uint32_t accent) {
  cairo_surface_t *image = cairo_image_surface_create_for_data(
      pixels, CAIRO_FORMAT_ARGB32, ICON_W * scale, ICON_H * scale,
      4 * ICON_W * scale);
  cairo_t *cr = cairo_create(image);
  cairo_scale(cr, scale, scale);
  cairo_select_font_face(cr, "Sans", CAIRO_FONT_SLANT_NORMAL,
                         CAIRO_FONT_WEIGHT_BOLD);
  cairo_set_font_size(cr, 13);
  cairo_text_extents_t t;
  cairo_text_extents(cr, label, &t);
  double width = t.x_advance + 51;
  if (width > 316)
    width = 316;
  pill(cr, 16, 20, width);
  cairo_set_source_rgba(cr, 0, 0, 0, .24);
  cairo_fill(cr);
  pill(cr, 16, 17, width);
  tint(cr, bg, .98);
  cairo_fill_preserve(cr);
  tint(cr, accent, .95);
  cairo_set_line_width(cr, 1.5);
  cairo_stroke(cr);
  // Two overlapping sheets, the copy action.
  cairo_set_line_width(cr, 2);
  cairo_set_line_join(cr, CAIRO_LINE_JOIN_ROUND);
  cairo_rectangle(cr, 27, 26, 11, 14);
  cairo_stroke(cr);
  cairo_rectangle(cr, 32, 30, 11, 14);
  tint(cr, bg, 1);
  cairo_fill_preserve(cr);
  tint(cr, accent, 1);
  cairo_stroke(cr);
  cairo_rectangle(cr, 50, 18, width - 40, 34);
  cairo_clip(cr);
  tint(cr, text, 1);
  cairo_move_to(cr, 53, 40);
  cairo_show_text(cr, label);
  cairo_surface_flush(image);
  int ok = cairo_status(cr) == CAIRO_STATUS_SUCCESS;
  cairo_destroy(cr);
  cairo_surface_destroy(image);
  return ok;
}
static void clear_icon(struct bridge *b) {
  if (b->icon)
    wl_surface_destroy(b->icon);
  if (b->buffer)
    wl_buffer_destroy(b->buffer);
  b->icon = NULL;
  b->buffer = NULL;
}
void sc_drag_label(struct bridge *b, const char *label, uint32_t bg,
                   uint32_t text, uint32_t accent, int hidpi) {
  if (!b->icon || b->buffer)
    return;
  int scale = hidpi && wl_surface_get_version(b->icon) >= 3 ? 2 : 1;
  int size = ICON_W * ICON_H * 4 * scale * scale;
  int fd = memfd_create("slintcommander-drag", MFD_CLOEXEC);
  if (fd < 0)
    return;
  if (ftruncate(fd, size) < 0) {
    close(fd);
    return;
  }
  unsigned char *pixels =
      mmap(NULL, size, PROT_WRITE | PROT_READ, MAP_SHARED, fd, 0);
  if (pixels == MAP_FAILED) {
    close(fd);
    return;
  }
  int ok = paint_icon(pixels, scale, label, bg, text, accent);
  munmap(pixels, size);
  if (!ok) {
    close(fd);
    return;
  }
  struct wl_shm_pool *pool = wl_shm_create_pool(b->shm, fd, size);
  close(fd);
  if (!pool)
    return;
  b->buffer =
      wl_shm_pool_create_buffer(pool, 0, ICON_W * scale, ICON_H * scale,
                                4 * ICON_W * scale, WL_SHM_FORMAT_ARGB8888);
  wl_shm_pool_destroy(pool);
  if (!b->buffer)
    return;
  if (scale > 1)
    wl_surface_set_buffer_scale(b->icon, scale);
  wl_surface_attach(b->icon, b->buffer, 0, 0);
  wl_surface_damage(b->icon, 0, 0, ICON_W, ICON_H);
  wl_surface_commit(b->icon);
  wl_display_flush(b->display);
}
