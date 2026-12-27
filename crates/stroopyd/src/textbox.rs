//! Writes straight into the focused text box, as an input method does for
//! Japanese or Chinese. Words show underlined while you speak and are swapped
//! for the finished text at the end. Silk sits under the cursor.
//!
//! Apps have to offer their text box over Wayland. For the rest, `commit`
//! returns false and the caller pastes instead.

use crate::{
    focus::Events,
    silk::{self, Silk},
};
use anyhow::{Context, Result};
use std::{
    fs::File,
    io::ErrorKind,
    ops::Range,
    os::{
        fd::{AsFd, AsRawFd, FromRawFd, OwnedFd},
        unix::fs::FileExt,
    },
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};
use stroopy_core::config::Size;
use tokio::sync::{oneshot, watch};
use wayland_client::{
    backend::WaylandError,
    delegate_noop,
    globals::{registry_queue_init, GlobalListContents},
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_output::{self, WlOutput},
        wl_region::WlRegion,
        wl_registry::WlRegistry,
        wl_seat::WlSeat,
        wl_shm,
        wl_shm_pool::WlShmPool,
        wl_subcompositor::WlSubcompositor,
        wl_subsurface::WlSubsurface,
        wl_surface::WlSurface,
    },
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
};
use wayland_protocols::wp::{
    text_input::zv3::client::zwp_text_input_v3::ContentPurpose,
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};
use wayland_protocols_misc::zwp_input_method_v2::client::{
    zwp_input_method_manager_v2::ZwpInputMethodManagerV2,
    zwp_input_method_v2::{self, ZwpInputMethodV2},
    zwp_input_popup_surface_v2::{self, ZwpInputPopupSurfaceV2},
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, ZwlrLayerSurfaceV1},
};

const FRAME: Duration = Duration::from_millis(16);
/// Wayland messages hold 4 KB, so longer text goes in pieces.
const PIECE: usize = 3000;
/// How long the silk takes to fade once the text is in.
const FADE: Duration = Duration::from_millis(400);
/// How long an app gets to offer its text box.
const OFFER: Duration = Duration::from_millis(200);
/// Chromium holds back where its cursor is until it next hears from us, so the
/// words are sent again once it has had time to draw them.
const REPEAT: Duration = Duration::from_millis(50);
/// How long Hyprland gets to say you left a text box once you change window.
const LEFT: Duration = Duration::from_millis(60);
/// How far apart lines of text usually are, in cursor heights.
const LINE: f32 = 1.3;

enum Request {
    Open(Size),
    /// Opens it to finish an earlier dictation, without silk.
    Reopen,
    Show(String),
    Rewind(bool),
    Levels(Vec<f32>),
    Calm(bool),
    /// Hides the silk, or brings it back.
    Hide(bool),
    /// You're in another window.
    Moved,
    /// Replies false if there is no text box.
    Type {
        text: String,
        /// Lets go of the text box afterwards.
        last: bool,
        reply: oneshot::Sender<bool>,
    },
    /// Closes, and replies with the unfinished words.
    Leave(oneshot::Sender<String>),
    Close,
}

#[derive(Clone)]
pub struct TextBox {
    requests: mpsc::Sender<Request>,
    wake: Arc<OwnedFd>,
    /// Set while you're in a text box. The number changes with every visit.
    active: watch::Receiver<Option<u64>>,
    /// The first one you were in since you started talking.
    home: watch::Receiver<Option<u64>>,
}

impl TextBox {
    /// Fails if the compositor has no input method support.
    pub fn start() -> Result<Self> {
        let wake = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        anyhow::ensure!(wake >= 0, "no eventfd");
        let wake = Arc::new(unsafe { OwnedFd::from_raw_fd(wake) });
        let (requests, inbox) = mpsc::channel();
        let (active_tx, active) = watch::channel(None);
        let (home_tx, home) = watch::channel(None);
        let mut typist = Typist::connect(active_tx, home_tx)?;
        std::thread::Builder::new().name("textbox".into()).spawn({
            let wake = Arc::clone(&wake);
            move || {
                if let Err(error) = typist.run(&inbox, &wake) {
                    tracing::warn!("typing into text boxes stopped, pasting instead: {error:#}");
                }
                typist.state.active.send_replace(None);
            }
        })?;
        let textbox = Self {
            requests,
            wake,
            active,
            home,
        };
        tokio::spawn({
            let textbox = textbox.clone();
            async move {
                if let Err(error) = textbox.follow_windows().await {
                    tracing::warn!("can't tell when you change window: {error:#}");
                }
            }
        });
        Ok(textbox)
    }

