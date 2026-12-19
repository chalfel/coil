//! Fetches a page over TLS 1.3, and prints the first line of the answer and
//! how many bytes came: `TLS_ADDRESS`, `TLS_PORT` and `TLS_NAME` say from where.
//!
//! The server's certificate isn't checked: see `coil::tls`.

use coil::{Handle, Runtime, TlsStream};

async fn fetch(handle: Handle) -> i32 {
    let mut address = [127u8, 0, 0, 1];
    if let Ok(text) = std::env::var("TLS_ADDRESS") {
        let mut i = 0;
        for part in text.split('.') {
            if i < 4 {
                address[i] = part.parse::<u8>().unwrap_or(0);
            }
            i += 1;
        }
    }
    let port = match std::env::var("TLS_PORT") {
        Ok(text) => text.parse::<u16>().unwrap_or(443),
        Err(_) => 443,
    };
    let name = std::env::var("TLS_NAME").unwrap_or(String::from("localhost"));

    let stream = match handle.connect(address, port).await {
        Ok(stream) => stream,
        Err(error) => {
            println!("FAILED to connect: {}", error);
            return 1;
        }
    };
    let mut tls = match TlsStream::connect_unverified(stream, Some(&name)).await {
        Ok(tls) => tls,
        Err(error) => {
            println!("FAILED the handshake: {}", error);
            return 1;
        }
    };
    let mut request = String::from("GET / HTTP/1.1\r\nHost: ");
    request.push_str(&name);
    request.push_str("\r\nConnection: close\r\nUser-Agent: coil\r\n\r\n");
    if let Err(error) = tls.write_all(request.as_bytes()).await {
        println!("FAILED to send: {}", error);
        return 1;
    }
    let mut answer = Vec::new();
    let mut buffer = vec![0u8; 16 * 1024];
    loop {
        match tls.read(&mut buffer).await {
            Ok(0) => break,
            Ok(count) => answer.extend_from_slice(&buffer[..count]),
            Err(error) => {
                println!("FAILED to read after {} bytes: {}", answer.len(), error);
                return 1;
            }
        }
    }
    let _ = tls.close().await;
    let mut end = 0;
    while end < answer.len() && answer[end] != b'\r' {
        end += 1;
    }
    println!("{} ({} bytes)", String::from_utf8_lossy(&answer[..end]), answer.len());
    0
}

fn main() {
    let runtime = match Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            println!("FAILED to start the runtime: {}", error);
            std::process::exit(1);
        }
    };
    let handle = runtime.handle();
    let code = runtime.block_on(fetch(handle));
    std::process::exit(code);
}
