#[cfg(windows)]
mod win_imp {
//! HTTPS requests and WebSockets through Windows' own WinHTTP and certificate store.
//! The relay uses the system proxy and blocking threads. The public page reader is direct and async.
use std::{
    ffi::c_void,
    net::{IpAddr, SocketAddr},
    sync::{mpsc, Mutex},
};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::Networking::{WinHttp::*, WinSock::{AF_INET, AF_INET6, SOCKADDR_IN, SOCKADDR_IN6}},
};

/// An open WinHTTP handle, closed on drop.
struct Handle(*mut c_void);
// WinHTTP handles may be used from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { let _ = WinHttpCloseHandle(self.0); }
    }
}

fn handle(p: *mut c_void, what: &str) -> Result<Handle, String> {
    if p.is_null() { Err(format!("{what}: {}", windows::core::Error::from_thread())) } else { Ok(Handle(p)) }
}

fn open_request(method: &str, host: &str, path: &str, port: u16, flags: WINHTTP_OPEN_REQUEST_FLAGS,
                mode: u32) -> Result<(Handle, Handle, Handle), String> {
    unsafe {
        let session = handle(WinHttpOpen(w!("Progravity"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), mode), "open")?;
        // Resolve, connect, send, receive (ms). The WebSocket's own heartbeat covers idle time.
        WinHttpSetTimeouts(session.0, 15_000, 15_000, 30_000, 60_000).map_err(|e| format!("timeouts: {e}"))?;
        let conn = handle(WinHttpConnect(session.0, &HSTRING::from(host), port, 0), "connect")?;
        let req = handle(WinHttpOpenRequest(conn.0, &HSTRING::from(method), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(),
                                            std::ptr::null(), flags), "request")?;
        // All requests carry credentials intended for this one origin.
        WinHttpSetOption(Some(req.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&WINHTTP_DISABLE_REDIRECTS.to_ne_bytes()))
            .map_err(|e| format!("redirect policy: {e}"))?;
        Ok((session, conn, req))
    }
}

fn status(req: &Handle) -> Result<u16, String> {
    unsafe {
        let (mut status, mut size) = (0u32, 4u32);
        WinHttpQueryHeaders(req.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(),
                            Some((&mut status as *mut u32).cast()), &mut size, std::ptr::null_mut())
            .map_err(|e| format!("status: {e}"))?;
        Ok(status as u16)
    }
}

const READ_CHUNK: usize = 65_536;
type HttpEvents = tokio::sync::mpsc::UnboundedReceiver<Result<Vec<u8>, u32>>;

struct HttpIo {
    events: tokio::sync::mpsc::UnboundedSender<Result<Vec<u8>, u32>>,
    buffer: [u8; READ_CHUNK],
}

unsafe extern "system" fn http_event(_: *mut c_void, context: usize, status: u32, info: *mut c_void, len: u32) {
    if context == 0 { return; }
    let io = context as *mut HttpIo;
    let result = match status {
        WINHTTP_CALLBACK_STATUS_HANDLE_CLOSING => {
            // WinHTTP has finished with the buffer and guarantees this callback is last.
            drop(unsafe { Box::from_raw(io) });
            return;
        }
        WINHTTP_CALLBACK_STATUS_SENDREQUEST_COMPLETE | WINHTTP_CALLBACK_STATUS_HEADERS_AVAILABLE => Ok(Vec::new()),
        WINHTTP_CALLBACK_STATUS_READ_COMPLETE if len == 0 => Ok(Vec::new()),
        WINHTTP_CALLBACK_STATUS_READ_COMPLETE => Ok(unsafe { std::slice::from_raw_parts(info.cast(), len as usize) }.to_vec()),
        WINHTTP_CALLBACK_STATUS_REQUEST_ERROR => Err(unsafe { (*info.cast::<WINHTTP_ASYNC_RESULT>()).dwError }),
        _ => return,
    };
    // Waking the reader can cause it to close the handle immediately.
    let events = unsafe { (*io).events.clone() };
    let _ = events.send(result);
}

/// One pinned, unauthenticated request. Dropping it cancels any pending WinHTTP I/O.
pub struct HttpPage {
    req: Handle,
    _conn: Handle,
    _session: Handle,
    events: HttpEvents,
    buffer: usize,
}

