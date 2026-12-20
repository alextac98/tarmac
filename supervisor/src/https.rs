// SPDX-License-Identifier: GPL-3.0-or-later
//! AP-only TLS termination. One bounded HTTP/1 request per connection. The
//! settings process never receives owner credentials or an update capability.
mod trust;
use crate::{
    controller::{Action, Controller, Network, nonce},
    store::{Result, atomic, limited},
    update::AppAction,
};
use openssl::{
    asn1::{Asn1Integer, Asn1Time},
    bn::{BigNum, MsbOption},
    ec::{EcGroup, EcKey},
    hash::MessageDigest,
    nid::Nid,
    pkey::PKey,
    ssl::{SslAcceptor, SslMethod, SslVersion},
    x509::{X509, X509NameBuilder, extension::SubjectAlternativeName},
};
use serde::Deserialize;
use std::{
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, TcpListener, TcpStream},
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use trust::{RECOVERY_SECONDS, Session, TRUST_SECONDS};

const IP: &str = "172.31.0.2";
const HOSTNAME: &str = "tarmac.local";
const LOGIN: &str = include_str!("../assets/login.html");
const MAINTENANCE: &str = include_str!("../assets/maintenance.html");
const HEADER_LIMIT: usize = 8192;
const BODY_LIMIT: usize = 128 * 1024;

// Bound the TLS handshake and request together. An idle timeout alone
// restarts on each byte, so a slow client could occupy a worker indefinitely.
struct Incoming {
    socket: TcpStream,
    deadline: Instant,
}

impl Read for Incoming {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.socket
            .set_read_timeout(Some(left.min(Duration::from_secs(6))))?;
        self.socket.read(buf)
    }
}

impl Write for Incoming {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.socket.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.socket.flush()
    }
}

fn certificate(path: &Path) -> std::result::Result<SslAcceptor, Box<dyn std::error::Error>> {
    if !path.try_exists()? {
        let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1)?;
        let key = PKey::from_ec_key(EcKey::generate(&group)?)?;
        let mut name = X509NameBuilder::new()?;
        name.append_entry_by_nid(Nid::COMMONNAME, "Tarmac")?;
        let name = name.build();
        let mut cert = X509::builder()?;
        let mut serial = BigNum::new()?;
        serial.rand(128, MsbOption::ONE, false)?;
        let serial = Asn1Integer::from_bn(&serial)?;
        cert.set_version(2)?;
        cert.set_serial_number(&serial)?;
        cert.set_subject_name(&name)?;
        cert.set_issuer_name(&name)?;
        cert.set_pubkey(&key)?;
        // No battery-backed clock on the target. The phone checks these dates.
        let start = Asn1Time::from_unix(1_735_689_600)?;
        let end = Asn1Time::from_unix(2_208_988_800)?;
        cert.set_not_before(&start)?;
        cert.set_not_after(&end)?;
        let san = SubjectAlternativeName::new()
            .ip(IP)
            .dns(HOSTNAME)
            .build(&cert.x509v3_context(None, None))?;
        cert.append_extension(san)?;
        cert.sign(&key, MessageDigest::sha256())?;
        let mut pem = cert.build().to_pem()?;
        pem.extend(key.private_key_to_pem_pkcs8()?);
        atomic(path, &pem)?;
    }
    let pem = limited(path, 16384)?;
    let mut tls = SslAcceptor::mozilla_intermediate_v5(SslMethod::tls_server())?;
    tls.set_min_proto_version(Some(SslVersion::TLS1_2))?;
    let certificate = X509::from_pem(&pem)?;
    tls.set_certificate(&certificate)?;
    let key = PKey::private_key_from_pem(&pem)?;
    tls.set_private_key(&key)?;
    tls.check_private_key()?;
    Ok(tls.build())
}

struct Request {
    method: String,
    target: String,
    session: Option<String>,
    body: Vec<u8>,
}

// The two URLs are separate browser origins, even on the same interface.
fn owner_host(authority: &str) -> Option<&'static str> {
    let host = authority.strip_suffix(":443").unwrap_or(authority);
    [IP, HOSTNAME]
        .into_iter()
        .find(|name| host.eq_ignore_ascii_case(name))
}

