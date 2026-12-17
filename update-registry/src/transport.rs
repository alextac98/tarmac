// SPDX-License-Identifier: GPL-3.0-or-later
//! Read-only HTTPS transport. The supervised process keeps file descriptors
//! for staging. curl gets pipes and an anonymous, single-repository token.
use super::Result;
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(super) const REGISTRY: &str = "https://ghcr.io/";
const CDN: &str = "https://pkg-containers.githubusercontent.com/";
const HEADER_LIMIT: u64 = 16 * 1024;

pub(super) enum Response {
    Body { digest: Option<String> },
    Redirect(String),
}

pub(super) trait Transport: Send {
    fn request(
        &self,
        url: &str,
        token: Option<&str>,
        limit: u64,
        out: &mut dyn Write,
    ) -> Result<Response>;
}

pub(super) fn get(
    http: &dyn Transport,
    url: &str,
    token: Option<&str>,
    limit: u64,
    out: &mut dyn Write,
) -> Result<Option<String>> {
    let mut url = url.to_owned();
    let mut auth = token;
    for _ in 0..=3 {
        // The URL goes into a quoted curl config on stdin, never argv or logs.
        if !(url.starts_with(REGISTRY) || url.starts_with(CDN))
            || !url
                .bytes()
                .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\'))
            || url.len() > HEADER_LIMIT as usize
        {
            return Err("Untrusted registry redirect".into());
        }
        match http.request(&url, auth, limit, out)? {
            Response::Body { digest } => return Ok(digest),
            Response::Redirect(location) => {
                url = location;
                auth = None;
            }
        }
    }
    Err("Too many registry redirects".into())
}

pub(super) struct Curl {
    deadline: Instant,
}
impl Curl {
    pub fn for_os() -> Self {
        Self {
            deadline: Instant::now() + Duration::from_secs(260),
        }
    }
    pub fn new() -> Self {
        Self {
            deadline: Instant::now() + Duration::from_secs(90),
        }
    }
}