impl HttpPage {
    fn start(host: &str, path: &str, addr: SocketAddr, secure: bool) -> Result<Self, String> {
        unsafe {
            let session = handle(WinHttpOpen(w!("WebPageReader/1.0"), WINHTTP_ACCESS_TYPE_NO_PROXY,
                PCWSTR::null(), PCWSTR::null(), WINHTTP_FLAG_ASYNC), "open web session")?;
            // A different WinHTTP session must never supply a pooled, unpinned connection.
            WinHttpSetOption(Some(session.0), WINHTTP_OPTION_DISABLE_GLOBAL_POOLING, Some(&1u32.to_ne_bytes()))
                .map_err(|e| format!("isolate web session: {e}"))?;
            let conn = handle(WinHttpConnect(session.0, &HSTRING::from(host), addr.port(), 0), "web connection")?;
            let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
            let req = handle(WinHttpOpenRequest(conn.0, w!("GET"), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(),
                std::ptr::null(), flags | WINHTTP_FLAG_ESCAPE_DISABLE), "web request")?;
            let disabled = WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES |
                WINHTTP_DISABLE_AUTHENTICATION | WINHTTP_DISABLE_KEEP_ALIVE;
            WinHttpSetOption(Some(req.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&disabled.to_ne_bytes()))
                .map_err(|e| format!("isolate web request: {e}"))?;
            if secure {
                WinHttpSetOption(Some(req.0), WINHTTP_OPTION_CLIENT_CERT_CONTEXT, None)
                    .map_err(|e| format!("disable client certificates: {e}"))?;
                // The 26100 SDK defines these flags; windows 0.62 does not expose them.
                const SERVER_CERT_CHAIN_BUILD_FLAGS: u32 = 148;
                const CACHE_ONLY_URL_RETRIEVAL: u32 = 4;
                const DISABLE_AIA: u32 = 8192;
                let flags = CACHE_ONLY_URL_RETRIEVAL | DISABLE_AIA;
                WinHttpSetOption(Some(req.0), SERVER_CERT_CHAIN_BUILD_FLAGS, Some(&flags.to_ne_bytes()))
                    .map_err(|e| format!("isolate certificate checks: {e}"))?;
            }
            // Pin DNS before sending. The original hostname still identifies the HTTP and TLS peer.
            let numeric = HSTRING::from(addr.ip().to_string());
            let bytes = std::slice::from_raw_parts(numeric.as_ptr().cast(), (numeric.len() + 1) * 2);
            WinHttpSetOption(Some(req.0), WINHTTP_OPTION_RESOLUTION_HOSTNAME, Some(bytes))
                .map_err(|e| format!("pin the web address: {e}"))?;
            let old = WinHttpSetStatusCallback(req.0, Some(http_event), WINHTTP_CALLBACK_STATUS_SENDREQUEST_COMPLETE |
                WINHTTP_CALLBACK_STATUS_HEADERS_AVAILABLE | WINHTTP_CALLBACK_STATUS_READ_COMPLETE |
                WINHTTP_CALLBACK_STATUS_REQUEST_ERROR | WINHTTP_CALLBACK_STATUS_HANDLE_CREATED |
                WINHTTP_CALLBACK_STATUS_HANDLE_CLOSING, 0);
            if old.is_some_and(|callback| callback as usize == usize::MAX) {
                return Err(format!("web callback: {}", windows::core::Error::from_thread()));
            }
            let (tx, events) = tokio::sync::mpsc::unbounded_channel();
            let io = Box::into_raw(Box::new(HttpIo { events: tx, buffer: [0; READ_CHUNK] }));
            let context = io as usize;
            if let Err(e) = WinHttpSetOption(Some(req.0), WINHTTP_OPTION_CONTEXT_VALUE, Some(&context.to_ne_bytes())) {
                drop(Box::from_raw(io));
                return Err(format!("web callback context: {e}"));
            }
            let buffer = std::ptr::addr_of_mut!((*io).buffer) as usize;
            // Markdown first where a site offers it (as Claude Code's WebFetch asks), then HTML.
            let headers = w!("Accept-Encoding: identity\r\nAccept: text/markdown, text/html;q=0.9, text/plain;q=0.8, application/pdf;q=0.7, */*;q=0.5\r\n");
            WinHttpSendRequest(req.0, Some(headers.as_wide()), None, 0, 0, context)
                .map_err(|e| format!("send web request: {e}"))?;
            Ok(Self { req, _conn: conn, _session: session, events, buffer })
        }
    }

    pub async fn open(host: &str, path: &str, addr: SocketAddr, secure: bool) -> Result<Self, String> {
        let mut page = Self::start(host, path, addr, secure)?;
        page.completed().await?;
        unsafe { WinHttpReceiveResponse(page.req.0, std::ptr::null_mut()) }.map_err(|e| format!("web response: {e}"))?;
        page.completed().await?;
        if page.peer()? != addr {
            return Err("The web connection did not use the checked IP address.".into());
        }
        Ok(page)
    }

