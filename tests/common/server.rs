//! Localhost HTTP test servers shared by the integration tests.
//!
//! Replaces the per-file `Server`/`WkServer`/`DelayServer`/capture-server
//! copies that each test file used to define. `TestServer::start` handles
//! requests serially (matching most originals); `start_routed` spawns a
//! thread per connection and supports `Route::Close`/`Stall`/truncated
//! bodies. `DelayServer` is the threaded, delayed variant used by the
//! concurrency probes. The `capture_server*` functions keep the older
//! fire-and-forget `(base, Arc<Mutex<Vec<String>>>)` shape.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    pub authorization: Option<String>,
    pub accept_encoding: Option<String>,
    pub update_check: Option<String>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub raw: String,
}

impl RecordedRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Resp {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Overrides the real body length when set (lying Content-Length).
    pub content_length: Option<usize>,
}

impl Resp {
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.into(),
            content_length: None,
        }
    }

    pub fn json(status: u16, body: serde_json::Value) -> Self {
        Self {
            status,
            headers: vec![("content-type".to_string(), "application/json".to_string())],
            body: body.to_string().into_bytes(),
            content_length: None,
        }
    }

    pub fn text(status: u16, body: &str) -> Self {
        Self::new(status, body.as_bytes().to_vec())
    }

    pub fn bytes(status: u16, body: Vec<u8>) -> Self {
        Self::new(status, body)
    }

    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    pub fn with_content_length(mut self, len: Option<usize>) -> Self {
        self.content_length = len;
        self
    }

    pub fn rate_limited() -> Self {
        Self::json(
            403,
            serde_json::json!({ "message": "API rate limit exceeded" }),
        )
        .with_header("x-ratelimit-remaining", "0")
    }

    pub fn permission_denied() -> Self {
        Self::json(403, serde_json::json!({ "message": "Not Found" }))
            .with_header("x-ratelimit-remaining", "59")
    }

    pub fn not_found() -> Self {
        Self::json(404, serde_json::json!({ "message": "Not Found" }))
    }
}

#[derive(Debug, Clone)]
pub enum Route {
    Resp(Resp),
    Close,
    Stall,
    TruncatedBody(Resp),
}

fn read_request(stream: &mut TcpStream) -> RecordedRequest {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..pos]).into_owned();
                    let content_length = head
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            if name.trim().eq_ignore_ascii_case("content-length") {
                                value.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    if buf.len() >= pos + 4 + content_length {
                        break;
                    }
                }
                if buf.len() > 1_048_576 {
                    break;
                }
            }
        }
    }
    let raw = String::from_utf8_lossy(&buf).into_owned();
    let mut lines = raw.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let headers: Vec<(String, String)> = lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_string(), value.trim().to_string()))
        })
        .collect();
    let header = |name: &str| {
        headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    };
    let body_start = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4);
    let body = match body_start {
        Some(start) if start < buf.len() => buf[start..].to_vec(),
        _ => Vec::new(),
    };
    RecordedRequest {
        method,
        path,
        authorization: header("authorization"),
        accept_encoding: header("accept-encoding"),
        update_check: header("x-skills-update-check"),
        headers,
        body,
        raw,
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "X",
    }
}

fn write_response(stream: &mut TcpStream, resp: &Resp, truncated: bool) {
    let mut declared: Option<usize> = None;
    let mut head = format!(
        "HTTP/1.1 {} {}\r\n",
        resp.status,
        reason_phrase(resp.status)
    );
    for (name, value) in &resp.headers {
        if name.eq_ignore_ascii_case("content-length") {
            declared = value.parse().ok();
        }
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    let content_length = resp.content_length.or(declared).unwrap_or_else(|| {
        if truncated {
            resp.body.len() + 4096
        } else {
            resp.body.len()
        }
    });
    head.push_str(&format!(
        "Content-Length: {content_length}\r\nConnection: close\r\n\r\n"
    ));
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&resp.body);
    let _ = stream.flush();
}

