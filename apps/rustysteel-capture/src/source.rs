//! Where the picture comes from: Windows Graphics Capture, or desktop duplication when that stays silent, which happens with
//! games in exclusive full screen and when Windows' capture service is stuck.
use crate::{
    clock::{self, SECOND},
    cover::Cover,
};
use rustysteel_common::{config::Capture, log};
use rustysteel_media::gpu::{self, Path, Scaler, Size};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc, Arc,
    },
    time::Duration,
};
use windows::{
    core::{factory, Interface, Result},
    Foundation::{TimeSpan, TypedEventHandler},
    Graphics::{
        Capture::*,
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Foundation::{E_ABORT, E_FAIL, HWND, POINT, RECT},
        Graphics::{
            Direct3D11::*,
            Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS},
            Dxgi::{Common::*, *},
            Gdi::{ClientToScreen, GetMonitorInfoW, HMONITOR, MONITORINFO},
        },
        System::{
            Com::{CoInitializeEx, COINIT_MULTITHREADED},
            WinRT::{Direct3D11::*, Graphics::Capture::IGraphicsCaptureItemInterop},
        },
        UI::WindowsAndMessaging::{GetClientRect, GetForegroundWindow, IsHungAppWindow, IsWindow, IsWindowVisible},
    },
};

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
/// A window in front that sends nothing for this long is asked for in the other way.
const SILENCE: i64 = 3 * SECOND / 2;
/// Nothing moves when there was no new picture this many times, so it is not waited for.
const STILL: u32 = 4;
/// Longest wait for Windows to start a capture, when there is no other way to go on with
const ANSWER: Duration = Duration::from_secs(2);
/// Pictures that come without a pause for this long show that a way works. One alone can be the last breath of a capture.
const STEADY: i64 = 2 * SECOND;
/// A lost display must not be reopened at frame rate while Windows is unavailable.
const DUPLICATE_RETRY: i64 = SECOND / 4;

#[derive(Clone, Copy)]
pub enum Target {
    Window(HWND),
    Screen(HMONITOR),
}
// SAFETY: both are only numbers to Windows, and valid on every thread.
unsafe impl Send for Target {}

impl Target {
    /// `Closed` can come late or never, so the window itself is asked.
    pub fn gone(&self) -> bool {
        // SAFETY: a stale handle is fine here.
        unsafe {
            match self {
                Self::Window(w) => !IsWindow(Some(*w)).as_bool(),
                Self::Screen(m) => {
                    let mut info = MONITORINFO {
                        cbSize: size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    !GetMonitorInfoW(*m, &mut info).as_bool()
                }
            }
        }
    }

    /// The window does not answer, or is hidden, as while a game ends.
    fn stuck(&self) -> bool {
        // SAFETY: a stale handle is fine here.
        matches!(self, Self::Window(w) if unsafe { IsHungAppWindow(*w).as_bool() || !IsWindowVisible(*w).as_bool() })
    }

    fn in_front(&self) -> bool {
        // SAFETY: no preconditions.
        matches!(self, Self::Window(w) if unsafe { GetForegroundWindow() } == *w)
    }
}

/// A new picture, and which part of the texture it is
pub struct Image {
    pub texture: ID3D11Texture2D,
    pub part: RECT,
    pub turned: Turned,
    /// Time since the picture that Windows had before it
    pub gap: i64,
}

/// A screen that stands on its side gives pictures that lie. This is how they were turned, clockwise, and the size of the screen.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Turned {
    quarters: i32,
    width: i32,
    height: i32,
}

impl Turned {
    /// Where a part of the screen is in the picture that lies
    fn lying(self, r: RECT) -> RECT {
        let (w, h) = (self.width, self.height);
        let (left, top, right, bottom) = match self.quarters {
            1 => (r.top, w - r.right, r.bottom, w - r.left),
            2 => (w - r.right, h - r.bottom, w - r.left, h - r.top),
            3 => (h - r.bottom, r.left, h - r.top, r.right),
            _ => return r,
        };
        RECT { left, top, right, bottom }
    }
}

