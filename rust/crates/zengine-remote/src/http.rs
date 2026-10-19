//! The little HTTP/1.1 the control server needs, on std sockets: one request per connection (`Connection: close`),
//! bodies sized by `Content-Length`. No proxies, no TLS: the server only listens on 127.0.0.1.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::time::Duration;

/// Requests larger than this are refused.
pub const MAX_BODY: usize = 64 << 20;
const MAX_HEAD: usize = 64 << 10;

#[derive(Debug, Default)]
pub struct Message {
    /// Request: "POST /rpc HTTP/1.1"; response: "HTTP/1.1 200 OK".
    pub start: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Message {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

fn invalid(m: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, m.to_owned())
}

/// Reads one message (start line, headers, body).
pub fn read_message(stream: &mut impl Read) -> io::Result<Message> {
    let mut r = BufReader::new(stream);
    let mut head = 0usize;
    let mut line = String::new();
    let mut msg = Message::default();
    loop {
        line.clear();
        let n = r.read_line(&mut line)?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "connection closed"));
        }
        head += n;
        if head > MAX_HEAD {
            return Err(invalid("headers too large"));
        }
        let l = line.trim_end_matches(['\r', '\n']);
        if msg.start.is_empty() {
            if l.is_empty() {
                continue;
            }
            msg.start = l.to_owned();
            continue;
        }
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            msg.headers.push((k.trim().to_owned(), v.trim().to_owned()));
        }
    }
    let len: usize = msg.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
    if len > MAX_BODY {
        return Err(invalid("body too large"));
    }
    msg.body = vec![0; len];
    r.read_exact(&mut msg.body)?;
    Ok(msg)
}

/// Writes a response with a JSON body and closes the sending side.
pub fn write_response(stream: &mut TcpStream, status: u16, reason: &str, body: &[u8]) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()?;
    let _ = stream.shutdown(Shutdown::Write);
    Ok(())
}

/// Why a client request failed.
#[derive(Debug)]
pub enum ClientError {
    /// Nothing listens on the port.
    Refused(io::Error),
    /// No (complete) answer within the timeout.
    Timeout,
    Io(io::Error),
}

/// POSTs `body` to `http://127.0.0.1:<port><path>`; returns the status code and the body.
pub fn post(
    port: u16,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
) -> Result<(u16, Vec<u8>), ClientError> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(5).min(timeout)).map_err(|e| match e.kind() {
        io::ErrorKind::TimedOut => ClientError::Timeout,
        _ => ClientError::Refused(e),
    })?;
    let to = timeout.max(Duration::from_millis(10));
    let _ = s.set_read_timeout(Some(to));
    let _ = s.set_write_timeout(Some(to));
    let _ = s.set_nodelay(true);
    let mut head = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let io = |e: io::Error| match e.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => ClientError::Timeout,
        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted => ClientError::Refused(e),
        _ => ClientError::Io(e),
    };
    s.write_all(head.as_bytes()).map_err(io)?;
    s.write_all(body).map_err(io)?;
    let m = read_message(&mut s).map_err(io)?;
    let status = m.start.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    Ok((status, m.body))
}
