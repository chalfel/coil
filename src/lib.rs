//! coil: an async runtime for Rattle, with one event loop per thread.

mod channel;
pub mod cipher;
mod net;
mod runtime;
mod sync;
mod sys;
mod timers;
pub mod tls;
#[cfg(test)]
mod tests;

pub use channel::{Receiver, Sender};
pub use net::{TIMED_OUT, TcpListener, TcpStream};
pub use runtime::{Deadline, Handle, JoinHandle, Runtime, Task, run_on_threads};
pub use sync::{Permit, Semaphore};
pub use tls::TlsStream;