impl Image {
    /// The way of a part of this picture to a place in a picture of another size and colour space
    pub fn way(&self, scaler: &Scaler, part: &RECT, to: &RECT, out: (Size, DXGI_COLOR_SPACE_TYPE), fps: u32) -> Result<Path> {
        let lying = self.turned.lying(*part);
        let size = ((lying.right - lying.left) as u32, (lying.bottom - lying.top) as u32);
        let path = scaler.path((size, gpu::RGB), out, fps, false)?;
        scaler.place(&path, Some(&lying), to);
        scaler.turn(&path, self.turned.quarters);
        Ok(path)
    }
}

enum Way {
    Graphics(Graphics),
    Duplicate(Duplicate),
}

pub struct Source {
    way: Way,
    /// Runs beside the duplication, and may only have been silent because nothing moved. Its pictures are used at once, but the
    /// duplication stays until they keep coming.
    spare: Option<Graphics>,
    spare_flow: Flow,
    /// A new one that Windows has not started yet
    coming: Option<mpsc::Receiver<Parcel<Result<Graphics>>>>,
    dev: ID3D11Device,
    target: Target,
    cursor: bool,
    fps: u32,
    /// Last new picture
    heard: i64,
    flow: Flow,
    /// When the other way may be tried
    patience: i64,
    /// New pictures since the last change
    count: u32,
    duplicate_retry_at: i64,
}

/// Tells whether pictures keep coming.
#[derive(Default)]
struct Flow {
    since: i64,
    last: i64,
}

impl Flow {
    /// With each new picture. True when there was no pause for a while.
    fn steady(&mut self, now: i64) -> bool {
        if now - self.last > SECOND / 2 {
            self.since = now;
        }
        self.last = now;
        now - self.since >= STEADY
    }
}

/// The inside of a window on the screen, without title bar and borders
pub unsafe fn inside(w: HWND) -> Result<RECT> {
    let (mut r, mut p) = (RECT::default(), POINT::default());
    GetClientRect(w, &mut r)?;
    ClientToScreen(w, &mut p).ok()?;
    Ok(RECT {
        left: p.x,
        top: p.y,
        right: p.x + r.right,
        bottom: p.y + r.bottom,
    })
}

pub fn cut(a: RECT, b: RECT) -> RECT {
    RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    }
}

fn moved(r: RECT, x: i32, y: i32) -> RECT {
    RECT {
        left: r.left - x,
        top: r.top - y,
        right: r.right - x,
        bottom: r.bottom - y,
    }
}

fn usable(r: RECT) -> bool {
    r.right - r.left >= 16 && r.bottom - r.top >= 16
}

impl Source {
    pub fn open(dev: &ID3D11Device, target: &Target, cfg: &Capture) -> Result<Self> {
        let target = *target;
        let way = match Graphics::start(dev, &target, cfg.cursor, cfg.fps) {
            Ok(g) => Way::Graphics(g),
            Err(e) => {
                log!("Windows Graphics Capture failed: {e}");
                // SAFETY: the device is alive, and used on this thread.
                Way::Duplicate(unsafe { Duplicate::open(dev, &target, cfg.fps)? })
            }
        };
        Ok(Self {
            way,
            spare: None,
            spare_flow: Flow::default(),
            coming: None,
            dev: dev.clone(),
            target,
            cursor: cfg.cursor,
            fps: cfg.fps,
            heard: clock::now(),
            flow: Flow::default(),
            patience: SILENCE,
            count: 0,
            duplicate_retry_at: 0,
        })
    }

    pub fn size(&self) -> (i32, i32) {
        let r = match &self.way {
            Way::Graphics(g) => g.part,
            Way::Duplicate(d) => d.part(&self.target).unwrap_or(d.area),
        };
        (r.right - r.left, r.bottom - r.top)
    }

