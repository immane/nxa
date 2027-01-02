// Measurement overlay for a disposable macOS build only. No tool or approval authority.
fn probe_callback() -> std::io::Result<Option<std::os::unix::net::UnixStream>> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let Some(path) = std::env::var_os("NXA_26B_SOCKET") else {
        return Ok(None);
    };
    let mut peer = UnixStream::connect(path)?;
    peer.set_read_timeout(Some(Duration::from_secs(1)))?;
    peer.set_write_timeout(Some(Duration::from_secs(1)))?;
    // One fixed-size exchange: request, nested callback, response, receipt.
    let mut frame = [0; 8];
    peer.read_exact(&mut frame)?;
    if &frame != b"start:1\n" {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    peer.write_all(b"check:1\n")?;
    peer.read_exact(&mut frame)?;
    if &frame != b"allow:1\n" {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    peer.write_all(b"ready:1\n")?;
    Ok(Some(peer))
}
