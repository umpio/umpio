//! `sandbox net`: the dev end of the env's tun link, the dev container's only network (started
//! by init.sh as root). Creates tun0 to the gate and routes everything through it, says so in
//! [`UP`], then pumps its packets: connected to the gate's socket in the `link` volume, or on
//! Apple over a socket of its own, which the host joins to the gate's.

use std::path::Path;

use anyhow::Result;

/// Written once tun0 is up and routed, for init.sh to wait on.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const UP: &str = shared::dir!(run, "net-up");

#[cfg(target_os = "linux")]
pub fn serve(socket: &Path, listen: bool) -> Result<()> {
    use anyhow::Context;
    use shared::tun;

    let dev = tun::create(tun::NAME, tun::DEV_ADDR, tun::GATE_ADDR).context("create tun0")?;
    tun::default_route(tun::NAME).context("route through tun0")?;
    if listen {
        let listener =
            tun::listen(socket, 0o600).with_context(|| format!("bind {}", socket.display()))?;
        std::fs::write(UP, "")?;
        return tun::serve(dev, listener, None).context("tun link");
    }
    std::fs::write(UP, "")?;
    // For net.log, which init.sh shows when the link didn't start.
    tun::serve_connecting(dev, socket, |e| {
        eprintln!("sandbox net: connect to {}: {e}", socket.display());
    })
    .context("tun link")
}

#[cfg(not(target_os = "linux"))]
pub fn serve(_socket: &Path, _listen: bool) -> Result<()> {
    anyhow::bail!("the tun link runs only on Linux")
}

#[cfg(test)]
mod tests {
    #[test]
    fn init_waits_for_what_the_link_writes() {
        let init = include_str!("../assets/init.sh");
        assert!(init.contains(&format!("[ ! -f {} ]", super::UP)));
    }
}
