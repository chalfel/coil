//! Thin wrappers over the Linux system calls that the reactor needs.
//! Every answer is the raw one: a count or descriptor, or a negated error number.

use std::os::linux;

pub const EAGAIN: isize = -11;
pub const EINTR: isize = -4;
pub const EINPROGRESS: isize = -115;

pub const EPOLLIN: u32 = 0x1;
pub const EPOLLOUT: u32 = 0x4;
pub const EPOLLERR: u32 = 0x8;
pub const EPOLLHUP: u32 = 0x10;
pub const EPOLLRDHUP: u32 = 0x2000;
pub const EPOLLET: u32 = 0x8000_0000;

const AF_INET: u32 = 2;
/// `SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC`
const STREAM_NONBLOCKING: u32 = 0x8_0801;
/// `SOCK_NONBLOCK | SOCK_CLOEXEC`
const ACCEPT_FLAGS: u32 = 0x8_0800;
const EPOLL_CLOEXEC: u32 = 0x8_0000;
const MSG_NOSIGNAL: u32 = 0x4000;

const SOL_SOCKET: u32 = 1;
const SO_REUSEADDR: u32 = 2;
const SO_ERROR: u32 = 4;
const SO_REUSEPORT: u32 = 15;
const SOL_TCP: u32 = 6;
const TCP_NODELAY: u32 = 1;

const EPOLL_CTL_ADD: u32 = 1;

const ONE: [u8; 4] = [1, 0, 0, 0];

fn address_of(address: [u8; 4], port: u16) -> [u8; 16] {
    let port = port.to_be_bytes();
    [2, 0, port[0], port[1], address[0], address[1], address[2], address[3], 0, 0, 0, 0, 0, 0, 0, 0]
}

/// A non-blocking IPv4 listener. With `reuse_port`, each thread can own one on
/// the same port, and the kernel spreads connections over them.
pub fn listener(address: [u8; 4], port: u16, reuse_port: bool, backlog: u32) -> isize {
    let answer = linux::socket(AF_INET, STREAM_NONBLOCKING, 0);
    if answer < 0 {
        return answer;
    }
    let fd = answer as u32;
    linux::setsockopt_reuseaddr(fd, SOL_SOCKET, SO_REUSEADDR, Some(&ONE), 4);
    if reuse_port {
        linux::setsockopt_reuseport(fd, SOL_SOCKET, SO_REUSEPORT, Some(&ONE), 4);
    }
    let bound = linux::bind(fd, Some(&address_of(address, port)), 16);
    if bound < 0 {
        close(fd);
        return bound;
    }
    let listening = linux::listen(fd, backlog);
    if listening < 0 {
        close(fd);
        return listening;
    }
    answer
}

/// The port that a socket is bound to, or a negated error number.
pub fn local_port(fd: u32) -> isize {
    let mut address = [0u8; 128];
    let mut size = [128, 0, 0, 0];
    let answer = linux::getsockname(fd, &mut address, &mut size);
    if answer < 0 {
        return answer;
    }
    u16::from_be_bytes([address[2], address[3]]) as isize
}

/// The next waiting connection, already non-blocking, or `EAGAIN`.
pub fn accept(listener: u32) -> isize {
    loop {
        let answer = linux::accept4_no_address(listener, 0, 0, ACCEPT_FLAGS);
        if answer != EINTR {
            return answer;
        }
    }
}

/// A non-blocking socket, and the answer of its `connect`, which is usually `EINPROGRESS`.
pub fn start_connect(address: [u8; 4], port: u16) -> (isize, isize) {
    let answer = linux::socket(AF_INET, STREAM_NONBLOCKING, 0);
    if answer < 0 {
        return (answer, answer);
    }
    loop {
        let connected = linux::connect(answer as u32, Some(&address_of(address, port)), 16);
        if connected != EINTR {
            return (answer, connected);
        }
    }
}

/// The error that a socket is holding, as a negated number, or 0.
pub fn take_error(fd: u32) -> isize {
    let mut value = [0u8; 128];
    let mut size = [128, 0, 0, 0];
    let answer = linux::getsockopt_error(fd, SOL_SOCKET, SO_ERROR, &mut value, &mut size);
    if answer < 0 {
        return answer;
    }
    -(i32::from_le_bytes([value[0], value[1], value[2], value[3]]) as isize)
}

pub fn set_nodelay(fd: u32) {
    linux::setsockopt_nodelay(fd, SOL_TCP, TCP_NODELAY, Some(&ONE), 4);
}

pub fn epoll_new() -> isize {
    linux::epoll_create1(EPOLL_CLOEXEC)
}

/// Registers `fd` for every edge. Its events come back carrying `fd`.
pub fn epoll_add(epoll: u32, fd: u32) -> isize {
    let e = (EPOLLIN | EPOLLOUT | EPOLLRDHUP | EPOLLET).to_le_bytes();
    let t = fd.to_le_bytes();
    let event: [u8; 12] = [e[0], e[1], e[2], e[3], t[0], t[1], t[2], t[3], 0, 0, 0, 0];
    linux::epoll_ctl_add(epoll, EPOLL_CTL_ADD, fd, Some(&event))
}

/// How many events one wait can give.
pub const EVENTS: usize = 512;
/// An event is 12 bytes: its flags, then the descriptor that it was registered with.
pub const EVENT_BYTES: usize = EVENTS * 12;

/// Waits for at most `timeout` milliseconds, or forever at `u32::MAX`, and
/// gives how many events were written. An interruption counts as none.
pub fn epoll_wait(epoll: u32, events: &mut [u8; EVENT_BYTES], timeout: u32) -> isize {
    let answer = linux::epoll_wait(epoll, events, EVENTS as u32, timeout);
    if answer == EINTR { 0 } else { answer }
}

pub fn recv(fd: u32, buffer: &mut [u8]) -> isize {
    loop {
        let answer = linux::recvfrom_no_address(fd, buffer, 0, 0);
        if answer != EINTR {
            return answer;
        }
    }
}

pub fn send(fd: u32, bytes: &[u8]) -> isize {
    loop {
        let answer = linux::sendto(fd, bytes, MSG_NOSIGNAL, None, 0);
        if answer != EINTR {
            return answer;
        }
    }
}

pub fn close(fd: u32) {
    unsafe {
        linux::close(fd);
    }
}

/// Fills some of `buffer` from the kernel's generator, and says how much.
pub fn random(buffer: &mut [u8]) -> isize {
    loop {
        if buffer.is_empty() {
            return 0;
        }
        let answer = linux::getrandom(buffer, 0);
        if answer != EINTR {
            return answer;
        }
    }
}