    async fn follow_windows(&self) -> Result<()> {
        let mut events = Events::listen().await?;
        let mut window = events.next_window().await?;
        loop {
            let next = events.next_window().await?;
            if next != window {
                self.send(Request::Moved);
                window = next;
            }
        }
    }

    /// `size` is for the silk under the cursor.
    pub fn open(&self, size: Size) {
        self.send(Request::Open(size));
    }

    /// Replaces the unfinished words.
    pub fn show(&self, text: String) {
        self.send(Request::Show(text));
    }

    /// Runs the silk back, or on again. Call it before `show`.
    pub fn rewind(&self, back: bool) {
        self.send(Request::Rewind(back));
    }

    pub fn levels(&self, bands: Vec<f32>) {
        self.send(Request::Levels(bands));
    }

    /// True once you stop talking and the finished text is on its way.
    pub fn calm(&self, on: bool) {
        self.send(Request::Calm(on));
    }

    /// Hides the silk without letting go of the text box, or brings it back.
    pub fn hide(&self, on: bool) {
        self.send(Request::Hide(on));
    }

    pub fn reopen(&self) {
        self.send(Request::Reopen);
    }

    /// Swaps the unfinished words for finished text, and closes after the `last`
    /// piece. False if there is no text box.
    pub async fn write(&self, text: &str, last: bool) -> bool {
        let (reply, typed) = oneshot::channel();
        self.send(Request::Type {
            text: text.to_owned(),
            last,
            reply,
        });
        typed.await.unwrap_or(false)
    }

    /// Which text box you're in.
    pub fn visit(&self) -> Option<u64> {
        *self.active.borrow()
    }

    /// Which text box the words you're saying belong in.
    pub fn home(&self) -> Option<u64> {
        *self.home.borrow()
    }

    /// Closes, and returns the words that were showing.
    pub async fn leave(&self) -> String {
        let (reply, words) = oneshot::channel();
        self.send(Request::Leave(reply));
        words.await.unwrap_or_default()
    }

    /// Removes the unfinished words.
    pub fn close(&self) {
        self.send(Request::Close);
    }

    /// Waits briefly for the focused app to offer its text box.
    pub async fn offered(&self) -> bool {
        let mut active = self.active.clone();
        let offered = tokio::time::timeout(OFFER, active.wait_for(Option::is_some)).await;
        matches!(offered, Ok(Ok(_)))
    }

    fn send(&self, request: Request) {
        if self.requests.send(request).is_ok() {
            unsafe { libc::eventfd_write(self.wake.as_raw_fd(), 1) };
        }
    }
}

struct Typist {
    connection: Connection,
    queue: EventQueue<State>,
    state: State,
}

struct State {
    manager: ZwpInputMethodManagerV2,
    seat: WlSeat,
    compositor: WlCompositor,
    subcompositor: WlSubcompositor,
    shm: wl_shm::WlShm,
    /// For `Refresh`. Without them the silk stays on one line.
    overlays: Option<(ZwlrLayerShellV1, WpViewporter)>,
    /// Only exists while dictating, so another input method can work otherwise.
    session: Option<Session>,
    /// Dictations not finished yet. You can start one while another is transcribed.
    open: usize,
    text: String,
    /// What the text box shows. Falls behind `text` if you leave while talking.
    shown: String,
    /// When to send them again.
    repeat: Option<Instant>,
    /// When you last changed window, until it's clear that Hyprland said so.
    moved: Option<Instant>,
    calm: bool,
    /// The first text box you were in since you started talking. The words stay there.
    home: watch::Sender<Option<u64>>,
    visits: u64,
    /// No silk.
    bare: bool,
    silk: Silk,
    /// The cursor is on another line, so the picture is wrong until it is redrawn.
    stale: bool,
    /// As wide as the widest screen. Hyprland keeps a popup that wide in one
    /// place and says where the cursor is inside it.
    strip: usize,
    /// Kept so its size arrives.
    _screens: Vec<WlOutput>,
    active: watch::Sender<Option<u64>>,
}