    async fn completed(&mut self) -> Result<Vec<u8>, String> {
        self.events.recv().await.ok_or("The web request closed early.")?
            .map_err(|e| format!("Web request failed: {}", io_error(e)))
    }

    fn peer(&self) -> Result<SocketAddr, String> {
        let mut len = std::mem::size_of::<WINHTTP_CONNECTION_INFO>() as u32;
        let mut info = WINHTTP_CONNECTION_INFO { cbSize: len, ..Default::default() };
        unsafe {
            WinHttpQueryOption(self.req.0, WINHTTP_OPTION_CONNECTION_INFO, Some(std::ptr::from_mut(&mut info).cast()), &mut len)
                .map_err(|e| format!("verify the web peer: {e}"))?;
            let addr = std::ptr::from_ref(&info.RemoteAddress);
            let (ip, port) = match info.RemoteAddress.ss_family {
                AF_INET => {
                    let v4 = &*addr.cast::<SOCKADDR_IN>();
                    (IpAddr::from(v4.sin_addr.S_un.S_addr.to_ne_bytes()), v4.sin_port)
                }
                AF_INET6 => {
                    let v6 = &*addr.cast::<SOCKADDR_IN6>();
                    (IpAddr::from(v6.sin6_addr.u.Byte).to_canonical(), v6.sin6_port)
                }
                _ => return Err("The web peer has an unknown address family.".into()),
            };
            Ok((ip, u16::from_be(port)).into())
        }
    }

    pub fn status(&self) -> Result<u16, String> {
        status(&self.req)
    }

    pub fn header(&self, name: &str) -> Result<Option<String>, String> {
        response_header(&self.req, name)
    }

    pub async fn body(&mut self, limit: usize) -> Result<Vec<u8>, String> {
        let mut body = Vec::new();
        loop {
            unsafe { WinHttpReadData(self.req.0, self.buffer as *mut c_void, READ_CHUNK as u32, std::ptr::null_mut()) }
                .map_err(|e| format!("read web response: {e}"))?;
            let chunk = self.completed().await?;
            if chunk.is_empty() { return Ok(body); }
            if body.len() + chunk.len() > limit {
                body.extend_from_slice(&chunk[..limit - body.len()]);
                return Ok(body);
            }
            body.extend_from_slice(&chunk);
        }
    }
}

fn response_header(req: &Handle, name: &str) -> Result<Option<String>, String> {
    let name = HSTRING::from(name);
    let mut len = 0;
    let error = unsafe { WinHttpQueryHeaders(req.0, WINHTTP_QUERY_CUSTOM, &name, None, &mut len, std::ptr::null_mut()) }.err();
    if error.is_some_and(|e| e.code() == windows::core::HRESULT::from_win32(ERROR_WINHTTP_HEADER_NOT_FOUND)) {
        return Ok(None);
    }
    if len == 0 || len > 64 * 1024 {
        return Err("Invalid web response headers.".into());
    }
    let mut value = vec![0u16; len.div_ceil(2) as usize];
    unsafe { WinHttpQueryHeaders(req.0, WINHTTP_QUERY_CUSTOM, &name,
        Some(value.as_mut_ptr().cast()), &mut len, std::ptr::null_mut()) }.map_err(|e| format!("web response header: {e}"))?;
    String::from_utf16(&value[..(len / 2) as usize]).map(Some).map_err(|_| "Invalid web response header.".into())
}

/// One HTTPS request. Returns the status and the body.
pub fn request(method: &str, host: &str, path: &str, headers: &str, body: &[u8]) -> Result<(u16, Vec<u8>), String> {
    let (_session, _conn, req) = open_request(method, host, path, 443, WINHTTP_FLAG_SECURE, 0)?;
    let len = u32::try_from(body.len()).map_err(|_| "body too large")?;
    unsafe {
        let h = zeroize::Zeroizing::new(headers.encode_utf16().collect::<Vec<_>>());
        WinHttpSendRequest(req.0, (!h.is_empty()).then_some(&h[..]), Some(body.as_ptr().cast()), len, len, 0)
            .map_err(|e| format!("could not reach {host}: {e}"))?;
    }
    unsafe {
        WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(|e| format!("no answer from {host}: {e}"))?;
    }
    let status = status(&req)?;
    let mut out = Vec::new();
    loop {
        let mut n = 0u32;
        unsafe { WinHttpQueryDataAvailable(req.0, &mut n) }.map_err(|e| format!("reading the answer: {e}"))?;
        if n == 0 { return Ok((status, out)); }
        let start = out.len();
        if start + n as usize > 4 << 20 { return Err("Cloudflare response too large".into()); }
        out.resize(start + n as usize, 0);
        let mut read = 0u32;
        unsafe { WinHttpReadData(req.0, out[start..].as_mut_ptr().cast(), n, &mut read) }.map_err(|e| format!("reading the answer: {e}"))?;
        out.truncate(start + read as usize);
    }
}

