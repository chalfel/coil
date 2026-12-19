//! A counting semaphore for the tasks of one runtime, which is what a pool of
//! connections needs: waiters are served in the order they came.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use crate::runtime::{Handle, Shared};

struct State {
    permits: usize,
    waiters: VecDeque<usize>,
}

impl State {
    fn remove(&mut self, task: usize) {
        let mut i = 0;
        while i < self.waiters.len() {
            if self.waiters[i] == task {
                self.waiters.remove(i);
                return;
            }
            i += 1;
        }
    }
}

/// Cloning it gives another handle to the same permits.
#[derive(Clone)]
pub struct Semaphore {
    state: Rc<RefCell<State>>,
    shared: Shared,
}

/// One permit, which goes back when this is dropped.
pub struct Permit {
    state: Rc<RefCell<State>>,
    shared: Shared,
}

pub struct Acquire<'a> {
    semaphore: &'a Semaphore,
    /// The task that is queued for a permit, once it is.
    task: Option<usize>,
}

fn wake_next(state: &Rc<RefCell<State>>, shared: &Shared) {
    let next = {
        let state = state.borrow();
        if state.permits == 0 {
            return;
        }
        match state.waiters.front() {
            Some(task) => *task,
            None => return,
        }
    };
    shared.borrow_mut().wake(next);
}

impl Future for Acquire<'_> {
    type Output = Permit;

    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Permit> {
        let current = self.semaphore.shared.borrow().current;
        let mut state = self.semaphore.state.borrow_mut();
        // Whoever has waited longest goes first.
        let is_next = match state.waiters.front() {
            Some(first) => *first == current,
            None => true,
        };
        if state.permits > 0 && is_next {
            state.permits -= 1;
            state.remove(current);
            drop(state);
            self.task = None;
            // If permits are left, the next in line can take one too.
            wake_next(&self.semaphore.state, &self.semaphore.shared);
            return Poll::Ready(Permit {
                state: self.semaphore.state.clone(),
                shared: self.semaphore.shared.clone(),
            });
        }
        if self.task.is_none() {
            state.waiters.push_back(current);
            drop(state);
            self.task = Some(current);
        }
        Poll::Pending
    }
}

impl Drop for Acquire<'_> {
    fn drop(&mut self) {
        // One that gives up, as under a timeout, must not hold the line.
        if let Some(task) = self.task {
            self.semaphore.state.borrow_mut().remove(task);
            wake_next(&self.semaphore.state, &self.semaphore.shared);
        }
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.state.borrow_mut().permits += 1;
        wake_next(&self.state, &self.shared);
    }
}

impl Semaphore {
    /// Waits for a permit. A task should await one of these at a time.
    pub fn acquire(&self) -> Acquire<'_> {
        Acquire { semaphore: self, task: None }
    }

    /// How many permits are free now.
    pub fn available(&self) -> usize {
        self.state.borrow().permits
    }
}

impl Handle {
    pub fn semaphore(&self, permits: usize) -> Semaphore {
        Semaphore {
            state: Rc::new(RefCell::new(State { permits, waiters: VecDeque::new() })),
            shared: self.shared.clone(),
        }
    }
}