struct Session {
    method: ZwpInputMethodV2,
    popup: ZwpInputPopupSurfaceV2,
    /// Under the line you're on.
    here: Sheet,
    /// Under the line before, attached to the one above.
    above: Sheet,
    attached: WlSubsurface,
    refresh: Option<Refresh>,
    /// How many `done` events have arrived. Every commit must quote it.
    serial: u32,
    offered: bool,
    private: bool,
    /// When it last said you went in or out of a text box.
    told: Option<Instant>,
    /// You left a text box without a word from Hyprland. It only follows you while
    /// an input method is connected, so it misses a move to the window it last
    /// saw. This stays connected until it catches up, or that text box would be
    /// missing from then on.
    missed: bool,
    /// The dictation is done, and this only stays until the silk has faded.
    closing: Option<Instant>,
}

/// A see-through surface with two pictures that take turns, so one is never drawn
/// on while it is shown.
struct Sheet {
    surface: WlSurface,
    size: [usize; 2],
    file: File,
    pixels: Vec<u8>,
    buffers: [WlBuffer; 2],
    next: usize,
}

impl Sheet {
    fn new(state: &State, size: [usize; 2], queue: &QueueHandle<State>) -> Result<Self> {
        let [w, h] = size;
        let bytes = w * h * 4;
        let fd = unsafe { libc::memfd_create(c"stroopy-silk".as_ptr(), libc::MFD_CLOEXEC) };
        anyhow::ensure!(fd >= 0, "no memory file");
        let file = unsafe { File::from_raw_fd(fd) };
        file.set_len(bytes as u64 * 2)?;
        let pool = state
            .shm
            .create_pool(file.as_fd(), bytes as i32 * 2, queue, ());
        let buffers = [0, bytes as i32].map(|at| {
            let format = wl_shm::Format::Argb8888;
            pool.create_buffer(at, w as i32, h as i32, w as i32 * 4, format, queue, ())
        });
        pool.destroy();
        Ok(Self {
            surface: state.compositor.create_surface(queue, ()),
            size,
            file,
            pixels: vec![0; bytes],
            buffers,
            next: 0,
        })
    }

    /// Clicks go to whatever is underneath.
    fn ignore_clicks(&self, compositor: &WlCompositor, queue: &QueueHandle<State>) {
        let nowhere = compositor.create_region(queue, ());
        self.surface.set_input_region(Some(&nowhere));
        nowhere.destroy();
    }

    /// `changed` is which columns are different.
    fn show(&mut self, changed: Range<usize>) -> Result<()> {
        let at = self.next * self.pixels.len();
        self.file.write_all_at(&self.pixels, at as u64)?;
        self.surface.attach(Some(&self.buffers[self.next]), 0, 0);
        let (from, wide) = (changed.start as i32, changed.len() as i32);
        self.surface
            .damage_buffer(from, 0, wide, self.size[1] as i32);
        self.surface.commit();
        self.next = 1 - self.next;
        Ok(())
    }

    fn destroy(&self) {
        self.surface.destroy();
        self.buffers.iter().for_each(WlBuffer::destroy);
    }
}

/// An empty layer over the whole screen. Hyprland draws the silk on the line
/// before, but only refreshes that part of the screen if something else changes
/// there, so this says it did. One pixel, stretched.
struct Refresh {
    layer: ZwlrLayerSurfaceV1,
    viewport: WpViewport,
    sheet: Sheet,
    ready: bool,
}

impl Refresh {
    fn new(state: &State, queue: &QueueHandle<State>) -> Result<Option<Self>> {
        let Some((shell, viewporter)) = &state.overlays else {
            return Ok(None);
        };
        let sheet = Sheet::new(state, [1, 1], queue)?;
        sheet.ignore_clicks(&state.compositor, queue);
        let viewport = viewporter.get_viewport(&sheet.surface, queue, ());
        let name = "stroopy".to_owned();
        let layer = shell.get_layer_surface(&sheet.surface, None, Layer::Overlay, name, queue, ());
        layer.set_anchor(Anchor::all());
        layer.set_exclusive_zone(-1);
        sheet.surface.commit();
        Ok(Some(Self {
            layer,
            viewport,
            sheet,
            ready: false,
        }))
    }

    fn destroy(&self) {
        self.viewport.destroy();
        self.layer.destroy();
        self.sheet.destroy();
    }
}

