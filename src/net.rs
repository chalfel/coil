//! Non-blocking TCP. Each call tries its system call first, and waits for the
//! descriptor's next edge only if that would block.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use crate::runtime::{Handle, Shared};
use crate::sys;

const BACKLOG: u32 = 4096;

/// Is pending once, until the descriptor's next edge.
struct Wait<'a> {
    shared: &'a Shared,
    fd: u32,
    is_write: bool,
    is_armed: bool,
}

impl Future for Wait<'_> {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        if self.is_armed {
            return Poll::Ready(());
        }
        self.is_armed = true;
        self.shared.borrow_mut().wait_for(self.fd, self.is_write);
        Poll::Pending
    }
}

fn wait(shared: &Shared, fd: u32, is_write: bool) -> Wait<'_> {
    Wait { shared, fd, is_write, is_armed: false }
}

pub struct TcpListener {
    shared: Shared,
    fd: u32,
}

pub struct TcpStream {
    shared: Shared,
    fd: u32,
}

impl TcpListener {
    /// The port that it is bound to, which the system picked if 0 was asked for.
    pub fn port(&self) -> u16 {
        let answer = sys::local_port(self.fd);
        if answer < 0 { 0 } else { answer as u16 }
    }

    /// The next connection, or a negated error number.
    pub async fn accept(&self) -> Result<TcpStream, isize> {
        loop {
            let answer = sys::accept(self.fd);
            if answer >= 0 {
                sys::set_nodelay(answer as u32);
                return TcpStream::watched(&self.shared, answer as u32);
            }
            if answer != sys::EAGAIN {
                return Err(answer);
            }
            wait(&self.shared, self.fd, false).await;
        }
    }
}

impl Drop for TcpListener {
    fn drop(&mut self) {
        self.shared.borrow_mut().forget(self.fd);
        sys::close(self.fd);
    }
}

impl TcpStream {
    fn watched(shared: &Shared, fd: u32) -> Result<TcpStream, isize> {
        let answer = shared.borrow_mut().register(fd);
        if answer < 0 {
            sys::close(fd);
            return Err(answer);
        }
        Ok(TcpStream { shared: shared.clone(), fd })
    }

    /// Reads at least one byte, unless the peer has finished: then it gives 0.
    pub async fn read(&self, buffer: &mut [u8]) -> Result<usize, isize> {
        loop {
            let answer = sys::recv(self.fd, buffer);
            if answer >= 0 {
                return Ok(answer as usize);
            }
            if answer != sys::EAGAIN {
                return Err(answer);
            }
            wait(&self.shared, self.fd, false).await;
        }
    }

    /// Fills the whole buffer. It gives `false` if the peer finished first.
    pub async fn read_exact(&self, buffer: &mut [u8]) -> Result<bool, isize> {
        let mut filled = 0;
        while filled < buffer.len() {
            let count = self.read(&mut buffer[filled..]).await?;
            if count == 0 {
                return Ok(false);
            }
            filled += count;
        }
        Ok(true)
    }

    /// Writes some of the bytes, and says how many.
    pub async fn write(&self, bytes: &[u8]) -> Result<usize, isize> {
        loop {
            let answer = sys::send(self.fd, bytes);
            if answer >= 0 {
                return Ok(answer as usize);
            }
            if answer != sys::EAGAIN {
                return Err(answer);
            }
            wait(&self.shared, self.fd, true).await;
        }
    }

    pub async fn write_all(&self, bytes: &[u8]) -> Result<(), isize> {
        let mut sent = 0;
        while sent < bytes.len() {
            sent += self.write(&bytes[sent..]).await?;
        }
        Ok(())
    }
}

impl Drop for TcpStream {
    fn drop(&mut self) {
        self.shared.borrow_mut().forget(self.fd);
        sys::close(self.fd);
    }
}

impl Handle {
    /// Listens on every interface. Port 0 has the system pick one.
    pub fn listen(&self, port: u16) -> Result<TcpListener, isize> {
        self.listen_on([0, 0, 0, 0], port, true)
    }

    /// Listens on one IPv4 address. With `reuse_port`, other threads and
    /// processes can listen on the same port, and the kernel spreads connections.
    pub fn listen_on(&self, address: [u8; 4], port: u16, reuse_port: bool) -> Result<TcpListener, isize> {
        let answer = sys::listener(address, port, reuse_port, BACKLOG);
        if answer < 0 {
            return Err(answer);
        }
        let fd = answer as u32;
        let registered = self.shared.borrow_mut().register(fd);
        if registered < 0 {
            sys::close(fd);
            return Err(registered);
        }
        Ok(TcpListener { shared: self.shared.clone(), fd })
    }

    /// Connects to an IPv4 address.
    pub async fn connect(&self, address: [u8; 4], port: u16) -> Result<TcpStream, isize> {
        let (fd, answer) = sys::start_connect(address, port);
        if fd < 0 {
            return Err(fd);
        }
        if answer < 0 && answer != sys::EINPROGRESS {
            sys::close(fd as u32);
            return Err(answer);
        }
        let stream = TcpStream::watched(&self.shared, fd as u32)?;
        if answer == sys::EINPROGRESS {
            wait(&self.shared, stream.fd, true).await;
            let error = sys::take_error(stream.fd);
            if error < 0 {
                return Err(error);
            }
        }
        sys::set_nodelay(stream.fd);
        Ok(stream)
    }
}
