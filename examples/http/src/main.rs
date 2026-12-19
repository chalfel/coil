//! A minimal HTTP server over the runtime: one task per connection on every
//! core. It answers each request it finds with the same response, which is
//! enough to measure what a task per connection costs.

use coil::{Handle, Task, TcpStream, run_on_threads};

const RESPONSE: &[u8] =
    b"HTTP/1.1 200 OK\r\nServer: coil\r\nContent-Type: text/plain\r\nContent-Length: 13\r\n\r\nHello, World!";

async fn serve(stream: TcpStream) {
    let mut input = vec![0u8; 16 * 1024];
    let mut output = Vec::with_capacity(16 * 1024);
    let mut filled = 0;
    loop {
        let count = match stream.read(&mut input[filled..]).await {
            Ok(0) | Err(_) => return,
            Ok(count) => count,
        };
        filled += count;
        // Each request with no body ends at an empty line.
        let mut at = 0;
        let mut i = 3;
        while i < filled {
            if input[i] == b'\n' && input[i - 1] == b'\r' && input[i - 2] == b'\n' && input[i - 3] == b'\r' {
                output.extend_from_slice(RESPONSE);
                at = i + 1;
                i += 4;
            } else {
                i += 1;
            }
        }
        if at > 0 {
            input.copy_within(at..filled, 0);
            filled -= at;
            if stream.write_all(&output).await.is_err() {
                return;
            }
            output.clear();
        }
        if filled == input.len() {
            return;
        }
    }
}

async fn accept(handle: Handle) {
    let listener = match handle.listen(8081) {
        Ok(listener) => listener,
        Err(error) => {
            println!("coil: could not listen on 8081 (error {})", -error);
            return;
        }
    };
    loop {
        if let Ok(stream) = listener.accept().await {
            drop(handle.spawn(serve(stream)));
        }
    }
}

fn start(handle: Handle) -> Task {
    Box::pin(accept(handle))
}

fn main() {
    run_on_threads(0, start);
}
