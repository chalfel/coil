//! An unbounded queue between tasks of one runtime, with any number of senders.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use crate::runtime::{Handle, NONE, Shared};

struct Queue<T> {
    items: VecDeque<T>,
    receiver: usize,
    senders: usize,
    has_receiver: bool,
}

pub struct Sender<T> {
    queue: Rc<RefCell<Queue<T>>>,
    shared: Shared,
}

pub struct Receiver<T> {
    queue: Rc<RefCell<Queue<T>>>,
    shared: Shared,
}

impl<T> Sender<T> {
    /// Queues a value. It gives `false`, and drops the value, if the receiver is gone.
    pub fn send(&self, value: T) -> bool {
        let waiter = {
            let mut queue = self.queue.borrow_mut();
            if !queue.has_receiver {
                return false;
            }
            queue.items.push_back(value);
            queue.receiver
        };
        self.shared.borrow_mut().wake(waiter);
        true
    }
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Sender<T> {
        self.queue.borrow_mut().senders += 1;
        Sender { queue: self.queue.clone(), shared: self.shared.clone() }
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let waiter = {
            let mut queue = self.queue.borrow_mut();
            queue.senders -= 1;
            if queue.senders > 0 {
                return;
            }
            queue.receiver
        };
        // The receiver learns that nothing more will come.
        self.shared.borrow_mut().wake(waiter);
    }
}

pub struct Receive<'a, T> {
    receiver: &'a Receiver<T>,
}

impl<T> Future for Receive<'_, T> {
    type Output = Option<T>;

    fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<T>> {
        let mut queue = self.receiver.queue.borrow_mut();
        if let Some(value) = queue.items.pop_front() {
            return Poll::Ready(Some(value));
        }
        if queue.senders == 0 {
            return Poll::Ready(None);
        }
        queue.receiver = self.receiver.shared.borrow().current;
        Poll::Pending
    }
}

impl<T> Receiver<T> {
    /// The next value, in the order sent, or `None` once every sender is gone
    /// and the queue is empty.
    pub fn receive(&self) -> Receive<'_, T> {
        Receive { receiver: self }
    }

    /// The next value if one is queued, without waiting.
    pub fn try_receive(&self) -> Option<T> {
        self.queue.borrow_mut().items.pop_front()
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        let mut queue = self.queue.borrow_mut();
        queue.has_receiver = false;
        queue.receiver = NONE;
        let items = std::mem::take(&mut queue.items);
        drop(queue);
        drop(items);
    }
}

impl Handle {
    pub fn channel<T>(&self) -> (Sender<T>, Receiver<T>) {
        let queue = Rc::new(RefCell::new(Queue { items: VecDeque::new(), receiver: NONE, senders: 1, has_receiver: true }));
        (Sender { queue: queue.clone(), shared: self.shared.clone() }, Receiver { queue, shared: self.shared.clone() })
    }
}
