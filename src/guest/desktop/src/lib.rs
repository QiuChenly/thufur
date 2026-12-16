//! The host desktop's side of Thufur Tools, written once for the app's
//! manager and `thufur run`'s window: the pasteboard and the machine's view
//! behind a session's [`Desktop`]. The pasteboard's types cross as an offer
//! while the machine has focus, and its bytes only when the guest pastes;
//! the guest's offers go on the pasteboard with a provider, which fetches a
//! type only when something on the host pastes it. Files dragged across the
//! view cross as [drags](drag).
//!
//! This core is the same on every host; what touches the host's own APIs
//! lives in its platform module, such as [`macos`].
mod drag;
mod files;
#[cfg(target_os = "macos")]
mod macos;
mod media;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(not(target_os = "macos"))]
mod unintegrated;
#[cfg(not(target_os = "macos"))]
use unintegrated as platform;

pub use drag::{DragEvent, guest_items, write_guest_item};
use std::{
    collections::HashMap,
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak,
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use thufur_guest::{
    Agent, Channel, Clip, Clipboard, Desktop, Drag, Fault, GuestTools, Policy, Sink, WeakChannel,
    image::ARTWORK_SIDE,
    protocol::{
        MAX_ARTWORK, MAX_CLIPBOARD, StreamId,
        message::{
            Answer, Application, FirmwareSetting, Hold, Item, MediaCommand, Network, Offer,
            Outcome, PNG, Player, PointerShape, Position, Purpose, Query, Representation, TEXT,
            TrayClick, TrayIcon, Window, WindowControl,
        },
        transfer::Bytes,
    },
};
#[cfg(not(target_os = "macos"))]
pub use unintegrated::{
    now_playing,
    pasteboard::{HostClipboard, supply as supply_clipboard},
};

const POLL: Duration = Duration::from_millis(250);
/// How long a paste on the host waits for the guest's bytes.
const FETCH: Duration = Duration::from_secs(10);
/// How long a query waits for the agent, which takes longer than a capture's
/// first frame may.
const QUERY: Duration = Duration::from_secs(8);
/// How often a waiting fetch asks whether to go on.
const TICK: Duration = Duration::from_millis(100);
/// How often at most the guest's player reaches Now Playing and the front
/// end, each time on the main thread.
const PACE: Duration = Duration::from_millis(100);

/// What the host's session reports, for a front end that shows it.
#[derive(Clone, Debug)]
pub enum Event {
    Connected(Agent),
    Disconnected,
    /// A guest connection ended on this fault, for the machine's log.
    Faulted(Fault),
    /// The guest's clipboard crossed, with its media types.
    GuestOffer(Vec<String>),
    /// A guest drag is ready to leave the machine's view with this token,
    /// which [`guest_items`] and [`write_guest_item`] take, as the host's
    /// `thufur_desktop_drag_out` does; `None` once it is gone.
    GuestDrag(Option<u64>),
    /// The guest's windows while seamless mode is on, front-most first, or
    /// none while the guest cannot list them.
    Windows(Option<Vec<Window>>),
    /// The guest pointer's shape while seamless mode is on.
    Pointer(PointerShape),
    /// Where a guest program holds the pointer inside part of its desktop.
    PointerHeld(Option<Hold>),
    /// Where the guest's pointer is while a program holds it.
    PointerPosition(Position),
    /// The guest's player while the host shows it, or none.
    Media(Option<Player>),
    /// The artwork of the player reported next, or none.
    Artwork(Option<Vec<u8>>),
    /// What the guest can open, whose icons follow.
    Applications(Vec<Application>),
    /// An application's icon, as a PNG.
    ApplicationIcon(u32, Vec<u8>),
    /// The icon of what a listed window belongs to, as a PNG.
    WindowIcon(u64, Vec<u8>),
    /// The notification area's icons while seamless mode is on, whose images
    /// follow.
    Tray(Vec<TrayIcon>),
    /// A listed notification-area icon's image, as a PNG.
    TrayImage(u32, Vec<u8>),
    /// What VMware Tools in the guest says of itself, through the backdoor
    /// port's guest RPC.
    GuestTools(GuestTools),
    /// The guest's names on its network, as Thufur Tools report them.
    Network(Network),
    /// The guest is shutting down and asks to start again with this
    /// firmware setting changed, which a front end whose policy allows it
    /// applies once the machine is off.
    FirmwareRestart(FirmwareSetting),
}

pub type Report = Arc<dyn Fn(Event) + Send + Sync>;

#[derive(Default)]
struct State {
    agent: Option<Agent>,
    /// The pasteboard types of the host's offer, by index.
    host: Vec<&'static str>,
    /// The guest's offer and the pasteboard types it went on as, by index.
    guest: Option<(u32, Vec<&'static str>)>,
    /// The change count of the pasteboard's last own write.
    written: i64,
    /// The outcomes of fetches, until their waiters take them.
    fetches: HashMap<StreamId, Outcome>,
    /// The host's drag into the guest: its offer and listing.
    drop: Option<(u32, Arc<thufur_guest::protocol::listing::Listing>)>,
    /// The guest's drag offer, whose listing arrives once it enters the host.
    guest_drag: Option<drag::GuestDrag>,
}

struct Shared {
    number: u32,
    state: Mutex<State>,
    done: Condvar,
    report: Option<Report>,
    /// Weak, since the channel holds this through its session's desktop.
    channel: OnceLock<WeakChannel<Pasteboard>>,
    drags: Mutex<Option<mpsc::Sender<DragEvent>>>,
    watch: Mutex<Option<platform::watch::Watch>>,
    media: Mutex<Option<Media>>,
}

struct Media {
    worker: thread::ThreadId,
    wake: mpsc::SyncSender<()>,
    /// Only the latest update matters while artwork is in transit.
    player: Option<Player>,
}

impl Media {
    fn artwork(&self) -> Option<u32> {
        self.player.as_ref()?.artwork
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn channel(&self) -> Option<Channel<Pasteboard>> {
        self.channel.get()?.upgrade()
    }

    fn media(&self) -> MutexGuard<'_, Option<Media>> {
        self.media.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn clear_media(&self) {
        platform::now_playing::update(media::Update::Gone(self.number), media_command);
        if let Some(report) = &self.report {
            report(Event::Artwork(None));
            report(Event::Media(None));
        }
    }
}

/// The sessions whose offers are on the pasteboard or in a drag, by number.
fn sessions() -> &'static Mutex<HashMap<u32, Weak<Shared>>> {
    static SESSIONS: OnceLock<Mutex<HashMap<u32, Weak<Shared>>>> = OnceLock::new();
    SESSIONS.get_or_init(Mutex::default)
}

fn session(number: u32) -> Option<Arc<Shared>> {
    let sessions = sessions().lock().unwrap_or_else(|p| p.into_inner());
    sessions.get(&number).and_then(Weak::upgrade)
}

impl Pasteboard {
    /// Passes the guest's player to Now Playing, while media controls are on.
    fn media(&self, player: Option<Player>) {
        if let Some(media) = self.0.media().as_mut() {
            media.player = player;
            let _ = media.wake.try_send(());
        }
    }

    fn report(&self, event: Event) {
        if let Some(report) = &self.0.report {
            report(event);
        }
    }
}

/// The session's desktop: the general pasteboard.
pub struct Pasteboard(Arc<Shared>);

impl Desktop for Pasteboard {
    fn connected(&mut self, agent: &Agent) {
        self.0.state().agent = Some(agent.clone());
        self.report(Event::Connected(agent.clone()));
    }

    fn disconnected(&mut self) {
        let mut state = self.0.state();
        state.agent = None;
        state.guest = None;
        state.drop = None;
        let dragging = state.guest_drag.take().is_some_and(|drag| drag.ready);
        drop(state);
        if dragging {
            self.report(Event::GuestDrag(None));
        }
        self.media(None);
        self.report(Event::Disconnected);
    }

    fn faulted(&mut self, fault: &Fault) {
        self.report(Event::Faulted(fault.clone()));
    }

    fn guest_media(&mut self, player: Option<&Player>) {
        self.media(player.cloned());
    }

    fn guest_network(&mut self, network: &Network) {
        self.report(Event::Network(network.clone()));
    }

    fn guest_firmware_restart(&mut self, setting: FirmwareSetting) {
        self.report(Event::FirmwareRestart(setting));
    }

    fn guest_windows(&mut self, windows: Option<&[Window]>) {
        self.report(Event::Windows(windows.map(<[Window]>::to_vec)));
    }

    fn guest_pointer(&mut self, shape: PointerShape) {
        self.report(Event::Pointer(shape));
    }

    fn guest_pointer_held(&mut self, held: Option<Hold>) {
        self.report(Event::PointerHeld(held));
    }

    fn guest_pointer_position(&mut self, position: Position) {
        self.report(Event::PointerPosition(position));
    }

    fn guest_applications(&mut self, applications: &[Application]) {
        self.report(Event::Applications(applications.to_vec()));
    }

    fn guest_application_icon(&mut self, id: u32, png: &[u8]) {
        self.report(Event::ApplicationIcon(id, png.to_vec()));
    }

    fn guest_window_icon(&mut self, id: u64, png: &[u8]) {
        self.report(Event::WindowIcon(id, png.to_vec()));
    }

    fn guest_tray(&mut self, icons: &[TrayIcon]) {
        self.report(Event::Tray(icons.to_vec()));
    }

    fn guest_tray_image(&mut self, id: u32, png: &[u8]) {
        self.report(Event::TrayImage(id, png.to_vec()));
    }

    fn guest_tools(&mut self, tools: &GuestTools) {
        self.report(Event::GuestTools(tools.clone()));
    }

    fn guest_offer(&mut self, offer: &Offer) {
        // Artwork is fetched with the player it belongs to.
        if offer.purpose == Purpose::Artwork {
            return;
        }
        if offer.purpose == Purpose::Drag {
            let dragging = offer.tree.map(|_| drag::GuestDrag {
                offer: offer.id,
                entries: None,
                ready: false,
                listing: None,
            });
            let ended = std::mem::replace(&mut self.0.state().guest_drag, dragging);
            if ended.is_some_and(|ended| ended.ready) {
                self.report(Event::GuestDrag(None));
            }
            return;
        }
        let kinds: Vec<&'static str> = offer
            .representations
            .iter()
            .filter_map(|representation| {
                platform::pasteboard::TYPES
                    .iter()
                    .find(|(media, _)| *media == representation.media_type)
                    .map(|(_, kind)| *kind)
            })
            .collect();
        if kinds.is_empty() {
            return;
        }
        let token = u64::from(self.0.number) << 32 | u64::from(offer.id);
        let written = platform::pasteboard::offer(token, &kinds);
        let mut state = self.0.state();
        state.written = written;
        state.guest = Some((offer.id, kinds));
        drop(state);
        if let Some(report) = &self.0.report {
            let types = offer
                .representations
                .iter()
                .map(|r| r.media_type.clone())
                .collect();
            report(Event::GuestOffer(types));
        }
    }

    fn open(&mut self, offer: u32, item: Item) -> Option<Box<dyn Read + Send>> {
        let state = self.0.state();
        match item {
            Item::Representation(index) => {
                let kind = *state.host.get(usize::from(index))?;
                drop(state);
                // The session calls this holding itself, and a read of its own
                // offer would ask it for the bytes from inside AppKit: the
                // session would wait on itself, holding the pasteboard's lock.
                if holds_own(&self.0) {
                    return None;
                }
                Some(Box::new(Cursor::new(read_type(&self.0, kind)?)))
            }
            Item::File(index) => {
                let (dropped, listing) = state.drop.as_ref()?;
                (*dropped == offer).then(|| listing.open(index)).flatten()
            }
            Item::Tree => None,
        }
    }

    fn guest_drag(&mut self, event: Drag) {
        match event {
            Drag::Enter(entered) => drag::entered(&self.0, entered.offer),
            Drag::Leave => {
                let mut state = self.0.state();
                let ended = state.guest_drag.as_mut().filter(|drag| drag.ready);
                let ended = ended.map(|drag| drag.ready = false).is_some();
                drop(state);
                if ended {
                    self.report(Event::GuestDrag(None));
                }
            }
            Drag::Move(_) | Drag::Drop => {}
        }
    }

    fn fetched(&mut self, stream: StreamId, outcome: Outcome) {
        // Every fetch's waiter takes its outcome out.
        self.0.state().fetches.insert(stream, outcome);
        self.0.done.notify_all();
    }
}

/// The pasteboard's types, as the model's representations and the
/// pasteboard types behind them.
fn offered() -> (Vec<Representation>, Vec<&'static str>) {
    let present = platform::pasteboard::types();
    platform::pasteboard::TYPES
        .iter()
        .filter(|(_, kind)| present.iter().any(|present| present == kind))
        .map(|(media, kind)| {
            let representation = Representation {
                media_type: (*media).into(),
                size: None,
            };
            (representation, *kind)
        })
        .unzip()
}

/// Supplies `kind` of the offer `token` names to a paste on the host,
/// fetching it from the guest; `None` when the guest no longer has it. It
/// waits for the guest, so a front end calls it off its main thread.
pub fn provide(token: u64, kind: &str) -> Option<Vec<u8>> {
    let shared = session((token >> 32) as u32)?;
    fetch(&shared, token as u32, kind)
}

fn fetch(shared: &Shared, offer: u32, kind: &str) -> Option<Vec<u8>> {
    let index = {
        let state = shared.state();
        let (current, kinds) = state.guest.as_ref()?;
        if *current != offer {
            return None;
        }
        kinds.iter().position(|known| *known == kind)? as u16
    };
    fetch_representation(shared, offer, index, MAX_CLIPBOARD)
}

fn fetch_representation(shared: &Shared, offer: u32, index: u16, limit: usize) -> Option<Vec<u8>> {
    let sink = Bytes::new(limit);
    let item = Item::Representation(index);
    let deadline = Instant::now() + FETCH;
    let outcome = fetch_into(shared, offer, item, Box::new(sink.clone()), || {
        Instant::now() < deadline
    });
    (outcome == Some(Outcome::Complete)).then(|| sink.take())
}

/// The pasteboard's `kind`. Another session's guest offer is fetched from
/// that session, not through the pasteboard, which would ask for it from
/// inside AppKit under the lock every session's pasteboard access takes.
fn read_type(own: &Shared, kind: &str) -> Option<Vec<u8>> {
    let count = platform::pasteboard::change_count();
    let holder = sessions()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .values()
        .filter_map(Weak::upgrade)
        .filter(|shared| !std::ptr::eq(&**shared, own))
        .find_map(|shared| {
            let state = shared.state();
            let offer = state.guest.as_ref()?.0;
            let holds = state.written == count;
            drop(state);
            holds.then_some((shared, offer))
        });
    match holder {
        Some((shared, offer)) => fetch(&shared, offer, kind),
        None => platform::pasteboard::read(kind),
    }
}

/// Fetches `item` of the guest's offer `offer` into `sink` and waits for
/// the outcome, asking `go_on` between waits; a fetch it gives up is
/// cancelled and has none. `None` as well when the fetch cannot start.
fn fetch_into(
    shared: &Shared,
    offer: u32,
    item: Item,
    sink: Sink,
    mut go_on: impl FnMut() -> bool,
) -> Option<Outcome> {
    let channel = shared.channel()?;
    // The session's reader reports outcomes holding the session, so the
    // state is taken only after it; an outcome may already be there.
    let stream = channel.with(|session| session.fetch(offer, item, sink))?;
    let mut state = shared.state();
    let outcome = loop {
        if let Some(outcome) = state.fetches.remove(&stream) {
            break Some(outcome);
        }
        if !go_on() {
            break None;
        }
        state = shared
            .done
            .wait_timeout(state, TICK)
            .unwrap_or_else(|p| p.into_inner())
            .0;
    };
    drop(state);
    if outcome.is_none() {
        channel.with(|session| session.cancel(stream));
    }
    outcome
}

/// A machine's Thufur Tools session on the host's desktop.
pub struct Tools {
    shared: Arc<Shared>,
    channel: Channel<Pasteboard>,
    /// Has the pasteboard thread offer the pasteboard; dropping it ends the
    /// thread.
    announce: mpsc::Sender<()>,
}

impl Tools {
    pub fn start(socket: &Path, policy: Policy, report: Option<Report>) -> io::Result<Self> {
        static NUMBER: AtomicU32 = AtomicU32::new(1);
        let shared = Arc::new(Shared {
            number: NUMBER.fetch_add(1, Ordering::Relaxed),
            state: Mutex::default(),
            done: Condvar::new(),
            report,
            channel: OnceLock::new(),
            drags: Mutex::default(),
            watch: Mutex::default(),
            media: Mutex::default(),
        });
        let channel = Channel::listen(socket, Pasteboard(Arc::clone(&shared)), policy)?;
        let _ = shared.channel.set(channel.downgrade());
        sessions()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(shared.number, Arc::downgrade(&shared));
        let (drags, events) = mpsc::channel();
        *shared.drags.lock().unwrap_or_else(|p| p.into_inner()) = Some(drags);
        let served = Arc::downgrade(&shared);
        thread::Builder::new()
            .name("drags".into())
            .spawn(move || drag::serve(served, events))?;
        let (announce, announcing) = mpsc::channel();
        let watched = Arc::downgrade(&shared);
        thread::Builder::new()
            .name("pasteboard".into())
            .spawn(move || watch(&watched, &announcing))?;
        Ok(Self {
            shared,
            channel,
            announce,
        })
    }

    fn channel(&self) -> &Channel<Pasteboard> {
        &self.channel
    }

    /// The machine's window gained or lost focus; gaining it offers what the
    /// pasteboard holds, from the pasteboard's thread, since reading it may
    /// wait on another machine's guest.
    pub fn focus(&self, focused: bool) {
        self.channel().with(|session| session.set_focus(focused));
        if focused {
            let _ = self.announce.send(());
        }
    }

    pub fn serve_vmport(&self, socket: &Path) -> io::Result<()> {
        self.channel().serve_vmport(socket)
    }

    /// Serves the shared folder's virtio-fs device at `socket`.
    pub fn serve_files(&self, socket: &Path) -> io::Result<()> {
        self.channel().serve_files(socket)
    }

    pub fn guest_tools(&self) -> GuestTools {
        self.channel().with(|session| session.guest_tools())
    }

    /// Has the guest's tools shut it down, or restart it: Thufur Tools, else
    /// VMware Tools; false when neither listens.
    pub fn guest_power(&self, restart: bool) -> bool {
        self.channel().with(|session| session.guest_power(restart))
    }

    /// Has VMware Tools in the guest set its displays to `heads`, widths and
    /// heights left to right; false when no resolution server listens.
    pub fn guest_topology(&self, heads: &[(u32, u32)]) -> bool {
        self.channel().with(|session| session.guest_topology(heads))
    }

    pub fn policy(&self) -> Policy {
        self.channel().with(|session| session.policy())
    }

    pub fn set_policy(&self, policy: Policy) {
        self.channel().with(|session| session.set_policy(policy));
    }

    /// Shares `items` with the guest's shared folder from now on, watching
    /// them for changes the guest then lists again.
    pub fn share(&self, items: Vec<thufur_guest::folders::Item>) {
        let mut watch = self.shared.watch.lock().unwrap_or_else(|p| p.into_inner());
        *watch = None;
        let roots: Vec<(String, PathBuf)> = items
            .iter()
            .filter_map(|item| Some((item.name.clone(), item.path.canonicalize().ok()?)))
            .collect();
        let shared = Arc::downgrade(&self.shared);
        let report = Box::new(move |paths: Vec<PathBuf>| {
            let Some(shared) = shared.upgrade() else {
                return;
            };
            let mut changed: Vec<String> = paths
                .iter()
                .filter_map(|path| relative(&roots, path))
                .collect();
            changed.sort();
            changed.dedup();
            if let (Some(channel), false) = (shared.channel(), changed.is_empty()) {
                channel.with(|session| session.changed(changed));
            }
        });
        let paths: Vec<PathBuf> = items.iter().map(|item| item.path.clone()).collect();
        *watch = match paths.is_empty() {
            true => None,
            false => platform::watch::Watch::start(&paths, report),
        };
        let server = (!items.is_empty()).then(|| thufur_guest::folders::Server::new(items));
        self.channel().with(|session| session.share(server));
    }

    /// Shows the guest's player in the host's Now Playing, or stops. Only the
    /// app does; `thufur run` leaves it off.
    pub fn set_media(&self, on: bool) {
        let mut media = self.shared.media();
        match (on, media.is_some()) {
            (true, false) => {
                let (wake, wakes) = mpsc::sync_channel(1);
                let shared = Arc::downgrade(&self.shared);
                if let Ok(worker) = thread::Builder::new()
                    .name("media".into())
                    .spawn(move || media_players(&shared, &wakes))
                {
                    *media = Some(Media {
                        worker: worker.thread().id(),
                        wake,
                        player: None,
                    });
                }
            }
            (false, true) => {
                *media = None;
                self.shared.clear_media();
            }
            _ => {}
        }
    }

    pub fn media_command(&self, command: MediaCommand) {
        self.channel()
            .with(|session| session.media_command(command));
    }

    /// While on, the agent lists the guest's windows as [`Event::Windows`].
    pub fn set_seamless(&self, on: bool) {
        self.channel().with(|session| session.seamless(on));
    }

    pub fn launch(&self, id: u32) {
        self.channel().with(|session| session.launch(id));
    }

    /// Clicks a listed notification-area icon, whose program shows what it
    /// opens at `at`.
    pub fn tray_click(&self, id: u32, click: TrayClick, at: Position) {
        self.channel()
            .with(|session| session.tray_click(id, click, at));
    }

    /// Closes the menu the last secondary click on an icon opened, if it is
    /// still open.
    pub fn tray_dismiss(&self) {
        self.channel().with(|session| session.tray_dismiss());
    }

    pub fn window_control(&self, id: u64, control: WindowControl) {
        self.channel()
            .with(|session| session.window_control(id, control));
    }

    pub fn drag(&self, event: DragEvent) {
        let drags = self.shared.drags.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(drags) = drags.as_ref() {
            let _ = drags.send(event);
        }
    }

    pub fn query(&self, query: Query) -> Result<Answer, String> {
        self.channel().query(query, QUERY)
    }

    /// As the guest's signed-in user.
    pub fn run(
        &self,
        program: &str,
        arguments: &[String],
        directory: Option<&str>,
        limit: Duration,
    ) -> Result<thufur_guest::Ran, String> {
        self.channel().run(program, arguments, directory, limit)
    }

    /// As the guest's signed-in user.
    pub fn put_file(
        &self,
        path: &str,
        source: Box<dyn Read + Send>,
        size: u64,
        limit: Duration,
    ) -> Result<u64, String> {
        self.channel().put_file(path, source, size, limit)
    }

    pub fn get_file(&self, path: &str, sink: Sink, limit: Duration) -> Result<u64, String> {
        self.channel().get_file(path, sink, limit)
    }

    /// Leaves the host's pasteboard alone.
    pub fn write_clipboard(&self, text: &str) -> Result<(), String> {
        let written = self.channel().with(|session| session.write_clipboard(text));
        written.map_err(Into::into)
    }

    pub fn read_clipboard(&self) -> Result<Clipboard, String> {
        self.channel().read_clipboard(FETCH)
    }

    pub fn agent(&self) -> Option<Agent> {
        self.shared.state().agent.clone()
    }
}

impl Drop for Tools {
    fn drop(&mut self) {
        self.set_media(false);
        self.shared
            .drags
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        sessions()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.shared.number);
    }
}

/// Passes a session's players to Now Playing, each with its artwork, which
/// it fetches when the guest offers new artwork.
fn media_players(shared: &Weak<Shared>, wakes: &mpsc::Receiver<()>) {
    use media::Update;
    use platform::now_playing::update;
    let mut shown = None;
    let mut artwork = None;
    let mut next = Instant::now();
    let worker = thread::current().id();
    for () in wakes {
        if let Some(wait) = next.checked_duration_since(Instant::now()) {
            thread::sleep(wait);
        }
        next = Instant::now() + PACE;
        let Some(shared) = shared.upgrade() else {
            return;
        };
        let mut active = shared.media();
        let Some(media) = active.as_ref().filter(|m| m.worker == worker) else {
            return;
        };
        let offer = media.artwork();
        if offer != shown {
            drop(active);
            let image = offer
                .and_then(|id| fetch_representation(&shared, id, 0, MAX_ARTWORK))
                .filter(|image| thufur_guest::image::fits(image, ARTWORK_SIDE));
            let data = image.as_deref().map(Arc::from);
            // A pause can retire this worker while the artwork is in transit.
            active = shared.media();
            let Some(media) = active.as_ref().filter(|m| m.worker == worker) else {
                return;
            };
            if media.artwork() != offer {
                continue;
            }
            shown = offer;
            artwork = data;
            if media.player.is_some()
                && let Some(report) = &shared.report
            {
                report(Event::Artwork(image));
            }
        }
        // The latest player includes any update that woke us during the wait.
        let _ = wakes.try_recv();
        let Some(player) = active.as_mut().and_then(|m| m.player.take()) else {
            shared.clear_media();
            continue;
        };
        if let Some(report) = &shared.report {
            report(Event::Media(Some(player.clone())));
        }
        update(
            Update::Player(shared.number, player, artwork.clone()),
            media_command,
        );
    }
}

/// Sends a command from the host's controls to the session that holds Now
/// Playing.
fn media_command(number: u32, command: MediaCommand) {
    if let Some(channel) = session(number).as_ref().and_then(|shared| shared.channel()) {
        channel.with(|session| session.media_command(command));
    }
}

/// The shared folder's path of a host directory below one of `roots`.
fn relative(roots: &[(String, PathBuf)], path: &Path) -> Option<String> {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    roots.iter().find_map(|(name, root)| {
        // FSEvents reports a shared file's change as its folder's.
        if root.is_file() && root.parent() == Some(path.as_path()) {
            return Some(String::new());
        }
        let rest = path.strip_prefix(root).ok()?;
        let mut relative = name.clone();
        for component in rest.components() {
            relative.push('/');
            relative.push_str(component.as_os_str().to_str()?);
        }
        Some(relative)
    })
}

/// Offers the pasteboard's content, which the session lets cross only with
/// focus and the policy's consent. VMware's copy and paste takes the content
/// itself, which is read here, outside the session, since a paste of the
/// guest's own clipboard asks the session for it.
fn announce(shared: &Shared) {
    // The guest already holds what it offered, which only it can serve.
    if holds_own(shared) {
        return;
    }
    let (representations, kinds) = offered();
    if representations.is_empty() {
        return;
    }
    shared.state().host = kinds;
    let Some(channel) = shared.channel() else {
        return;
    };
    let copy_paste = channel.with(|session| {
        let _ = session.announce(representations);
        session.copy_paste_to_guest()
    });
    if copy_paste && shared.state().written != platform::pasteboard::change_count() {
        let read = |media: &str| {
            let (_, kind) = platform::pasteboard::TYPES
                .iter()
                .find(|(known, _)| *known == media)?;
            read_type(shared, kind)
        };
        let clip = Clip {
            text: read(TEXT).and_then(|bytes| String::from_utf8(bytes).ok()),
            png: read(PNG),
        };
        channel.with(|session| session.push_clipboard(&clip));
    }
}

/// Whether the pasteboard still holds what this session wrote of the
/// guest's offer. The pasteboard's lock is taken without the state's, which
/// a provider called under it takes.
fn holds_own(shared: &Shared) -> bool {
    let written = {
        let state = shared.state();
        state.guest.as_ref().map(|_| state.written)
    };
    written == Some(platform::pasteboard::change_count())
}

/// Offers each change of the pasteboard that is not the session's own, and
/// the pasteboard as each focus asks, until the session goes.
fn watch(shared: &Weak<Shared>, focused: &mpsc::Receiver<()>) {
    let mut seen = platform::pasteboard::change_count();
    loop {
        let asked = match focused.recv_timeout(POLL) {
            Ok(()) => true,
            Err(mpsc::RecvTimeoutError::Timeout) => false,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        let count = platform::pasteboard::change_count();
        if count == seen && !asked {
            continue;
        }
        seen = count;
        let Some(shared) = shared.upgrade() else {
            return;
        };
        if asked || shared.state().written != count {
            announce(&shared);
        }
    }
}
