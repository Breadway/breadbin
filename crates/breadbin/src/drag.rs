//! Dragging files to and from other programs. Slint does not do this on
//! Wayland, so it is done beside it, on the same connection.

use std::{
    fs::File,
    io::{Read, Write},
    os::fd::{AsFd, OwnedFd},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    thread,
    time::Duration,
};

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{MemfdFlags, memfd_create},
    pipe::{PipeFlags, pipe_with},
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum,
    backend::{Backend, ObjectId},
    delegate_noop, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::{DndAction, WlDataDeviceManager},
        wl_data_offer::{self, WlDataOffer},
        wl_data_source::{self, WlDataSource},
        wl_pointer::{self, ButtonState, WlPointer},
        wl_registry::WlRegistry,
        wl_seat::{self, Capability, WlSeat},
        wl_shm::{Format, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};

const FILES: &str = "text/uri-list";
const TEXT: &str = "text/plain;charset=utf-8";
/// More than this is no list of files.
const MOST: u64 = 16 << 20;
/// A program that does not finish writing is not waited for.
const PATIENCE: Timespec = Timespec {
    tv_sec: 10,
    tv_nsec: 0,
};
const ICON: i32 = 36;

#[derive(Debug, Clone, PartialEq)]
pub enum Moved {
    /// Files are over the window, here.
    Over(f32, f32),
    Left,
    /// Files were let go of here, as a list of URIs.
    Dropped(String),
    /// What was dragged from here has landed, or has not.
    Ended,
}

type Tell = Arc<dyn Fn(Moved) + Send + Sync>;

/// Everything needed to begin a drag.
pub struct Drags {
    qh: QueueHandle<State>,
    connection: Connection,
    manager: WlDataDeviceManager,
    device: WlDataDevice,
    compositor: WlCompositor,
    shm: WlShm,
    window: WlSurface,
    press: Arc<AtomicU32>,
}

struct State {
    tell: Tell,
    press: Arc<AtomicU32>,
    pointer: Option<WlPointer>,
    /// The offer that is over the window, and whether it has files.
    offer: Option<WlDataOffer>,
    coming: Vec<(WlDataOffer, bool)>,
}

/// The list for one drag, kept with it.
struct Uris(Arc<str>, Option<WlSurface>);

impl Drags {
    /// `None` where there is no Wayland, or the window is not open yet.
    pub fn new(
        window: &slint::Window,
        tell: impl Fn(Moved) + Send + Sync + 'static,
    ) -> Option<Self> {
        let handle = window.window_handle();
        let RawDisplayHandle::Wayland(display) = handle.display_handle().ok()?.as_raw() else {
            return None;
        };
        let RawWindowHandle::Wayland(surface) = handle.window_handle().ok()?.as_raw() else {
            return None;
        };
        // SAFETY: both belong to the one window, which is open until the
        // program ends, and the program ends without closing the display.
        let (backend, surface) = unsafe {
            let id = ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast());
            (
                Backend::from_foreign_display(display.display.as_ptr().cast()),
                id.ok()?,
            )
        };
        let connection = Connection::from_backend(backend);
        let window = WlSurface::from_id(&connection, surface).ok()?;
        let (globals, mut queue) = registry_queue_init::<State>(&connection).ok()?;
        let qh = queue.handle();
        let manager: WlDataDeviceManager = globals.bind(&qh, 3..=3, ()).ok()?;
        let seat: WlSeat = globals.bind(&qh, 1..=5, ()).ok()?;
        let press = Arc::new(AtomicU32::new(0));
        let drags = Self {
            device: manager.get_data_device(&seat, &qh, ()),
            compositor: globals.bind(&qh, 4..=4, ()).ok()?,
            shm: globals.bind(&qh, 1..=1, ()).ok()?,
            press: press.clone(),
            manager,
            window,
            connection,
            qh,
        };
        let mut state = State {
            tell: Arc::new(tell),
            press,
            pointer: None,
            offer: None,
            coming: Vec::new(),
        };
        thread::spawn(move || while queue.blocking_dispatch(&mut state).is_ok() {});
        Some(drags)
    }

    /// Let the user drag these out. They are only ever offered to be copied, so
    /// that no other program removes them.
    pub fn start(&self, uris: String, many: bool, colour: [u8; 3]) -> bool {
        let serial = self.press.swap(0, Ordering::Relaxed);
        if serial == 0 {
            return false;
        }
        let icon = self.icon(many, colour);
        let data = Uris(uris.into(), icon.clone());
        let source = self.manager.create_data_source(&self.qh, data);
        source.offer(FILES.into());
        source.offer(TEXT.into());
        source.set_actions(DndAction::Copy);
        let window = Some(&self.window).filter(|w| w.is_alive());
        let Some(window) = window else {
            return false;
        };
        self.device
            .start_drag(Some(&source), window, icon.as_ref(), serial);
        if let Some(icon) = &icon {
            icon.damage_buffer(0, 0, ICON, ICON);
            icon.commit();
        }
        self.connection.flush().is_ok()
    }

    /// A sheet of paper, or several.
    fn icon(&self, many: bool, [r, g, b]: [u8; 3]) -> Option<WlSurface> {
        let size = ICON * ICON * 4;
        let memory = memfd_create("breadbin-drag", MemfdFlags::CLOEXEC).ok()?;
        let mut pixels = Vec::with_capacity(size as usize);
        for y in 0..ICON {
            for x in 0..ICON {
                let sheet = |at: i32| {
                    let (x, y) = (x - 8 - at, y - 4 - at);
                    let inside = (0..20).contains(&x) && (0..26).contains(&y);
                    let fold = x - y > 12;
                    let edge = x == 0 || y == 0 || x == 19 || y == 25 || x - y == 12;
                    (inside && !fold).then_some(edge)
                };
                let edge = sheet(0).or_else(|| sheet(5).filter(|_| many));
                let shade = |c: u8| if edge == Some(true) { c / 2 } else { c };
                pixels.extend(match edge {
                    Some(_) => [shade(b), shade(g), shade(r), 255],
                    None => [0; 4],
                });
            }
        }
        let mut memory = File::from(memory);
        memory.write_all(&pixels).ok()?;
        let pool = self.shm.create_pool(memory.as_fd(), size, &self.qh, ());
        let buffer = pool.create_buffer(0, ICON, ICON, ICON * 4, Format::Argb8888, &self.qh, ());
        pool.destroy();
        let surface = self.compositor.create_surface(&self.qh, ());
        surface.attach(Some(&buffer), 0, 0);
        Some(surface)
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        state: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        (): &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(can),
        } = event
        {
            if !can.contains(Capability::Pointer) {
                state.pointer = None;
            } else if state.pointer.is_none() {
                state.pointer = Some(seat.get_pointer(qh, ()));
            }
        }
    }
}

