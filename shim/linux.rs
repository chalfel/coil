//! Stands in for Rattle's `std::os::linux` so the same sources can be built
//! with rustc for testing. Each call answers a count or a negated error number.

#![allow(dead_code)]

use std::ffi::{c_int, c_void};

mod c {
    use std::ffi::{c_int, c_void};
    unsafe extern "C" {
        pub fn socket(domain: c_int, kind: c_int, protocol: c_int) -> c_int;
        pub fn setsockopt(fd: c_int, level: c_int, name: c_int, value: *const c_void, size: u32) -> c_int;
        pub fn bind(fd: c_int, address: *const c_void, size: u32) -> c_int;
        pub fn listen(fd: c_int, backlog: c_int) -> c_int;
        pub fn accept4(fd: c_int, address: *mut c_void, size: *mut u32, flags: c_int) -> c_int;
        pub fn epoll_create1(flags: c_int) -> c_int;
        pub fn epoll_ctl(epoll: c_int, operation: c_int, fd: c_int, event: *const c_void) -> c_int;
        pub fn epoll_wait(epoll: c_int, events: *mut c_void, capacity: c_int, timeout: c_int) -> c_int;
        pub fn recvfrom(fd: c_int, buffer: *mut c_void, size: usize, flags: c_int, address: *mut c_void, length: *mut u32) -> isize;
        pub fn sendto(fd: c_int, bytes: *const c_void, size: usize, flags: c_int, address: *const c_void, length: u32) -> isize;
        pub fn close(fd: c_int) -> c_int;
        pub fn connect(fd: c_int, address: *const c_void, size: u32) -> c_int;
        pub fn getsockname(fd: c_int, address: *mut c_void, size: *mut u32) -> c_int;
        pub fn getsockopt(fd: c_int, level: c_int, name: c_int, value: *mut c_void, size: *mut u32) -> c_int;
        pub fn getrandom(buffer: *mut c_void, size: usize, flags: u32) -> isize;
    pub fn __errno_location() -> *mut c_int;
    }
}

fn answer(value: isize) -> isize {
    if value < 0 { -(unsafe { *c::__errno_location() } as isize) } else { value }
}

fn start(bytes: Option<&[u8]>) -> *const c_void {
    match bytes {
        Some(bytes) => bytes.as_ptr() as *const c_void,
        None => std::ptr::null(),
    }
}

pub fn socket(a: u32, b: u32, c: u32) -> isize {
    answer(unsafe { c::socket(a as c_int, b as c_int, c as c_int) } as isize)
}

fn set(fd: u32, level: u32, name: u32, value: Option<&[u8]>, size: u32) -> isize {
    answer(unsafe { c::setsockopt(fd as c_int, level as c_int, name as c_int, start(value), size) } as isize)
}
pub fn setsockopt_reuseaddr(fd: u32, level: u32, name: u32, value: Option<&[u8]>, size: u32) -> isize {
    set(fd, level, name, value, size)
}
pub fn setsockopt_reuseport(fd: u32, level: u32, name: u32, value: Option<&[u8]>, size: u32) -> isize {
    set(fd, level, name, value, size)
}
pub fn setsockopt_nodelay(fd: u32, level: u32, name: u32, value: Option<&[u8]>, size: u32) -> isize {
    set(fd, level, name, value, size)
}
pub fn bind(fd: u32, address: Option<&[u8]>, size: u32) -> isize {
    answer(unsafe { c::bind(fd as c_int, start(address), size) } as isize)
}
pub fn listen(fd: u32, backlog: u32) -> isize {
    answer(unsafe { c::listen(fd as c_int, backlog as c_int) } as isize)
}
pub fn accept4_no_address(fd: u32, _address: usize, _size: usize, flags: u32) -> isize {
    answer(unsafe { c::accept4(fd as c_int, std::ptr::null_mut(), std::ptr::null_mut(), flags as c_int) } as isize)
}
pub fn epoll_create1(flags: u32) -> isize {
    answer(unsafe { c::epoll_create1(flags as c_int) } as isize)
}
pub fn epoll_ctl_add(epoll: u32, operation: u32, fd: u32, event: Option<&[u8]>) -> isize {
    answer(unsafe { c::epoll_ctl(epoll as c_int, operation as c_int, fd as c_int, start(event)) } as isize)
}
pub fn epoll_wait(epoll: u32, events: &mut [u8], capacity: u32, timeout: u32) -> isize {
    answer(unsafe { c::epoll_wait(epoll as c_int, events.as_mut_ptr() as *mut c_void, capacity as c_int, timeout as c_int) } as isize)
}
pub fn recvfrom_no_address(fd: u32, buffer: &mut [u8], flags: u32, _address: usize) -> isize {
    answer(unsafe { c::recvfrom(fd as c_int, buffer.as_mut_ptr() as *mut c_void, buffer.len(), flags as c_int, std::ptr::null_mut(), std::ptr::null_mut())
    })
}
pub fn sendto(fd: u32, bytes: &[u8], flags: u32, _address: Option<&[u8]>, _size: u32) -> isize {
    answer(unsafe { c::sendto(fd as c_int, bytes.as_ptr() as *const c_void, bytes.len(), flags as c_int, std::ptr::null(), 0) })
}
pub unsafe fn close(fd: u32) -> isize {
    answer(unsafe { c::close(fd as c_int) } as isize)
}
pub fn connect(fd: u32, address: Option<&[u8]>, size: u32) -> isize {
    answer(unsafe { c::connect(fd as c_int, start(address), size) } as isize)
}
pub fn getrandom(buffer: &mut [u8], flags: u32) -> isize {
    answer(unsafe { c::getrandom(buffer.as_mut_ptr() as *mut c_void, buffer.len(), flags) })
}
pub fn getsockname(fd: u32, address: &mut [u8], size: &mut [u8]) -> isize {
    answer(unsafe { c::getsockname(fd as c_int, address.as_mut_ptr() as *mut c_void, size.as_mut_ptr() as *mut u32) } as isize)
}
pub fn getsockopt_error(fd: u32, level: u32, name: u32, value: &mut [u8], size: &mut [u8]) -> isize {
    answer(unsafe {
        c::getsockopt(fd as c_int, level as c_int, name as c_int, value.as_mut_ptr() as *mut c_void, size.as_mut_ptr() as *mut u32)
    } as isize)
}