    /// The newest picture, when there is a new one
    pub fn next(&mut self) -> Result<Option<Image>> {
        if let Some(g) = self.coming.as_ref().and_then(|c| match c.try_recv() {
            Err(mpsc::TryRecvError::Empty) => None,
            r => Some(r.ok().and_then(|g| g.unpack().ok())),
        }) {
            self.coming = None;
            if let Some(g) = g {
                self.spare_flow = Flow::default();
                if let Some(old) = self.spare.replace(g) {
                    old.close();
                }
            }
        }
        let mut got = match &mut self.spare {
            // SAFETY: used on the thread that made it.
            Some(s) => unsafe { s.next(&self.target, 0)? },
            None => None,
        };
        if got.is_some() && self.spare_flow.steady(clock::now()) {
            if let Some(s) = self.spare.take() {
                log!("Windows Graphics Capture has new pictures, going on with it");
                self.way = Way::Graphics(s);
            }
        }
        got = if got.is_some() {
            got
        } else {
            // SAFETY: as above.
            unsafe {
                match &mut self.way {
                    Way::Graphics(g) => g.next(&self.target, 500 / self.fps)?,
                    Way::Duplicate(d) if !duplicate_retry_due(d.copy.is_some(), clock::now(), self.duplicate_retry_at) => None,
                    Way::Duplicate(d) => match d.next(&self.target) {
                        Ok(i) => i,
                        Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST || e.code() == DXGI_ERROR_INVALID_CALL => {
                            // The screen changed its mode, or a protected window is shown. It can take a while until it is back.
                            // Windows wants the old one gone first.
                            d.copy = None;
                            match Duplicate::open(&self.dev, &self.target, self.fps) {
                                Ok(mut new) => {
                                    new.cover = std::mem::take(&mut d.cover);
                                    log!("the screen was lost and is back: {e}");
                                    *d = new;
                                    self.duplicate_retry_at = 0;
                                }
                                Err(_) => self.duplicate_retry_at = clock::now().saturating_add(DUPLICATE_RETRY),
                            }
                            None
                        }
                        Err(e) => return Err(e),
                    },
                }
            }
        };
        let now = clock::now();
        if got.is_some() {
            self.heard = now;
            self.count += 1;
            if self.flow.steady(now) {
                self.patience = SILENCE; // or the next silence would be taken for the stillness of the last ones
            }
        } else if now - self.heard > self.patience {
            self.change(now);
        }
        Ok(got)
    }

    /// Gives the picture back once all work with it is on its way to the GPU. Windows only prepares the next one after that.
    pub fn done(&mut self) {
        if let Way::Duplicate(d) = &mut self.way {
            // SAFETY: used on the thread that made it. A lost screen is noticed at the next picture.
            let _ = unsafe { d.release() };
        }
    }

    fn change(&mut self, now: i64) {
        self.heard = now;
        let whole = matches!(self.target, Target::Screen(_));
        if !whole && !self.target.in_front() {
            return; // the other way would show what is before it
        }
        if self.target.stuck() {
            return; // a game that loads or ends sends nothing either way
        }
        // Nothing moves in some menus, so a silent way is not always a broken one. Ask less and less often.
        self.patience = (self.patience * 2).min(60 * SECOND);
        if matches!(self.way, Way::Duplicate(_)) {
            // It goes on while Windows starts another capture, which can take for ever. So there is never more than one on its way.
            if self.coming.is_none() {
                self.coming = Graphics::ask(&self.dev, &self.target, self.cursor, self.fps).ok();
            }
            return;
        }
        // SAFETY: as in `open`.
        match unsafe { Duplicate::open(&self.dev, &self.target, self.fps) } {
            Ok(d) => {
                log!("no new picture after {}, going on with desktop duplication", self.count);
                if let Way::Graphics(g) = std::mem::replace(&mut self.way, Way::Duplicate(d)) {
                    self.spare = Some(g);
                }
                self.spare_flow = Flow::default();
                self.count = 0;
            }
            Err(e) => log!("the other way to capture failed: {e}"),
        }
    }

    /// Ends the capture on a thread of its own, because Windows may never come back from it when the game has gone.
    /// Says when it is done.
    pub fn close(self) -> mpsc::Receiver<()> {
        let (tx, rx) = mpsc::channel();
        let Self { way, spare, dev, .. } = self;
        let mut all: Vec<Graphics> = spare.into_iter().collect();
        match way {
            Way::Graphics(g) => all.push(g),
            // Released with the process. This can hang in the driver.
            Way::Duplicate(d) => std::mem::forget(d),
        }
        let all = Parcel((all, dev));
        crate::named("close", move || {
            let all = all.unpack();
            all.0.iter().for_each(Graphics::close);
            let _ = tx.send(());
            std::mem::forget(all);
        });
        rx
    }
}

/// Carries free threaded objects to another thread.
struct Parcel<T>(T);
// SAFETY: only used for the device and for the objects of a free threaded frame pool. The device is protected for several threads.
unsafe impl<T> Send for Parcel<T> {}

impl<T> Parcel<T> {
    fn unpack(self) -> T {
        self.0
    }
}

