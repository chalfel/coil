//! The executor and its reactor. A runtime belongs to one thread: its tasks
//! never move, so they need no locks, no atomics and no `Send`.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::Future;
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::task::{Context, Poll, Waker};
use std::thread;
use std::time::{Duration, Instant};

use crate::sys;
use crate::timers::Timers;

/// The task that `block_on` was given.
pub(crate) const MAIN: usize = usize::MAX;
/// No task.
pub(crate) const NONE: usize = usize::MAX - 1;

const EVENTS: usize = 512;

pub type Task = Pin<Box<dyn Future<Output = ()>>>;

struct Slot {
    /// Taken out while the task is being polled.
    future: Option<Task>,
    is_live: bool,
    is_queued: bool,
}

/// Who waits for a descriptor.
#[derive(Clone, Copy)]
struct Waiters {
    reader: usize,
    writer: usize,
}

pub(crate) struct Inner {
    epoll: u32,
    tasks: Vec<Slot>,
    free: Vec<usize>,
    ready: VecDeque<usize>,
    is_main_ready: bool,
    /// The task that is being polled.
    pub(crate) current: usize,
    fds: Vec<Waiters>,
    timers: Timers,
    started: Instant,
}

pub(crate) type Shared = Rc<RefCell<Inner>>;

impl Inner {
    /// Queues a task to be polled again. Waking no task, or one that has ended, does nothing.
    pub(crate) fn wake(&mut self, task: usize) {
        if task == MAIN {
            self.is_main_ready = true;
        } else if task < self.tasks.len() {
            let slot = &mut self.tasks[task];
            if slot.is_live && !slot.is_queued {
                slot.is_queued = true;
                self.ready.push_back(task);
            }
        }
    }

    /// Nanoseconds since the runtime started.
    pub(crate) fn now(&self) -> u64 {
        self.started.elapsed().as_nanos() as u64
    }

    /// Starts watching a descriptor, which no task waits for yet.
    pub(crate) fn register(&mut self, fd: u32) -> isize {
        let slot = fd as usize;
        while self.fds.len() <= slot {
            self.fds.push(Waiters { reader: NONE, writer: NONE });
        }
        self.fds[slot] = Waiters { reader: NONE, writer: NONE };
        sys::epoll_add(self.epoll, fd)
    }

    /// Forgets a descriptor that is about to be closed, and wakes whoever waited for it.
    pub(crate) fn forget(&mut self, fd: u32) {
        let slot = fd as usize;
        if slot < self.fds.len() {
            let waiters = self.fds[slot];
            self.fds[slot] = Waiters { reader: NONE, writer: NONE };
            self.wake(waiters.reader);
            self.wake(waiters.writer);
        }
    }

    /// Has the current task woken at the descriptor's next edge.
    pub(crate) fn wait_for(&mut self, fd: u32, is_write: bool) {
        let slot = fd as usize;
        if slot < self.fds.len() {
            if is_write {
                self.fds[slot].writer = self.current;
            } else {
                self.fds[slot].reader = self.current;
            }
        }
    }

    fn insert(&mut self, task: Task) {
        let slot = Slot { future: Some(task), is_live: true, is_queued: true };
        let id = match self.free.pop() {
            Some(id) => {
                self.tasks[id] = slot;
                id
            }
            None => {
                self.tasks.push(slot);
                self.tasks.len() - 1
            }
        };
        self.ready.push_back(id);
    }
}

pub struct Runtime {
    shared: Shared,
}

/// What a task uses to reach its runtime. Cloning it is cheap.
#[derive(Clone)]
pub struct Handle {
    pub(crate) shared: Shared,
}

impl Runtime {
    /// A runtime for the calling thread, or a negated error number.
    pub fn new() -> Result<Runtime, isize> {
        let epoll = sys::epoll_new();
        if epoll < 0 {
            return Err(epoll);
        }
        let inner = Inner {
            epoll: epoll as u32,
            tasks: Vec::new(),
            free: Vec::new(),
            ready: VecDeque::new(),
            is_main_ready: false,
            current: MAIN,
            fds: Vec::new(),
            timers: Timers::new(),
            started: Instant::now(),
        };
        Ok(Runtime { shared: Rc::new(RefCell::new(inner)) })
    }

