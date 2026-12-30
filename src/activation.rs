//! What the window needs from a Wayland compositor and winit does not do: coming to the front, leaving the
//! screen when it is closed to the tray, and knowing whether anyone can see it ([`FrameWatch`]).
//!
//! A Wayland program may not raise its own window; it needs a token from the compositor that says
//! the user asked for it (`xdg-activation`). A second `oxytide` started from a launcher, a link or a
//! `.desktop` action gets one in `XDG_ACTIVATION_TOKEN` and hands it over (see `ipc`); the running
//! instance then activates its window with it. winit has no way to do that (its `focus_window` does
//! nothing on Wayland), so this talks to the compositor itself, over the window's own connection.

use std::ffi::c_void;
use std::io::{PipeReader, PipeWriter};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::{wl_registry, wl_surface::WlSurface};
use wayland_client::{Connection, Dispatch, DispatchError, EventQueue, Proxy, QueueHandle};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

/// The longest token taken from another process.
const MAX_TOKEN: usize = 256;

/// The window's Wayland connection and surface.
#[derive(Clone, Copy)]
pub struct Surface {
    display: NonNull<c_void>,
    surface: NonNull<c_void>,
}

impl Surface {
    /// The Wayland handles of a window, if it is a Wayland window.
    pub fn of(window: &impl raw_window_handle::HasWindowHandle, display: &impl raw_window_handle::HasDisplayHandle) -> Option<Self> {
        let raw_window_handle::RawWindowHandle::Wayland(w) = window.window_handle().ok()?.as_raw() else { return None };
        let raw_window_handle::RawDisplayHandle::Wayland(d) = display.display_handle().ok()?.as_raw() else { return None };
        Some(Self { display: d.display, surface: w.surface })
    }
}

/// A token as another process may send it: printable ASCII of sensible length.
pub fn valid_token(token: &str) -> bool {
    !token.is_empty() && token.len() <= MAX_TOKEN && token.bytes().all(|b| b.is_ascii_graphic())
}

struct State;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<XdgActivationV1, ()> for State {
    fn event(_: &mut Self, _: &XdgActivationV1, _: <XdgActivationV1 as Proxy>::Event, (): &(), _: &Connection, _: &QueueHandle<Self>) {}
}

/// Ask the compositor to bring `surface` to the front, with `token`.
///
/// # Safety
///
/// `surface` must hold the handles of a window that is open now (they stay valid for this call).
pub unsafe fn activate(surface: Surface, token: &str) -> Result<(), String> {
    if !valid_token(token) {
        return Err("not a valid activation token".into());
    }
    // SAFETY: the display belongs to the open window and outlives this call; the backend made
    // from it is dropped before returning, and it does not close a display it did not open.
    let backend = unsafe { Backend::from_foreign_display(surface.display.as_ptr().cast()) };
    let conn = Connection::from_backend(backend);
    let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|e| e.to_string())?;
    let activation: XdgActivationV1 = globals.bind(&queue.handle(), 1..=1, ()).map_err(|e| format!("the compositor has no xdg-activation: {e}"))?;
    // SAFETY: the surface pointer is the open window's wl_surface, alive for this call.
    let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast()) }.map_err(|e| e.to_string())?;
    let wl_surface = WlSurface::from_id(&conn, id).map_err(|e| e.to_string())?;
    activation.activate(token.to_string(), &wl_surface);
    activation.destroy();
    queue.roundtrip(&mut State).map_err(|e| e.to_string())?;
    Ok(())
}

/// Take a closed window off the screen.
///
/// On Wayland, winit takes a closed window down only on the next turn of its event loop, and
/// that loop does not turn while the app waits in the tray or finishes its changes: without this,
/// the window stayed on the screen, frozen, until the desktop offered to end the "not responding"
/// program. A surface without a buffer is not shown; winit destroys it when the window is opened
/// again.
///
/// # Safety
///
/// `surface` must hold the handles of a window that eframe has closed and winit not yet taken
/// down (between the return of `run_native` and the next one): its surface and connection are
/// still alive then.
pub unsafe fn unmap(surface: Surface) -> Result<(), String> {
    // SAFETY: as in `activate`: the connection outlives this call and is not closed by it.
    let backend = unsafe { Backend::from_foreign_display(surface.display.as_ptr().cast()) };
    let conn = Connection::from_backend(backend);
    // SAFETY: the caller promises the surface is still alive.
    let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast()) }.map_err(|e| e.to_string())?;
    let wl_surface = WlSurface::from_id(&conn, id).map_err(|e| e.to_string())?;
    wl_surface.attach(None, 0, 0);
    wl_surface.commit();
    conn.flush().map_err(|e| e.to_string())
}

