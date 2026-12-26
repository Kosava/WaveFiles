use super::*;
use std::ffi::{c_char, CString};
use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
const WIDTH: u16 = 340;
const HEIGHT: u16 = 62;
unsafe extern "C" {
    fn sc_drag_pixels(
        out: *mut u8,
        capacity: usize,
        label: *const c_char,
        bg: u32,
        text: u32,
        accent: u32,
    ) -> i32;
}
fn outline(pixels: &[u8]) -> Vec<Rectangle> {
    let mut out = Vec::new();
    for (y, row) in pixels
        .as_chunks::<{ WIDTH as usize * 4 }>()
        .0
        .iter()
        .enumerate()
    {
        let mut cols = row
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, px)| px[3] > 150);
        if let Some((left, _)) = cols.next() {
            let right = cols.next_back().map_or(left, |(x, _)| x);
            out.push(Rectangle {
                x: left as i16,
                y: y as i16,
                width: (right - left + 1) as u16,
                height: 1,
            });
        }
    }
    out
}
impl XDrag {
    pub(super) fn icon(&self, w: &MainWindow, paths: &[PathBuf]) -> Result<Window> {
        let c = &self.c;
        let root = c.get_geometry(self.origin)?.reply()?.root;
        let info = c.setup();
        if !cfg!(target_endian = "little")
            || info.image_byte_order != ImageOrder::LSB_FIRST
            || !info
                .roots
                .iter()
                .any(|s| s.root == root && s.root_depth == 24)
            || !info
                .pixmap_formats
                .iter()
                .any(|f| f.depth == 24 && f.bits_per_pixel == 32)
        {
            return Err("unsupported X11 pixel layout".into());
        }
        let name = CString::new(native_drag::drag_label(paths))?;
        let theme = w.global::<crate::Theme>();
        let mut pixels = vec![0u8; WIDTH as usize * HEIGHT as usize * 4];
        // The renderer checks capacity and writes only during this call.
        let ok = unsafe {
            sc_drag_pixels(
                pixels.as_mut_ptr(),
                pixels.len(),
                name.as_ptr(),
                theme.get_elevated().as_argb_encoded(),
                theme.get_text().as_argb_encoded(),
                theme.get_accent().as_argb_encoded(),
            )
        };
        let shape = outline(&pixels);
        if ok == 0 || shape.is_empty() {
            return Err("empty drag icon".into());
        }
        let pix = c.generate_id()?;
        let gc = c.generate_id()?;
        let win = c.generate_id()?;
        c.create_pixmap(24, pix, root, WIDTH, HEIGHT)?.check()?;
        let result = (|| -> Result<()> {
            c.create_gc(gc, pix, &CreateGCAux::new())?.check()?;
            let paint = c
                .put_image(
                    ImageFormat::Z_PIXMAP,
                    pix,
                    gc,
                    WIDTH,
                    HEIGHT,
                    0,
                    0,
                    0,
                    24,
                    &pixels,
                )?
                .check();
            c.free_gc(gc)?;
            paint?;
            c.create_window(
                24,
                win,
                root,
                0,
                0,
                WIDTH,
                HEIGHT,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new()
                    .background_pixmap(pix)
                    .override_redirect(1),
            )?
            .check()?;
            // The badge must not intercept hit testing as the pointer moves.
            c.shape_rectangles(SO::SET, SK::INPUT, ClipOrdering::UNSORTED, win, 0, 0, &[])?
                .check()?;
            c.shape_rectangles(
                SO::SET,
                SK::BOUNDING,
                ClipOrdering::UNSORTED,
                win,
                0,
                0,
                &shape,
            )?
            .check()?;
            Ok(())
        })();
        c.free_pixmap(pix)?;
        if let Err(e) = result {
            c.destroy_window(win)?.ignore_error();
            return Err(e);
        }
        Ok(win)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transparent_margin_is_excluded() {
        let mut pixels = vec![0; WIDTH as usize * 4];
        pixels[7] = 255;
        pixels[11] = 240;
        let rows = outline(&pixels);
        assert_eq!(rows.len(), 1);
        let r = rows[0];
        assert_eq!((r.x, r.y, r.width, r.height), (1, 0, 2, 1));
    }
}
