// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! One HTTP fake for every test that needs a server on this machine.
//!
//! [`Http::serve`] answers a script of [`Route`]s in order, each request
//! matched against the next route. [`Http::serve_with`] hands each request
//! to a closure for the cases a static script cannot express (a source that
//! answers by path, a reply held open, a dropped connection).
//!
//! The fake listens on a loopback port, records every request, and owns its
//! worker thread: dropping the last [`Handle`] stops and joins it.

use std::{
    collections::{HashMap, VecDeque},
    fmt,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// What a [`Http::serve_with`] closure is: one request in, one answer out.
type Handler = dyn for<'a> Fn(&Exchange<'a>) -> Option<Reply> + Send + Sync;

/// The shared HTTP fake.
pub struct Http;

impl Http {
    /// Serves `routes` in order: the n-th request is matched against the
    /// n-th route, which answers it. Requests past the script get a 500 and
    /// are recorded as unscripted.
    pub fn serve(routes: impl IntoIterator<Item = Route>) -> Handle {
        let routes: Arc<Vec<Route>> = Arc::new(routes.into_iter().collect());
        Self::serve_with(move |exchange| {
            let Some(route) = routes.get(exchange.index()) else {
                exchange.unscripted();
                return Some(Reply::new(500, ""));
            };
            let line = exchange.request().line().to_owned();
            assert!(
                line.starts_with(&format!("{} {}", route.method, route.path)),
                "expected {} {}, got {line}",
                route.method,
                route.path
            );
            if route.hold {
                exchange.hold();
            }
            Some(route.reply.clone())
        })
    }

    /// Serves every request through `handler`, on its own thread per
    /// connection, so a held exchange never blocks the next request.
    /// Returning `None` drops the connection without an answer.
    pub fn serve_with(
        handler: impl Fn(&Exchange) -> Option<Reply> + Send + Sync + 'static,
    ) -> Handle {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        let next = Arc::new(AtomicUsize::new(0));
        let handler: Arc<Handler> = Arc::new(handler);

        let requests = Arc::new(Requests::default());
        let (unscripted_tx, unscripted_rx) = mpsc::channel();
        let (arrival_tx, arrival_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));

        let requests_for_inner = Arc::clone(&requests);
        let join = {
            let stop = Arc::clone(&stop);
            let next = Arc::clone(&next);
            let handler = Arc::clone(&handler);
            let release_rx = Arc::clone(&release_rx);
            thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    let (conn, _) = match listener.accept() {
                        Ok(pair) => pair,
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                            continue;
                        }
                        Err(_) => break,
                    };
                    let index = next.fetch_add(1, Ordering::SeqCst);
                    let handler = Arc::clone(&handler);
                    let requests = Arc::clone(&requests);
                    let unscripted_tx = unscripted_tx.clone();
                    let arrival_tx = arrival_tx.clone();
                    let release_rx = Arc::clone(&release_rx);
                    thread::spawn(move || {
                        serve_one(
                            conn,
                            index,
                            &*handler,
                            &requests,
                            &unscripted_tx,
                            &arrival_tx,
                            &release_rx,
                        );
                    });
                }
            })
        };

        Handle {
            inner: Arc::new(Inner {
                addr,
                stop,
                requests: requests_for_inner,
                unscripted: Mutex::new(unscripted_rx),
                arrival: Mutex::new(arrival_rx),
                release: Mutex::new(Some(release_tx)),
                join: Mutex::new(Some(join)),
            }),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn serve_one(
    mut conn: TcpStream,
    index: usize,
    handler: &Handler,
    requests: &Requests,
    unscripted_tx: &Sender<String>,
    arrival_tx: &Sender<()>,
    release_rx: &Mutex<Receiver<()>>,
) {
    let Some(request) = read_request(&mut conn) else {
        return;
    };
    requests.send(request.clone());
    let exchange = Exchange {
        request: &request,
        index,
        unscripted_tx,
        arrival_tx,
        release_rx,
    };
    let Some(reply) = handler(&exchange) else {
        return;
    };
    let mut head = format!(
        "HTTP/1.1 {} X\r\nContent-Length: {}\r\n",
        reply.status,
        reply.body.len()
    );
    for (name, value) in &reply.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("Connection: close\r\n\r\n");
    let _ = conn.write_all(head.as_bytes());
    let _ = conn.write_all(reply.body.as_bytes());
}

/// Reads one whole request: its head, then the body Content-Length promises.
fn read_request(conn: &mut TcpStream) -> Option<Request> {
    conn.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    let mut raw = Vec::new();
    let mut buf = [0; 4096];
    loop {
        let n = match conn.read(&mut buf) {
            Ok(0) => return None,
            Ok(n) => n,
            Err(_) => return None,
        };
        raw.extend_from_slice(&buf[..n]);
        if let Some(end) = find_head_end(&raw) {
            let text = String::from_utf8_lossy(&raw[..end]);
            let length = content_length(&text);
            if raw.len() >= end + 4 + length {
                break;
            }
        }
    }
    Some(Request::parse(raw))
}

fn find_head_end(raw: &[u8]) -> Option<usize> {
    raw.windows(4).position(|window| window == b"\r\n\r\n")
}

fn content_length(head: &str) -> usize {
    head.lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().ok())?
        })
        .unwrap_or(0)
}