    pub fn handle(&self) -> Handle {
        Handle { shared: self.shared.clone() }
    }

    /// Runs `future` to its end, along with every task that is spawned meanwhile.
    /// Tasks that are still pending then stay so until the next `block_on`.
    pub fn block_on<F: Future>(&self, future: F) -> F::Output {
        let mut future = pin!(future);
        let mut context = Context::from_waker(Waker::noop());
        let mut events = vec![0u8; EVENTS * 12];
        self.shared.borrow_mut().is_main_ready = true;
        loop {
            let runs_main = {
                let mut inner = self.shared.borrow_mut();
                let is_ready = inner.is_main_ready;
                inner.is_main_ready = false;
                inner.current = MAIN;
                is_ready
            };
            if runs_main {
                if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
                    return output;
                }
            }

            // Only the tasks that are queued now run before the next look at
            // the reactor, so one that wakes itself can't starve the others.
            let mut budget = self.shared.borrow().ready.len();
            while budget > 0 {
                budget -= 1;
                let next = {
                    let mut inner = self.shared.borrow_mut();
                    match inner.ready.pop_front() {
                        Some(id) => {
                            inner.current = id;
                            let slot = &mut inner.tasks[id];
                            slot.is_queued = false;
                            Some((id, slot.future.take()))
                        }
                        None => None,
                    }
                };
                let (id, task) = match next {
                    Some(next) => next,
                    None => break,
                };
                if let Some(mut task) = task {
                    if task.as_mut().poll(&mut context).is_ready() {
                        // Dropped with nothing borrowed, since its destructors may use the runtime.
                        drop(task);
                        let mut inner = self.shared.borrow_mut();
                        inner.tasks[id].is_live = false;
                        inner.free.push(id);
                    } else {
                        self.shared.borrow_mut().tasks[id].future = Some(task);
                    }
                }
            }

            let (epoll, timeout) = {
                let inner = self.shared.borrow();
                let timeout = if inner.is_main_ready || !inner.ready.is_empty() {
                    0
                } else {
                    match inner.timers.next() {
                        None => u32::MAX,
                        Some(deadline) => {
                            let now = inner.now();
                            if deadline <= now {
                                0
                            } else {
                                // Rounded up, so a timer is never early.
                                let wait = (deadline - now + 999_999) / 1_000_000;
                                if wait > 0x7fff_ffff { 0x7fff_ffff } else { wait as u32 }
                            }
                        }
                    }
                };
                (inner.epoll, timeout)
            };
            let count = sys::epoll_wait(epoll, &mut events, EVENTS as u32, timeout);
            if count < 0 {
                panic!("epoll_wait failed");
            }

            let mut inner = self.shared.borrow_mut();
            let mut i = 0;
            while i < count as usize {
                let at = i * 12;
                let flags = u32::from_le_bytes([events[at], events[at + 1], events[at + 2], events[at + 3]]);
                let fd = u32::from_le_bytes([events[at + 4], events[at + 5], events[at + 6], events[at + 7]]) as usize;
                if fd < inner.fds.len() {
                    let waiters = inner.fds[fd];
                    let is_broken = flags & (sys::EPOLLERR | sys::EPOLLHUP) != 0;
                    if is_broken || flags & (sys::EPOLLIN | sys::EPOLLRDHUP) != 0 {
                        inner.wake(waiters.reader);
                    }
                    if is_broken || flags & sys::EPOLLOUT != 0 {
                        inner.wake(waiters.writer);
                    }
                }
                i += 1;
            }
            if inner.timers.len() > 0 {
                let now = inner.now();
                while let Some(task) = inner.timers.pop_due(now) {
                    inner.wake(task);
                }
            }
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // Tasks hold handles, which hold the runtime: dropping them here breaks that cycle.
        let mut tasks = Vec::new();
        let epoll = {
            let mut inner = self.shared.borrow_mut();
            let mut i = 0;
            while i < inner.tasks.len() {
                inner.tasks[i].is_live = false;
                if let Some(task) = inner.tasks[i].future.take() {
                    tasks.push(task);
                }
                i += 1;
            }
            inner.ready.clear();
            inner.epoll
        };
        drop(tasks);
        sys::close(epoll);
    }
}

struct JoinState<T> {
    value: Option<T>,
    waiter: usize,
}