struct Graphics {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    rt: IDirect3DDevice,
    _item: GraphicsCaptureItem,
    closed: Arc<AtomicBool>,
    /// Kept until the next one, because its texture is in use
    frame: Option<Direct3D11CaptureFrame>,
    /// Time of the last picture
    at: i64,
    /// Times in a row that there was nothing new
    quiet: u32,
    size: SizeInt32,
    part: RECT,
}

impl Graphics {
    fn close(&self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }

    /// On a thread of its own, because these calls never come back when Windows' capture service is stuck.
    fn start(dev: &ID3D11Device, target: &Target, cursor: bool, fps: u32) -> Result<Self> {
        let coming = Self::ask(dev, target, cursor, fps)?;
        coming.recv_timeout(ANSWER).map_or_else(|_| Err(E_ABORT.into()), Parcel::unpack)
    }

    /// The same without waiting for it
    fn ask(dev: &ID3D11Device, target: &Target, cursor: bool, fps: u32) -> Result<mpsc::Receiver<Parcel<Result<Self>>>> {
        // SAFETY: the device is alive.
        let rt: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dev.cast::<IDXGIDevice>()?)?.cast()? };
        let (rt, target) = (Parcel(rt), *target);
        let (tx, rx) = mpsc::channel();
        crate::named("capture start", move || {
            // SAFETY: COM for this thread, never ended, because the session goes on after it.
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            // SAFETY: everything in there is free threaded.
            let _ = tx.send(Parcel(unsafe { Self::open(rt.unpack(), &target, cursor, fps) }));
        });
        Ok(rx)
    }

    unsafe fn open(rt: IDirect3DDevice, target: &Target, cursor: bool, fps: u32) -> Result<Self> {
        let make = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = match target {
            Target::Window(w) => make.CreateForWindow(*w)?,
            Target::Screen(m) => make.CreateForMonitor(*m)?,
        };
        let size = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&rt, FORMAT, 2, size)?;
        let session = pool.CreateCaptureSession(&item)?;
        let _ = session.SetIsBorderRequired(false);
        let _ = session.SetIsCursorCaptureEnabled(cursor);
        // On a fast screen, every frame would be copied, and most of them thrown away. Twice as many as are recorded is enough to
        // always have a fresh one, without beating against the rate of the screen.
        let _ = session.SetMinUpdateInterval(TimeSpan {
            Duration: SECOND / (2 * fps as i64),
        });
        let closed = Arc::new(AtomicBool::new(false));
        let on_close = closed.clone();
        item.Closed(&TypedEventHandler::new(move |_, _| {
            on_close.store(true, Relaxed);
            Ok(())
        }))?;
        session.StartCapture()?;
        let part = Self::part(target, size);
        Ok(Self {
            pool,
            session,
            rt,
            _item: item,
            closed,
            frame: None,
            at: 0,
            quiet: 0,
            size,
            part,
        })
    }

    /// The inside of the window in its picture, which has the size of the window with title bar and borders
    unsafe fn part(target: &Target, size: SizeInt32) -> RECT {
        let all = RECT {
            left: 0,
            top: 0,
            right: size.Width,
            bottom: size.Height,
        };
        let Target::Window(w) = target else { return all };
        let mut frame = RECT::default();
        let got = DwmGetWindowAttribute(*w, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut frame).cast(), size_of::<RECT>() as u32);
        let Ok(inner) = got.and_then(|()| inside(*w)) else { return all };
        let r = cut(moved(inner, frame.left, frame.top), all);
        if usable(r) && frame.right - frame.left == size.Width && frame.bottom - frame.top == size.Height {
            r
        } else {
            all
        }
    }

    /// Waits up to so many milliseconds for a picture that is about to come. Windows is often a little late when a game keeps the
    /// graphics card busy, and the last picture once more is seen as a stutter.
    unsafe fn next(&mut self, target: &Target, wait: u32) -> Result<Option<Image>> {
        let mut got = self.newest()?;
        let end = clock::now() + wait as i64 * SECOND / 1000;
        while got.is_none() && self.quiet < STILL && !self.closed.load(Relaxed) && clock::now() < end {
            std::thread::sleep(Duration::from_millis(1));
            got = self.newest()?;
        }
        self.quiet = if got.is_some() { 0 } else { self.quiet.saturating_add(1) };
        got.map_or(Ok(None), |gap| self.image(target, gap))
    }

    /// Takes the newest picture, if there is one, and gives the longest time between those that have come.
    fn newest(&mut self) -> Result<Option<i64>> {
        let mut gap = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            let at = f.SystemRelativeTime()?.Duration;
            gap = gap.max(Some(at - std::mem::replace(&mut self.at, at)));
            if let Some(old) = self.frame.replace(f) {
                let _ = old.Close();
            }
        }
        Ok(gap)
    }

    unsafe fn image(&mut self, target: &Target, gap: i64) -> Result<Option<Image>> {
        let Some(f) = self.frame.as_ref().filter(|_| !self.closed.load(Relaxed)) else {
            return Ok(None);
        };
        let now = f.ContentSize()?;
        if now != self.size && now.Width > 0 && now.Height > 0 {
            self.size = now;
            self.part = Self::part(target, now);
            self.pool.Recreate(&self.rt, FORMAT, 2, now)?;
            return Ok(None); // this one still has the old size
        }
        let texture: ID3D11Texture2D = f.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
        let mut d = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut d);
        if (d.Width as i32, d.Height as i32) != (now.Width, now.Height) {
            // A window that changes twice in a moment leaves a picture that says it has the new size in a texture of the old one.
            // The graphics card refuses to read past its edge.
            self.pool.Recreate(&self.rt, FORMAT, 2, now)?;
            return Ok(None);
        }
        Ok(Some(Image {
            texture,
            part: self.part,
            turned: Turned::default(),
            gap,
        }))
    }
}

