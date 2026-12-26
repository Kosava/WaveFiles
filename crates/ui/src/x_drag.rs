//! X11 file drags. Use a private selection owner so winit keeps its own event queue.
mod icon;
use crate::{native_drag, ui, MainWindow};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{
    winit_030::{
        winit::event::{ElementState, MouseButton, WindowEvent},
        EventResult, WinitWindowAccessor,
    },
    ComponentHandle,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use x11rb::{
    connection::{Connection, RequestConnection},
    protocol::{xproto::*, Event},
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
    CURRENT_TIME, NONE,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
x11rb::atom_manager! {
    Atoms:AtomsCookie{
        XdndAware,XdndProxy,XdndSelection,XdndEnter,XdndLeave,XdndPosition,XdndStatus,
        XdndActionCopy,XdndActionPrivate,XdndActionList,XdndDrop,XdndFinished,TARGETS,
        uri:b"text/uri-list",
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Target {
    window: Window,
    proxy: Window,
    version: u32,
}
struct Offer {
    icon: Option<Window>,
    released: Option<(Option<Target>, u32)>,
    bytes: Vec<u8>,
    target: Option<Target>,
    last: Option<u32>,
    accepted: bool,
    waiting: Option<Instant>,
    dropped: Option<Instant>,
}
#[derive(Default)]
struct Receiving {
    hover: bool,
    paths: Vec<PathBuf>,
    destination: Option<PathBuf>,
}
pub(crate) struct XDrag {
    c: RustConnection,
    a: Atoms,
    origin: Window,
    owner: Window,
    outgoing: Option<Offer>,
    incoming: Receiving,
    pub(crate) pressed: Option<Vec<PathBuf>>,
}

fn pack(x: i16, y: i16) -> u32 {
    (x as u16 as u32) << 16 | y as u16 as u32
}
fn over(rect: [f32; 4], x: f32, y: f32) -> bool {
    x >= rect[0] && y >= rect[1] && x < rect[2] && y < rect[3]
}
fn pane_at(w: &MainWindow, p: &QueryPointerReply) -> Option<usize> {
    let scale = w.window().scale_factor();
    (0..2).find(|&pane| {
        over(
            std::array::from_fn(|i| w.invoke_drop_edge(pane as i32, i as i32)),
            p.win_x as f32 / scale,
            p.win_y as f32 / scale,
        )
    })
}
impl XDrag {
    fn new(origin: Window) -> Result<Self> {
        let (c, screen) = x11rb::connect(None)?;
        let owner = c.generate_id()?;
        let a = Atoms::new(&c)?.reply()?;
        let root = c.setup().roots[screen].root;
        c.create_window(
            0,
            owner,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new(),
        )?
        .check()?;
        c.change_property32(PropMode::REPLACE, owner, a.XdndAware, AtomEnum::ATOM, &[5])?;
        c.change_property32(
            PropMode::REPLACE,
            owner,
            a.XdndActionList,
            AtomEnum::ATOM,
            &[a.XdndActionCopy],
        )?;
        c.flush()?;
        Ok(Self {
            c,
            a,
            origin,
            owner,
            outgoing: None,
            incoming: Receiving::default(),
            pressed: None,
        })
    }
    fn prop(&self, win: Window, key: Atom, kind: AtomEnum) -> Option<u32> {
        let r = self
            .c
            .get_property(false, win, key, kind, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        let value = r.value32()?.next();
        value
    }
    fn target(&self, root: Window) -> Option<Target> {
        // Follow the window-manager frame down to the first XDND-aware client.
        let mut win = root;
        for _ in 0..16 {
            win = self.c.query_pointer(win).ok()?.reply().ok()?.child;
            if win == NONE || win == self.origin {
                return None;
            }
            let proxy = self
                .prop(win, self.a.XdndProxy, AtomEnum::WINDOW)
                .filter(|&p| {
                    p != NONE && self.prop(p, self.a.XdndProxy, AtomEnum::WINDOW) == Some(p)
                })
                .unwrap_or(win);
            if let Some(version) = self
                .prop(proxy, self.a.XdndAware, AtomEnum::ATOM)
                .filter(|&v| v >= 3)
            {
                return Some(Target {
                    window: win,
                    proxy,
                    version: version.min(5),
                });
            }
        }
        None
    }
    fn message(&self, t: Target, kind: Atom, data: [u32; 5]) -> Result<()> {
        let msg = ClientMessageEvent::new(32, t.window, kind, data);
        self.c
            .send_event(false, t.proxy, EventMask::NO_EVENT, msg)?
            .ignore_error();
        Ok(())
    }
    fn begin(&mut self, paths: &[PathBuf]) -> Result<()> {
        let bytes = native_drag::uri_list(paths);
        if paths.is_empty() || bytes.len() + 64 > self.c.maximum_request_bytes() {
            return Err("Selection too large for X11 drag".into());
        }
        self.c
            .set_selection_owner(self.owner, self.a.XdndSelection, CURRENT_TIME)?
            .check()?;
        if self
            .c
            .get_selection_owner(self.a.XdndSelection)?
            .reply()?
            .owner
            != self.owner
        {
            return Err("X11 selection unavailable".into());
        }
        self.outgoing = Some(Offer {
            bytes,
            icon: None,
            released: None,
            target: None,
            last: None,
            accepted: false,
            waiting: None,
            dropped: None,
        });
        self.pressed = None;
        Ok(())
    }
    fn stop(&mut self) -> Result<()> {
        if let Some(d) = self.outgoing.take() {
            if let Some(icon) = d.icon {
                self.c.destroy_window(icon)?.ignore_error();
            }
            if let Some(t) = d.target.filter(|_| d.dropped.is_none()) {
                self.message(t, self.a.XdndLeave, [self.owner, 0, 0, 0, 0])?;
            }
            if self
                .c
                .get_selection_owner(self.a.XdndSelection)?
                .reply()?
                .owner
                == self.owner
            {
                self.c
                    .set_selection_owner(NONE, self.a.XdndSelection, CURRENT_TIME)?;
            }
            self.c.flush()?;
        }
        Ok(())
    }
    fn selection(&self, r: SelectionRequestEvent) -> Result<()> {
        let property = if r.property == NONE {
            r.target
        } else {
            r.property
        };
        let mut answer = NONE;
        if let Some(d) = self
            .outgoing
            .as_ref()
            .filter(|_| r.selection == self.a.XdndSelection && r.owner == self.owner)
        {
            if r.target == self.a.uri {
                self.c
                    .change_property8(PropMode::REPLACE, r.requestor, property, r.target, &d.bytes)?
                    .ignore_error();
                answer = property;
            } else if r.target == self.a.TARGETS {
                self.c
                    .change_property32(
                        PropMode::REPLACE,
                        r.requestor,
                        property,
                        AtomEnum::ATOM,
                        &[self.a.TARGETS, self.a.uri],
                    )?
                    .ignore_error();
                answer = property;
            }
        }
        let notify = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: r.time,
            requestor: r.requestor,
            selection: r.selection,
            target: r.target,
            property: answer,
        };
        self.c
            .send_event(false, r.requestor, EventMask::NO_EVENT, notify)?
            .ignore_error();
        Ok(())
    }
    fn events(&mut self) -> Result<()> {
        for _ in 0..64 {
            let Some(ev) = self.c.poll_for_event()? else {
                break;
            };
            match ev {
                Event::SelectionRequest(r) => self.selection(r)?,
                Event::SelectionClear(e) if e.selection == self.a.XdndSelection => self.stop()?,
                Event::ClientMessage(m) if m.window == self.owner && m.format == 32 => {
                    let v = m.data.as_data32();
                    let Some(d) = self.outgoing.as_mut() else {
                        continue;
                    };
                    if !d
                        .target
                        .is_some_and(|t| t.window == v[0] || t.proxy == v[0])
                    {
                        continue;
                    }
                    if m.type_ == self.a.XdndStatus {
                        d.waiting = None;
                        d.accepted = v[1] & 1 != 0
                            && (v[4] == self.a.XdndActionCopy || v[4] == self.a.XdndActionPrivate);
                    } else if m.type_ == self.a.XdndFinished && d.dropped.is_some() {
                        self.stop()?
                    }
                }
                _ => {}
            }
        }
        self.c.flush()?;
        Ok(())
    }
    fn advance(&mut self) -> Result<()> {
        self.events()?;
        let Some(d) = self.outgoing.as_ref() else {
            return Ok(());
        };
        if let Some(when) = d.dropped {
            if when.elapsed() > Duration::from_secs(15) {
                self.stop()?;
            }
            return Ok(());
        }
        // Freeze the destination at release, even if XdndStatus arrives late.
        let (target, xy, down) = if let Some((t, xy)) = d.released {
            (t, xy, false)
        } else {
            let p = self.c.query_pointer(self.origin)?.reply()?;
            let down = p.mask.contains(KeyButMask::BUTTON1);
            let xy = pack(p.root_x, p.root_y);
            let target = self.target(p.root);
            if let Some(icon) = d.icon {
                if down {
                    self.c.configure_window(
                        icon,
                        &ConfigureWindowAux::new()
                            .x(p.root_x as i32)
                            .y(p.root_y as i32)
                            .stack_mode(StackMode::ABOVE),
                    )?;
                    self.c.map_window(icon)?;
                } else {
                    self.c.unmap_window(icon)?;
                }
                self.c.flush()?;
            }
            if !down {
                self.outgoing.as_mut().unwrap().released = Some((target, xy));
            }
            (target, xy, down)
        };
        let d = self.outgoing.as_ref().unwrap();
        if d.target != target {
            if let Some(old) = d.target {
                self.message(old, self.a.XdndLeave, [self.owner, 0, 0, 0, 0])?;
            }
            if let Some(new) = target {
                self.message(
                    new,
                    self.a.XdndEnter,
                    [self.owner, new.version << 24, self.a.uri, 0, 0],
                )?;
            }
            let d = self.outgoing.as_mut().unwrap();
            d.target = target;
            d.accepted = false;
            d.waiting = None;
            d.last = None;
        }
        let Some(t) = target else {
            if !down {
                self.stop()?;
            }
            return Ok(());
        };
        let d = self.outgoing.as_ref().unwrap();
        if let Some(sent) = d.waiting {
            if sent.elapsed() < Duration::from_millis(500) {
                return Ok(());
            }
            if !down {
                return self.stop();
            }
        }
        if d.last != Some(xy) || d.waiting.is_some() {
            self.message(
                t,
                self.a.XdndPosition,
                [self.owner, 0, xy, CURRENT_TIME, self.a.XdndActionCopy],
            )?;
            let d = self.outgoing.as_mut().unwrap();
            d.waiting = Some(Instant::now());
            d.last = Some(xy);
        } else if !down {
            if !d.accepted {
                return self.stop();
            }
            self.message(t, self.a.XdndDrop, [self.owner, 0, CURRENT_TIME, 0, 0])?;
            self.outgoing.as_mut().unwrap().dropped = Some(Instant::now());
        }
        self.c.flush()?;
        Ok(())
    }
}
fn handoff(ui: &ui::Ui, moving: bool) {
    ui.local.borrow_mut().drag = None;
    ui.drag_timer.set_interval(Duration::from_millis(12));
    let _ = slint::invoke_from_event_loop(move || {
        ui::with_ui(|u| u.with_win(|w| native_drag::release(w.window(), u, moving)))
    });
}
pub fn alt(ui: &ui::Ui) -> bool {
    let mut x = ui.x_drag.borrow_mut();
    let Some(x) = x.as_mut() else { return false };
    let Some(paths) = x.pressed.take() else {
        return false;
    };
    if x.outgoing.is_some()
        || !x
            .c
            .query_pointer(x.origin)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some_and(|p| p.mask.contains(KeyButMask::BUTTON1))
    {
        return false;
    }
    if let Err(e) = x.begin(&paths) {
        ui.flash(&e.to_string());
        return false;
    }
    ui.with_win(|w| {
        let icon = x.icon(w, &paths).ok();
        x.outgoing.as_mut().unwrap().icon = icon;
    });
    let moving = ui.local.borrow().drag.is_some();
    handoff(ui, moving);
    true
}
pub fn cancel(ui: &ui::Ui) -> bool {
    let mut x = ui.x_drag.borrow_mut();
    let Some(x) = x.as_mut() else { return false };
    if x.outgoing.as_ref().is_some_and(|d| d.dropped.is_none()) {
        let _ = x.stop();
        return true;
    }
    false
}
impl XDrag {
    fn tick(&mut self, w: &MainWindow, u: &ui::Ui) -> Result<()> {
        if self.outgoing.is_some() {
            self.advance()?;
        } else if u.local.borrow().drag.is_some() {
            let p = self.c.query_pointer(self.origin)?.reply()?;
            let size = w.window().size();
            if p.mask.contains(KeyButMask::BUTTON1)
                && (p.win_x < 0
                    || p.win_y < 0
                    || p.win_x as u32 >= size.width
                    || p.win_y as u32 >= size.height)
            {
                let paths = u.local.borrow().drag.as_ref().unwrap().1.clone();
                self.begin(&paths)?;
                let icon = self.icon(w, &paths).ok();
                self.outgoing.as_mut().unwrap().icon = icon;
                handoff(u, true);
            }
        }
        if self.incoming.hover {
            let p = self.c.query_pointer(self.origin)?.reply()?;
            let pane = pane_at(w, &p);
            w.set_external_hover(pane.map_or(0, |p| p as i32 + 1));
        }
        if !self.incoming.paths.is_empty() {
            let drop = std::mem::take(&mut self.incoming);
            w.set_external_hover(0);
            if let Some(dst) = drop
                .destination
                .filter(|_| matches!(u.local.borrow().mode, ui::Mode::Normal))
            {
                u.transfer(drop.paths, dst, false)
            } else {
                u.flash("Drop files over an available file pane")
            }
        }
        Ok(())
    }
}
fn monitor_change(event: &WindowEvent) {
    if matches!(event, WindowEvent::ScaleFactorChanged { .. }) {
        let _ = slint::invoke_from_event_loop(|| ui::with_ui(|u| u.apply_zoom()));
    }
}
pub fn install(w: &MainWindow, u: &ui::Ui) -> bool {
    let handle = w.window().window_handle();
    let Ok(h) = handle.window_handle() else {
        return false;
    };
    let id = match h.as_raw() {
        RawWindowHandle::Xlib(x) => x.window as u32,
        RawWindowHandle::Xcb(x) => x.window.get(),
        _ => {
            w.window().on_winit_window_event(|_, event| {
                monitor_change(event);
                EventResult::Propagate
            });
            return false;
        }
    };
    let x = match XDrag::new(id) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("X11 drag unavailable: {e}");
            return true;
        }
    };
    *u.x_drag.borrow_mut() = Some(x);
    // Winit sends one DroppedFile per URI in a single event loop turn.
    w.window().on_winit_window_event(move |_, event| {
        monitor_change(event);
        ui::with_ui(|u| {
            let Ok(mut state) = u.x_drag.try_borrow_mut() else {
                return;
            };
            let Some(x) = state.as_mut() else { return };
            match event {
                WindowEvent::MouseInput {
                    state: ElementState::Released,
                    button: MouseButton::Left,
                    ..
                } => x.pressed = None,
                WindowEvent::HoveredFile(_) => x.incoming.hover = true,
                WindowEvent::HoveredFileCancelled => {
                    x.incoming.hover = false;
                    u.with_win(|w| w.set_external_hover(0));
                }
                WindowEvent::DroppedFile(path) if path.is_absolute() && path.parent().is_some() => {
                    if x.incoming.paths.is_empty() {
                        x.incoming.hover = false;
                        if let Some(w) = u.win.upgrade() {
                            x.incoming.destination =
                                x.c.query_pointer(id)
                                    .ok()
                                    .and_then(|c| c.reply().ok())
                                    .and_then(|p| pane_at(&w, &p))
                                    .map(|pane| u.ws.borrow().panes[pane].tab().path.clone());
                        }
                    }
                    x.incoming.paths.push(path.clone());
                }
                _ => {}
            }
        });
        EventResult::Propagate
    });
    u.drag_timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(40),
        || {
            ui::with_ui(|ui| {
                ui.with_win(|w| {
                    let mut state = ui.x_drag.borrow_mut();
                    let Some(x) = state.as_mut() else { return };
                    if let Err(e) = x.tick(w, ui) {
                        let _ = x.stop();
                        ui.flash(&format!("X11 drag failed: {e}"));
                    }
                    let active = x.outgoing.is_some()
                        || x.incoming.hover
                        || ui.local.borrow().drag.is_some();
                    let ms = Duration::from_millis(if active { 12 } else { 40 });
                    if ui.drag_timer.interval() != ms {
                        ui.drag_timer.set_interval(ms);
                    }
                })
            })
        },
    );
    true
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn screen_coordinates() {
        assert_eq!(pack(-1, 2), 0xffff0002);
        assert_eq!(pack(10, -3), 0x000afffd);
    }
    #[test]
    fn hover_excludes_edges() {
        assert!(over([20., 50., 100., 150.], 20., 50.));
        assert!(!over([20., 50., 100., 150.], 100., 60.));
        assert!(!over([0.; 4], 0., 0.));
    }

    // The test takes ownership of XdndSelection. Only run on a disposable display.
    #[test]
    #[ignore = "needs a private Xvfb display"]
    fn isolated_xdnd_selection() -> Result<()> {
        assert_eq!(std::env::var("SC_XVFB_TEST").as_deref(), Ok("1"));
        let (peer, screen) = x11rb::connect(None)?;
        let root = peer.setup().roots[screen].root;
        let receiver = peer.generate_id()?;
        peer.create_window(
            0,
            receiver,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new(),
        )?
        .check()?;
        let mut x = XDrag::new(root)?;
        x.begin(&[PathBuf::from("/tmp/test file"), PathBuf::from("/tmp/č")])?;
        let t = Target {
            window: receiver,
            proxy: receiver,
            version: 5,
        };
        x.outgoing.as_mut().unwrap().target = Some(t);
        x.message(t, x.a.XdndEnter, [x.owner, 5 << 24, x.a.uri, 0, 0])?;
        x.c.flush()?;
        let Event::ClientMessage(m) = peer.wait_for_event()? else {
            panic!("missing enter")
        };
        assert_eq!(m.data.as_data32()[2], x.a.uri);
        let status = ClientMessageEvent::new(
            32,
            x.owner,
            x.a.XdndStatus,
            [receiver, 1, 0, 0, x.a.XdndActionCopy],
        );
        peer.send_event(false, x.owner, EventMask::NO_EVENT, status)?
            .check()?;
        peer.convert_selection(
            receiver,
            x.a.XdndSelection,
            x.a.uri,
            x.a.XdndSelection,
            CURRENT_TIME,
        )?
        .check()?;
        x.c.get_input_focus()?.reply()?;
        x.events()?;
        assert!(x.outgoing.as_ref().unwrap().accepted);
        let Event::SelectionNotify(n) = peer.wait_for_event()? else {
            panic!("missing selection")
        };
        assert_eq!(n.property, x.a.XdndSelection);
        let raw = peer
            .get_property(true, receiver, n.property, x.a.uri, 0, 1024)?
            .reply()?
            .value;
        assert_eq!(raw, b"file:///tmp/test%20file\r\nfile:///tmp/%C4%8D\r\n");
        x.stop()?;
        assert_eq!(
            x.c.get_selection_owner(x.a.XdndSelection)?.reply()?.owner,
            NONE
        );
        Ok(())
    }
}
