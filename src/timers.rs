//! A binary min-heap of deadlines, each with the task that waits for it.

#[derive(Clone, Copy)]
struct Entry {
    deadline: u64,
    task: usize,
}

pub struct Timers {
    heap: Vec<Entry>,
}

impl Timers {
    pub fn new() -> Timers {
        Timers { heap: Vec::new() }
    }

    pub fn len(&self) -> usize {
        self.heap.len()
    }

    pub fn push(&mut self, deadline: u64, task: usize) {
        self.heap.push(Entry { deadline, task });
        let mut at = self.heap.len() - 1;
        while at > 0 {
            let parent = (at - 1) / 2;
            if self.heap[parent].deadline <= self.heap[at].deadline {
                break;
            }
            self.heap.swap(parent, at);
            at = parent;
        }
    }

    /// The earliest deadline, if there is any.
    pub fn next(&self) -> Option<u64> {
        if self.heap.is_empty() { None } else { Some(self.heap[0].deadline) }
    }

    /// Removes the earliest entry if its deadline is at or before `now`, and gives its task.
    pub fn pop_due(&mut self, now: u64) -> Option<usize> {
        if self.heap.is_empty() || self.heap[0].deadline > now {
            return None;
        }
        let task = self.heap[0].task;
        let last = self.heap.len() - 1;
        self.heap.swap(0, last);
        self.heap.pop();
        let mut at = 0;
        loop {
            let left = at * 2 + 1;
            let right = left + 1;
            let mut least = at;
            if left < self.heap.len() && self.heap[left].deadline < self.heap[least].deadline {
                least = left;
            }
            if right < self.heap.len() && self.heap[right].deadline < self.heap[least].deadline {
                least = right;
            }
            if least == at {
                break;
            }
            self.heap.swap(at, least);
            at = least;
        }
        Some(task)
    }
}