fn request(stream: &mut impl Read) -> Result<Request> {
    let mut data = [0; HEADER_LIMIT];
    let mut used = 0;
    while !data[..used].windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut data[used..]).map_err(|_| "Read error.")?;
        if n == 0 {
            return Err("Missing or oversized header.".into());
        }
        used += n;
    }
    let mut headers = [httparse::EMPTY_HEADER; 48];
    let mut r = httparse::Request::new(&mut headers);
    let httparse::Status::Complete(end) =
        r.parse(&data[..used]).map_err(|_| "Bad HTTP request.")?
    else {
        return Err("Incomplete header.".into());
    };
    let method = r.method.take().unwrap_or("");
    let target = r.path.take().unwrap_or("");
    if !matches!(method, "GET" | "POST" | "PUT" | "DELETE")
        || !target.starts_with('/')
        || target.starts_with("//")
        || !target.bytes().all(|b| b.is_ascii_graphic() && b != b'\\')
    {
        return Err("Invalid target.".into());
    }
    let header = |name: &str| -> Result<Option<&str>> {
        let mut values = r
            .headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case(name));
        let val = values
            .next()
            .map(|h| std::str::from_utf8(h.value))
            .transpose()
            .map_err(|_| "Bad header.")?;
        if values.next().is_some() {
            return Err("Duplicate header.".into());
        }
        Ok(val)
    };
    let host = header("host")?
        .and_then(owner_host)
        .ok_or("Invalid host.")?;
    if header("transfer-encoding")?.is_some()
        || method != "GET"
            && header("origin")?
                .and_then(|o| o.strip_prefix("https://"))
                .and_then(owner_host)
                != Some(host)
    {
        return Err("Invalid host or origin.".into());
    }
    let size = header("content-length")?
        .unwrap_or("0")
        .parse::<usize>()
        .map_err(|_| "Missing length.")?;
    if size > BODY_LIMIT || (method == "GET" && size > 0) || used - end > size {
        return Err("Invalid request size.".into());
    }
    let session = header("cookie")?
        .and_then(|v| {
            v.split(';')
                .find_map(|s| s.trim().strip_prefix("__Host-tarmac="))
        })
        .map(str::to_string);
    let mut body = vec![0; size];
    body[..used - end].copy_from_slice(&data[end..used]);
    stream
        .read_exact(&mut body[used - end..])
        .map_err(|_| "Incomplete body.")?;
    Ok(Request {
        method: method.into(),
        target: target.into(),
        session,
        body,
    })
}

struct Reply {
    status: u16,
    mime: String,
    body: Vec<u8>,
    session: Option<(String, u32)>,
}
impl Reply {
    fn new(status: u16, mime: &str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            mime: mime.into(),
            body: body.into(),
            session: None,
        }
    }
    fn text(status: u16, msg: &str) -> Self {
        Self::new(status, "text/plain; charset=utf-8", msg)
    }
    fn html(msg: &str) -> Self {
        Self::new(200, "text/html; charset=utf-8", msg)
    }
    fn send(self, stream: &mut impl Write) -> std::io::Result<()> {
        write!(
            stream,
            "HTTP/1.1 {} Response\r\nContent-Length: {}\r\nContent-Type: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: same-origin\r\nContent-Security-Policy: default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'\r\nConnection: close\r\n",
            self.status,
            self.body.len(),
            self.mime
        )?;
        if let Some((token, age)) = self.session {
            write!(
                stream,
                "Set-Cookie: __Host-tarmac={token}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age={age}\r\n"
            )?;
        }
        stream.write_all(b"\r\n")?;
        stream.write_all(&self.body)?;
        stream.flush()
    }
}