/// One request the fake received.
#[derive(Clone)]
pub struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
    raw: String,
}

impl Request {
    fn parse(raw: Vec<u8>) -> Self {
        let raw = String::from_utf8_lossy(&raw).into_owned();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
        let mut lines = head.lines();
        let line = lines.next().unwrap_or_default();
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap_or_default().to_owned();
        let path = parts.next().unwrap_or_default().to_owned();
        let headers = lines
            .filter_map(|line| {
                let (name, value) = line.split_once(':')?;
                Some((name.trim().to_ascii_lowercase(), value.trim().to_owned()))
            })
            .collect();
        Request {
            method,
            path,
            headers,
            body: body.to_owned(),
            raw,
        }
    }

    /// The request line, e.g. `REPORT /cal/ HTTP/1.1`.
    pub fn line(&self) -> &str {
        self.raw.lines().next().unwrap_or_default()
    }

    pub fn method(&self) -> &str {
        &self.method
    }

    /// The request target, query included.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// A header's value, case-insensitive on the name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    pub fn headers(&self) -> &HashMap<String, String> {
        &self.headers
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    /// The whole request as sent: line, headers and body.
    pub fn raw(&self) -> &str {
        &self.raw
    }
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("line", &self.line())
            .finish_non_exhaustive()
    }
}

/// What a route (or a handler) answers.
#[derive(Clone)]
pub struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    pub fn new(status: u16, body: impl Into<String>) -> Self {
        Reply {
            status,
            headers: Vec::new(),
            body: body.into(),
        }
    }

    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn json(body: impl Into<String>) -> Self {
        Self::new(200, body).header("Content-Type", "application/json")
    }

    pub fn xml(body: impl Into<String>) -> Self {
        Self::new(207, body).header("Content-Type", "application/xml")
    }

    pub fn ics(body: impl Into<String>) -> Self {
        Self::new(200, body).header("Content-Type", "text/calendar; charset=utf-8")
    }
}

/// One scripted answer: matches a method and the start of a path.
pub struct Route {
    method: &'static str,
    path: &'static str,
    reply: Reply,
    hold: bool,
}

impl Route {
    pub fn new(
        method: &'static str,
        path: &'static str,
        status: u16,
        body: impl Into<String>,
    ) -> Self {
        Route {
            method,
            path,
            reply: Reply::new(status, body),
            hold: false,
        }
    }