type ReadResult = Result<WINHTTP_WEB_SOCKET_STATUS, u32>;

struct Events {
    read: mpsc::Sender<ReadResult>,
    write: mpsc::Sender<Result<(), u32>>,
    websocket: bool,
}

impl Events {
    fn new(websocket: bool) -> (Box<Self>, mpsc::Receiver<ReadResult>, mpsc::Receiver<Result<(), u32>>) {
        let (read, receive) = mpsc::channel();
        let (write, sent) = mpsc::channel();
        (Box::new(Self { read, write, websocket }), receive, sent)
    }
}

unsafe extern "system" fn completed(_: *mut c_void, context: usize, status: u32, info: *mut c_void, _: u32) {
    if context == 0 { return; }
    let ptr = context as *mut Events;
    if status == WINHTTP_CALLBACK_STATUS_HANDLE_CLOSING {
        // WinHTTP makes this the last callback. Dropping the senders also wakes canceled I/O.
        drop(unsafe { Box::from_raw(ptr) });
        return;
    }
    let events = unsafe { &*ptr };
    match status {
        WINHTTP_CALLBACK_STATUS_SENDREQUEST_COMPLETE | WINHTTP_CALLBACK_STATUS_HEADERS_AVAILABLE |
        WINHTTP_CALLBACK_STATUS_WRITE_COMPLETE => { let _ = events.write.send(Ok(())); }
        WINHTTP_CALLBACK_STATUS_READ_COMPLETE => {
            let _ = events.read.send(Ok(unsafe { *info.cast::<WINHTTP_WEB_SOCKET_STATUS>() }));
        }
        WINHTTP_CALLBACK_STATUS_REQUEST_ERROR => {
            let error = unsafe { (*info.cast::<WINHTTP_ASYNC_RESULT>()).dwError };
            if events.websocket && unsafe { (*info.cast::<WINHTTP_WEB_SOCKET_ASYNC_RESULT>()).Operation } == WINHTTP_WEB_SOCKET_RECEIVE_OPERATION {
                let _ = events.read.send(Err(error));
            } else {
                let _ = events.write.send(Err(error));
            }
        }
        _ => {}
    }
}

fn io_error(error: u32) -> String {
    windows::core::Error::from_hresult(windows::core::HRESULT::from_win32(error)).to_string()
}

fn wait_write(write: &mpsc::Receiver<Result<(), u32>>) -> Result<(), String> {
    write.recv().map_err(|_| "socket closed".to_string())?.map_err(io_error)
}

fn handshake_error(code: u32) -> String {
    match code {
        ERROR_WINHTTP_TIMEOUT => "timeout",
        ERROR_WINHTTP_NAME_NOT_RESOLVED => "dns",
        ERROR_WINHTTP_CANNOT_CONNECT => "unreachable",
        ERROR_WINHTTP_CONNECTION_ERROR => "disconnected",
        ERROR_WINHTTP_SECURE_FAILURE => "tls",
        _ => "unavailable",
    }.into()
}

fn upgrade_error(error: windows::core::Error) -> String {
    let code = error.code().0 as u32 & 0xffff;
    if error.code() == windows::core::HRESULT::from_win32(code) {
        handshake_error(code)
    } else {
        "unavailable".into()
    }
}

fn wait_upgrade(ready: &mpsc::Receiver<Result<(), u32>>) -> Result<(), String> {
    ready.recv().map_err(|_| "socket closed".to_string())?.map_err(handshake_error)
}

#[test]
fn upgrade_preserves_network_failure_categories() {
    let (tx, rx) = mpsc::channel();
    for (code, expected) in [(12002, "timeout"), (12007, "dns"), (12029, "unreachable"),
                             (12030, "disconnected"), (12175, "tls"), (999, "unavailable")] {
        tx.send(Err(code)).unwrap();
        assert_eq!(wait_upgrade(&rx).unwrap_err(), expected);
        let immediate = windows::core::Error::from_hresult(windows::core::HRESULT::from_win32(code));
        assert_eq!(upgrade_error(immediate), expected);
    }
}

/// A client WebSocket for text messages. One `recv` and one `send` may run at the same time.
pub struct WebSocket {
    pub relay_version: Option<String>,
    ws: Mutex<Option<Handle>>,
    _conn: Handle,
    _session: Handle,
    read: Mutex<(mpsc::Receiver<ReadResult>, Vec<u8>)>,
    write: Mutex<mpsc::Receiver<Result<(), u32>>>,
    /// Why `recv` last gave up, as a fixed word for the log.
    ended: Mutex<&'static str>,
}

