use super::*;
use crate::FileViewer;
use fm_core::{
    i18n::{sr, text},
    viewer::{self, HEX_PAGE, PAGE},
};
use std::sync::{atomic::AtomicU64, mpsc};

#[derive(Clone, Default)]
struct Position {
    offset: u64,
    hex: bool,
    last_query: String,
}

struct Page {
    pos: Position,
    size: u64,
    body: String,
    image: Option<(u32, u32, Vec<u8>)>,
}

fn load(
    path: &Path,
    mut pos: Position,
    action: &str,
    query: String,
    cancel: impl Fn() -> bool,
) -> Result<Page, String> {
    let io = |e: std::io::Error| e.to_string();
    let mut file = viewer::open(path).map_err(io)?;
    let size = file.metadata().map_err(io)?.len();
    if action == "image" || (action == "open" && preview::is_image(path, size)) {
        if !preview::is_image(path, size) {
            return Err(text(
                "Unsupported image or larger than 48 MiB",
                "Nepodržana slika ili veća od 48 MiB",
            )
            .into());
        }
        match preview::build(path).body {
            PreviewBody::Image {
                width,
                height,
                rgba,
            } => {
                return Ok(Page {
                    pos: Position::default(),
                    size,
                    body: String::new(),
                    image: Some((width, height, rgba)),
                })
            }
            PreviewBody::Error(e) if action == "image" => return Err(e),
            _ if action == "image" => {
                return Err(text("Cannot display image", "Ne mogu da prikažem sliku").into())
            }
            _ => {}
        }
    }
    let step = if pos.hex { HEX_PAGE } else { PAGE };
    match action {
        "first" => pos.offset = 0,
        "last" => pos.offset = size.saturating_sub(1) / step * step,
        "next" => pos.offset += step,
        "prev" => pos.offset = pos.offset.saturating_sub(step),
        "hex" => pos.hex = true,
        "text" => pos.hex = false,
        "find" => {
            let start = pos.offset + u64::from(pos.last_query == query);
            let found = viewer::find(&mut file, start, query.as_bytes(), &cancel).map_err(io)?;
            pos.offset = found.ok_or_else(|| text("No match", "Nema rezultata").to_string())?;
            pos.last_query = query;
            pos.hex = false;
        }
        _ => {}
    }
    if action != "find" {
        pos.last_query.clear();
    }
    pos.offset = pos.offset.min(size.saturating_sub(1));
    let data =
        viewer::read(&mut file, pos.offset, if pos.hex { HEX_PAGE } else { PAGE }).map_err(io)?;
    if action == "open" {
        pos.hex = data.contains(&0);
    }
    let body = if pos.hex {
        viewer::hex(&data, pos.offset)
    } else {
        viewer::text(&data, pos.offset)
    };
    Ok(Page {
        pos,
        size,
        body,
        image: None,
    })
}

fn display(w: &FileViewer, page: Page) {
    let Page {
        pos,
        size,
        body,
        image,
    } = page;
    let step = if pos.hex { HEX_PAGE } else { PAGE };
    let end = (pos.offset + step).min(size);
    w.set_back(image.is_none() && pos.offset > 0);
    w.set_more(image.is_none() && end < size);
    w.set_hex(pos.hex);
    w.set_showing_image(image.is_some());
    w.set_content(body.into());
    if let Some((width, height, rgba)) = image {
        let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&rgba, width, height);
        w.set_picture(Image::from_rgba8(buf));
        w.set_status(format!("{width} × {height} · {size} B").into());
    } else {
        w.set_picture(Image::default());
        let mode = if pos.hex { "HEX" } else { "UTF-8" };
        w.set_status(format!("{mode} · 0x{:X} · {end} / {size} B", pos.offset).into());
        w.invoke_reset_page(pos.last_query.len() as i32);
    }
}

impl Ui {
    pub fn open_viewer(&self) {
        let path = {
            let ws = self.ws.borrow();
            let tab = ws.tab();
            tab.focused()
                .filter(|e| !e.is_dir())
                .map(|e| tab.path_of(e))
        };
        let Some(path) = path else {
            self.info_dialog("WaveFiles", text("Select a file", "Izaberi fajl"));
            return;
        };
        if let Err(e) = show(path) {
            self.info_dialog("WaveFiles", &e.to_string());
        }
    }
}