fn stall(stream: &mut TcpStream, shutdown: &AtomicBool) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
    let mut buf = [0u8; 1024];
    while !shutdown.load(Ordering::Relaxed) {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(_) => break,
        }
    }
}

/// Serial localhost server: one request at a time, in accept order.
pub struct TestServer {
    pub base: String,
    /// Alias of `base` for fixtures that named the field `url`.
    pub url: String,
    requests: RecordedRequests,
    shutdown: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
    routes: Option<Arc<Mutex<HashMap<String, Resp>>>>,
}

fn bind() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind server");
    listener.set_nonblocking(true).expect("nonblocking");
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    (listener, base)
}

impl TestServer {
    pub fn start<F>(handler: F) -> Self
    where
        F: Fn(&RecordedRequest) -> Resp + Send + 'static,
    {
        let (listener, base) = bind();
        let requests: RecordedRequests = Arc::new(Mutex::new(Vec::new()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let recorded = requests.clone();
        let stop = shutdown.clone();
        let handle = std::thread::spawn(move || loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).expect("blocking stream");
                    let req = read_request(&mut stream);
                    recorded
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(req.clone());
                    let resp = handler(&req);
                    write_response(&mut stream, &resp, false);
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        });
        Self {
            url: base.clone(),
            base,
            requests,
            shutdown,
            handle: Some(handle),
            routes: None,
        }
    }