fn duplicate_retry_due(open: bool, now: i64, retry_at: i64) -> bool {
    open || now >= retry_at
}

/// Desktop duplication never returns desktop pixels for an unfocused window.
/// The focus check is used both before and after AcquireNextFrame can wait.
fn duplication_visible(target: &Target, focused: impl FnOnce() -> bool) -> bool {
    matches!(target, Target::Screen(_)) || focused()
}

struct Duplicate {
    /// Nothing while the screen is lost
    copy: Option<IDXGIOutputDuplication>,
    /// The screen's place on the desktop
    area: RECT,
    turned: Turned,
    held: bool,
    /// Time of the last picture
    at: i64,
    /// Milliseconds to wait for a picture that is about to come
    wait: u32,
    /// Another window is in front
    covered: bool,
    /// Finds what lies over the game without being in front
    cover: Cover,
}

impl Duplicate {
    unsafe fn open(dev: &ID3D11Device, target: &Target, fps: u32) -> Result<Self> {
        let adapter = dev.cast::<IDXGIDevice>()?.GetAdapter()?;
        let mut best = None;
        for i in 0.. {
            let Ok(o) = adapter.EnumOutputs(i) else { break };
            let d = o.GetDesc()?;
            let fits = match target {
                Target::Screen(m) => (d.Monitor == *m) as i64,
                Target::Window(w) => {
                    let r = cut(inside(*w)?, d.DesktopCoordinates);
                    (r.right - r.left).max(0) as i64 * (r.bottom - r.top).max(0) as i64
                }
            };
            if fits > best.as_ref().map_or(0, |b: &(i64, _, _)| b.0) {
                best = Some((fits, o, d));
            }
        }
        let (_, o, d) = best.ok_or(DXGI_ERROR_NOT_FOUND)?;
        Ok(Self {
            copy: Some(o.cast::<IDXGIOutput1>()?.DuplicateOutput(dev)?),
            area: d.DesktopCoordinates,
            turned: Turned {
                quarters: (d.Rotation.0 - 1).max(0),
                width: d.DesktopCoordinates.right - d.DesktopCoordinates.left,
                height: d.DesktopCoordinates.bottom - d.DesktopCoordinates.top,
            },
            held: false,
            at: 0,
            wait: 500 / fps,
            covered: false,
            cover: Cover::default(),
        })
    }

    fn part(&self, target: &Target) -> Option<RECT> {
        let r = match target {
            Target::Screen(_) => self.area,
            // SAFETY: a stale handle only fails.
            Target::Window(w) => cut(unsafe { inside(*w) }.ok()?, self.area),
        };
        usable(r).then(|| moved(r, self.area.left, self.area.top))
    }

