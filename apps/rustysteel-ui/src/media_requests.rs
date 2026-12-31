//! The threads that answer the page on `clip://`. Each kind of work has a few of them and a short line to wait in. A thread only lives
//! while there is work, and whoever finds the line full hears so at once.
use rustysteel_common::log;
use std::{
    collections::VecDeque,
    io,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{Arc, Mutex, MutexGuard},
    thread,
};
use tauri::http::{header, Request, Response, StatusCode};

type Answer = Response<Vec<u8>>;
type Work<A> = Box<dyn FnOnce() -> A + Send>;
type Reply<A> = Box<dyn FnOnce(A) + Send>;
type Spawn = fn(&'static str, Box<dyn FnOnce() + Send>) -> io::Result<()>;

struct Job<A> {
    work: Work<A>,
    reply: Reply<A>,
}

struct Line<A> {
    waiting: VecDeque<Job<A>>,
    /// Threads that run or are being started. Each looks at the line once more before it is taken off here.
    workers: usize,
}

struct Pool<A> {
    name: &'static str,
    workers: usize,
    queued: usize,
    /// The answer when there is no room
    refused: fn() -> A,
    /// The answer when the work panicked
    broken: fn() -> A,
    spawn: Spawn,
    line: Mutex<Line<A>>,
}

impl<A: 'static> Pool<A> {
    fn new(name: &'static str, workers: usize, queued: usize, refused: fn() -> A, broken: fn() -> A, spawn: Spawn) -> Arc<Self> {
        let line = Mutex::new(Line {
            waiting: VecDeque::new(),
            workers: 0,
        });
        Arc::new(Self {
            name,
            workers,
            queued,
            refused,
            broken,
            spawn,
            line,
        })
    }

    fn line(&self) -> MutexGuard<'_, Line<A>> {
        self.line.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Never waits for work. Every job gets exactly one answer, and none is given while the line is locked.
    fn submit(self: &Arc<Self>, work: Work<A>, reply: Reply<A>) {
        let mut line = self.line();
        if line.waiting.len() >= self.queued {
            drop(line);
            return self.reply(reply, (self.refused)());
        }
        line.waiting.push_back(Job { work, reply });
        if line.workers >= self.workers {
            return;
        }
        line.workers += 1;
        drop(line);
        let pool = self.clone();
        let Err(e) = (self.spawn)(self.name, Box::new(move || pool.work())) else {
            return;
        };
        log!("{}: no thread: {e}", self.name);
        let mut line = self.line();
        line.workers -= 1;
        // Any other thread still gets to them. Without one, nobody would.
        let stranded = if line.workers == 0 {
            std::mem::take(&mut line.waiting)
        } else {
            VecDeque::new()
        };
        drop(line);
        for job in stranded {
            self.reply(job.reply, (self.refused)());
        }
    }

    /// Works until the line is empty.
    fn work(&self) {
        loop {
            let mut line = self.line();
            let Some(job) = line.waiting.pop_front() else {
                line.workers -= 1;
                return;
            };
            drop(line);
            let answer = catch_unwind(AssertUnwindSafe(job.work)).unwrap_or_else(|_| {
                log!("{}: a request panicked", self.name);
                (self.broken)()
            });
            self.reply(job.reply, answer);
        }
    }

    fn reply(&self, reply: Reply<A>, answer: A) {
        if catch_unwind(AssertUnwindSafe(move || reply(answer))).is_err() {
            log!("{}: an answer panicked", self.name);
        }
    }
}

fn start(name: &'static str, work: Box<dyn FnOnce() + Send>) -> io::Result<()> {
    thread::Builder::new().name(name.into()).spawn(work).map(drop)
}

/// An answer without content that the page may see, and that is asked for anew the next time
fn empty(status: StatusCode) -> Answer {
    let mut r = Response::new(vec![]);
    *r.status_mut() = status;
    let page = header::HeaderValue::from_static("http://tauri.localhost");
    r.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, page);
    r.headers_mut()
        .insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    r
}

fn refused() -> Answer {
    let mut r = empty(StatusCode::SERVICE_UNAVAILABLE);
    r.headers_mut().insert(header::RETRY_AFTER, header::HeaderValue::from_static("1"));
    r
}

fn broken() -> Answer {
    empty(StatusCode::INTERNAL_SERVER_ERROR)
}

/// Pictures and peaks are work for the whole processor, so they do not share threads with what is playing.
fn heavy(path: &str) -> bool {
    matches!(path.trim_start_matches('/').split('/').next(), Some("thumb" | "peaks"))
}

pub struct Requests {
    heavy: Arc<Pool<Answer>>,
    play: Arc<Pool<Answer>>,
}

impl Default for Requests {
    fn default() -> Self {
        Self {
            heavy: Pool::new("clip-heavy", 4, 128, refused, broken, start),
            play: Pool::new("clip-play", 4, 64, refused, broken, start),
        }
    }
}

