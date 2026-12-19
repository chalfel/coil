# coil

An async runtime for [Rattle](https://github.com/anthropics/rattle): tasks, timers, channels and TCP,
with one event loop per thread.

> **Status: work in progress.** The logic is tested with rustc over a libc shim. It has not been through
> Rattle's compiler yet, so expect fixes there.

```rust
use coil::{Handle, Task, TcpStream, run_on_threads};

async fn echo(stream: TcpStream) {
    let mut buffer = vec![0u8; 4096];
    loop {
        match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(count) => {
                if stream.write_all(&buffer[0..count]).await.is_err() {
                    return;
                }
            }
        }
    }
}

async fn accept(handle: Handle) {
    let Ok(listener) = handle.listen(7000) else { return };
    loop {
        if let Ok(stream) = listener.accept().await {
            drop(handle.spawn(echo(stream)));
        }
    }
}

fn start(handle: Handle) -> Task {
    Box::pin(accept(handle))
}

fn main() {
    run_on_threads(0, start); // one runtime per processor
}
```

## Design

- **Thread per core.** A runtime belongs to one thread and its tasks never move. So a task needs no
  `Send`, shared state is an `Rc<RefCell<_>>`, and nothing on the hot path takes a lock or touches an
  atomic. `run_on_threads` starts one runtime per processor, each with its own `SO_REUSEPORT` listener.
- **No wakers.** Since tasks stay put, the reactor records which task waits for which descriptor, timer
  or channel, and queues it directly. Futures are polled with a no-op waker.
- **Try first, wait on the edge.** Each IO call makes its system call at once and waits only if that
  would block. Descriptors are registered once, edge-triggered, and never modified.
- **Fair.** Only the tasks that are ready when a turn starts run in it, so a task that keeps waking
  itself can't starve IO or timers.
- **Timers in a heap**, with `epoll_wait`'s timeout as the only clock.

## API

| | |
|---|---|
| `Runtime::new`, `block_on`, `handle` | A runtime for the calling thread |
| `run_on_threads(n, start)` | One runtime on each of `n` threads |
| `handle.spawn(future)` | A task, and a `JoinHandle` that gives its output |
| `handle.sleep`, `timeout`, `yield_now` | Time |
| `handle.channel()` | An unbounded queue between tasks |
| `handle.listen`, `listen_on`, `connect` | TCP |
| `TcpStream::read`, `read_exact`, `write`, `write_all` | Through `&self`, so one task can read while another writes |

A `Handle` is passed to whatever needs the runtime; there is no global one.

## Testing

```sh
bazel test //:coil_test   # under Rattle
./shim/test.sh            # the same sources under rustc
```

The tests cover the timer heap, spawning and joining, fairness, time, channels, and TCP over loopback:
megabytes in both directions at once, hundreds of connections, timeouts, and refused connections.

## Not there yet

Waking a task from another thread, a blocking-work pool, UDP and Unix sockets, files, DNS, TLS,
bounded channels, `select` over several futures, and cancelling a task by its handle.

## License

Apache-2.0
