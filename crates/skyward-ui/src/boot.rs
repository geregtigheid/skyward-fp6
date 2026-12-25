//! Whether the pages are shown yet while the recovery starts with the
//! module that brings the touchscreen loading in the background (dev8.3),
//! as the loading and the panel's input device come, in whichever order
//! (dev8.4: the loading ending first, by a few milliseconds, was taken for
//! no panel at all, the keys put in charge and the log told so, though the
//! panel came up at once).

/// How long after its module has loaded the panel's input device may still
/// come: the kernel registers it before the module's load returns, and the
/// device node, and Skyward's look at it, come after.
pub const PANEL_AFTER_LOAD_MS: u64 = 2_000;

/// How long after the pages start the screen says the recovery is
/// starting, at most: past it, the keys work the pages until a panel comes.
pub const TOUCH_LIMIT_MS: u64 = 20_000;

/// What the screen does now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelWait {
    /// It goes on saying the recovery is starting.
    Wait,
    /// The panel is there and its module has loaded: the pages show,
    /// touched.
    Ready,
    /// The module has loaded and no panel came in the time after: the
    /// pages show, worked with the keys, until one comes.
    NoPanel,
    /// The module still loads, past the time allowed: the pages show,
    /// worked with the keys, until a panel comes.
    TimedOut,
}

/// Whether the screen says the recovery is starting as the pages start:
/// where the phone has a module loaded in the background and no panel is
/// there yet, whether its load has ended or not (dev8.4 review: a load
/// ended a moment before the pages started, the panel's device not yet
/// there, went past [`panel_wait`] to the pages shown at once, with no
/// panel).
pub fn wait_at_start(background_modules: bool, panel: bool) -> bool {
    background_modules && !panel
}

/// Whether to show the pages `elapsed_ms` after they started, the module
/// `loading` or loaded `since_loaded_ms` ago, the panel there or not.
pub fn panel_wait(elapsed_ms: u64, loading: bool, since_loaded_ms: Option<u64>, panel: bool) -> PanelWait {
    match (panel, loading) {
        (true, false) => PanelWait::Ready,
        // The panel is there, its driver still returning from its start.
        (true, true) if elapsed_ms < TOUCH_LIMIT_MS => PanelWait::Wait,
        (true, true) => PanelWait::Ready,
        (false, true) if elapsed_ms < TOUCH_LIMIT_MS => PanelWait::Wait,
        (false, true) => PanelWait::TimedOut,
        (false, false) => match since_loaded_ms {
            Some(after) if after >= PANEL_AFTER_LOAD_MS => PanelWait::NoPanel,
            _ if elapsed_ms >= TOUCH_LIMIT_MS + PANEL_AFTER_LOAD_MS => PanelWait::NoPanel,
            _ => PanelWait::Wait,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Steps of 10 ms from the pages' start: when the module's load ends,
    /// and when the panel is seen; what the screen does at each step,
    /// until the pages show, and when.
    fn run(loaded_at: Option<u64>, panel_at: Option<u64>) -> (PanelWait, u64) {
        let mut t = 0;
        loop {
            let loading = loaded_at.is_none_or(|at| t < at);
            let since = loaded_at.filter(|&at| t >= at).map(|at| t - at);
            let panel = panel_at.is_some_and(|at| t >= at);
            let w = panel_wait(t, loading, since, panel);
            if w != PanelWait::Wait {
                return (w, t);
            }
            t += 10;
            assert!(t < 60_000, "the screen waits for ever");
        }
    }

    #[test]
    fn the_panel_seen_a_moment_after_its_module_loaded_shows_the_pages_touched() {
        // dev8.3 acceptance A: loaded at 14.684 s, the panel there since
        // 14.679 s and seen by the loop only after.
        for lag in [0, 10, 20, 100, 500, 1_990] {
            assert_eq!(run(Some(8_000), Some(8_000 + lag)), (PanelWait::Ready, 8_000 + lag), "the panel seen {lag} ms after");
        }
    }

    #[test]
    fn the_panel_seen_before_its_module_returns_waits_for_the_load_to_end() {
        assert_eq!(run(Some(8_000), Some(7_990)), (PanelWait::Ready, 8_000));
        assert_eq!(run(Some(8_000), Some(100)), (PanelWait::Ready, 8_000));
    }

    #[test]
    fn a_module_that_brings_no_panel_gives_the_keys_charge_after_a_short_wait() {
        assert_eq!(run(Some(8_000), None), (PanelWait::NoPanel, 8_000 + PANEL_AFTER_LOAD_MS));
        assert_eq!(run(Some(0), None), (PanelWait::NoPanel, PANEL_AFTER_LOAD_MS), "a module loaded before the pages started");
        assert_eq!(run(Some(8_000), Some(8_000 + PANEL_AFTER_LOAD_MS + 50)).0, PanelWait::NoPanel, "a panel later than that comes to the pages shown");
    }

    #[test]
    fn a_module_still_loading_at_the_limit_gives_the_keys_charge() {
        assert_eq!(run(None, None), (PanelWait::TimedOut, TOUCH_LIMIT_MS));
        assert_eq!(run(Some(TOUCH_LIMIT_MS + 5_000), None), (PanelWait::TimedOut, TOUCH_LIMIT_MS));
        assert_eq!(run(None, Some(3_000)), (PanelWait::Ready, TOUCH_LIMIT_MS), "a panel there with its load not returned: shown at the limit, touched");
    }

    #[test]
    fn a_load_ended_before_the_pages_started_still_waits_for_its_panel() {
        assert!(wait_at_start(true, false), "loaded or loading, no panel yet: wait");
        assert!(!wait_at_start(true, true), "the panel there: the pages at once");
        assert!(!wait_at_start(false, false), "no module in the background: as before");
        // Seen loaded as the pages start, the panel's device a moment later.
        assert_eq!(run(Some(0), Some(50)), (PanelWait::Ready, 50));
    }

    #[test]
    fn the_pages_show_at_once_where_the_panel_and_its_module_are_there_already() {
        assert_eq!(run(Some(0), Some(0)), (PanelWait::Ready, 0));
    }
}
