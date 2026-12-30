//! The phone's sound for the page (`GET /audio`): the daemon hands on the phone's AAC-ELD
//! ([`ictl_protocol::Request::AudioStream`]), which browsers don't decode, so it is turned into Opus here with the
//! system's AudioToolbox (macOS only).
//!
//! To the page: Opus packets of 20 ms (48 kHz, stereo), each after a 2-byte big-endian length. Nothing is sent while the
//! phone is quiet except an empty packet now and then, which shows that the connection is alive.

use tokio::io::{AsyncRead, AsyncWrite};

#[cfg(target_os = "macos")]
mod mac;

/// Whether this computer can turn the phone's sound into what a page plays
pub const SUPPORTED: bool = cfg!(target_os = "macos");

/// Sends the sound read from the daemon to one page until either side goes
#[cfg(target_os = "macos")]
pub async fn serve(source: impl AsyncRead + Unpin, page: &mut (impl AsyncWrite + Unpin), low_bandwidth: bool) {
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// The page stopped reading
    const STUCK: Duration = Duration::from_secs(10);
    let mut codec = match mac::Transcoder::new(if low_bandwidth { 24_000 } else { 48_000 }) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("sound: no AAC-ELD to Opus conversion: {e}");
            return;
        }
    };
    // reads in a task of its own: a read cut off by `select!` would lose the place in the stream
    let (tx, mut units) = tokio::sync::mpsc::channel::<Vec<u8>>(100);
    let read = async move {
        let mut source = source;
        while let Ok(len) = source.read_u16().await {
            let mut unit = vec![0; usize::from(len)];
            if source.read_exact(&mut unit).await.is_err() || tx.send(unit).await.is_err() {
                return;
            }
        }
    };
    let write = async {
        let mut alive = tokio::time::interval(Duration::from_secs(5));
        loop {
            let mut out = Vec::new();
            tokio::select! {
                u = units.recv() => {
                    let Some(u) = u else { return };
                    for packet in codec.push(&u) {
                        out.extend_from_slice(&(packet.len() as u16).to_be_bytes());
                        out.extend_from_slice(&packet);
                    }
                }
                _ = alive.tick() => out.extend_from_slice(&[0, 0]),
            }
            if !out.is_empty() && !matches!(tokio::time::timeout(STUCK, page.write_all(&out)).await, Ok(Ok(()))) {
                return;
            }
        }
    };
    tokio::select! {
        () = read => {}
        () = write => {}
    }
}

/// Sends the sound read from the daemon to one page: nothing on this system ([`SUPPORTED`])
#[cfg(not(target_os = "macos"))]
pub async fn serve(_source: impl AsyncRead + Unpin, _page: &mut (impl AsyncWrite + Unpin), _low_bandwidth: bool) {}