    pub fn reply(method: &'static str, path: &'static str, reply: Reply) -> Self {
        Route {
            method,
            path,
            reply,
            hold: false,
        }
    }

    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.reply = self.reply.header(name, value);
        self
    }

    /// Holds the answer until the test calls [`Handle::release`], after
    /// signalling [`Handle::arrival`].
    pub fn held(mut self) -> Self {
        self.hold = true;
        self
    }
}

/// One request being served, handed to a [`Http::serve_with`] closure.
pub struct Exchange<'a> {
    request: &'a Request,
    index: usize,
    unscripted_tx: &'a Sender<String>,
    arrival_tx: &'a Sender<()>,
    release_rx: &'a Mutex<Receiver<()>>,
}

impl<'a> Exchange<'a> {
    pub fn request(&self) -> &'a Request {
        self.request
    }

    pub fn index(&self) -> usize {
        self.index
    }

    /// Marks this request as one the script did not cover.
    pub fn unscripted(&self) {
        let _ = self.unscripted_tx.send(self.request.line().to_owned());
    }

    /// Signals that this request arrived and waits for [`Handle::release`]
    /// (or for the handle to drop, which unblocks too).
    pub fn hold(&self) {
        let _ = self.arrival_tx.send(());
        let _ = self
            .release_rx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .recv();
    }
}

struct Inner {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    requests: Arc<Requests>,
    unscripted: Mutex<Receiver<String>>,
    arrival: Mutex<Receiver<()>>,
    release: Mutex<Option<Sender<()>>>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the nonblocking accept loop, then unblock any held exchange.
        let _ = TcpStream::connect(self.addr);
        self.release
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(join) = self.join.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = join.join();
        }
    }
}

/// A running fake. Cloning shares it; the last clone dropping stops it.
#[derive(Clone)]
pub struct Handle {
    inner: Arc<Inner>,
}

impl Handle {
    /// The fake's origin, with a trailing slash.
    pub fn url(&self) -> String {
        format!("http://{}/", self.inner.addr)
    }

    /// [`url`](Self::url) joined with `path`.
    pub fn url_for(&self, path: &str) -> String {
        format!(
            "http://{}/{}",
            self.inner.addr,
            path.trim_start_matches('/')
        )
    }

    /// The next request, blocking until one arrives.
    pub fn recv(&self) -> Request {
        self.inner.requests.recv()
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Result<Request, RecvTimeoutError> {
        self.inner.requests.recv_timeout(timeout)
    }

    pub fn try_recv(&self) -> Result<Request, TryRecvError> {
        self.inner.requests.try_recv()
    }

    /// The next request the script did not cover, if any.
    pub fn unscripted(&self) -> Result<String, TryRecvError> {
        self.inner
            .unscripted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .try_recv()
    }

    /// Blocks until a held exchange arrives.
    pub fn arrival(&self) {
        let _ = self
            .inner
            .arrival
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .recv();
    }

    /// Releases the next held exchange.
    pub fn release(&self) {
        if let Some(release) = self
            .inner
            .release
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            let _ = release.send(());
        }
    }
}

/// The recorded requests, waited on without holding the lock while blocked.
#[derive(Default)]
struct Requests {
    queue: Mutex<VecDeque<Request>>,
    ready: Condvar,
}

impl Requests {
    fn send(&self, request: Request) {
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(request);
        self.ready.notify_all();
    }

    fn recv(&self) -> Request {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        while queue.is_empty() {
            queue = self.ready.wait(queue).unwrap_or_else(|e| e.into_inner());
        }
        queue.pop_front().unwrap()
    }

    fn recv_timeout(&self, timeout: Duration) -> Result<Request, RecvTimeoutError> {
        let deadline = Instant::now() + timeout;
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(request) = queue.pop_front() {
                return Ok(request);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(RecvTimeoutError::Timeout);
            }
            let (guard, _) = self
                .ready
                .wait_timeout(queue, deadline - now)
                .unwrap_or_else(|e| e.into_inner());
            queue = guard;
        }
    }

    fn try_recv(&self) -> Result<Request, TryRecvError> {
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
            .ok_or(TryRecvError::Empty)
    }
}