    /// Thread-per-connection server whose handler can close, stall, or
    /// truncate.
    pub fn start_routed<F>(handler: F) -> Self
    where
        F: Fn(&RecordedRequest) -> Route + Send + Sync + 'static,
    {
        let (listener, base) = bind();
        let requests: RecordedRequests = Arc::new(Mutex::new(Vec::new()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let handler = Arc::new(handler);
        let thread_requests = requests.clone();
        let thread_shutdown = shutdown.clone();
        let handle = std::thread::spawn(move || loop {
            if thread_shutdown.load(Ordering::Relaxed) {
                break;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).expect("blocking stream");
                    let handler = handler.clone();
                    let recorded_sink = thread_requests.clone();
                    let conn_shutdown = thread_shutdown.clone();
                    std::thread::spawn(move || {
                        let req = read_request(&mut stream);
                        recorded_sink
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(req.clone());
                        match handler(&req) {
                            Route::Stall => stall(&mut stream, &conn_shutdown),
                            Route::Close => drop(stream),
                            Route::Resp(resp) => write_response(&mut stream, &resp, false),
                            Route::TruncatedBody(resp) => write_response(&mut stream, &resp, true),
                        }
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        });
        Self {
            url: base.clone(),
            base,
            requests,
            shutdown,
            handle: Some(handle),
            routes: None,
        }
    }

    /// Route-map server: `set`/`set_text`/`set_resp` register exact paths;
    /// unknown paths get the fallback (default `404 not found`). Responses
    /// without a content-type header get one derived from the path suffix
    /// (`.json` / `.tgz|.tar.gz|.gz` / plain), matching the download
    /// fixtures this replaces.
    pub fn routes() -> Self {
        Self::routes_with(|_req| None)
    }

    pub fn routes_with<F>(fallback: F) -> Self
    where
        F: Fn(&RecordedRequest) -> Option<Resp> + Send + Sync + 'static,
    {
        let routes: Arc<Mutex<HashMap<String, Resp>>> = Arc::new(Mutex::new(HashMap::new()));
        let thread_routes = routes.clone();
        let mut server = Self::start(move |req| {
            let hit = thread_routes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&req.path)
                .cloned()
                .or_else(|| fallback(req))
                .unwrap_or_else(|| Resp::text(404, "not found"));
            if hit
                .headers
                .iter()
                .any(|(n, _)| n.eq_ignore_ascii_case("content-type"))
            {
                hit
            } else {
                let bare = req.path.split('?').next().unwrap_or(&req.path);
                let ctype = if bare.ends_with(".json") {
                    "application/json"
                } else if bare.ends_with(".tgz")
                    || bare.ends_with(".tar.gz")
                    || bare.ends_with(".gz")
                {
                    "application/gzip"
                } else {
                    "text/plain"
                };
                hit.with_header("content-type", ctype)
            }
        });
        server.routes = Some(routes);
        server
    }

    pub fn set(&self, path: &str, status: u16, body: Vec<u8>) {
        self.set_resp(path, Resp::bytes(status, body));
    }

    pub fn set_text(&self, path: &str, status: u16, body: &str) {
        self.set_resp(path, Resp::text(status, body));
    }

    pub fn set_resp(&self, path: &str, resp: Resp) {
        self.routes
            .as_ref()
            .expect("set on non-routes TestServer")
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path.to_string(), resp);
    }

    /// Queue server: responses pop in order; `fallback` answers once the
    /// queue is drained.
    pub fn queue(responses: Vec<Resp>, fallback: Resp) -> Self {
        let queue: Arc<Mutex<VecDeque<Resp>>> =
            Arc::new(Mutex::new(responses.into_iter().collect()));
        Self::start(move |_req| {
            queue
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pop_front()
                .unwrap_or_else(|| fallback.clone())
        })
    }

    pub fn recorded(&self) -> Vec<RecordedRequest> {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn paths(&self) -> Vec<String> {
        self.recorded().into_iter().map(|r| r.path).collect()
    }

    pub fn request_count(&self) -> usize {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    pub fn fetched(&self, path: &str) -> bool {
        self.paths().iter().any(|p| p == path)
    }

    pub fn count_ending(&self, suffix: &str) -> usize {
        self.paths().iter().filter(|p| p.ends_with(suffix)).count()
    }

    pub fn authorization_for(&self, path: &str) -> Option<String> {
        self.recorded()
            .into_iter()
            .filter(|r| r.path == path)
            .find_map(|r| r.header("authorization").map(str::to_string))
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

type ByteRoutes = Arc<Mutex<HashMap<String, Vec<u8>>>>;
type RecordedRequests = Arc<Mutex<Vec<RecordedRequest>>>;
type RequestIntervals = Arc<Mutex<Vec<Interval>>>;
type RespHandler = Arc<dyn Fn(&RecordedRequest) -> Resp + Send + Sync>;

#[derive(Debug, Clone)]
pub struct Interval {
    pub path: String,
    pub start: Instant,
    pub end: Instant,
}

/// Threaded delay server: records arrival intervals and peak in-flight
/// count so concurrency probes can assert overlap.
pub struct DelayServer {
    pub base: String,
    requests: RecordedRequests,
    intervals: RequestIntervals,
    peak_count: Arc<AtomicUsize>,
    shutdown: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
    routes: Option<ByteRoutes>,
}

impl DelayServer {
    pub fn start<F>(delay: Duration, handler: F) -> Self
    where
        F: Fn(&RecordedRequest) -> Resp + Send + Sync + 'static,
    {
        Self::spawn(delay, Arc::new(handler), None)
    }

    pub fn routes(delay: Duration) -> Self {
        let routes: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::new()));
        let thread_routes = routes.clone();
        let handler = move |req: &RecordedRequest| match thread_routes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&req.path)
        {
            Some(body) => {
                let ctype = if req.path.ends_with(".json") {
                    "application/json"
                } else {
                    "text/plain"
                };
                Resp::bytes(200, body.clone()).with_header("content-type", ctype)
            }
            None => Resp::text(404, "not found"),
        };
        let mut server = Self::spawn(delay, Arc::new(handler), Some(routes.clone()));
        server.routes = Some(routes);
        server
    }

    fn spawn(delay: Duration, handler: RespHandler, routes: Option<ByteRoutes>) -> Self {
        let (listener, base) = bind();
        let requests: RecordedRequests = Arc::new(Mutex::new(Vec::new()));
        let intervals: RequestIntervals = Arc::new(Mutex::new(Vec::new()));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let peak_count = Arc::new(AtomicUsize::new(0));
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_requests = requests.clone();
        let thread_intervals = intervals.clone();
        let thread_in_flight = in_flight.clone();
        let thread_peak = peak_count.clone();
        let thread_shutdown = shutdown.clone();
        let handle = std::thread::spawn(move || loop {
            if thread_shutdown.load(Ordering::Relaxed) {
                break;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).expect("blocking stream");
                    let recorded = thread_requests.clone();
                    let intervals = thread_intervals.clone();
                    let in_flight = thread_in_flight.clone();
                    let peak = thread_peak.clone();
                    let handler = handler.clone();
                    std::thread::spawn(move || {
                        let req = read_request(&mut stream);
                        recorded
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(req.clone());
                        let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(now, Ordering::SeqCst);
                        let start = Instant::now();
                        if !delay.is_zero() {
                            std::thread::sleep(delay);
                        }
                        let resp = handler(&req);
                        let end = Instant::now();
                        in_flight.fetch_sub(1, Ordering::SeqCst);
                        intervals
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(Interval {
                                path: req.path.clone(),
                                start,
                                end,
                            });
                        write_response(&mut stream, &resp, false);
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        });
        Self {
            base,
            requests,
            intervals,
            peak_count,
            shutdown,
            handle: Some(handle),
            routes,
        }
    }

    pub fn set(&self, path: &str, body: &str) {
        self.routes
            .as_ref()
            .expect("set on non-routes DelayServer")
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path.to_string(), body.as_bytes().to_vec());
    }

    pub fn peak(&self) -> usize {
        self.peak_count.load(Ordering::SeqCst)
    }

    pub fn recorded(&self) -> Vec<RecordedRequest> {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn paths(&self) -> Vec<String> {
        self.recorded().into_iter().map(|r| r.path).collect()
    }

    pub fn intervals(&self) -> Vec<Interval> {
        self.intervals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn first_interval_containing(&self, needle: &str) -> Interval {
        self.intervals()
            .into_iter()
            .find(|i| i.path.contains(needle))
            .unwrap_or_else(|| panic!("no recorded request containing {needle}"))
    }
}

impl Drop for DelayServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn capture_loop<F>(handler: F, record_path_only: bool) -> (String, Arc<Mutex<Vec<String>>>)
where
    F: Fn(&RecordedRequest) -> Route + Send + 'static,
{
    let (listener, base) = bind();
    let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = requests.clone();
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).expect("blocking stream");
                    let req = read_request(&mut stream);
                    captured
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(if record_path_only {
                            req.path.clone()
                        } else {
                            req.raw.clone()
                        });
                    match handler(&req) {
                        Route::Resp(resp) => write_response(&mut stream, &resp, false),
                        Route::Close => drop(stream),
                        Route::Stall => {
                            let stop = AtomicBool::new(false);
                            stall(&mut stream, &stop);
                        }
                        Route::TruncatedBody(resp) => write_response(&mut stream, &resp, true),
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });
    (base, requests)
}

/// Fire-and-forget capture server recording raw request strings; the
/// thread exits after a 30s deadline. Returned shape matches the older
/// per-file `spawn_capture_server` helpers.
pub fn capture_server<F>(handler: F) -> (String, Arc<Mutex<Vec<String>>>)
where
    F: Fn(&RecordedRequest) -> Resp + Send + 'static,
{
    capture_loop(move |req| Route::Resp(handler(req)), false)
}

/// Like `capture_server` but records only request targets.
pub fn capture_server_paths<F>(handler: F) -> (String, Arc<Mutex<Vec<String>>>)
where
    F: Fn(&RecordedRequest) -> Resp + Send + 'static,
{
    capture_loop(move |req| Route::Resp(handler(req)), true)
}

/// Capture server whose handler may close or stall connections.
pub fn capture_server_routed<F>(
    handler: F,
    record_path_only: bool,
) -> (String, Arc<Mutex<Vec<String>>>)
where
    F: Fn(&RecordedRequest) -> Route + Send + 'static,
{
    capture_loop(handler, record_path_only)
}