// Rebuild both messages. Never forward browser headers to the loopback process,
// nor let that process grant a cookie or set cross-origin access.
fn settings(req: &Request) -> Option<Reply> {
    let timeout = Duration::from_secs(12);
    let mut s =
        TcpStream::connect_timeout(&"127.0.0.1:80".parse().unwrap(), Duration::from_secs(1))
            .ok()?;
    s.set_read_timeout(Some(timeout)).ok()?;
    s.set_write_timeout(Some(timeout)).ok()?;
    write!(
        s,
        "{} {} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        req.method,
        req.target,
        req.body.len()
    )
    .ok()?;
    s.write_all(&req.body).ok()?;
    let mut data = Vec::new();
    s.take(4 * 1024 * 1024 + HEADER_LIMIT as u64)
        .read_to_end(&mut data)
        .ok()?;
    let mut h = [httparse::EMPTY_HEADER; 32];
    let mut res = httparse::Response::new(&mut h);
    let end = match res.parse(&data).ok()? {
        httparse::Status::Complete(n) => n,
        _ => return None,
    };
    let value = |name: &str| {
        res.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .and_then(|h| std::str::from_utf8(h.value).ok())
    };
    if value("content-length")?.parse::<usize>().ok()? != data.len() - end {
        return None;
    }
    Some(Reply::new(
        res.code?,
        value("content-type")?,
        data[end..].to_vec(),
    ))
}

// Everything else, including new settings routes, requires a trusted browser.
// Never forward a query string to a different handler than the one checked here.
fn everyday(method: &str, target: &str) -> bool {
    let path = target.split_once('?').map_or(target, |(path, _)| path);
    matches!(
        (method, path),
        (
            "GET",
            "/" | "/api/display" | "/api/media" | "/api/calibration"
        ) | ("GET" | "PUT", "/name" | "/options" | "/logo.png")
            | ("PUT", "/dashboard-solar")
            | ("POST", "/api/projection" | "/reset")
    )
}

struct Owner {
    code: Vec<u8>,
    session: Mutex<Session>,
    controller: Arc<Controller>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    parked: bool,
    stable_power: bool,
    unix: u64,
    build: Option<String>,
}

