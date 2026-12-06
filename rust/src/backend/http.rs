//! Thin synchronous HTTP helpers shared by the mod catalog and the campaign installers: a
//! GET request that either streams the response body to a file or parses it as JSON.
//! Blocking/synchronous on purpose - this is a desktop app with no other use for an async
//! runtime, so pulling one in just for a handful of downloads would be the opposite of
//! simple (see `docs/adr/0005-boring-rust.md`).

use std::io::Write;
use std::path::Path;
use std::time::Duration;

use super::log;

/// How long a download may go without receiving a single byte before it's abandoned.
pub const DOWNLOAD_STALL_TIMEOUT: Duration = Duration::from_mins(1);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Download `url`'s body into the file at `dest` (created or truncated), streaming it to disk
/// rather than holding it in memory: campaign releases are hundreds of MB. Returns the number
/// of bytes written. `stall_timeout` bounds how long any single read may wait for data, *not*
/// the whole transfer: on a slower connection an overall deadline killed downloads that were
/// progressing fine. A dead connection still fails within `stall_timeout`. On an error `dest`
/// may hold a partial body; callers own cleaning it up (see `staging::download`).
pub fn download_to_file(url: &str, dest: &Path, stall_timeout: Duration) -> Result<u64, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(CONNECT_TIMEOUT)
        .timeout_read(stall_timeout)
        .timeout_write(stall_timeout)
        .build();
    log::info(format_args!("download: GET {url}"));
    let resp = agent.get(url).set("User-Agent", "f2launcher").call().map_err(|e| failed(url, &e))?;
    let status = resp.status();
    let file = std::fs::File::create(dest).map_err(|e| format!("Couldn't create {}: {e}", dest.display()))?;
    let mut out = std::io::BufWriter::new(file);
    let written = std::io::copy(&mut resp.into_reader(), &mut out).map_err(|e| failed(url, &e))?;
    out.flush().map_err(|e| failed(url, &e))?;
    log::info(format_args!("download: {url} -> HTTP {status}, {written} bytes"));
    Ok(written)
}

/// Whether a release asset's file name ends in `.zip`, in any letter case.
pub fn has_zip_extension(name: &str) -> bool {
    Path::new(name).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
}

pub fn get_json(url: &str, timeout: Duration) -> Result<serde_json::Value, String> {
    log::info(format_args!("request: GET {url}"));
    let resp = ureq::get(url).set("User-Agent", "f2launcher").timeout(timeout).call().map_err(|e| failed(url, &e))?;
    let status = resp.status();
    let value = resp.into_json().map_err(|e| failed(url, &e))?;
    log::info(format_args!("request: {url} -> HTTP {status}"));
    Ok(value)
}

/// Logs a failed request with its URL (the error text alone often doesn't say which one) and
/// returns the error text unchanged for the caller's dialog.
fn failed(url: &str, e: &dyn std::fmt::Display) -> String {
    let message = e.to_string();
    log::warning(format_args!("request failed: {url}: {message}"));
    message
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;

    /// Starts a one-shot HTTP server on loopback: accepts exactly one connection, reads (and
    /// discards) the request, writes `raw_response` verbatim, then closes. Returns the URL to
    /// hit it at. No real network access involved - this never leaves 127.0.0.1.
    fn one_shot_server(raw_response: &'static [u8]) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf); // drain the request so the client isn't blocked
                let _ = stream.write_all(raw_response);
                let _ = stream.flush();
            }
        });
        format!("http://127.0.0.1:{port}/")
    }

    #[test]
    fn download_to_file_writes_the_response_body_to_disk() {
        let url = one_shot_server(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello");
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("body.part");
        let written = download_to_file(&url, &dest, Duration::from_secs(5)).unwrap();
        assert_eq!(written, 5);
        assert_eq!(std::fs::read(&dest).unwrap(), b"hello");
    }

    #[test]
    fn download_to_file_errors_on_a_4xx_status_without_writing_the_body() {
        let url = one_shot_server(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot found");
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("body.part");
        assert!(download_to_file(&url, &dest, Duration::from_secs(5)).is_err());
        assert!(!dest.exists());
    }

    #[test]
    fn download_to_file_errors_cleanly_when_nothing_is_listening() {
        // Bind to grab a free port, then drop the listener immediately so the port is
        // guaranteed to have nothing behind it - the connection attempt should fail fast
        // with a clean Err, not hang or panic.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let url = format!("http://127.0.0.1:{port}/");
        let tmp = tempfile::tempdir().unwrap();
        assert!(download_to_file(&url, &tmp.path().join("body.part"), Duration::from_secs(5)).is_err());
    }

    #[test]
    fn get_json_parses_a_well_formed_json_body() {
        let body = br#"{"tag_name":"v1.2.3"}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let mut raw = response.into_bytes();
        raw.extend_from_slice(body);
        // Leak it to get a 'static slice the spawned thread can hold onto - fine for a test.
        let url = one_shot_server(Box::leak(raw.into_boxed_slice()));
        let value = get_json(&url, Duration::from_secs(5)).unwrap();
        assert_eq!(value.get("tag_name").and_then(|v| v.as_str()), Some("v1.2.3"));
    }

    #[test]
    fn get_json_errors_on_a_body_that_is_not_valid_json() {
        let url = one_shot_server(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\nnot json!!!");
        assert!(get_json(&url, Duration::from_secs(5)).is_err());
    }
}
