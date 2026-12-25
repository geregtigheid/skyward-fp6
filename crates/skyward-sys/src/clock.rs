use anyhow::{anyhow, bail, Result};

/// The vendor persist partition, where Android's time daemon keeps how far
/// the real time runs ahead of the phone's real-time clock.
pub const PERSIST: &str = "/dev/block/by-name/persist";

/// Where the recovery mounts persist while it reads, read-only, when it is
/// not mounted already.
pub const MOUNT: &str = "/skyward/persist";

/// The time daemon's offset for the time of day, relative to persist's root:
/// milliseconds as a little-endian u64.
pub const OFFSET: &str = "time/ats_2";

/// Where the time daemon keeps the same offset on phones that keep it in
/// the data partition instead, as it does unless
/// persist.vendor.delta_time.enable is set, the FP6 among
/// them: readable once the data partition and its shared keys are open.
pub const DATA_OFFSET: &str = "/data/vendor/time/ats_2";

/// Whether the clock was set from persist when the recovery started.
#[cfg(target_os = "android")]
static SET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The real-time clock's count of seconds. On Qualcomm phones it runs from
/// whenever the PMIC last lost power, and Android never sets it.
pub const RTC: &str = "/sys/class/rtc/rtc0/since_epoch";

/// The offset an ats_ file holds, in milliseconds. A daemon that never had
/// the time stores none, and nothing can be told from the RTC alone.
pub fn offset(bytes: &[u8]) -> Result<u64> {
    let raw: [u8; 8] = bytes.try_into().map_err(|_| anyhow!("an offset is 8 bytes, this one is {}", bytes.len()))?;
    match u64::from_le_bytes(raw) {
        0 => bail!("the time daemon has stored no offset yet"),
        ms => Ok(ms),
    }
}

/// The real time, in Unix milliseconds, from the RTC's count of seconds and
/// the time daemon's offset.
pub fn wall(rtc_s: u64, offset_ms: u64) -> u64 {
    rtc_s * 1000 + offset_ms
}

/// Set the system clock to the real time and return it, in Unix
/// milliseconds: the RTC's count plus the offset Android left on persist.
#[cfg(target_os = "android")]
pub fn set_from_rtc() -> Result<u64> {
    use anyhow::Context;
    use std::fs;
    use std::path::Path;
    // An earlier run of the recovery service may have left persist mounted
    // where the phone's own programs use it, writable, and then it cannot
    // be mounted read-only besides.
    let read = match skyward_block::mount::points_of(skyward_block::devnum(PERSIST)?)?.first() {
        Some(at) => fs::read(at.join(OFFSET)).with_context(|| format!("read persist's {OFFSET}")),
        None => {
            let mount = Path::new(MOUNT);
            fs::create_dir_all(mount).with_context(|| format!("make {}", mount.display()))?;
            skyward_block::mount::mount_ro(Path::new(PERSIST), mount)?;
            let read = fs::read(mount.join(OFFSET)).with_context(|| format!("read persist's {OFFSET}"));
            skyward_block::mount::umount(mount)?;
            read
        }
    };
    let now = set(offset(&read?)?)?;
    SET.store(true, std::sync::atomic::Ordering::Relaxed);
    set_how(How::Android);
    Ok(now)
}

/// Where the recovery keeps the time set by hand, against the RTC's count
/// at that moment: on /metadata, which a restart keeps.
pub const KEPT: &str = "/metadata/skyward/clock";

/// How the clock came to be set, as far as the recovery knows: the time is
/// known only when the system's own offset or the user said what it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// Not known: the RTC's count from where it last began, which on these
    /// phones is when the battery was last connected.
    Unknown = 0,
    /// The RTC with the offset Android's time daemon keeps.
    Android = 1,
    /// The time the user set, carried on by the RTC since.
    ByHand = 2,
}

static HOW: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(How::Unknown as u8);

/// How the clock is set now.
pub fn how() -> How {
    match HOW.load(std::sync::atomic::Ordering::Relaxed) {
        1 => How::Android,
        2 => How::ByHand,
        _ => How::Unknown,
    }
}

#[cfg(target_os = "android")]
fn set_how(how: How) {
    HOW.store(how as u8, std::sync::atomic::Ordering::Relaxed);
}

/// The time set by hand, kept against the RTC: the RTC's count and the
/// real time at a moment the recovery knew both, in seconds, and when the
/// user last set it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pair {
    pub rtc: u64,
    pub real: i64,
    pub set: i64,
}

impl Pair {
    /// The pair as kept; none for anything else.
    pub fn read(text: &str) -> Option<Pair> {
        let mut rtc = None;
        let (mut real, mut set) = (None, None);
        for line in text.lines() {
            match line.split_once('=') {
                Some(("rtc", v)) => rtc = v.trim().parse().ok(),
                Some(("real", v)) => real = v.trim().parse().ok(),
                Some(("set", v)) => set = v.trim().parse().ok(),
                _ => {}
            }
        }
        Some(Pair { rtc: rtc?, real: real?, set: set? })
    }