impl Owner {
    fn handle(&self, r: Request) -> Result<Reply> {
        let route = (r.method.as_str(), r.target.as_str());
        if route == ("GET", "/owner.css") {
            return Ok(Reply::new(
                200,
                "text/css",
                include_str!("../assets/owner.css"),
            ));
        }
        let mut session = self.session.lock().unwrap();
        let token = r.session.as_deref();
        let access = self.access(&session, token);
        if route == ("POST", "/session") {
            if session
                .attempt
                .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
            {
                return Ok(Reply::text(429, "Wait two seconds and try again."));
            }
            session.attempt = Some(Instant::now());
            if r.body.len() != self.code.len() || !openssl::memcmp::eq(&r.body, &self.code) {
                return Ok(Reply::text(401, "Incorrect owner code."));
            }
            if access == "trusted" {
                return Ok(Reply::text(200, "Already trusted."));
            }
            let token = nonce()?;
            session.recovery = Some((token.clone(), Instant::now()));
            let mut ok = Reply::text(200, "Signed in.");
            ok.session = Some((token, RECOVERY_SECONDS));
            return Ok(ok);
        }
        let authorized = matches!(access, "trusted" | "temporary");
        match route {
            ("GET", "/session") => return Ok(Reply::text(200, access)),
            ("GET", "/pair") => return Ok(Reply::html(LOGIN)),
            ("POST", "/pair") => {
                let Some(cookie) = self.redeem(&mut session, &r.body, token)? else {
                    return Ok(Reply::text(
                        401,
                        "This code has expired or was used. Select New code on the car display.",
                    ));
                };
                let mut ok = Reply::text(200, "Browser trusted.");
                ok.session = Some((cookie, TRUST_SECONDS));
                return Ok(ok);
            }
            ("DELETE", "/session") if authorized => {
                self.sign_out(&mut session, token.unwrap())?;
                let mut ok = Reply::text(200, "Signed out.");
                ok.session = Some((String::new(), 0));
                return Ok(ok);
            }
            ("GET", "/maintenance" | "/sim") if !authorized => return Ok(Reply::html(LOGIN)),
            _ if !authorized && !everyday(route.0, route.1) => {
                return Ok(Reply::text(401, "Trust this browser to continue."));
            }
            _ => {}
        }
        drop(session);
        let ctl = &self.controller;
        let fallback = if authorized { MAINTENANCE } else { LOGIN };
        match route {
            ("GET", "/maintenance") => return Ok(Reply::html(MAINTENANCE)),
            ("GET", "/api/update/status") => {
                let body =
                    serde_json::to_vec(&*ctl.status.lock().unwrap()).map_err(|e| e.to_string())?;
                return Ok(Reply::new(200, "application/json", body));
            }
            ("GET", "/api/update/wifi") => {
                return Ok(Reply::new(
                    200,
                    "application/json",
                    ctl.wifi_status()?.into_bytes(),
                ));
            }
            ("POST", "/api/update/wifi/scan") => ctl.scan_wifi()?,
            ("POST", "/api/update/wifi/test") => {
                let network = if r.body.is_empty() {
                    None
                } else {
                    Some(serde_json::from_slice(&r.body).map_err(|_| "Invalid network details.")?)
                };
                ctl.test_wifi(network)?;
            }
            ("PUT", "/api/update/network") => {
                let n = serde_json::from_slice::<Network>(&r.body)
                    .map_err(|_| "Invalid network details.")?;
                ctl.network(Some(n))?;
            }
            ("DELETE", "/api/update/network") => ctl.network(None)?,
            (
                "POST",
                "/api/update/check"
                | "/api/update/install"
                | "/api/update/os"
                | "/api/update/development"
                | "/api/update/restore",
            ) => {
                let intent = serde_json::from_slice::<Intent>(&r.body)
                    .map_err(|_| "Missing owner confirmation.")?;
                if !intent.parked || !intent.stable_power {
                    return Err("Confirm parking and stable power.".into());
                }
                let action = match (route.1, intent.build) {
                    ("/api/update/os", None) => Action::System,
                    ("/api/update/install", None) => Action::App(AppAction::Install),
                    ("/api/update/check", None) => Action::App(AppAction::Check),
                    ("/api/update/restore", None) => Action::App(AppAction::Restore),
                    ("/api/update/development", Some(code)) => {
                        Action::App(AppAction::Development(code.parse()?))
                    }
                    _ => return Err("Supply a build code only for a development test.".into()),
                };
                ctl.start(action, intent.unix)?;
                return Ok(Reply::text(202, "Accepted."));
            }
            ("POST", "/api/update/rejoin") => {
                ctl.confirm(std::str::from_utf8(&r.body).map_err(|_| "Invalid challenge.")?)?
            }
            ("POST", "/api/update/cancel") => ctl.cancel()?,
            _ if r.target.starts_with("/api/update") || r.target.starts_with("/ota") => {
                return Ok(Reply::text(404, "Unknown operation."));
            }
            _ => {
                if ctl.status.lock().unwrap().busy {
                    return Ok(if route == ("GET", "/") {
                        Reply::html(fallback)
                    } else {
                        Reply::text(409, "Maintenance in progress.")
                    });
                }
                return Ok(settings(&r).unwrap_or_else(|| {
                    if route == ("GET", "/") {
                        Reply::html(fallback)
                    } else {
                        Reply::text(503, "Settings unavailable.")
                    }
                }));
            }
        }
        Ok(Reply::text(200, "OK"))
    }
}