impl Typist {
    fn connect(
        active: watch::Sender<Option<u64>>,
        home: watch::Sender<Option<u64>>,
    ) -> Result<Self> {
        let connection = Connection::connect_to_env()?;
        let (globals, queue) = registry_queue_init::<State>(&connection)?;
        let handle = queue.handle();
        let state = State {
            manager: globals
                .bind(&handle, 1..=1, ())
                .context("the compositor has no input method support")?,
            seat: globals.bind(&handle, 1..=1, ())?,
            compositor: globals.bind(&handle, 4..=4, ())?,
            subcompositor: globals.bind(&handle, 1..=1, ())?,
            shm: globals.bind(&handle, 1..=1, ())?,
            overlays: globals
                .bind(&handle, 1..=1, ())
                .ok()
                .zip(globals.bind(&handle, 1..=1, ()).ok()),
            session: None,
            open: 0,
            text: String::new(),
            shown: String::new(),
            repeat: None,
            moved: None,
            calm: false,
            home,
            visits: 0,
            bare: false,
            silk: Silk::new(Size::default(), 1),
            stale: false,
            strip: 1920,
            _screens: globals.contents().with_list(|all| {
                all.iter()
                    .filter(|global| global.interface == WlOutput::interface().name)
                    .map(|global| globals.registry().bind(global.name, 1, &handle, ()))
                    .collect()
            }),
            active,
        };
        Ok(Self {
            connection,
            queue,
            state,
        })
    }

    fn run(&mut self, inbox: &mpsc::Receiver<Request>, wake: &OwnedFd) -> Result<()> {
        let mut last = Instant::now();
        loop {
            self.queue.dispatch_pending(&mut self.state)?;
            loop {
                match inbox.try_recv() {
                    Ok(request) => self.state.handle(request, &self.queue.handle())?,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                }
            }
            self.state.close_faded();
            self.state.repeat();
            self.state.check_move();
            let closing = |session: &Session| session.closing.is_some();
            let drawing = !self.state.bare
                && (self.state.active.borrow().is_some()
                    || self.state.session.as_ref().is_some_and(closing));
            // Other events also end the wait below, but don't call for a new picture.
            if drawing && (self.state.stale || last.elapsed() >= FRAME) {
                let dt = last.elapsed().as_secs_f32().min(0.05);
                last = Instant::now();
                self.state.draw(dt, &self.queue.handle())?;
            }
            ignore_busy(self.connection.flush())?;
            // None means events are already waiting.
            let Some(guard) = self.queue.prepare_read() else {
                continue;
            };
            let mut fds =
                [guard.connection_fd().as_raw_fd(), wake.as_raw_fd()].map(|fd| libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                });
            let timeout = if drawing || self.state.moved.is_some() {
                FRAME.saturating_sub(last.elapsed()).as_millis() as i32 + 1
            } else {
                -1
            };
            unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout) };
            if fds[0].revents != 0 {
                ignore_busy(guard.read().map(drop))?;
            }
            if fds[1].revents != 0 {
                let mut count = 0;
                unsafe { libc::eventfd_read(wake.as_raw_fd(), &mut count) };
            }
        }
    }
}

impl State {
    fn handle(&mut self, request: Request, queue: &QueueHandle<Self>) -> Result<()> {
        match request {
            Request::Open(size) => {
                self.disconnect_if_done();
                self.open += 1;
                self.text.clear();
                self.shown.clear();
                self.calm = false;
                self.bare = false;
                self.home.send_replace(*self.active.borrow());
                if self.session.is_none() {
                    self.silk = Silk::new(size, self.strip);
                    self.session = Some(self.connect_method(queue)?);
                }
            }
            Request::Reopen => {
                self.disconnect_if_done();
                self.open += 1;
                if self.session.is_none() {
                    self.text.clear();
                    self.calm = false;
                    self.bare = true;
                    self.session = Some(self.connect_method(queue)?);
                }
            }
            Request::Show(text) => {
                self.silk.say(&text);
                self.text = text;
                self.show();
            }
            Request::Rewind(back) => self.silk.rewind(back),
            Request::Levels(bands) => self.silk.hear(&bands),
            Request::Calm(on) => self.calm = on,
            Request::Hide(on) => {
                self.bare = on;
                if let (true, Some(session)) = (on, &mut self.session) {
                    for sheet in [&mut session.above, &mut session.here] {
                        sheet.pixels.fill(0);
                        sheet.show(0..sheet.size[0])?;
                    }
                }
            }
            Request::Moved => self.moved = self.session.is_some().then(Instant::now),
            Request::Leave(reply) => {
                let _ = reply.send(std::mem::take(&mut self.shown));
                self.finish();
            }
            Request::Type { text, last, reply } => {
                let typed = self.commit(&text);
                if last {
                    self.finish();
                } else if self.open == 1 {
                    self.text.clear();
                    self.show();
                }
                let _ = reply.send(typed);
            }
            Request::Close => {
                self.text.clear();
                self.show();
                self.finish();
            }
        }
        Ok(())
    }

