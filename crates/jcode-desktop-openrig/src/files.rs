//! Files are always fetched from the configured local Core. Only Core may route
//! a request on to a paired computer and interpret an allowlisted file root.
use crate::{HostTarget, ReadFailure};
use serde_json::Value;
use std::io::Read;

fn failure(status: Option<u16>) -> ReadFailure {
    ReadFailure {
        status,
        message: None,
        error: "OpenRig file request failed".into(),
    }
}

fn request(
    base: &str,
    route: &str,
    body: Option<Value>,
    binary: bool,
) -> Result<Vec<u8>, ReadFailure> {
    let path = route.split('?').next().unwrap_or_default();
    let allowed = match (binary, body.is_some()) {
        (false, false) => matches!(
            path,
            "/api/hosts"
                | "/api/files/roots"
                | "/api/files/list"
                | "/api/files/read"
                | "/api/files/versions"
        ),
        (false, true) => path == "/api/files/write",
        (true, false) => path == "/api/files/asset",
        (true, true) => false,
    };
    let target = HostTarget::primary(base, "local");
    if !allowed
        || !target.is_local_machine()
        || route.contains(['#', '\\'])
        || route.chars().any(char::is_control)
    {
        return Err(failure(None));
    }
    let bearer = target.bearer(body.is_some()).map_err(|_| failure(None))?;
    let req = target
        .request(
            if body.is_some() { "POST" } else { "GET" },
            route,
            10,
            bearer.as_deref(),
        )
        .map_err(|_| failure(None))?;
    let response = match body {
        Some(value) => req.send_json(value),
        None => req.call(),
    };
    let response = match response {
        Ok(r) if (200..300).contains(&r.status()) => r,
        Ok(r) | Err(ureq::Error::Status(_, r)) => return Err(failure(Some(r.status()))),
        Err(_) => return Err(failure(None)),
    };
    let max = if binary {
        2 * 1024 * 1024
    } else {
        4 * 1024 * 1024
    };
    let mut bytes = vec![];
    response
        .into_reader()
        .take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| failure(None))?;
    if bytes.len() as u64 > max {
        return Err(failure(Some(413)));
    }
    Ok(bytes)
}

pub fn files_request(base: &str, route: &str, body: Option<Value>) -> Result<Value, ReadFailure> {
    serde_json::from_slice(&request(base, route, body, false)?).map_err(|_| failure(None))
}

pub fn files_asset(base: &str, route: &str) -> Result<Vec<u8>, ReadFailure> {
    let bytes = request(base, route, None, true)?;
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.starts_with(b"\xff\xd8\xff") {
        Ok(bytes)
    } else {
        Err(failure(None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_unrelated_origins_methods_and_paths() {
        // A connection failure must not make a broken allowlist look correct.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = &format!("http://{}", listener.local_addr().unwrap());
        for path in [
            "/api/files/list/../write",
            "/api/files/list#frag",
            "/api/files/write",
            "/api/transport/send",
            "//other/api/hosts",
        ] {
            assert!(files_request(base, path, None).is_err());
        }
        assert!(files_asset(base, "/api/files/list").is_err());
        assert!(files_request(base, "/api/files/read", Some(Value::Null)).is_err());
        assert!(files_asset("https://example.invalid", "/api/files/asset").is_err());
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