    pub fn text(&self) -> String {
        format!("rtc={}\nreal={}\nset={}\n", self.rtc, self.real, self.set)
    }

    /// The real time now, the RTC counting `rtc_now`: the time kept, on by
    /// as much as the RTC has counted since. None where the RTC counts less
    /// than it did then: it began again, as when the battery was
    /// disconnected, and the time is not known.
    pub fn now(&self, rtc_now: u64) -> Option<i64> {
        (rtc_now >= self.rtc).then(|| self.real + (rtc_now - self.rtc) as i64)
    }
}

/// The RTC's count, in seconds.
pub fn rtc() -> Result<u64> {
    use anyhow::Context;
    let text = std::fs::read_to_string(RTC).with_context(|| format!("read {RTC}"))?;
    text.trim().parse().with_context(|| format!("{RTC} holds {text:?}"))
}

/// Set the system clock to `unix` seconds, the time the user set or the
/// one kept carried on: the RTC is left as it is.
#[cfg(target_os = "android")]
pub fn set_unix(unix: i64, by_hand: bool) -> Result<()> {
    use anyhow::Context;
    let ts = libc::timespec { tv_sec: unix as libc::time_t, tv_nsec: 0 };
    if unsafe { libc::clock_settime(libc::CLOCK_REALTIME, &ts) } != 0 {
        return Err(std::io::Error::last_os_error()).context("set the system clock");
    }
    if by_hand {
        set_how(How::ByHand);
    }
    Ok(())
}

/// Set the system clock as [`set_from_rtc`] does, from the offset the time
/// daemon keeps in the data partition, where persist held none when the
/// recovery started; none when the clock was set then.
#[cfg(target_os = "android")]
pub fn set_from_data() -> Result<Option<u64>> {
    use anyhow::Context;
    if SET.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(None);
    }
    let held = std::fs::read(DATA_OFFSET).with_context(|| format!("read {DATA_OFFSET}"))?;
    let now = set(offset(&held)?)?;
    SET.store(true, std::sync::atomic::Ordering::Relaxed);
    set_how(How::Android);
    Ok(Some(now))
}

/// Set the system clock to the RTC's count plus `offset_ms`, and return the
/// time set, in Unix milliseconds.
#[cfg(target_os = "android")]
fn set(offset_ms: u64) -> Result<u64> {
    use anyhow::Context;
    use std::fs;
    let rtc = fs::read_to_string(RTC).with_context(|| format!("read {RTC}"))?;
    let rtc_s: u64 = rtc.trim().parse().with_context(|| format!("{RTC} holds {rtc:?}"))?;
    let now = wall(rtc_s, offset_ms);
    let ts = libc::timespec { tv_sec: (now / 1000) as libc::time_t, tv_nsec: ((now % 1000) * 1_000_000) as libc::c_long };
    if unsafe { libc::clock_settime(libc::CLOCK_REALTIME, &ts) } != 0 {
        return Err(std::io::Error::last_os_error()).context("set the system clock");
    }
    Ok(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_offset_and_the_rtc_make_the_time() {
        // A 13 Ultra on 2026-10-19: its RTC had counted 411912 seconds and
        // ats_2 held 1791968239417 ms; the computer's clock said
        // 1792380150 at that moment.
        let held = 1_791_968_239_417u64.to_le_bytes();
        let now = wall(411_912, offset(&held).unwrap());
        assert!(now / 1000 >= 1_792_380_150 && now / 1000 <= 1_792_380_152, "{now}");
    }

    #[test]
    fn an_offset_never_stored_or_cut_short_is_refused() {
        assert!(offset(&[0; 8]).is_err());
        assert!(offset(&[1, 2, 3]).is_err());
    }

    /// The time set by hand goes on with the RTC, and is not known once the
    /// RTC began again: on the FP6 it went from 203298 s to 56878 s between
    /// two of dev3's starts, the battery disconnected.
    #[test]
    fn the_time_set_by_hand_goes_on_with_the_rtc_and_is_lost_when_it_begins_again() {
        let set_at = 1_796_000_000; // 2026-11-29
        let pair = Pair { rtc: 203_298, real: set_at, set: set_at };
        assert_eq!(pair.now(203_298), Some(set_at));
        assert_eq!(pair.now(203_298 + 3_600), Some(set_at + 3_600), "an hour on");
        assert_eq!(pair.now(56_878), None, "the RTC began again");
        assert_eq!(Pair::read(&pair.text()), Some(pair));
        assert_eq!(Pair::read("rtc=1\nreal=2\n"), None, "one cut short is no pair");
        assert_eq!(Pair::read("rtc=x\nreal=2\nset=3\n"), None);
    }
}