    fn connect_method(&self, queue: &QueueHandle<Self>) -> Result<Session> {
        let method = self.manager.get_input_method(&self.seat, queue, ());
        let size = [self.silk.width, self.silk.height];
        let (here, above) = (
            Sheet::new(self, size, queue)?,
            Sheet::new(self, size, queue)?,
        );
        here.surface.set_buffer_scale(silk::SCALE as i32);
        above.surface.set_buffer_scale(silk::SCALE as i32);
        above.ignore_clicks(&self.compositor, queue);
        let attached = self
            .subcompositor
            .get_subsurface(&above.surface, &here.surface, queue, ());
        let popup = method.get_input_popup_surface(&here.surface, queue, ());
        Ok(Session {
            method,
            popup,
            here,
            above,
            attached,
            refresh: None,
            serial: 0,
            offered: false,
            private: false,
            told: None,
            missed: false,
            closing: None,
        })
    }

    fn ready(&self) -> Option<&Session> {
        self.session
            .as_ref()
            .filter(|_| self.active.borrow().is_some())
    }

    fn show(&mut self) {
        let Some(session) = self.ready() else { return };
        // Words only ever show in the text box they belong in.
        if *self.home.borrow() != *self.active.borrow() {
            return;
        }
        let text = tail(&self.text).to_owned();
        let end = text.len() as i32;
        session.method.set_preedit_string(text.clone(), end, end);
        session.method.commit(session.serial);
        self.shown = text;
        self.repeat = Some(Instant::now() + REPEAT);
    }

    fn repeat(&mut self) {
        if self.repeat.is_some_and(|at| at <= Instant::now()) {
            if !self.text.is_empty() {
                self.show();
            }
            self.repeat = None;
        }
    }

    fn commit(&mut self, text: &str) -> bool {
        let Some(session) = self.ready() else {
            return false;
        };
        for piece in pieces(text) {
            session.method.commit_string(piece.to_owned());
            session.method.commit(session.serial);
        }
        true
    }

    /// Lets go of the text box, unless another dictation still needs it.
    fn finish(&mut self) {
        self.open = self.open.saturating_sub(1);
        if self.open > 0 {
            self.show();
            return;
        }
        self.text.clear();
        self.shown.clear();
        self.active.send_replace(None);
        self.home.send_replace(None);
        self.silk.land();
        match &mut self.session {
            Some(session) if session.offered && !self.bare => {
                session.closing = Some(Instant::now());
            }
            Some(session) if session.missed => {}
            _ => self.disconnect(),
        }
    }

    fn check_move(&mut self) {
        let Some(at) = self.moved.filter(|at| at.elapsed() > LEFT) else {
            return;
        };
        self.moved = None;
        let Some(session) = &mut self.session else {
            return;
        };
        let told = session.told.is_some_and(|told| told + LEFT > at);
        if session.offered && !told {
            tracing::debug!("you left a text box and Hyprland didn't say");
            (session.offered, session.missed) = (false, true);
            self.active.send_replace(None);
        }
    }

    fn close_faded(&mut self) {
        let closing = self.session.as_ref().and_then(|session| session.closing);
        if closing.is_some_and(|since| since.elapsed() > FADE) {
            self.disconnect();
        }
    }

    /// Nothing needs the last connection any more.
    fn disconnect_if_done(&mut self) {
        let done = |session: &Session| session.closing.is_some() || session.missed;
        if self.open == 0 && self.session.as_ref().is_some_and(done) {
            self.disconnect();
        }
    }

    fn disconnect(&mut self) {
        if let Some(session) = self.session.take() {
            session.attached.destroy();
            session.popup.destroy();
            session.above.destroy();
            session.here.destroy();
            session.method.destroy();
            if let Some(refresh) = session.refresh {
                refresh.destroy();
            }
        }
    }

    fn draw(&mut self, dt: f32, queue: &QueueHandle<Self>) -> Result<()> {
        self.stale = false;
        let Some(mut session) = self.session.take() else {
            return Ok(());
        };
        let Session { here, above, .. } = &mut session;
        let [below, before] = self
            .silk
            .draw(dt, self.calm, &mut here.pixels, &mut above.pixels);
        let two_lines = self.overlays.is_some() && !before.is_empty();
        // This one waits for the one it is attached to, so they change together.
        if two_lines {
            above.show(before)?;
        }
        here.show(below)?;
        if two_lines {
            match &mut session.refresh {
                Some(refresh) if refresh.ready => refresh.sheet.show(0..1)?,
                Some(_) => {}
                None => session.refresh = Refresh::new(self, queue)?,
            }
        }
        self.session = Some(session);
        Ok(())
    }
}