/// A WebSocket close code as a fixed word (RFC 6455, 7.4.1).
fn close_kind(code: u16) -> &'static str {
    match code {
        1000 => "closed_normal",
        1001 => "closed_going_away",
        1006 => "closed_abnormal",
        1011 => "closed_server_error",
        1012 => "closed_restart",
        1013 => "closed_try_later",
        _ => "closed_other",
    }
}

impl WebSocket {
    /// Open `wss://host/path`. Err carries the HTTP status when the server refused the upgrade.
    pub fn connect(host: &str, path: &str, headers: &str) -> Result<WebSocket, String> {
        #[cfg(test)]
        if let Some(port) = host.strip_prefix("127.0.0.1:").and_then(|p| p.parse::<u16>().ok()) {
            let handles = open_request("GET", "127.0.0.1", path, port, WINHTTP_OPEN_REQUEST_FLAGS(0), WINHTTP_FLAG_ASYNC)?;
            return Self::upgrade(handles, headers);
        }
        let handles = open_request("GET", host, path, 443, WINHTTP_FLAG_SECURE, WINHTTP_FLAG_ASYNC)?;
        Self::upgrade(handles, headers)
    }

    fn upgrade((session, conn, req): (Handle, Handle, Handle), headers: &str) -> Result<WebSocket, String> {
        use zeroize::Zeroize;
        let mut h: Vec<u16> = headers.encode_utf16().collect();
        unsafe {
            WinHttpSetOption(Some(req.0), WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET, None).map_err(|e| format!("upgrade: {e}"))?;
            let old = WinHttpSetStatusCallback(req.0, Some(completed),
                WINHTTP_CALLBACK_STATUS_SENDREQUEST_COMPLETE | WINHTTP_CALLBACK_STATUS_HEADERS_AVAILABLE |
                WINHTTP_CALLBACK_STATUS_READ_COMPLETE | WINHTTP_CALLBACK_STATUS_WRITE_COMPLETE |
                WINHTTP_CALLBACK_STATUS_REQUEST_ERROR | WINHTTP_CALLBACK_STATUS_HANDLE_CLOSING, 0);
            if old.is_some_and(|callback| callback as usize == usize::MAX) {
                h.zeroize();
                return Err(format!("callback: {}", windows::core::Error::from_thread()));
            }
            let (events, _, ready) = Events::new(false);
            let context = Box::into_raw(events);
            let option = WinHttpSetOption(Some(req.0), WINHTTP_OPTION_CONTEXT_VALUE, Some(&(context as usize).to_ne_bytes()));
            if let Err(e) = option {
                drop(Box::from_raw(context));
                h.zeroize();
                return Err(format!("callback context: {e}"));
            }
            let sent = WinHttpSendRequest(req.0, (!h.is_empty()).then_some(&h[..]), None, 0, 0, context as usize);
            h.zeroize();
            sent.map_err(upgrade_error)?;
            wait_upgrade(&ready)?;
            WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(upgrade_error)?;
            wait_upgrade(&ready)?;
            let status = status(&req)?;
            if status != 101 { return Err(format!("the relay answered {status}")); }
            let relay_version = response_header(&req, "X-Progravity-Relay-Version")?;

            // The upgraded handle inherits the callback, with its own context.
            let (events, read, write) = Events::new(true);
            let context = Box::into_raw(events);
            let ws = handle(WinHttpWebSocketCompleteUpgrade(req.0, Some(context as usize)), "upgrade");
            if ws.is_err() { drop(Box::from_raw(context)); }
            Ok(WebSocket { relay_version, ws: Mutex::new(Some(ws?)), _conn: conn, _session: session, read: Mutex::new((read, vec![0u8; 64 << 10])), write: Mutex::new(write), ended: Mutex::new("unknown") })
        }
    }

    pub fn send(&self, text: &str) -> Result<(), String> {
        let write = self.write.lock().unwrap(); // One pending send at a time.
        let e = {
            let ws = self.ws.lock().unwrap();
            let ws = ws.as_ref().ok_or("socket closed")?;
            unsafe { WinHttpWebSocketSend(ws.0, WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE, Some(text.as_bytes())) }
        };
        // Keep the buffer alive until WinHTTP reports completion or destroys the handle.
        if e == 0 { wait_write(&write) } else { Err(format!("send: {}", io_error(e))) }
    }