/// Awaiting it gives the task's output. Dropping it lets the task run on alone.
pub struct JoinHandle<T> {
    state: Rc<RefCell<JoinState<T>>>,
    shared: Shared,
}

impl<T> Future for JoinHandle<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<T> {
        let mut state = self.state.borrow_mut();
        match state.value.take() {
            Some(value) => Poll::Ready(value),
            None => {
                state.waiter = self.shared.borrow().current;
                Poll::Pending
            }
        }
    }
}

pub struct Sleep {
    shared: Shared,
    deadline: u64,
    is_set: bool,
}

impl Sleep {
    /// Whether the time has come. If not, the current task is woken when it does.
    fn is_over(&mut self) -> bool {
        let mut inner = self.shared.borrow_mut();
        if inner.now() >= self.deadline {
            return true;
        }
        if !self.is_set {
            let task = inner.current;
            inner.timers.push(self.deadline, task);
            drop(inner);
            self.is_set = true;
        }
        false
    }
}

impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        if self.is_over() { Poll::Ready(()) } else { Poll::Pending }
    }
}

pub struct Yield {
    shared: Shared,
    has_yielded: bool,
}

impl Future for Yield {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        if self.has_yielded {
            return Poll::Ready(());
        }
        self.has_yielded = true;
        let mut inner = self.shared.borrow_mut();
        let task = inner.current;
        inner.wake(task);
        Poll::Pending
    }
}

pub struct Timeout<F> {
    future: Pin<Box<F>>,
    sleep: Sleep,
}

impl<F: Future> Future for Timeout<F> {
    type Output = Option<F::Output>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<F::Output>> {
        if let Poll::Ready(output) = self.future.as_mut().poll(context) {
            return Poll::Ready(Some(output));
        }
        if self.sleep.is_over() { Poll::Ready(None) } else { Poll::Pending }
    }
}

impl Handle {
    /// Starts a task on this thread's runtime.
    pub fn spawn<T: 'static, F: Future<Output = T> + 'static>(&self, future: F) -> JoinHandle<T> {
        let state = Rc::new(RefCell::new(JoinState { value: None, waiter: NONE }));
        let theirs = state.clone();
        let shared = self.shared.clone();
        let task: Task = Box::pin(async move {
            let value = future.await;
            let waiter = {
                let mut state = theirs.borrow_mut();
                state.value = Some(value);
                state.waiter
            };
            shared.borrow_mut().wake(waiter);
        });
        self.shared.borrow_mut().insert(task);
        JoinHandle { state, shared: self.shared.clone() }
    }

    /// Completes after at least `duration`.
    pub fn sleep(&self, duration: Duration) -> Sleep {
        let deadline = self.shared.borrow().now().saturating_add(duration.as_nanos() as u64);
        Sleep { shared: self.shared.clone(), deadline, is_set: false }
    }

    /// Lets every other ready task run once before the caller goes on.
    pub fn yield_now(&self) -> Yield {
        Yield { shared: self.shared.clone(), has_yielded: false }
    }

    /// Gives `future`'s output, or `None` if it takes longer than `duration`.
    /// Then the future is dropped where it stopped.
    pub fn timeout<F: Future>(&self, duration: Duration, future: F) -> Timeout<F> {
        Timeout { future: Box::pin(future), sleep: self.sleep(duration) }
    }

    /// How many tasks have been spawned and haven't ended.
    pub fn tasks(&self) -> usize {
        let inner = self.shared.borrow();
        inner.tasks.len() - inner.free.len()
    }
}

/// Runs `start` on a runtime of its own on each of `threads` threads, the
/// caller's included, and returns when the caller's ends. 0 threads means one
/// per processor.
pub fn run_on_threads(threads: usize, start: fn(Handle) -> Task) {
    let threads = if threads > 0 {
        threads
    } else {
        match thread::available_parallelism() {
            Ok(count) => count.get(),
            Err(_) => 1,
        }
    };
    let mut i = 1;
    while i < threads {
        thread::spawn(move || run(start));
        i += 1;
    }
    run(start);
}

fn run(start: fn(Handle) -> Task) {
    if let Ok(runtime) = Runtime::new() {
        runtime.block_on(start(runtime.handle()));
    }
}