impl Dispatch<ZwpInputMethodV2, ()> for State {
    fn event(
        state: &mut Self,
        method: &ZwpInputMethodV2,
        event: zwp_input_method_v2::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_input_method_v2::Event;
        let Some(session) = state.session.as_mut().filter(|s| s.method == *method) else {
            return;
        };
        match event {
            Event::Activate => {
                (session.offered, session.private) = (true, false);
                (session.told, session.missed) = (Some(Instant::now()), false);
                state.visits += 1;
            }
            Event::Deactivate | Event::Unavailable => {
                session.offered = false;
                (session.told, session.missed) = (Some(Instant::now()), false);
            }
            Event::ContentType { purpose, .. } => {
                // Never show a spoken password.
                session.private = matches!(
                    purpose,
                    WEnum::Value(ContentPurpose::Password | ContentPurpose::Pin)
                );
            }
            Event::Done => {
                session.serial += 1;
                if session.closing.is_some() {
                    return;
                }
                if state.open == 0 && !session.missed {
                    state.disconnect();
                    return;
                }
                let on = (session.offered && !session.private).then_some(state.visits);
                if state.home.borrow().is_none() {
                    state.home.send_replace(on);
                }
                if state.active.send_replace(on) != on && !state.text.is_empty() {
                    state.show();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpInputPopupSurfaceV2, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwpInputPopupSurfaceV2,
        event: zwp_input_popup_surface_v2::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_input_popup_surface_v2::Event::TextInputRectangle { x, height, .. } = event {
            // Hyprland makes up a big square until the app says where its cursor is.
            if height >= 300 {
                return;
            }
            if state.silk.cursor(x as f32, height as f32) {
                state.stale = true;
                if let Some(session) = &state.session {
                    let up = (height as f32 * LINE).round() as i32;
                    session.attached.set_position(0, -up);
                }
            }
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for State {
    fn event(
        state: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let session = state.session.as_mut();
        let refresh = session.and_then(|session| session.refresh.as_mut());
        let Some(refresh) = refresh.filter(|refresh| refresh.layer == *layer) else {
            return;
        };
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                layer.ack_configure(serial);
                let [width, height] = [width, height].map(|side| side.max(1) as i32);
                refresh.viewport.set_destination(width, height);
                refresh.ready = true;
            }
            zwlr_layer_surface_v1::Event::Closed => refresh.ready = false,
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Real pixels, so it is always at least as wide as the scaled screen.
        if let wl_output::Event::Mode { width, height, .. } = event {
            state.strip = state.strip.max(width.max(height) as usize);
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

delegate_noop!(State: ZwpInputMethodManagerV2);
delegate_noop!(State: WlCompositor);
delegate_noop!(State: WlShmPool);
delegate_noop!(State: WlSubcompositor);
delegate_noop!(State: WlSubsurface);
delegate_noop!(State: WlRegion);
delegate_noop!(State: ZwlrLayerShellV1);
delegate_noop!(State: WpViewporter);
delegate_noop!(State: WpViewport);
delegate_noop!(State: ignore WlSeat);
delegate_noop!(State: ignore WlSurface);
delegate_noop!(State: ignore WlBuffer);
delegate_noop!(State: ignore wl_shm::WlShm);

/// The socket having nothing for us, or being full, only means try again.
fn ignore_busy(result: Result<(), WaylandError>) -> Result<()> {
    match result {
        Err(WaylandError::Io(error)) if error.kind() == ErrorKind::WouldBlock => Ok(()),
        result => Ok(result?),
    }
}

/// The end of the text, as much as one message can hold.
fn tail(text: &str) -> &str {
    let from = text.ceil_char_boundary(text.len().saturating_sub(PIECE));
    &text[from..]
}

fn pieces(mut text: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    while !text.is_empty() {
        let (piece, rest) = text.split_at(text.floor_char_boundary(PIECE));
        pieces.push(piece);
        text = rest;
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_between_letters() {
        let text = "naïve 👍 ".repeat(700);
        assert_eq!(pieces(&text).concat(), text);
        assert!(pieces(&text).iter().all(|piece| piece.len() <= PIECE));
        assert!(text.ends_with(tail(&text)) && tail(&text).len() <= PIECE);
        assert!(pieces("").is_empty());
    }
}