impl Transport for Curl {
    fn request(
        &self,
        url: &str,
        token: Option<&str>,
        limit: u64,
        out: &mut dyn Write,
    ) -> Result<Response> {
        let remaining = self
            .deadline
            .saturating_duration_since(Instant::now())
            .as_secs();
        if remaining == 0 {
            return Err("Registry timeout".into());
        }
        let mut command = Command::new("/usr/bin/curl");
        command
            .env_clear()
            .current_dir("/")
            .args([
                "-q",
                "--silent",
                "--http1.1",
                "--include",
                "--globoff",
                "--proto",
                "=https",
                "--tlsv1.2",
                "--cacert",
                "/etc/ssl/certs/ca-certificates.crt",
                "--connect-timeout",
                "8",
                "--max-time",
                &remaining.to_string(),
                "--max-filesize",
                &limit.max(HEADER_LIMIT).to_string(),
                "--config",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // SAFETY: geteuid takes no pointers. CommandExt::uid also clears the
        // supplementary groups inherited from the supervisor.
        if unsafe { libc::geteuid() } == 0 {
            command.gid(65534).uid(65534);
        }
        let mut child = command
            .spawn()
            .map_err(|_| "Cannot start registry client")?;
        let result = (|| {
            let mut config = child.stdin.take().unwrap();
            writeln!(config, "url = \"{url}\"").map_err(|_| "Cannot configure registry request")?;
            if let Some(auth) = token {
                writeln!(config, "header = \"Authorization: Bearer {auth}\"")
                    .map_err(|_| "Cannot configure registry authentication")?;
            }
            if url.contains("/manifests/") {
                writeln!(
                    config,
                    "header = \"Accept: application/vnd.oci.image.manifest.v1+json\""
                )
                .map_err(|_| "Cannot configure registry media type")?;
            }
            drop(config);
            response(BufReader::new(child.stdout.take().unwrap()), limit, out)
        })();
        // A redirect never needs its body. Reap on every exit, including
        // write failures, and reject truncated responses even if size matched.
        if !matches!(result, Ok(Response::Body { .. })) {
            let _ = child.kill();
        }
        let status = child
            .wait()
            .map_err(|_| "Cannot wait for registry client")?;
        if matches!(result, Ok(Response::Body { .. })) && !status.success() {
            return Err("Incomplete registry download".into());
        }
        result
    }
}

fn response(mut input: impl BufRead, limit: u64, out: &mut dyn Write) -> Result<Response> {
    const INVALID: &str = "Invalid registry response";
    let mut headers = input.by_ref().take(HEADER_LIMIT);
    let mut status = String::new();
    headers.read_line(&mut status).map_err(|_| INVALID)?;
    let code = status.split_ascii_whitespace().nth(1).ok_or(INVALID)?;
    let mut location = None;
    let mut digest = None;
    loop {
        let mut line = String::new();
        headers.read_line(&mut line).map_err(|_| INVALID)?;
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').ok_or(INVALID)?;
        let slot = if key.eq_ignore_ascii_case("location") {
            &mut location
        } else if key.eq_ignore_ascii_case("docker-content-digest") {
            &mut digest
        } else {
            continue;
        };
        if slot.replace(value.trim().to_owned()).is_some() {
            return Err(INVALID.into());
        }
    }
    match code {
        "200" => {
            let size = io::copy(&mut input.take(limit + 1), out)
                .map_err(|_| "Cannot download or save update")?;
            if size > limit {
                return Err("Registry response exceeds size limit".into());
            }
            Ok(Response::Body { digest })
        }
        "301" | "302" | "303" | "307" | "308" => Ok(Response::Redirect(location.ok_or(INVALID)?)),
        "401" | "403" => Err("Registry refused anonymous access".into()),
        "404" => Err("Release unavailable".into()),
        "429" => Err("Registry rate limited. Try again later".into()),
        _ => Err("Registry request failed".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_response_and_error_handling() {
        let mut out = Vec::new();
        let valid = b"HTTP/1.1 200 OK\r\nDocker-Content-Digest: test\r\n\r\n\0ok";
        assert!(
            matches!(response(&valid[..],3,&mut out),Ok(Response::Body{digest:Some(d)}) if d=="test")
        );
        assert_eq!(out, b"\0ok");
        assert!(response(&valid[..], 2, &mut out).is_err());
        for invalid in [
            "HTTP/1.1 401 No\r\n\r\n",
            "HTTP/1.1 200 OK\r\n",
            "HTTP/1.1 307 Moved\r\nLocation: a\r\nLocation: b\r\n\r\n",
        ] {
            assert!(response(invalid.as_bytes(), 3, &mut out).is_err());
        }
        let long = format!(
            "HTTP/1.1 200 OK\r\nX: {}\r\n\r\n",
            "x".repeat(HEADER_LIMIT as usize)
        );
        assert!(response(long.as_bytes(), 3, &mut out).is_err());
    }

    #[test]
    fn redirects_never_forward_the_token() {
        struct Mock;
        impl Transport for Mock {
            fn request(
                &self,
                url: &str,
                token: Option<&str>,
                _: u64,
                _: &mut dyn Write,
            ) -> Result<Response> {
                if url == REGISTRY {
                    assert_eq!(token, Some("opaque"));
                    return Ok(Response::Redirect(CDN.to_owned()));
                }
                assert_eq!(url, CDN);
                assert_eq!(token, None);
                Ok(Response::Body { digest: None })
            }
        }
        get(&Mock, REGISTRY, Some("opaque"), 1024, &mut Vec::new()).unwrap();
        for bad in [
            "http://ghcr.io/",
            "https://ghcr.io@other/",
            "https://ghcr.io.evil/",
            "https://ghcr.io/\"\n",
            "file:///etc/passwd",
        ] {
            assert!(get(&Mock, bad, None, 100, &mut Vec::new()).is_err());
        }
    }
}