impl Requests {
    /// Has `serve` answer the request on another thread. `reply` is always called once, on this thread when there is no room.
    pub fn answer(
        &self,
        request: Request<Vec<u8>>,
        serve: impl FnOnce(&Request<Vec<u8>>) -> Answer + Send + 'static,
        reply: impl FnOnce(Answer) + Send + 'static,
    ) {
        let pool = if heavy(request.uri().path()) { &self.heavy } else { &self.play };
        pool.submit(Box::new(move || serve(&request)), Box::new(reply));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering::SeqCst},
            mpsc,
        },
        time::{Duration, Instant},
    };

    const LONG: Duration = Duration::from_secs(10);

    fn pool(workers: usize, queued: usize, spawn: Spawn) -> Arc<Pool<&'static str>> {
        Pool::new("test", workers, queued, || "refused", || "broken", spawn)
    }

    fn idle<A: 'static>(pool: &Pool<A>) {
        let end = Instant::now() + LONG;
        while pool.line().workers > 0 {
            assert!(Instant::now() < end, "a worker stayed");
            thread::sleep(Duration::from_millis(1));
        }
        assert!(pool.line().waiting.is_empty());
    }

    #[test]
    fn the_line_is_bounded_and_workers_leave() {
        let pool = pool(2, 3, start);
        let gate = Arc::new(Mutex::new(()));
        let shut = gate.lock().unwrap();
        let (running, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (begin, begun) = mpsc::channel();
        let (tell, told) = mpsc::channel();
        let submit = || {
            let (gate, running, most, begin, tell) = (gate.clone(), running.clone(), most.clone(), begin.clone(), tell.clone());
            pool.submit(
                Box::new(move || {
                    most.fetch_max(running.fetch_add(1, SeqCst) + 1, SeqCst);
                    let _ = begin.send(());
                    drop(gate.lock());
                    running.fetch_sub(1, SeqCst);
                    "done"
                }),
                Box::new(move |a| tell.send(a).unwrap()),
            );
        };
        for _ in 0..2 {
            submit();
            begun.recv_timeout(LONG).unwrap();
        }
        for _ in 0..3 {
            submit();
        }
        assert!(told.try_recv().is_err());
        submit();
        assert_eq!(told.try_recv(), Ok("refused"));
        {
            let line = pool.line();
            assert_eq!((line.workers, line.waiting.len()), (2, 3));
        }
        drop(shut);
        for _ in 0..5 {
            assert_eq!(told.recv_timeout(LONG), Ok("done"));
        }
        idle(&pool);
        assert_eq!(most.load(SeqCst), 2);
    }

    #[test]
    fn a_panic_is_answered_and_the_pool_goes_on() {
        let pool = pool(1, 4, start);
        let (tell, told) = mpsc::channel();
        let again = tell.clone();
        pool.submit(Box::new(|| panic!("on purpose")), Box::new(move |a| tell.send(a).unwrap()));
        pool.submit(Box::new(|| "done"), Box::new(|_| panic!("on purpose")));
        pool.submit(Box::new(|| "done"), Box::new(move |a| again.send(a).unwrap()));
        assert_eq!(told.recv_timeout(LONG), Ok("broken"));
        assert_eq!(told.recv_timeout(LONG), Ok("done"));
        idle(&pool);
    }

    #[test]
    fn without_a_thread_the_request_is_refused() {
        let pool = pool(2, 4, |_, _| Err(io::Error::other("no thread")));
        let (tell, told) = mpsc::channel();
        for _ in 0..3 {
            let tell = tell.clone();
            pool.submit(Box::new(|| "done"), Box::new(move |a| tell.send(a).unwrap()));
            assert_eq!(told.try_recv(), Ok("refused"));
        }
        idle(&pool);
    }

    #[test]
    fn playback_does_not_wait_for_pictures() {
        let requests = Requests::default();
        let ask = |path: &str| Request::builder().uri(format!("clip://localhost{path}")).body(vec![]).unwrap();
        let gate = Arc::new(Mutex::new(()));
        let shut = gate.lock().unwrap();
        for _ in 0..8 {
            let gate = gate.clone();
            let serve = move |_: &Request<Vec<u8>>| {
                drop(gate.lock());
                Response::new(vec![])
            };
            requests.answer(ask("/thumb/a"), serve, |_| {});
        }
        let (tell, told) = mpsc::channel();
        requests.answer(ask("/video/a"), |_| Response::new(vec![7]), move |a| tell.send(a.into_body()).unwrap());
        assert_eq!(told.recv_timeout(LONG), Ok(vec![7]));
        drop(shut);
        idle(&requests.heavy);
        idle(&requests.play);
    }

    #[test]
    fn a_reused_worker_can_serve_mta_media_then_sta_shell_work() {
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
        let pool = pool(1, 4, start);
        let gate = Arc::new(Mutex::new(()));
        let shut = gate.lock().unwrap();
        let first_gate = gate.clone();
        let (tell, told) = mpsc::channel();
        let first = tell.clone();
        pool.submit(
            Box::new(move || {
                let _media = rustysteel_media::scope().unwrap();
                drop(first_gate.lock());
                "media"
            }),
            Box::new(move |a| first.send(a).unwrap()),
        );
        pool.submit(
            Box::new(|| {
                // SAFETY: both calls belong to this test worker, balanced.
                unsafe {
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
                    CoUninitialize();
                }
                "shell"
            }),
            Box::new(move |a| tell.send(a).unwrap()),
        );
        drop(shut);
        assert_eq!(told.recv_timeout(LONG), Ok("media"));
        assert_eq!(told.recv_timeout(LONG), Ok("shell"));
        idle(&pool);
    }

    #[test]
    fn kinds_and_refusals() {
        assert!(heavy("/thumb/a") && heavy("/peaks/a/0"));
        assert!(!heavy("/video/a") && !heavy("/sound/a/0/1") && !heavy("/sticker/thumb"));
        let r = refused();
        assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(r.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "http://tauri.localhost");
    }
}