fn show(path: PathBuf) -> Result<(), slint::PlatformError> {
    let w = FileViewer::new()?;
    w.set_sr(sr());
    w.set_filename(path.display().to_string().into());
    let generation = Arc::new(AtomicU64::new(0));
    let closed = generation.clone();
    let weak = w.as_weak();
    w.on_close_viewer(move || {
        closed.fetch_add(1, Ordering::Relaxed);
        if let Some(w) = weak.upgrade() {
            let _ = w.hide();
        }
    });
    // One worker per window. A newer request invalidates queued work and ongoing searches.
    let (tx, rx) = mpsc::channel::<(u64, String, String)>();
    let closed = generation.clone();
    w.window().on_close_requested(move || {
        closed.fetch_add(1, Ordering::Relaxed);
        slint::CloseRequestResponse::HideWindow
    });
    let id = generation.clone();
    let weak = w.as_weak();
    w.on_action(move |action, query| {
        if let Some(w) = weak.upgrade() {
            let seq = id.fetch_add(1, Ordering::Relaxed) + 1;
            w.set_status(text("Loading…", "Učitavanje…").into());
            let _ = tx.send((seq, action.to_string(), query.to_string()));
        }
    });
    let weak = w.as_weak();
    std::thread::spawn(move || {
        let mut pos = Position::default();
        while let Ok((seq, action, query)) = rx.recv() {
            let stale = || generation.load(Ordering::Relaxed) != seq;
            if stale() {
                continue;
            }
            let result = load(&path, pos.clone(), &action, query, stale);
            if stale() {
                continue;
            }
            if let Ok(page) = &result {
                pos = page.pos.clone();
            }
            let id = generation.clone();
            let _ = weak.upgrade_in_event_loop(move |w| {
                if id.load(Ordering::Relaxed) == seq {
                    match result {
                        Ok(page) => display(&w, page),
                        Err(e) => w.set_status(e.into()),
                    }
                }
            });
        }
    });
    w.show()?;
    w.invoke_action("open".into(), "".into());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_wrap_and_switch_mode() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui/viewer.rs");
        let run = |pos, action| load(&path, pos, action, "Position".into(), || false).unwrap();
        let first = run(Position::default(), "find");
        assert!(first.body.starts_with("Position"));
        let next = run(first.pos.clone(), "find");
        assert!(next.pos.offset > first.pos.offset);
        let hex = run(next.pos.clone(), "hex");
        assert!(hex.body.contains("50 6F 73 69 74 69 6F 6E"));
        assert_eq!(hex.pos.offset, next.pos.offset);
        let end = Position {
            offset: first.size - 1,
            ..Default::default()
        };
        assert_eq!(run(end, "find").pos.offset, first.pos.offset);
    }

    #[test]
    fn image_and_text_window() {
        i_slint_backend_testing::init_no_event_loop();
        let w = FileViewer::new().unwrap();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let img = load(
            &dir.join("ui/app-icon.png"),
            Position::default(),
            "open",
            String::new(),
            || false,
        )
        .unwrap();
        display(&w, img);
        assert!(w.get_showing_image());
        assert!(!w.get_more());
        let txt = load(
            &dir.join("src/ui/viewer.rs"),
            Position::default(),
            "open",
            String::new(),
            || false,
        )
        .unwrap();
        display(&w, txt);
        assert!(!w.get_showing_image());
        assert!(w.get_more());
        assert!(w.get_content().starts_with("use super"));
    }
}

#[cfg(test)]
#[test]
fn viewer_keyboard_search_and_close() {
    use slint::platform::{Key, WindowEvent};
    i_slint_backend_testing::init_no_event_loop();
    let win = FileViewer::new().unwrap();
    let actions = Rc::new(RefCell::new(Vec::new()));
    let output = actions.clone();
    win.on_action(move |action, query| {
        output
            .borrow_mut()
            .push((action.to_string(), query.to_string()))
    });
    let closed = Rc::new(std::cell::Cell::new(false));
    let flag = closed.clone();
    win.on_close_viewer(move || flag.set(true));
    win.show().unwrap();
    let press = |text: slint::SharedString| {
        win.window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        win.window()
            .dispatch_event(WindowEvent::KeyReleased { text });
    };
    win.set_more(true);
    press(Key::PageDown.into());
    win.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    press("f".into());
    win.window().dispatch_event(WindowEvent::KeyReleased {
        text: Key::Control.into(),
    });
    press("x".into());
    press(Key::Return.into());
    assert_eq!(
        *actions.borrow(),
        vec![
            ("next".to_string(), String::new()),
            ("find".to_string(), "x".into())
        ]
    );
    press(Key::Escape.into());
    assert!(closed.get());
    win.hide().unwrap();
}