/// Since when an answer of the compositor is missing.
#[derive(Default)]
struct Pending(Option<Instant>);

impl Pending {
    fn asked(&mut self, now: Instant) {
        self.0.get_or_insert(now);
    }

    fn answered(&mut self) {
        self.0 = None;
    }

    fn is_hidden(&self, now: Instant) -> bool {
        self.0.is_some_and(|since| now.saturating_duration_since(since) > Duration::from_secs(1))
    }
}

impl Dispatch<WlCallback, ()> for Pending {
    fn event(pending: &mut Self, _: &WlCallback, _: wl_callback::Event, (): &(), _: &Connection, _: &QueueHandle<Self>) {
        pending.answered();
    }
}

struct Answers {
    conn: Connection,
    queue: EventQueue<Pending>,
    pending: Pending,
    /// The connection has failed: no answer means nothing any more.
    is_broken: bool,
    /// The last [`FrameWatch::wait`] was in vain. Until there is an answer, nothing waits again.
    is_late: bool,
}

impl Answers {
    fn take_in(&mut self) {
        let result = self.queue.dispatch_pending(&mut self.pending);
        // `dispatch_pending` does not report errors of the connection.
        let error = self.conn.backend().last_error().map(DispatchError::from).or(result.err());
        if let (Some(e), false) = (error, self.is_broken) {
            log::warn!("the compositor no longer says whether the window can be seen: {e}");
            self.is_broken = true;
        }
        self.is_late &= self.pending.0.is_some();
    }

    fn is_missing(&self) -> bool {
        !self.is_broken && self.pending.0.is_some()
    }
}

/// Finds out whether anyone can see the window. Wayland does not say, but a compositor asks for the next
/// picture (`wl_surface.frame`) only while it shows the last one.
pub struct FrameWatch {
    surface: WlSurface,
    answers: Arc<Mutex<Answers>>,
    wake: Arc<Mutex<dyn Fn() + Send>>,
    waiting: Option<Waiting>,
}

impl FrameWatch {
    /// `wake` is called on another thread when a hidden window can be seen again.
    ///
    /// # Safety
    ///
    /// `surface` must hold the handles of a window that stays open until this value is dropped.
    pub unsafe fn new(surface: Surface, wake: impl Fn() + Send + 'static) -> Result<Self, String> {
        // SAFETY: the caller keeps the window and with it the display until this value, which holds all
        // copies of the backend, is gone; the backend does not close a display it did not open.
        let backend = unsafe { Backend::from_foreign_display(surface.display.as_ptr().cast()) };
        let conn = Connection::from_backend(backend);
        // SAFETY: the caller promises that the surface is alive.
        let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast()) }.map_err(|e| e.to_string())?;
        let surface = WlSurface::from_id(&conn, id).map_err(|e| e.to_string())?;
        let answers = Answers { queue: conn.new_event_queue(), conn, pending: Pending::default(), is_broken: false, is_late: false };
        Ok(Self { surface, answers: Arc::new(Mutex::new(answers)), wake: Arc::new(Mutex::new(wake)), waiting: None })
    }

    /// Asks for an answer to the picture that is presented next (the buffer swap commits the request).
    pub fn before_present(&mut self, now: Instant) {
        let mut answers = lock(&self.answers);
        if !answers.is_broken && answers.pending.0.is_none() {
            self.surface.frame(&answers.queue.handle(), ());
            answers.pending.asked(now);
        }
    }

    /// Waits until the compositor wants the next picture, but not for longer than `most`. Says whether that took a
    /// wait, or nothing if it is not known when the compositor wants one.
    pub fn wait(&mut self, most: Duration) -> Option<bool> {
        let start = Instant::now();
        let mut has_waited = false;
        loop {
            let guard = {
                let mut answers = lock(&self.answers);
                answers.take_in();
                if answers.is_broken {
                    return None;
                }
                if !answers.is_missing() {
                    return Some(has_waited);
                }
                let left = if answers.is_late { Duration::ZERO } else { most.saturating_sub(start.elapsed()) };
                answers.conn.prepare_read().map(|guard| (guard, left))
            };
            let Some((guard, left)) = guard else { continue };
            let is_there = can_read(&[guard.connection_fd()], Some(left)).unwrap_or_else(|e| {
                log::warn!("could not wait for the compositor: {e}");
                [false]
            });
            if is_there == [false] {
                lock(&self.answers).is_late = true;
                return None;
            }
            has_waited |= !left.is_zero();
            let _ = guard.read();
        }
    }

    pub fn is_hidden(&mut self, now: Instant) -> bool {
        let is_hidden = {
            let mut answers = lock(&self.answers);
            answers.take_in();
            !answers.is_broken && answers.pending.is_hidden(now)
        };
        if !is_hidden {
            self.waiting = None;
        } else if self.waiting.is_none() {
            self.waiting = Waiting::start(self.answers.clone(), self.wake.clone())
                .inspect_err(|e| log::warn!("nothing wakes the window when it can be seen again: {e}"))
                .ok();
        }
        is_hidden
    }
}

