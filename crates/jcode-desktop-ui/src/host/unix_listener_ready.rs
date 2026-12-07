//! Wait for a connection or in-process shutdown without waking idle socket threads.
pub(crate) use jcode_desktop_sys::wait_for_unix_listener as wait;

#[cfg(test)]
use std::os::unix::net::{UnixListener, UnixStream};

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::Shutdown, sync::mpsc, thread, time::Duration};

    #[test]
    fn listener_wakes_only_for_a_client_or_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.sock");
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let (stop, closing) = UnixStream::pair().unwrap();
        let (result, events) = mpsc::channel();
        thread::scope(move |threads| {
            threads.spawn(move || {
                while wait(&listener, &closing).unwrap() {
                    if result.send(listener.accept().is_ok()).is_err() {
                        return;
                    }
                }
                let _ = result.send(false);
            });
            assert!(matches!(
                events.recv_timeout(Duration::from_millis(50)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
            let _client = UnixStream::connect(path).unwrap();
            assert!(events.recv_timeout(Duration::from_secs(2)).unwrap());
            stop.shutdown(Shutdown::Write).unwrap();
            assert!(!events.recv_timeout(Duration::from_secs(2)).unwrap());
        });
    }
}