impl Dispatch<WlPointer, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_pointer::Event::Button {
            serial,
            state: WEnum::Value(now),
            ..
        } = event
        {
            // A drag has to name the press it comes from.
            let serial = if now == ButtonState::Pressed {
                serial
            } else {
                0
            };
            state.press.store(serial, Ordering::Relaxed);
        }
    }
}

impl Dispatch<WlDataDevice, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        (): &(),
        connection: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_data_device::Event;
        match event {
            Event::DataOffer { id } => state.coming.push((id, false)),
            Event::Enter {
                serial,
                x,
                y,
                id: Some(offer),
                ..
            } => {
                let coming = std::mem::take(&mut state.coming);
                let files = coming.iter().any(|(o, files)| *o == offer && *files);
                if files {
                    offer.accept(serial, Some(FILES.into()));
                    offer.set_actions(DndAction::Copy, DndAction::Copy);
                    state.offer = Some(offer);
                    (state.tell)(Moved::Over(x as f32, y as f32));
                } else {
                    offer.accept(serial, None);
                }
            }
            Event::Motion { x, y, .. } if state.offer.is_some() => {
                (state.tell)(Moved::Over(x as f32, y as f32));
            }
            Event::Leave => {
                if let Some(offer) = state.offer.take() {
                    offer.destroy();
                    (state.tell)(Moved::Left);
                }
            }
            Event::Drop => {
                let Some(offer) = state.offer.take() else {
                    return;
                };
                let Ok((read, write)) = pipe_with(PipeFlags::CLOEXEC) else {
                    return;
                };
                offer.receive(FILES.into(), write.as_fd());
                let _ = connection.flush();
                drop(write);
                let (tell, connection) = (state.tell.clone(), connection.clone());
                thread::spawn(move || {
                    let text = read_all(read);
                    if text.is_some() {
                        offer.finish();
                    }
                    offer.destroy();
                    let _ = connection.flush();
                    tell(text.map_or(Moved::Left, Moved::Dropped));
                });
            }
            // The clipboard's, which is not looked at here.
            Event::Selection { id } => {
                state.coming.clear();
                if let Some(offer) = id {
                    offer.destroy();
                }
            }
            _ => {}
        }
    }

    event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}

fn read_all(pipe: OwnedFd) -> Option<String> {
    let mut pipe = File::from(pipe);
    let (mut all, mut chunk) = (Vec::new(), [0; 8192]);
    loop {
        let mut wait = [PollFd::new(&pipe, PollFlags::IN)];
        if poll(&mut wait, Some(&PATIENCE)).ok()? == 0 || all.len() as u64 > MOST {
            return None;
        }
        match pipe.read(&mut chunk).ok()? {
            0 => return String::from_utf8(all).ok(),
            n => all.extend_from_slice(&chunk[..n]),
        }
    }
}

impl Dispatch<WlDataOffer, ()> for State {
    fn event(
        state: &mut Self,
        offer: &WlDataOffer,
        event: wl_data_offer::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event
            && mime_type == FILES
            && let Some((_, files)) = state.coming.iter_mut().find(|(o, _)| o == offer)
        {
            *files = true;
        }
    }
}

impl Dispatch<WlDataSource, Uris> for State {
    fn event(
        state: &mut Self,
        source: &WlDataSource,
        event: wl_data_source::Event,
        data: &Uris,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_data_source::Event;
        match event {
            Event::Send { fd, .. } => {
                let uris = data.0.clone();
                thread::spawn(move || {
                    let _ = File::from(fd).write_all(uris.as_bytes());
                });
            }
            Event::Cancelled | Event::DndFinished => {
                source.destroy();
                if let Some(icon) = &data.1 {
                    icon.destroy();
                }
                // What was dropped on ourselves is read first.
                let tell = state.tell.clone();
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(100));
                    tell(Moved::Ended);
                });
            }
            _ => {}
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(State: WlDataDeviceManager);
delegate_noop!(State: WlCompositor);
delegate_noop!(State: WlShmPool);
delegate_noop!(State: ignore WlShm);
delegate_noop!(State: ignore WlBuffer);
delegate_noop!(State: ignore WlSurface);
