# coil

An async runtime for [Rattle](https://github.com/anthropics/rattle): tasks, timers, channels and TCP,
with one event loop per thread.

> **Status: alpha.** It builds with Rattle's compiler with every proof checked, so the executor, the
> reactor and the example are proved memory safe, and its tests pass under Rattle. Its API may still
> change, it has no functional contracts yet, and Rattle itself is a research preview that isn't
> security audited.

It is what [venom](https://github.com/chalfel/venom) serves HTTP on and what
[fang](https://github.com/chalfel/fang) talks to PostgreSQL on.
[venom-todo](https://github.com/chalfel/venom-todo) is an app that uses the three.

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
  would block. Descriptors are registered once, edge-triggered, and never modified. A read that didn't
  fill its buffer has emptied the socket, so the next one waits for an edge without asking the system.
- **Deadlines that cost one timer.** A `Deadline` can be moved as often as a request comes, and still
  has at most one timer pending, so a time limit on every read doesn't fill the heap.
- **Fair.** Only the tasks that are ready when a turn starts run in it, so a task that keeps waking
  itself can't starve IO or timers.
- **Timers in a heap**, with `epoll_wait`'s timeout as the only clock.

## Numbers

`examples/http` answers every request with a fixed response, with one task per connection. Built by
Rattle at O3 with proofs, on an i7-14700F (28 threads), with `wrk -t8 -c256` on the same machine over
loopback: 1.75M requests a second, and 18.3M with 16 requests pipelined. The example does no routing, so
this measures the runtime and not a framework.

## API

| | |
|---|---|
| `Runtime::new`, `block_on`, `handle` | A runtime for the calling thread |
| `run_on_threads(n, start)` | One runtime on each of `n` threads |
| `handle.spawn(future)` | A task, and a `JoinHandle` that gives its output, or aborts it |
| `handle.sleep`, `timeout`, `yield_now` | Time |
| `handle.deadline(duration)` | A limit for reads and writes, which `reset` moves |
| `handle.channel()` | An unbounded queue between tasks |
| `handle.semaphore(permits)` | Permits that tasks wait for in turn, as for a pool |
| `handle.listen`, `listen_on`, `connect` | TCP |
| `TcpStream::read`, `read_exact`, `write`, `write_all` | Through `&self`, so one task can read while another writes |
| `TcpStream::read_by`, `write_all_by` | The same, giving `Err(TIMED_OUT)` once a `Deadline` passes |
| `TlsStream::connect_unverified(stream, name)` | TLS 1.3 over a stream that has connected, with `read`, `read_by`, `write_all`, `close` |
| `cipher::{sha256, hmac, x25519, seal, open}` | What TLS is made of: SHA-256, HKDF, X25519, ChaCha20-Poly1305 |

A `Handle` is passed to whatever needs the runtime; there is no global one.

## TLS

`TlsStream` is a TLS 1.3 client written here from the RFCs, with no dependency: X25519 for the key
exchange and `TLS_CHACHA20_POLY1305_SHA256` for the records, which nearly every current server offers. It
checks the server's Finished message, answers key updates and reads session tickets without using them.

**It doesn't check the server's certificate yet**, which is why the function is called
`connect_unverified`. The connection is encrypted and nobody who only listens can read or change it,
but somebody who can stand between the two ends can pose as the server. That is PostgreSQL's
`sslmode=require`, and less than a browser gives. The cryptography avoids branches on secrets but
hasn't been measured for timing, and none of it is audited.

`examples/tls` fetches a page from any HTTPS server.

## Testing

```sh
bazel test //:coil_test   # under Rattle
./shim/test.sh            # the same sources under rustc
```

The tests cover the timer heap, spawning and joining, fairness, time, channels, and TCP over loopback:
megabytes in both directions at once, hundreds of connections, timeouts, deadlines, refused
connections, the semaphore's order and aborting. The cryptography is checked against the vectors of
RFC 5869, 7748, 8439 and 8448. CI runs both: the rustc build, and Rattle's build with every proof checked, in the
[rattlec](https://github.com/chalfel/rattlec) image.

## Not there yet

Waking a task from another thread, a blocking-work pool, UDP and Unix sockets, files, DNS, certificate
checking and client certificates in TLS, TLS 1.2, a TLS server, bounded channels, and `select` over several futures. A timer isn't removed when what set it is dropped:
it fires once, to no effect.

## License

Apache-2.0
