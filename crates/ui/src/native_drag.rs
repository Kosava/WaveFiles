//! Hand an in-window Slint drag to the compositor on window exit or Alt while holding a file.
use crate::{file_clipboard, ui, MainWindow};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use slint::{
    platform::{PointerEventButton, WindowEvent},
    ComponentHandle,
};
use std::{
    ffi::c_void, fs::File, io::Write, os::fd::FromRawFd, path::PathBuf, ptr::NonNull, sync::Arc,
    time::Duration,
};
unsafe extern "C" {
    fn sc_drag_new(
        display: *mut c_void,
        origin: *mut c_void,
        send: extern "C" fn(*mut c_void, i32),
    ) -> *mut c_void;
    fn sc_drag_poll(
        bridge: *mut c_void,
        width: f64,
        height: f64,
        armed: i32,
        payload: *mut c_void,
    ) -> i32;
    fn sc_drag_targets(bridge: *mut c_void, rects: *const f32);
    fn sc_drag_hover(bridge: *mut c_void) -> i32;
    fn sc_drag_take(bridge: *mut c_void, target: *mut i32) -> i32;
    fn sc_drag_done(bridge: *mut c_void, ok: i32);
    fn sc_drag_label(
        bridge: *mut c_void,
        label: *const std::ffi::c_char,
        bg: u32,
        text: u32,
        accent: u32,
        hidpi: i32,
    );
    fn sc_drag_free(bridge: *mut c_void);
}
#[derive(Default)]
struct Payload(Arc<[u8]>);
extern "C" fn send(payload: *mut c_void, fd: i32) {
    // Only called synchronously from sc_drag_poll. The Wayland send event transfers fd ownership.
    let bytes = unsafe { (*payload.cast::<Payload>()).0.clone() };
    let mut pipe = unsafe { File::from_raw_fd(fd) };
    let _ = std::thread::Builder::new()
        .name("drag-send".into())
        .spawn(move || {
            let _ = pipe.write_all(&bytes);
        });
}
struct Incoming {
    file: File,
    dst: PathBuf,
    bytes: Vec<u8>,
    start: std::time::Instant,
}
impl Incoming {
    fn read(&mut self) -> Result<bool, &'static str> {
        use std::io::{ErrorKind, Read};
        if self.start.elapsed() > Duration::from_secs(8) {
            return Err("Drop timed out");
        }
        let mut buf = [0; 16384];
        for _ in 0..16 {
            match self.file.read(&mut buf) {
                Ok(0) => return Ok(true),
                Ok(n) => {
                    if self.bytes.len() + n > 8 * 1024 * 1024 {
                        return Err("Drop is too large");
                    }
                    self.bytes.extend_from_slice(&buf[..n])
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => return Err("Cannot read dropped files"),
            }
        }
        Ok(false)
    }
}
pub(crate) struct Bridge {
    incoming: Option<Incoming>,
    pressed_paths: Option<Vec<PathBuf>>,
    ptr: NonNull<c_void>,
    payload: Payload,
    _handle: slint::WindowHandle,
}
impl Drop for Bridge {
    fn drop(&mut self) {
        // Destroy proxies before releasing their callback storage or the winit handles.
        unsafe { sc_drag_free(self.ptr.as_ptr()) }
    }
}
pub(crate) fn drag_label(paths: &[PathBuf]) -> String {
    let [path] = paths else {
        return format!("{} items", paths.len());
    };
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .replace(char::is_control, " ");
    let count = name.chars().count();
    if count <= 28 {
        return name;
    }
    format!(
        "{}…{}",
        name.chars().take(16).collect::<String>(),
        name.chars().skip(count - 10).collect::<String>()
    )
}
pub(crate) fn uri_list(paths: &[PathBuf]) -> Vec<u8> {
    format!(
        "{}\r\n",
        file_clipboard::encode(paths).replace('\n', "\r\n")
    )
    .into_bytes()
}
impl Bridge {
    fn new(win: &slint::Window) -> Option<Self> {
        let handle = win.window_handle();
        let RawDisplayHandle::Wayland(d) = handle.display_handle().ok()?.as_raw() else {
            return None;
        };
        let RawWindowHandle::Wayland(w) = handle.window_handle().ok()?.as_raw() else {
            return None;
        };
        // The handle keeps both borrowed pointers alive.
        let ptr =
            NonNull::new(unsafe { sc_drag_new(d.display.as_ptr(), w.surface.as_ptr(), send) })?;
        Some(Self {
            ptr,
            pressed_paths: None,
            incoming: None,
            payload: Payload::default(),
            _handle: handle,
        })
    }
    fn poll(&mut self, win: &slint::Window, mode: i32) -> i32 {
        let size = win.size().to_logical(crate::native_scale(win));
        // All calls are on the UI thread and dispatch only the private queue.
        unsafe {
            sc_drag_poll(
                self.ptr.as_ptr(),
                size.width.into(),
                size.height.into(),
                mode,
                std::ptr::from_mut(&mut self.payload).cast(),
            )
        }
    }
    fn receive(&mut self, window: &MainWindow, ui: &ui::Ui) -> bool {
        let ptr = self.ptr.as_ptr();
        // All native calls run on the UI thread; take transfers ownership of the read end.
        let hover = unsafe { sc_drag_hover(ptr) };
        if window.get_external_hover() != hover {
            window.set_external_hover(hover);
        }
        let mut pane = 0;
        let fd = unsafe { sc_drag_take(ptr, &mut pane) };
        if fd >= 0 {
            let file = unsafe { File::from_raw_fd(fd) };
            let dst = ui.ws.borrow().panes[pane as usize].tab().path.clone();
            self.incoming = Some(Incoming {
                file,
                dst,
                bytes: Vec::new(),
                start: std::time::Instant::now(),
            });
        }
        if let Some(drop) = self.incoming.as_mut() {
            let result = match drop.read() {
                Ok(false) => return true,
                Ok(true) if !matches!(ui.local.borrow().mode, ui::Mode::Normal) => {
                    Err("Close the dialog before dropping files")
                }
                Ok(true) => file_clipboard::decode(&drop.bytes, false),
                Err(e) => Err(e),
            };
            unsafe { sc_drag_done(ptr, result.is_ok().into()) };
            match result {
                Ok(paths) => ui.transfer(paths, drop.dst.clone(), false),
                Err(e) => ui.flash(e),
            }
            self.incoming = None;
        }
        hover != 0
    }
    fn prepare(&mut self, ui: &ui::Ui, paths: &[PathBuf]) {
        self.payload.0 = uri_list(paths).into();
        let Ok(label) = std::ffi::CString::new(drag_label(paths)) else {
            return;
        };
        ui.with_win(|win| {
            let theme = win.global::<crate::Theme>();
            // The native renderer consumes the string synchronously.
            unsafe {
                sc_drag_label(
                    self.ptr.as_ptr(),
                    label.as_ptr(),
                    theme.get_elevated().as_argb_encoded(),
                    theme.get_text().as_argb_encoded(),
                    theme.get_accent().as_argb_encoded(),
                    (win.window().scale_factor() > 1.0).into(),
                )
            }
        });
    }
    fn tick(&mut self, win: &slint::Window, ui: &ui::Ui) -> bool {
        let armed = ui
            .local
            .borrow()
            .drag
            .as_ref()
            .is_some_and(|(_, paths)| !paths.is_empty());
        let state = self.poll(win, armed.into());
        if state == 1 {
            // No send callback can run until the next dispatch of this queue.
            let Some((_, paths)) = ui.local.borrow_mut().drag.take() else {
                return false;
            };
            self.prepare(ui, &paths);
            release(win, ui, true);
        } else if state == 0 && !self.payload.0.is_empty() {
            self.payload.0 = Arc::default();
        }
        armed || state != 0
    }
}
pub(crate) fn release(win: &slint::Window, ui: &ui::Ui, moving: bool) {
    let position = slint::LogicalPosition::new(-10., -10.);
    if moving {
        let _ = win.dispatch_event_with_result(WindowEvent::PointerMoved { position });
    }
    let _ = win.dispatch_event_with_result(WindowEvent::PointerReleased {
        position,
        button: PointerEventButton::Left,
    });
    ui.drag_ended();
}
pub fn row_pressed(ui: &ui::Ui, paths: Vec<PathBuf>) {
    if let Some(x) = ui.x_drag.borrow_mut().as_mut() {
        x.pressed = Some(paths);
        return;
    }
    if let Some(b) = ui.drag_bridge.borrow_mut().as_mut() {
        ui.with_win(|w| {
            b.poll(w.window(), -1);
        });
        b.pressed_paths = Some(paths);
    }
}
pub fn on_alt(ui: &ui::Ui) -> bool {
    let mut bridge = ui.drag_bridge.borrow_mut();
    let Some(b) = bridge.as_mut() else {
        return false;
    };
    let Some(paths) = b.pressed_paths.take() else {
        return false;
    };
    let Some(win) = ui.win.upgrade() else {
        return false;
    };
    let moving = ui.local.borrow().drag.is_some();
    if paths.is_empty() || b.poll(win.window(), 2) != 1 {
        return false;
    }
    b.prepare(ui, &paths);
    ui.local.borrow_mut().drag = None;
    ui.drag_timer.set_interval(Duration::from_millis(8));
    // Send start_drag immediately, but unwind the Slint key handler before synthesizing release.
    let _ = slint::invoke_from_event_loop(move || {
        ui::with_ui(|u| u.with_win(|w| release(w.window(), u, moving)))
    });
    true
}
pub fn install(win: &MainWindow, timer: &slint::Timer) {
    if matches!(win.window().window_handle().display_handle().map(|h|h.as_raw()),Ok(display) if !matches!(display,RawDisplayHandle::Wayland(_)))
    {
        return;
    }
    let weak = win.as_weak();

    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(100),
        move || {
            let Some(window) = weak.upgrade() else { return };
            ui::with_ui(|ui| {
                let mut bridge = ui.drag_bridge.borrow_mut();
                if bridge.is_none() {
                    *bridge = Bridge::new(window.window());
                }
                if let Some(b) = bridge.as_mut() {
                    let mut rects = [0f32; 8];
                    if matches!(ui.local.borrow().mode, ui::Mode::Normal) {
                        let ratio =
                            window.window().scale_factor() / crate::native_scale(window.window());
                        for (i, edge) in rects.iter_mut().enumerate() {
                            *edge = ratio * window.invoke_drop_edge((i / 4) as i32, (i % 4) as i32);
                        }
                    }
                    // The bridge immediately copies the two pane bounds.
                    unsafe { sc_drag_targets(b.ptr.as_ptr(), rects.as_ptr()) };
                    let outgoing = b.tick(window.window(), ui);
                    let active = b.receive(&window, ui) || outgoing;
                    let interval = Duration::from_millis(if active { 8 } else { 100 });
                    let timer = &ui.drag_timer;
                    if timer.interval() != interval {
                        timer.set_interval(interval);
                    }
                }
            });
        },
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn icon_label() {
        let p = PathBuf::from("/tmp/čitaj me.txt");
        assert_eq!(drag_label(std::slice::from_ref(&p)), "čitaj me.txt");
        assert_eq!(drag_label(&[p.clone(), p]), "2 items");
        let long = drag_label(&[PathBuf::from("ž".repeat(50) + ".mp4")]);
        assert!(long.contains('…') && long.ends_with(".mp4"));
    }
    #[test]
    fn external_uri_list() {
        use std::os::unix::ffi::OsStringExt;
        let paths = [
            PathBuf::from("/tmp/a #1"),
            PathBuf::from(std::ffi::OsString::from_vec(b"/tmp/\xff\n".to_vec())),
        ];
        assert_eq!(
            uri_list(&paths),
            b"file:///tmp/a%20%231\r\nfile:///tmp/%FF%0A\r\n"
        );
    }
}
