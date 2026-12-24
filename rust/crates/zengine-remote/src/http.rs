//! The little HTTP/1.1 the control server needs, on std sockets: supports persistent keep-alive connections
//! (`Connection: keep-alive`) and `Connection: close`, bodies sized by `Content-Length`. No proxies, no TLS:
//! the server only listens on 127.0.0.1.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Requests larger than this are refused.
pub const MAX_BODY: usize = 64 << 20;
const MAX_HEAD: usize = 64 << 10;
const POOL_IDLE_TTL: Duration = Duration::from_secs(15);
const POOL_MAX_PER_PORT: usize = 8;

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

    /// Whether the sender wants this HTTP/1.1 connection kept alive for further requests.
    pub fn wants_keep_alive(&self) -> bool {
        match self.header("Connection") {
            Some(v) if v.eq_ignore_ascii_case("close") => false,
            Some(v) if v.eq_ignore_ascii_case("keep-alive") => true,
            _ => self.start.contains("HTTP/1.1"),
        }
    }
}

fn invalid(m: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, m.to_owned())
}

/// Reads one message from an existing buffered reader (preserving trailing pipelined/keep-alive bytes).
pub fn read_message_buffered(r: &mut impl BufRead) -> io::Result<Message> {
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

/// Reads one message (start line, headers, body).
pub fn read_message(stream: &mut impl Read) -> io::Result<Message> {
    let mut r = BufReader::new(stream);
    read_message_buffered(&mut r)
}

/// Writes a response with a JSON body in a single `write_all` call; keeps the connection open when `keep_alive` is true.
pub fn write_response_keep_alive(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    body: &[u8],
    keep_alive: bool,
) -> io::Result<()> {
    use std::fmt::Write as _;
    let conn = if keep_alive { "keep-alive" } else { "close" };
    let mut out = Vec::with_capacity(128 + body.len());
    let mut head = String::with_capacity(128);
    let _ = write!(
        head,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: {conn}\r\n\r\n",
        body.len()
    );
    out.extend_from_slice(head.as_bytes());
    out.extend_from_slice(body);
    stream.write_all(&out)?;
    if !keep_alive {
        let _ = stream.shutdown(Shutdown::Write);
    }
    Ok(())
}

/// Writes a response with a JSON body and closes the sending side.
pub fn write_response(stream: &mut TcpStream, status: u16, reason: &str, body: &[u8]) -> io::Result<()> {
    write_response_keep_alive(stream, status, reason, body, false)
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

struct PooledConn {
    reader: BufReader<TcpStream>,
    last_used: Instant,
}

static CONN_POOL: LazyLock<Mutex<HashMap<u16, Vec<PooledConn>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn pop_pooled(port: u16) -> Option<BufReader<TcpStream>> {
    let mut map = CONN_POOL.lock().unwrap_or_else(|e| e.into_inner());
    let list = map.get_mut(&port)?;
    let now = Instant::now();
    while let Some(c) = list.pop() {
        if now.duration_since(c.last_used) < POOL_IDLE_TTL {
            return Some(c.reader);
        }
    }
    None
}

fn push_pooled(port: u16, reader: BufReader<TcpStream>) {
    let mut map = CONN_POOL.lock().unwrap_or_else(|e| e.into_inner());
    let list = map.entry(port).or_default();
    let now = Instant::now();
    list.retain(|c| now.duration_since(c.last_used) < POOL_IDLE_TTL);
    if list.len() < POOL_MAX_PER_PORT {
        list.push(PooledConn { reader, last_used: now });
    }
}

fn connect_stream(port: u16, timeout: Duration) -> Result<BufReader<TcpStream>, ClientError> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let s = TcpStream::connect_timeout(&addr, Duration::from_secs(5).min(timeout)).map_err(|e| match e.kind() {
        io::ErrorKind::TimedOut => ClientError::Timeout,
        _ => ClientError::Refused(e),
    })?;
    let _ = s.set_nodelay(true);
    Ok(BufReader::new(s))
}

/// POSTs `body` to `http://127.0.0.1:<port><path>` reusing a pooled HTTP/1.1 keep-alive connection when available;
/// returns the status code and the body.
pub fn post(
    port: u16,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
) -> Result<(u16, Vec<u8>), ClientError> {
    use std::fmt::Write as _;
    let mut head = String::with_capacity(160 + headers.len() * 48);
    let _ = write!(
        head,
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n",
        body.len()
    );
    for (k, v) in headers {
        let _ = write!(head, "{k}: {v}\r\n");
    }
    head.push_str("\r\n");
    let mut wire = Vec::with_capacity(head.len() + body.len());
    wire.extend_from_slice(head.as_bytes());
    wire.extend_from_slice(body);

    let to = timeout.max(Duration::from_millis(10));
    let io_err = |e: io::Error| match e.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => ClientError::Timeout,
        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted => ClientError::Refused(e),
        _ => ClientError::Io(e),
    };

    for attempt in 0..2 {
        let (mut reader, reused) = match (attempt, pop_pooled(port)) {
            (0, Some(r)) => (r, true),
            _ => (connect_stream(port, timeout)?, false),
        };
        let _ = reader.get_ref().set_read_timeout(Some(to));
        let _ = reader.get_ref().set_write_timeout(Some(to));

        if let Err(e) = reader.get_mut().write_all(&wire) {
            if reused {
                continue;
            }
            return Err(io_err(e));
        }
        match read_message_buffered(&mut reader) {
            Ok(m) => {
                let status = m.start.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
                if m.wants_keep_alive() {
                    push_pooled(port, reader);
                }
                return Ok((status, m.body));
            }
            Err(e)
                if reused
                    && matches!(
                        e.kind(),
                        io::ErrorKind::UnexpectedEof
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::BrokenPipe
                    ) =>
            {
                continue;
            }
            Err(e) => return Err(io_err(e)),
        }
    }
    unreachable!()
}