    unsafe fn release(&mut self) -> Result<()> {
        if let (true, Some(c)) = (std::mem::take(&mut self.held), &self.copy) {
            c.ReleaseFrame()?;
        }
        Ok(())
    }

    unsafe fn next(&mut self, target: &Target) -> Result<Option<Image>> {
        // Never show what else is on the screen.
        let covered = !duplication_visible(target, || target.in_front());
        if covered != self.covered {
            self.covered = covered;
            log!(
                "{}",
                if covered {
                    "another window is in front, the picture stands still"
                } else {
                    "in front again"
                }
            );
        }
        if covered {
            return Ok(None);
        }
        let (mut info, mut frame) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
        let end = clock::now() + self.wait as i64 * SECOND / 1000;
        loop {
            let copy = self.copy.as_ref().ok_or(DXGI_ERROR_ACCESS_LOST)?;
            let left = (end - clock::now()).max(0) as u64 * 1000;
            match copy.AcquireNextFrame(left.div_ceil(SECOND as u64) as u32, &mut info, &mut frame) {
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
                r => r?,
            }
            self.held = true;
            if info.LastPresentTime != 0 {
                break;
            }
            // Only the mouse pointer has moved. The picture may still come.
            frame = None;
            self.release()?;
            if clock::now() >= end {
                return Ok(None);
            }
        }
        let at = clock::of(info.LastPresentTime);
        let gap = (at - std::mem::replace(&mut self.at, at)) / info.AccumulatedFrames.max(1) as i64;
        let Some(part) = self.part(target) else {
            self.release()?;
            return Ok(None);
        };
        // AcquireNextFrame can wait while Alt+Tab changes focus. Recheck the
        // foreground before returning desktop pixels for a game-only target.
        if !duplication_visible(target, || target.in_front()) || matches!(target, Target::Window(w) if self.cover.hides(*w)) {
            self.release()?;
            return Ok(None);
        }
        let texture = frame.ok_or(E_FAIL)?.cast()?;
        Ok(Some(Image {
            texture,
            part,
            turned: self.turned,
            gap,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lost_duplication_has_bounded_retry_cadence() {
        let retry_at = DUPLICATE_RETRY;
        assert!(duplicate_retry_due(true, 0, retry_at));
        assert!(!duplicate_retry_due(false, 0, retry_at));
        assert!(!duplicate_retry_due(false, retry_at - 1, retry_at));
        assert!(duplicate_retry_due(false, retry_at, retry_at));
    }

    #[test]
    fn duplication_discards_a_frame_if_focus_changes_during_acquisition() {
        let window = Target::Window(HWND::default());
        assert!(duplication_visible(&window, || true));
        // The wait for a desktop frame happened between these two checks.
        assert!(!duplication_visible(&window, || false));
        let screen = Target::Screen(HMONITOR::default());
        assert!(duplication_visible(&screen, || panic!("screen does not require a game foreground")));
    }

    #[test]
    fn one_picture_is_not_a_way_that_works() {
        let mut f = Flow::default();
        let at = |ms: i64| 77 * SECOND + ms * SECOND / 1000;
        assert!(!f.steady(at(0)));
        assert!(!f.steady(at(3000)), "a pause");
        assert!((0..100).all(|n| !f.steady(at(3000 + n * 17))));
        assert!((120..200).all(|n| f.steady(at(3000 + n * 17))));
        assert!(!f.steady(at(9000)));
    }

    #[test]
    fn parts_of_a_screen_on_its_side() {
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        // The top left corner of a portrait screen of 1080 x 1920, which gives pictures of 1920 x 1080
        let turned = |quarters| Turned {
            quarters,
            width: 1080,
            height: 1920,
        };
        let corner = r(0, 0, 100, 50);
        assert_eq!(turned(0).lying(corner), corner);
        assert_eq!(turned(1).lying(corner), r(0, 980, 50, 1080));
        assert_eq!(turned(2).lying(corner), r(980, 1870, 1080, 1920));
        assert_eq!(turned(3).lying(corner), r(1870, 0, 1920, 100));
    }

    #[test]
    fn only_the_part_on_the_screen() {
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        let screen = r(2560, 0, 3640, 1920);
        assert_eq!(moved(cut(r(2000, 100, 3000, 700), screen), 2560, 0), r(0, 100, 440, 700));
        assert!(!usable(cut(r(0, 0, 100, 100), screen)));
    }
}