/// A thread that waits for the missing answer, until this is dropped.
struct Waiting {
    stop: Option<PipeWriter>,
    thread: Option<JoinHandle<()>>,
}

impl Waiting {
    fn start(answers: Arc<Mutex<Answers>>, wake: Arc<Mutex<dyn Fn() + Send>>) -> std::io::Result<Self> {
        let (stopped, stop) = std::io::pipe()?;
        let thread = std::thread::Builder::new().name("oxytide-frames".into()).spawn(move || {
            if wait_for_answer(&answers, &stopped) {
                lock(&wake)();
            }
        })?;
        Ok(Self { stop: Some(stop), thread: Some(thread) })
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        // The thread sees that the pipe is closed.
        self.stop = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// `false` if it was stopped before there was an answer (or an error, after which none can come).
fn wait_for_answer(answers: &Mutex<Answers>, stopped: &PipeReader) -> bool {
    loop {
        let guard = {
            let mut answers = lock(answers);
            // `flush` and `read` keep an error in the connection, where `take_in` finds it.
            let _ = answers.conn.flush();
            answers.take_in();
            if !answers.is_missing() {
                return true;
            }
            answers.conn.prepare_read()
        };
        // Without a guard, another reader of the connection has just brought events for this one.
        let Some(guard) = guard else { continue };
        match can_read(&[guard.connection_fd(), stopped.as_fd()], None) {
            Ok([_, false]) => {
                let _ = guard.read();
            }
            Ok([_, true]) => return false,
            Err(e) => {
                log::warn!("could not wait for the compositor: {e}");
                return false;
            }
        }
    }
}

/// Waits until one of them can be read or is closed at the other end, and says which. None is after `most`.
fn can_read<const N: usize>(from: &[BorrowedFd<'_>; N], most: Option<Duration>) -> std::io::Result<[bool; N]> {
    let until = most.map(|most| Instant::now() + most);
    let mut fds = from.map(|fd| libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 });
    loop {
        // rounded up, or the last millisecond would be a busy loop
        let left = until.map_or(-1, |until| until.saturating_duration_since(Instant::now()).as_micros().div_ceil(1000) as i32);
        // SAFETY: the pointer and the length are those of `fds`, and the descriptors are borrowed, so open.
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, left) } >= 0 {
            return Ok(fds.map(|fd| fd.revents != 0));
        }
        let e = std::io::Error::last_os_error();
        if e.kind() != std::io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The token this process was started with, if any (and only once: it is taken out of the
/// environment's meaning by being used).
pub fn startup_token() -> Option<String> {
    ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"].iter().find_map(|k| std::env::var(k).ok()).filter(|t| valid_token(t))
}

#[cfg(test)]
pub mod tests {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::sync::mpsc::{channel, Receiver, TryRecvError};

    use wayland_client::protocol::wl_compositor::WlCompositor;

    use super::*;

    #[test]
    fn only_plain_tokens_are_taken() {
        assert!(valid_token("kwin-1234_abc"));
        assert!(!valid_token(""));
        assert!(!valid_token("a b"));
        assert!(!valid_token("a\nb"));
        assert!(!valid_token(&"x".repeat(300)));
    }

    const SECOND: Duration = Duration::from_secs(1);
    const MOMENT: Duration = Duration::from_millis(100);

    #[test]
    fn a_second_without_an_answer_is_hidden() {
        let start = Instant::now();
        let mut pending = Pending::default();
        assert!(!pending.is_hidden(start + 60 * SECOND), "nothing was asked");
        pending.asked(start);
        pending.asked(start + 9 * MOMENT);
        assert!(!pending.is_hidden(start + 10 * MOMENT));
        assert!(pending.is_hidden(start + 11 * MOMENT));
        pending.answered();
        assert!(!pending.is_hidden(start + 12 * MOMENT));
    }

    wayland_client::delegate_noop!(State: ignore wl_registry::WlRegistry);
    wayland_client::delegate_noop!(State: WlCompositor);
    wayland_client::delegate_noop!(State: ignore WlSurface);

    /// A window whose compositor is the test. The watch comes first, so that it is dropped before the window.
    pub struct Fake {
        watch: FrameWatch,
        woken: Receiver<()>,
        registry: u32,
        surface: WlSurface,
        conn: Connection,
        pub compositor: UnixStream,
    }

    fn handles(conn: &Connection, surface: &WlSurface) -> Surface {
        Surface {
            display: NonNull::new(conn.backend().display_ptr().cast()).unwrap(),
            surface: NonNull::new(surface.id().as_ptr().cast()).unwrap(),
        }
    }

    impl Fake {
        /// `None` where libwayland is not installed, as on some machines that only build.
        pub fn new() -> Option<Self> {
            let (compositor, app) = UnixStream::pair().unwrap();
            let Ok(backend) = Backend::connect(app) else {
                eprintln!("not checked: there is no libwayland");
                return None;
            };
            let conn = Connection::from_backend(backend);
            let handle = conn.new_event_queue::<State>().handle();
            let registry = conn.display().get_registry(&handle, ());
            let surface = registry.bind::<WlCompositor, _, _>(1, 1, &handle, ()).create_surface(&handle, ());
            let (send, woken) = channel();
            // SAFETY: the fields are dropped in their order, so the surface and its connection outlive the watch.
            let watch = unsafe { FrameWatch::new(handles(&conn, &surface), move || send.send(()).unwrap()) }.unwrap();
            Some(Self { watch, woken, registry: registry.id().protocol_id(), surface, conn, compositor })
        }

        /// Another watch, for an app.
        ///
        /// # Safety
        ///
        /// It must be dropped before this value.
        pub unsafe fn watch(&self) -> FrameWatch {
            // SAFETY: as the caller promises
            unsafe { FrameWatch::new(handles(&self.conn, &self.surface), || ()) }.unwrap()
        }

        /// The object of the first request for a frame; the next ones follow it.
        pub fn callback(&self) -> u32 {
            self.surface.id().protocol_id() + 1
        }

        /// Asks at `start` and is hidden two seconds later.
        fn hide(&mut self, start: Instant) {
            self.watch.before_present(start);
            assert!(!self.watch.is_hidden(start));
            assert!(self.watch.is_hidden(start + 2 * SECOND));
        }

        fn send(&mut self, object: u32, opcode: u32, args: &[u32]) {
            let size = 8 + 4 * args.len() as u32;
            let words = [&[object, size << 16 | opcode], args].concat();
            self.compositor.write_all(&words.iter().flat_map(|word| word.to_ne_bytes()).collect::<Vec<u8>>()).unwrap();
        }

        fn answer(&mut self) {
            self.send(self.callback(), 0, &[0]);
        }
    }

    #[test]
    fn an_answer_wakes_a_hidden_window_once() {
        let Some(mut fake) = Fake::new() else { return };
        let start = Instant::now();
        fake.hide(start);
        assert!(fake.woken.recv_timeout(MOMENT).is_err(), "nobody has answered");
        fake.answer();
        fake.woken.recv_timeout(10 * SECOND).unwrap();
        assert!(!fake.watch.is_hidden(start + 3 * SECOND));
        assert!(fake.woken.recv_timeout(MOMENT).is_err());

        fake.watch.before_present(start + 3 * SECOND);
        assert!(fake.watch.is_hidden(start + 5 * SECOND), "it asks again");
    }

    #[test]
    fn the_app_and_the_watch_read_the_same_connection() {
        let Some(mut fake) = Fake::new() else { return };
        let start = Instant::now();
        let mut queue = fake.conn.new_event_queue::<State>();
        let app = std::thread::spawn(move || while queue.blocking_dispatch(&mut State).is_ok() {});
        fake.hide(start);
        // events that are not for the watch: `wl_registry.global` with a number, an empty name and a version
        for number in 0..100 {
            fake.send(fake.registry, 0, &[number, 1, 0, 1]);
        }
        assert!(fake.woken.recv_timeout(MOMENT).is_err());
        assert!(fake.watch.is_hidden(start + 3 * SECOND));
        fake.answer();
        fake.woken.recv_timeout(10 * SECOND).unwrap();
        assert!(!fake.watch.is_hidden(start + 3 * SECOND));
        fake.compositor.shutdown(std::net::Shutdown::Both).unwrap();
        app.join().unwrap();
    }

    /// What a wait of so long says, and how long it took.
    fn waits(fake: &mut Fake, most: Duration) -> (Option<bool>, Duration) {
        let start = Instant::now();
        (fake.watch.wait(most), start.elapsed())
    }

    #[test]
    fn a_frame_waits_until_the_compositor_wants_it() {
        let Some(mut fake) = Fake::new() else { return };
        assert_eq!(fake.watch.wait(SECOND), Some(false), "nothing was asked");
        fake.watch.before_present(Instant::now());
        // events that are not for the watch end no wait
        fake.send(fake.registry, 0, &[7, 1, 0, 1]);
        let callback = fake.callback();
        let mut compositor = fake.compositor.try_clone().unwrap();
        let answer = std::thread::spawn(move || {
            std::thread::sleep(MOMENT);
            compositor.write_all(&[callback, 12 << 16, 0].map(u32::to_ne_bytes).concat()).unwrap();
        });
        let (said, took) = waits(&mut fake, 10 * SECOND);
        answer.join().unwrap();
        assert_eq!(said, Some(true));
        assert!((MOMENT.mul_f32(0.9)..5 * SECOND).contains(&took), "{took:?}");
        assert_eq!(fake.watch.wait(SECOND), Some(false), "the answer is there already");
    }

    #[test]
    fn a_window_that_nobody_sees_holds_one_frame_back_and_no_more() {
        let Some(mut fake) = Fake::new() else { return };
        fake.watch.before_present(Instant::now());
        let (said, took) = waits(&mut fake, MOMENT);
        assert_eq!(said, None);
        assert!((MOMENT..SECOND).contains(&took), "{took:?}");
        for _ in 0..3 {
            fake.watch.before_present(Instant::now());
            let (said, took) = waits(&mut fake, 10 * SECOND);
            assert!(said.is_none() && took < SECOND, "{said:?} after {took:?}");
        }
        fake.answer();
        assert_eq!(fake.watch.wait(SECOND), Some(false), "it is seen again");
        fake.watch.before_present(Instant::now());
        assert!(waits(&mut fake, MOMENT).1 >= MOMENT, "and waits again");
    }

    #[test]
    fn a_frame_does_not_wait_for_a_compositor_that_is_gone() {
        let Some(mut fake) = Fake::new() else { return };
        fake.watch.before_present(Instant::now());
        fake.compositor.shutdown(std::net::Shutdown::Both).unwrap();
        let (said, took) = waits(&mut fake, 10 * SECOND);
        assert!(said.is_none() && took < SECOND, "{said:?} after {took:?}");
    }

    #[test]
    fn nothing_of_a_watch_is_left_when_it_is_dropped() {
        let Some(mut fake) = Fake::new() else { return };
        fake.hide(Instant::now());
        assert!(fake.watch.waiting.is_some());
        let start = Instant::now();
        drop(fake.watch);
        assert!(start.elapsed() < SECOND, "{:?}", start.elapsed());
        assert_eq!(fake.woken.try_recv(), Err(TryRecvError::Disconnected), "its thread can still wake the window");
    }

    #[test]
    fn a_window_without_a_compositor_counts_as_visible() {
        let start = Instant::now();
        let Some(mut fake) = Fake::new() else { return };
        fake.hide(start);
        fake.compositor.shutdown(std::net::Shutdown::Both).unwrap();
        fake.woken.recv_timeout(10 * SECOND).unwrap();
        assert!(!fake.watch.is_hidden(start + 3 * SECOND));

        // `wl_display.error`: object, code, and a text with its length, which libwayland prints
        let mut fake = Fake::new().unwrap();
        fake.hide(start);
        fake.send(1, 0, &[1, 0, 5, u32::from_ne_bytes(*b"test"), 0]);
        fake.woken.recv_timeout(10 * SECOND).unwrap();
        assert!(!fake.watch.is_hidden(start + 3 * SECOND));
        fake.watch.before_present(start + 4 * SECOND);
        assert!(!fake.watch.is_hidden(start + 60 * SECOND));
    }
}