pub fn serve(controller: Arc<Controller>) -> Result<()> {
    let code = limited(&controller.store.data.join("owner-code"), 130)
        .map_err(|_| "Owner code not provisioned.")?;
    let code = code.trim_ascii_end().to_vec();
    if !(20..=128).contains(&code.len()) || !code.iter().all(u8::is_ascii_graphic) {
        return Err("Invalid owner code.".into());
    }
    let tls = certificate(&controller.store.data.join("https.pem")).map_err(|e| e.to_string())?;
    let owner = Owner {
        code,
        session: Mutex::new(Session::load(&controller.store.data)),
        controller,
    };
    let hotspot = IP.parse::<Ipv4Addr>().expect("invalid hotspot IP");
    let listener = TcpListener::bind((hotspot, 443)).map_err(|e| e.to_string())?;
    thread::scope(|scope| {
        scope.spawn(|| {
            if let Err(e) = owner.serve_dashboard() {
                eprintln!("Dashboard pairing unavailable: {e}");
            }
        });
        for _ in 0..5 {
            scope.spawn(|| {
                loop {
                    let Ok((socket, addr)) = listener.accept() else {
                        thread::sleep(Duration::from_millis(200));
                        continue;
                    };
                    if !matches!(addr.ip(), IpAddr::V4(ip) if ip.octets()[..3] == hotspot.octets()[..3]) {
                        continue;
                    }
                    if socket.set_write_timeout(Some(Duration::from_secs(6))).is_err() {
                        continue;
                    }
                    let incoming = Incoming {
                        socket,
                        deadline: Instant::now() + Duration::from_secs(12),
                    };
                    let Ok(mut s) = tls.accept(incoming) else { continue };
                    let reply = match request(&mut s) {
                        Ok(r) => owner.handle(r).unwrap_or_else(|e| Reply::text(409, &e)),
                        Err(_) => Reply::text(400, "Invalid request."),
                    };
                    let _ = reply.send(&mut s);
                    let _ = s.shutdown();
                }
            });
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Fixture;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn more_bytes_do_not_extend_the_request_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut incoming = Incoming {
            socket: listener.accept().unwrap().0,
            deadline: Instant::now() + Duration::from_secs(12),
        };
        client.write_all(b"AB").unwrap();
        incoming.read_exact(&mut [0]).unwrap();
        incoming.deadline = Instant::now();
        assert_eq!(
            incoming.read(&mut [0]).unwrap_err().kind(),
            std::io::ErrorKind::TimedOut
        );
    }

    fn parse(method: &str, path: &str, body: &str, headers: &str) -> Result<Request> {
        let raw = format!(
            "{method} {path} HTTP/1.1\r\nHost: 172.31.0.2\r\n{headers}Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        request(&mut raw.as_bytes())
    }

    #[test]
    fn only_hotspot_host_and_https_origin_are_accepted() {
        for (host, valid) in [
            ("172.31.0.2", true),
            ("172.31.0.2:443", true),
            ("tarmac.local", true),
            ("Tarmac.LOCAL:443", true),
            ("tarmac.local:444", false),
            ("tarmac.local.example.org", false),
            ("other.local", false),
            ("tarmac.local@172.31.0.2", false),
            ("172.31.0.2:80", false),
            ("172.31.0.20", false),
            ("172.31.0.2.example.org", false),
        ] {
            let raw = format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n");
            assert_eq!(request(&mut raw.as_bytes()).is_ok(), valid, "{host}");
        }
        assert!(parse("POST", "/session", "", "Origin: http://172.31.0.2\r\n").is_err());
        assert!(parse("POST", "/session", "", "Origin: https://172.31.0.20\r\n").is_err());
    }

    #[test]
    fn owner_changes_require_the_same_https_origin() {
        for (host, origin, valid) in [
            ("tarmac.local", "https://tarmac.local", true),
            ("Tarmac.local:443", "https://tarmac.local", true),
            ("tarmac.local", "https://tarmac.local:443", true),
            ("172.31.0.2:443", "https://172.31.0.2", true),
            ("tarmac.local", "https://172.31.0.2", false),
            ("172.31.0.2", "https://tarmac.local", false),
            ("tarmac.local", "http://tarmac.local", false),
            ("tarmac.local", "https://tarmac.local:8443", false),
            (
                "tarmac.local",
                "https://tarmac.local.attacker.invalid",
                false,
            ),
            ("other.local", "https://other.local", false),
        ] {
            for method in ["POST", "PUT", "DELETE"] {
                let raw = format!(
                    "{method} /session HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\n\r\n"
                );
                assert_eq!(
                    request(&mut raw.as_bytes()).is_ok(),
                    valid,
                    "{method} {host} {origin}"
                );
            }
        }
    }

    #[test]
    fn rejects_forged_duplicate_and_ambiguous_requests() {
        for h in [
            "",
            "Origin: https://evil.invalid\r\n",
            "Origin: null\r\n",
            "Content-Length: 0\r\nOrigin: https://172.31.0.2\r\n",
            "Origin: https://172.31.0.2\r\nTransfer-Encoding: chunked\r\n",
            "Origin: https://172.31.0.2\r\nHost: attacker.invalid\r\n",
        ] {
            assert!(parse("POST", "/api/update/install", "{}", h).is_err())
        }
        assert!(parse("GET", "//other", "", "").is_err());
        assert!(parse("GET", "/", "unwanted", "").is_err());
        assert!(
            parse(
                "PUT",
                "/logo.png",
                &"a".repeat(BODY_LIMIT + 1),
                "Origin: https://172.31.0.2\r\n"
            )
            .is_err()
        );
    }

    #[test]
    fn only_everyday_settings_are_available_on_the_hotspot_without_trust() {
        for (method, path) in [
            ("GET", "/"),
            ("GET", "/api/display"),
            ("GET", "/api/media"),
            ("GET", "/api/calibration"),
            ("POST", "/api/projection"),
            ("GET", "/logo.png?t=1"),
            ("PUT", "/logo.png"),
            ("GET", "/name"),
            ("PUT", "/name"),
            ("GET", "/options"),
            ("PUT", "/options"),
            ("PUT", "/dashboard-solar"),
            ("POST", "/reset"),
        ] {
            assert!(everyday(method, path), "{method} {path}");
        }
        for path in [
            "/logs?which=current",
            "/diag",
            "/api/trips",
            "/api/parking",
            "/api/names",
            "/api/trips/123.gpx",
            "/api/obd/dtc/clear",
            "/api/obd/live",
            "/api/alert/test",
            "/api/time",
            "/api/update/status",
            "/api/update/network",
            "/api/update/os",
            "/api/update/install",
            "/api/update/development",
            "/api/update/restore",
            "/api/update/rejoin",
            "/api/update/cancel",
            "/api/display/../trips",
            "/options/other",
            "/sim",
            "/maintenance",
            "/trust.sock",
            "/new-route",
        ] {
            for method in ["GET", "POST", "PUT", "DELETE"] {
                assert!(!everyday(method, path), "{method} {path}");
            }
        }
        for (method, path) in [
            ("POST", "/pair"),
            ("PUT", "/options"),
            ("PUT", "/dashboard-solar"),
            ("POST", "/api/projection"),
        ] {
            assert!(parse(method, path, "data", "Origin: https://tarmac.local\r\n").is_err());
            assert!(parse(method, path, "data", "").is_err());
        }
    }

    #[test]
    fn switching_sign_in_methods_does_not_leave_a_second_credential() {
        let fixture = Fixture::new();
        let code = "owner-test-credential-only";
        let owner = Owner {
            code: code.as_bytes().to_vec(),
            session: Mutex::default(),
            controller: Arc::new(Controller::new(fixture.store)),
        };
        let send = |method, path, body, token: &str| {
            let headers =
                format!("Origin: https://172.31.0.2\r\nCookie: __Host-tarmac={token}\r\n");
            owner
                .handle(parse(method, path, body, &headers).unwrap())
                .unwrap()
        };
        let access = |cookie: &str| send("GET", "/session", "", cookie).body;

        // Upgrading this browser must retire its temporary session.
        let temporary = send("POST", "/session", code, "").session.unwrap().0;
        let (ticket, _screen) = owner.test_pairing();
        let trusted = send("POST", "/pair", &ticket, &temporary)
            .session
            .unwrap()
            .0;
        assert_eq!(access(&trusted), b"trusted");
        assert_eq!(access(&temporary), b"guest");
        send("DELETE", "/session", "", &trusted);
        assert_eq!(access(&temporary), b"guest");
        assert_eq!(access(&trusted), b"guest");

        // A recovery submission in an already trusted browser must not
        // overwrite its cookie and leave an unreachable persistent grant.
        owner.session.lock().unwrap().attempt = None;
        let (ticket, _screen) = owner.test_pairing();
        let trusted = send("POST", "/pair", &ticket, "").session.unwrap().0;
        let recovery = send("POST", "/session", code, &trusted);
        assert_eq!(recovery.status, 200);
        assert!(recovery.session.is_none());
        assert_eq!(access(&trusted), b"trusted");
        send("DELETE", "/session", "", &trusted);
        assert_eq!(access(&trusted), b"guest");
        assert_eq!(send("GET", "/api/update/status", "", &trusted).status, 401);
    }

    #[test]
    fn owner_session_network_and_sign_out() {
        let fixture = Fixture::new();
        let ctl = Arc::new(Controller::new(fixture.store));
        let code = "owner-test-credential-only";
        let owner = Owner {
            code: code.as_bytes().to_vec(),
            session: Mutex::default(),
            controller: ctl.clone(),
        };
        let origin = "Origin: https://172.31.0.2\r\n";
        let send =
            |method, path, body, headers| owner.handle(parse(method, path, body, headers).unwrap());
        assert_eq!(
            send("GET", "/api/update/status", "", "").unwrap().status,
            401
        );
        assert_eq!(
            send("POST", "/session", "invalid", origin).unwrap().status,
            401
        );
        assert_eq!(send("POST", "/session", code, origin).unwrap().status, 429);
        owner.session.lock().unwrap().attempt = None;
        let login = send("POST", "/session", code, origin).unwrap();
        let cookie = format!(
            "{origin}Cookie: __Host-tarmac={}\r\n",
            login.session.as_ref().unwrap().0
        );
        let mut bytes = Vec::new();
        login.send(&mut bytes).unwrap();
        let headers = String::from_utf8(bytes).unwrap();
        assert!(headers.contains("HttpOnly; Secure; SameSite=Strict; Max-Age=1800"));
        assert!(headers.contains("Referrer-Policy: same-origin\r\n"));
        assert!(send("POST", "/api/update/cancel", "", &cookie).is_err());
        {
            let mut s = ctl.status.lock().unwrap();
            s.busy = true;
            s.finalizing = true;
        }
        assert!(send("POST", "/api/update/cancel", "", &cookie).is_err());
        {
            let mut s = ctl.status.lock().unwrap();
            assert!(!s.cancelled);
            s.busy = false;
            s.finalizing = false;
        }
        let intent = r#"{"parked":true,"stable_power":true,"unix":1780000000}"#;
        assert_eq!(
            send("POST", "/api/update/os", intent, origin)
                .unwrap()
                .status,
            401
        );
        for body in [
            intent,
            r#"{"parked":true,"stable_power":false,"unix":1780000000}"#,
            r#"{"parked":true,"stable_power":true,"unix":1780000000,"url":"https://invalid.example/"}"#,
        ] {
            assert!(send("POST", "/api/update/os", body, &cookie).is_err());
        }
        assert_eq!(send("POST", "/ota", "", &cookie).unwrap().status, 404);
        assert_eq!(
            send("GET", "/maintenance", "", &cookie).unwrap().body,
            MAINTENANCE.as_bytes()
        );
        assert!(
            send(
                "POST",
                "/api/update/install",
                r#"{"parked":false,"stable_power":true,"unix":1780000000}"#,
                &cookie
            )
            .is_err()
        );
        assert!(
            send(
                "PUT",
                "/api/update/network",
                r#"{"ssid":"test\nnetwork={","password":"12345678"}"#,
                &cookie
            )
            .is_err()
        );
        send(
            "PUT",
            "/api/update/network",
            r#"{"ssid":"IEEE","password":"password"}"#,
            &cookie,
        )
        .unwrap();
        let path = ctl.store.data.join("station.conf");
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.contains("ssid=49454545"));
        assert!(
            contents
                .contains("psk=f42c6fc52df0ebef9ebb4b90b38a5f902e83fe1b135a70e23aed762e9710a12e")
        );
        assert!(!contents.contains("password"));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let status = send("GET", "/api/update/status", "", &cookie).unwrap();
        assert_eq!(status.status, 200);
        assert!(!String::from_utf8(status.body).unwrap().contains("IEEE"));
        send("DELETE", "/api/update/network", "", &cookie).unwrap();
        assert!(!path.exists());
        send("DELETE", "/session", "", &cookie).unwrap();
        assert_eq!(
            send("GET", "/api/update/status", "", &cookie)
                .unwrap()
                .status,
            401
        );
    }

    #[test]
    fn first_boot_tls_identity_is_stable_and_private() {
        let dir = tempfile::tempdir().unwrap();
        let pem = dir.path().join("https.pem");
        certificate(&pem).unwrap();
        let bytes = fs::read(&pem).unwrap();
        certificate(&pem).unwrap();
        assert_eq!(fs::read(&pem).unwrap(), bytes);
        assert_eq!(
            fs::metadata(&pem).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let cert = X509::from_pem(&bytes).unwrap();
        assert!(
            cert.subject_alt_names()
                .unwrap()
                .iter()
                .any(|san| san.dnsname() == Some("tarmac.local"))
        );
        assert!(
            cert.subject_alt_names()
                .unwrap()
                .iter()
                .any(|san| san.ipaddress() == Some(&[172, 31, 0, 2][..]))
        );
        fs::write(&pem, b"bad key").unwrap();
        assert!(certificate(&pem).is_err());
    }
}
