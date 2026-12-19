//! coil: an async runtime for Rattle, with one event loop per thread.

mod channel;
mod net;
mod runtime;
mod sys;
mod timers;
#[cfg(test)]
mod tests;

pub use channel::{Receiver, Sender};
pub use net::{TcpListener, TcpStream};
pub use runtime::{Handle, JoinHandle, Runtime, Task, run_on_threads};