    /// The next text message; None when the connection closed or was aborted (`ended` says which).
    pub fn recv(&self) -> Option<String> {
        let result = self.receive();
        if let Err(why) = &result { *self.ended.lock().unwrap() = why; }
        result.ok()
    }

    /// Why the last `recv` gave none.
    pub fn ended(&self) -> &'static str { *self.ended.lock().unwrap() }

    fn receive(&self) -> Result<String, &'static str> {
        let mut msg = Vec::new();
        let mut read_guard = self.read.lock().unwrap();
        let (read, buf) = &mut *read_guard;
        loop {
            let e = {
                let ws = self.ws.lock().unwrap();
                let ws = ws.as_ref().ok_or("shut_down")?;
                unsafe { WinHttpWebSocketReceive(ws.0, buf.as_mut_ptr().cast(), buf.len() as u32, std::ptr::null_mut(), std::ptr::null_mut()) }
            };
            if e != 0 { return Err("receive_refused"); }
            let result = read.recv().map_err(|_| "shut_down")?.map_err(|_| "connection_lost")?;
            let n = result.dwBytesTransferred as usize;
            if n > buf.len() || msg.len() + n > 13 << 20 { return Err("too_large"); }
            match result.eBufferType {
                WINHTTP_WEB_SOCKET_UTF8_FRAGMENT_BUFFER_TYPE => msg.extend_from_slice(&buf[..n]),
                WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE => {
                    msg.extend_from_slice(&buf[..n]);
                    return String::from_utf8(msg).map_err(|_| "bad_text");
                }
                WINHTTP_WEB_SOCKET_CLOSE_BUFFER_TYPE => {
                    let ws = self.ws.lock().unwrap();
                    let ws = ws.as_ref().ok_or("shut_down")?;
                    // RFC 6455 close reason is at most 123 bytes; passing 0 causes ERROR_INSUFFICIENT_BUFFER (122).
                    let (mut code, mut reason, mut used) = (0u16, [0u8; 123], 0u32);
                    let e = unsafe {
                        WinHttpWebSocketQueryCloseStatus(ws.0, &mut code, Some(reason.as_mut_ptr().cast()), reason.len() as u32, &mut used)
                    };
                    return Err(if e == 0 { close_kind(code) } else { "closed_unknown" });
                }
                _ => return Err("binary"),
            }
        }
    }

    /// Close after any API call returns, canceling pending asynchronous I/O.
    pub fn shutdown(&self) {
        drop(self.ws.lock().unwrap().take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use std::{io::{BufRead, BufReader, Read, Write}, net::TcpListener, sync::Arc, time::{Duration, Instant}};

    #[link(name = "crypt32")]
    extern "system" {
        fn CryptHashCertificate(provider: usize, algorithm: u32, flags: u32, data: *const u8,
            len: u32, hash: *mut u8, hash_len: *mut u32) -> i32;
    }

    #[tokio::test]
    async fn page_uses_pinned_ip_and_keeps_the_original_http_host() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let fixture = async {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut headers = Vec::new();
            while !headers.ends_with(b"\r\n\r\n") {
                headers.push(socket.read_u8().await.unwrap());
                assert!(headers.len() < 8192);
            }
            let request = String::from_utf8(headers).unwrap().to_ascii_lowercase();
            assert!(request.starts_with("get /path?name=a%20b http/1.1\r\n"), "{request}");
            assert!(request.contains(&format!("\r\nhost: pinned.test.invalid:{}\r\n", addr.port())), "{request}");
            assert!(!request.contains("\r\ncookie:") && !request.contains("\r\nauthorization:"));
            socket.write_all(b"HTTP/1.1 302 Found\r\nLocation: /next\r\nContent-Length: 4\r\n\r\nbody").await.unwrap();
        };
        let client = async {
            let mut page = HttpPage::open("pinned.test.invalid", "/path?name=a%20b", addr, false).await.unwrap();
            assert_eq!(page.status().unwrap(), 302);
            assert_eq!(page.header("Location").unwrap().as_deref(), Some("/next"));
            assert_eq!(page.header("Content-Type").unwrap(), None);
            assert_eq!(page.body(4).await.unwrap(), b"body");
        };
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(fixture, client) }).await.unwrap();
    }

    #[test]
    fn closing_cancels_a_receive_even_when_the_peer_stays_silent() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (finish, held) = mpsc::channel();
        let peer = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let request: Vec<_> = BufReader::new(&socket).lines().map(Result::unwrap).take_while(|l| !l.is_empty()).collect();
            let key = request.iter().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key")).map(|(_, v)| v.trim())).unwrap();
            let input = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
            let mut hash = [0; 20];
            let mut len = hash.len() as u32;
            assert_ne!(unsafe { CryptHashCertificate(0, 0x8004, 0, input.as_ptr(), input.len() as u32, hash.as_mut_ptr(), &mut len) }, 0);
            let accept = base64::engine::general_purpose::STANDARD.encode(hash);
            write!(socket, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\nX-Progravity-Relay-Version: 1\r\n\r\n").unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut frame = [0; 10]; // Two header bytes, a mask and four data bytes.
            socket.read_exact(&mut frame).unwrap();
            assert_eq!(&frame[..2], &[0x81, 0x84]);
            for i in 0..4 { frame[6 + i] ^= frame[2 + i]; }
            assert_eq!(&frame[6..], b"ping");
            socket.write_all(b"\x81\x04pong").unwrap();
            held.recv_timeout(Duration::from_secs(20)).ok();
        });
        let handles = open_request("GET", "127.0.0.1", "/", port, WINHTTP_OPEN_REQUEST_FLAGS(0), WINHTTP_FLAG_ASYNC).unwrap();
        let ws = Arc::new(WebSocket::upgrade(handles, "").unwrap());
        assert_eq!(ws.relay_version.as_deref(), Some("1"));
        ws.send("ping").unwrap();
        assert_eq!(ws.recv().as_deref(), Some("pong"));
        let (done, read) = mpsc::channel();
        let w = ws.clone();
        let reader = std::thread::spawn(move || { done.send(w.recv()).ok(); });
        let started = Instant::now();
        while ws.read.try_lock().is_ok() && started.elapsed() < Duration::from_secs(2) {
            std::thread::yield_now();
        }
        assert!(ws.read.try_lock().is_err());
        assert_eq!(read.recv_timeout(Duration::from_millis(50)), Err(mpsc::RecvTimeoutError::Timeout));
        ws.shutdown();
        let result = read.recv_timeout(Duration::from_secs(2));
        finish.send(()).ok();
        peer.join().unwrap();
        assert_eq!(result, Ok(None));
        reader.join().unwrap();
        assert_eq!(ws.read.lock().unwrap().0.recv_timeout(Duration::from_secs(2)), Err(mpsc::RecvTimeoutError::Disconnected));
    }
}

}
#[cfg(windows)]
pub use win_imp::*;

