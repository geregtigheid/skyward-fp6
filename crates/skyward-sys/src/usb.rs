//! The functions the USB port offers, which init sets up as
//! `sys.usb.config` asks: adb while the recovery waits, with files over MTP
//! beside it while file transfer is on.

use crate::{prop, set_prop, wait_prop};
use anyhow::{ensure, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

static MTP: AtomicBool = AtomicBool::new(false);

/// What the port offers while nothing else has it.
pub fn resting() -> &'static str {
    if MTP.load(Ordering::Relaxed) {
        "mtp,adb"
    } else {
        "adb"
    }
}

/// Whether MTP goes beside adb while the port rests: from when its function
/// has its descriptors until it goes, or until the port does not take it.
pub fn set_mtp(on: bool) {
    MTP.store(on, Ordering::Relaxed);
}

/// Whether the port offers MTP beside adb while it rests. It stops doing
/// so when the port did not take MTP, and file transfer is then to stop.
pub fn mtp() -> bool {
    MTP.load(Ordering::Relaxed)
}

/// Whether `config` offers file transfer.
fn with_mtp(config: &str) -> bool {
    config.split(',').any(|f| f == "mtp")
}

/// The file that says which controller the gadget is bound to, empty
/// where it is bound to none.
const UDC: &str = "/config/usb_gadget/g1/UDC";

/// Whether the gadget is bound to the port's controller, as its UDC file
/// says (dev8.3). A phone whose port is not set up through configfs has no
/// such file, and its port is taken as bound: going to "none" is what
/// takes its functions off.
pub fn bound() -> Result<bool> {
    match std::fs::read_to_string(UDC) {
        Ok(udc) => Ok(bound_to(&udc)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(anyhow::Error::new(e).context(format!("read {UDC}"))),
    }
}

/// Whether what the UDC file holds names a controller.
fn bound_to(udc: &str) -> bool {
    let udc = udc.trim();
    !udc.is_empty() && udc != "none"
}

/// What takes the functions off a port a recovery before this one left
/// with a function of its own (dev8.3): "none", which unbinds the gadget,
/// where it is bound; "unbound", the same without that, where the kernel
/// unbound it already as that recovery's function closed, which "none"
/// would try again and the kernel refuse.
pub fn clearing(bound: bool) -> &'static str {
    if bound { "none" } else { "unbound" }
}

/// Ask init for `config` and wait until it is in place. Going to "none",
/// or to "unbound", also waits for adbd to be gone, so its function is
/// free.
pub fn set(config: &str, timeout: Duration) -> Result<()> {
    set_prop("sys.usb.config", config)?;
    wait_prop("sys.usb.state", config, timeout)?;
    if config == "none" || config == "unbound" {
        let start = Instant::now();
        while !matches!(prop("init.svc.adbd").as_deref(), None | Some("stopped")) {
            ensure!(start.elapsed() < timeout, "adbd still runs {} ms after the port went to none", timeout.as_millis());
            thread::sleep(Duration::from_millis(10));
        }
    }
    Ok(())
}

/// Hand the port to `config` through "none", which stops the programs
/// serving it and takes every function off; init then sets the port up
/// once the programs behind the new configuration are ready. A port that
/// does not take file transfer goes back to adb alone, as [`take`] tells.
pub fn switch(config: &str, timeout: Duration) -> Result<()> {
    let start = Instant::now();
    set("none", timeout)?;
    take(config, timeout)?;
    crate::kmsg(&format!("the port took {config} in {} ms", start.elapsed().as_millis()))?;
    Ok(())
}

/// Bring the port, which offers nothing now, to what it offers at rest.
pub fn rest(timeout: Duration) -> Result<()> {
    take(resting(), timeout)
}

/// Bring the port, which offers nothing now, to `config`. Where that
/// offers file transfer and the port does not take it, file transfer
/// leaves what the port offers at rest and the port goes back to adb
/// alone, through "none", before the error is returned: MTP failing never
/// takes adb with it.
fn take(config: &str, timeout: Duration) -> Result<()> {
    let Err(e) = set(config, timeout) else { return Ok(()) };
    if !with_mtp(config) {
        return Err(e);
    }
    set_mtp(false);
    let back = set("none", timeout).and_then(|()| set("adb", timeout));
    let _ = crate::kmsg(&format!("the port did not take {config}: {e:#}; back to adb alone: {back:?}"));
    match back {
        Ok(()) => Err(e.context("the port went back to adb alone")),
        Err(b) => Err(e.context(format!("going back to adb alone failed too: {b:#}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_configuration_naming_mtp_offers_file_transfer() {
        assert!(with_mtp("mtp,adb"));
        assert!(with_mtp("mtp"));
        assert!(!with_mtp("adb"));
        assert!(!with_mtp("fastboot"));
        assert!(!with_mtp("sideload"));
        assert!(!with_mtp("none"));
    }

    #[test]
    fn a_gadget_bound_to_no_controller_is_cleared_without_unbinding_it_again() {
        assert!(bound_to("a600000.dwc3\n"));
        assert!(!bound_to("\n") && !bound_to("") && !bound_to("none\n"));
        assert_eq!(clearing(true), "none");
        assert_eq!(clearing(false), "unbound");
    }

    #[test]
    fn the_port_rests_with_adb_alone_once_mtp_is_off() {
        set_mtp(true);
        assert_eq!((resting(), mtp()), ("mtp,adb", true));
        set_mtp(false);
        assert_eq!((resting(), mtp()), ("adb", false));
    }
}