#[cfg(not(windows))]
mod unix_imp {
    use futures_util::{SinkExt, StreamExt};
    use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};
    use tokio::sync::mpsc;
    use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};

    pub struct HttpPage {
        response: Option<reqwest::Response>,
        status: u16,
        headers: HeaderMap,
    }

    impl HttpPage {
        pub async fn open(
            host: &str,
            path: &str,
            addr: SocketAddr,
            secure: bool,
        ) -> Result<Self, String> {
            let scheme = if secure { "https" } else { "http" };
            let default_port = if secure { 443 } else { 80 };
            let authority = if addr.port() == default_port {
                host.to_string()
            } else {
                format!("{host}:{}", addr.port())
            };
            let url = format!("{scheme}://{authority}{path}");
            let client = reqwest::Client::builder()
                .no_proxy()
                .resolve(host, addr)
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .map_err(|e| e.to_string())?;
            let response = client.get(&url)
                .header("Accept", "text/markdown, text/html;q=0.9, text/plain;q=0.8, application/pdf;q=0.7, */*;q=0.5")
                .header("Accept-Encoding", "identity")
                .send().await.map_err(|e| e.to_string())?;
            let status = response.status().as_u16();
            let headers = response.headers().clone();
            Ok(Self {
                response: Some(response),
                status,
                headers,
            })
        }

        pub fn status(&self) -> Result<u16, String> {
            Ok(self.status)
        }

        pub fn header(&self, name: &str) -> Result<Option<String>, String> {
            Ok(self
                .headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string))
        }

        pub async fn body(&mut self, limit: usize) -> Result<Vec<u8>, String> {
            let mut resp = self.response.take().ok_or("response already read")?;
            let mut out = Vec::new();
            while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
                if out.len() + chunk.len() > limit {
                    out.extend_from_slice(&chunk[..limit - out.len()]);
                    break;
                }
                out.extend_from_slice(&chunk);
            }
            Ok(out)
        }
    }

    fn parse_headers(raw: &str) -> Result<HeaderMap, String> {
        let mut map = HeaderMap::new();
        for line in raw.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if let Some((k, v)) = line.split_once(':') {
                let name = HeaderName::from_bytes(k.trim().as_bytes()).map_err(|e| e.to_string())?;
                let val = HeaderValue::from_str(v.trim()).map_err(|e| e.to_string())?;
                map.append(name, val);
            }
        }
        Ok(map)
    }

    pub fn request(
        method: &str,
        host: &str,
        path: &str,
        headers: &str,
        body: &[u8],
    ) -> Result<(u16, Vec<u8>), String> {
        let url = format!("https://{host}{path}");
        let hdrs = parse_headers(headers)?;
        let method = reqwest::Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?;
        let body = body.to_vec();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        rt.block_on(async move {
            let client = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(60))
                // Split across the host's addresses, so one unreachable address is skipped (update.rs).
                .connect_timeout(std::time::Duration::from_secs(10))
                .build()
                .map_err(|e| e.to_string())?;
            let mut resp = client
                .request(method, &url)
                .headers(hdrs)
                .body(body)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let status = resp.status().as_u16();
            const MAX_BODY: usize = 64 * 1024 * 1024;
            let mut bytes = Vec::new();
            while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
                if bytes.len() + chunk.len() > MAX_BODY {
                    return Err("Response exceeded size limit.".into());
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok((status, bytes))
        })
    }

    pub struct WebSocket {
        pub relay_version: Option<String>,
        tx: mpsc::UnboundedSender<String>,
        rx: Arc<Mutex<mpsc::UnboundedReceiver<String>>>,
        /// Wakes the connection's thread to close it, also while it waits for the peer (as
        /// WinHTTP's shutdown cancels a pending receive): `relay::serve` joins its reader on it.
        closed: Arc<tokio::sync::Notify>,
    }

    impl WebSocket {
        pub fn connect(host: &str, path: &str, headers: &str) -> Result<WebSocket, String> {
            let url = format!("wss://{host}{path}");
            // Tests only: the fake relay in `relay.rs` listens on loopback without TLS.
            #[cfg(test)]
            let url = if host.starts_with("127.0.0.1:") { format!("ws://{host}{path}") } else { url };
            let mut req = url.into_client_request().map_err(|e| e.to_string())?;
            for (k, v) in parse_headers(headers)? {
                if let Some(name) = k {
                    req.headers_mut().append(name, v);
                }
            }
            let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
            let (in_tx, in_rx) = mpsc::unbounded_channel::<String>();
            let closed = Arc::new(tokio::sync::Notify::new());
            let closed_bg = closed.clone();

            let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<Option<String>, String>>();
            std::thread::spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    let _ = ready_tx.send(Err("could not start websocket runtime".into()));
                    return;
                };
                rt.block_on(async move {
                    let conn = tokio_tungstenite::connect_async(req).await;
                    let (ws, _resp) = match conn {
                        Ok((ws, resp)) => {
                            let ver = resp.headers().get("x-progravity-relay-version").and_then(|v| v.to_str().ok()).map(str::to_string);
                            let _ = ready_tx.send(Ok(ver));
                            (ws, resp)
                        }
                        // The same words as WinHTTP's refusal, which `relay::connect_error` reads.
                        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
                            let _ = ready_tx.send(Err(format!("the relay answered {}", resp.status().as_u16())));
                            return;
                        }
                        Err(e) => {
                            let _ = ready_tx.send(Err(e.to_string()));
                            return;
                        }
                    };
                    let (mut write, mut read) = ws.split();
                    loop {
                        tokio::select! {
                            _ = closed_bg.notified() => {
                                let _ = write.close().await;
                                break;
                            }
                            Some(text) = out_rx.recv() => {
                                if write.send(Message::Text(text.into())).await.is_err() {
                                    break;
                                }
                            }
                            msg = read.next() => {
                                match msg {
                                    Some(Ok(Message::Text(t))) => {
                                        if in_tx.send(t.to_string()).is_err() { break; }
                                    }
                                    Some(Ok(Message::Ping(p))) => {
                                        let _ = write.send(Message::Pong(p)).await;
                                    }
                                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                                    _ => {}
                                }
                            }
                        }
                    }
                });
            });
            let relay_version = ready_rx
                .recv()
                .map_err(|_| "websocket thread exited".to_string())??;
            Ok(WebSocket {
                relay_version,
                tx: out_tx,
                rx: Arc::new(Mutex::new(in_rx)),
                closed,
            })
        }

        pub fn send(&self, text: &str) -> Result<(), String> {
            self.tx.send(text.to_string()).map_err(|_| "websocket closed".into())
        }

        pub fn recv(&self) -> Option<String> {
            self.rx.lock().unwrap().blocking_recv()
        }

        pub fn ended(&self) -> &'static str { "closed" }

        pub fn shutdown(&self) {
            // `notify_one` keeps the wake-up if the thread is not waiting yet.
            self.closed.notify_one();
        }
    }
}

#[cfg(not(windows))]
pub use unix_imp::{request, HttpPage, WebSocket};
