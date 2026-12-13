//! The picker's screen takeover: the workspace it puts behind the picker on
//! the invoking monitor, the bar it hides, and the calls that put both back.
//!
//! Two workspaces are involved, and both are needed: Hyprland draws a
//! monitor's *active* workspace and then a shown special workspace over it
//! (the render path draws the workspace's windows, the special dim and then
//! the special workspaces), so an empty special alone leaves the user's
//! windows on screen. The picker therefore shows its own special workspace
//! (the state `hyprctl -j monitors` reports while the picker owns the monitor)
//! *and* switches the active workspace to an empty named one, which is what
//! actually takes the windows away. Neither enters the normal numbering, and
//! Hyprland destroys both when the picker gives the monitor back.
//!
//! The decision is pure — what the monitor showed before is captured once, on
//! open, and [`restore`] turns it back into the dispatchers to run on close —
//! so every close path (Escape, an outside click, `pilo close`, another panel
//! replacing the picker, the output going away) restores the same state, once.

use crate::config;
use crate::services::compositor;

/// What the invoking monitor showed before the picker took it over.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PickerScreen {
    /// The output the picker took.
    pub monitor: String,
    /// The workspace it showed, as a dispatcher selector (`3`, `name:code`).
    pub workspace: String,
    /// The special workspace it had open, by the bare name the dispatcher
    /// takes (`""` is Hyprland's default special workspace); `None` when it
    /// showed none.
    pub special: Option<String>,
    /// Whether the bar was hidden before the picker opened.
    pub bar_hidden: bool,
}

/// The bare name `set_special_workspace` takes, from the full name
/// `monitors -j` reports: `special:foo` is `foo`, Hyprland's default special
/// workspace (named just `special`) is `""`, and nothing shown is `None`.
pub fn special_arg(full: &str) -> Option<String> {
    if full.is_empty() {
        return None;
    }
    Some(full.strip_prefix("special:").unwrap_or("").to_string())
}

/// The dispatchers that give the monitor to the picker: the picker's special
/// workspace, then an empty named workspace under it.
pub fn open_calls(s: &PickerScreen) -> Vec<String> {
    if s.monitor.is_empty() {
        return Vec::new();
    }
    vec![
        format!("m:set_special_workspace({:?})", config::PICKER_WORKSPACE),
        format!(
            "m:set_workspace({:?})",
            format!("name:{}", config::PICKER_WORKSPACE)
        ),
    ]
}

/// The whole transition as one `hyprctl eval`, against the monitor named once:
/// two processes would let a frame render between the calls — on open the
/// picker's special over the user's windows, on close theirs over the picker's
/// empty workspace.
pub fn chunk(monitor: &str, calls: &[String]) -> Option<String> {
    if monitor.is_empty() || calls.is_empty() {
        return None;
    }
    // `hyprctl eval` takes an expression, so the statements ride in a function
    // that is called at once.
    Some(format!(
        "(function() local m = hl.get_monitor({monitor:?}); {} end)()",
        calls.join("; ")
    ))
}

/// What a close has to put back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restore {
    /// Compositor dispatchers, in order.
    pub calls: Vec<String>,
    /// The bar was revealed before opening, so it comes back with its usual
    /// reveal. A bar that was auto-hidden stays hidden.
    pub reveal_bar: bool,
}

/// The dispatchers that give the monitor back: the workspace it showed, then
/// its special workspace exactly as it was — shown again if it was, cleared
/// if it was not (the picker's own special is what is showing meanwhile, and
/// it is empty, so the workspace coming back first shows nothing over it).
pub fn restore(s: &PickerScreen) -> Restore {
    if s.monitor.is_empty() {
        return Restore {
            calls: Vec::new(),
            reveal_bar: !s.bar_hidden,
        };
    }
    let special = match &s.special {
        Some(name) => format!("m:set_special_workspace({name:?})"),
        None => "m:set_special_workspace(nil)".to_string(),
    };
    Restore {
        calls: vec![format!("m:set_workspace({:?})", s.workspace), special],
        reveal_bar: !s.bar_hidden,
    }
}

/// A pilo that was killed while the picker owned a monitor leaves it on
/// `picker` (and on `special:picker`): at startup any monitor still showing
/// either is put back on its first normal workspace, with that special
/// cleared. Read from the compositor, so it needs nothing written down.
pub fn recover() {
    let Some(screens) = compositor::monitor_screens() else {
        return;
    };
    for (monitor, workspace, special) in screens {
        let on_picker = workspace == format!("name:{}", config::PICKER_WORKSPACE);
        let stranded_special = special == format!("special:{}", config::PICKER_WORKSPACE);
        if !on_picker && !stranded_special {
            continue;
        }
        if on_picker {
            let back = compositor::first_normal_workspace(&monitor).unwrap_or_else(|| "1".into());
            compositor::eval(format!(
                "hl.get_monitor({monitor:?}):set_workspace({back:?})"
            ));
        }
        if stranded_special {
            compositor::eval(format!(
                "hl.get_monitor({monitor:?}):set_special_workspace(nil)"
            ));
        }
    }
}

impl PickerScreen {
    /// Capture the monitor's state as it is right now: read live from the
    /// compositor, never from a polled copy that may be a second old.
    pub fn capture(monitor: &str, bar_hidden: bool) -> Option<Self> {
        let (workspace, special) = compositor::monitor_screen(monitor)?;
        Some(Self {
            monitor: monitor.to_string(),
            workspace,
            special: special_arg(&special),
            bar_hidden,
        })
    }

    /// Take the monitor in one compositor round trip.
    pub fn take(&self) {
        if let Some(c) = chunk(&self.monitor, &open_calls(self)) {
            compositor::eval(c);
        }
    }

    /// Give it back in one compositor round trip.
    pub fn give_back(&self) -> Restore {
        let r = restore(self);
        if let Some(c) = chunk(&self.monitor, &r.calls) {
            compositor::eval(c);
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(special: Option<&str>, bar_hidden: bool) -> PickerScreen {
        PickerScreen {
            monitor: "DP-1".into(),
            workspace: "3".into(),
            special: special.map(str::to_string),
            bar_hidden,
        }
    }

    #[test]
    fn the_special_name_is_the_bare_one_hyprland_takes() {
        assert_eq!(special_arg(""), None, "nothing shown");
        assert_eq!(
            special_arg("special"),
            Some(String::new()),
            "the default special workspace has no name of its own"
        );
        assert_eq!(
            special_arg("special:scratchpad").as_deref(),
            Some("scratchpad")
        );
    }

    #[test]
    fn opening_shows_the_pickers_special_and_an_empty_workspace_under_it() {
        let calls = open_calls(&screen(None, false));
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(
            calls[0].contains("set_special_workspace(\"picker\")"),
            "the picker's own special workspace is what monitors -j shows: {calls:?}"
        );
        assert!(
            calls[1].contains("set_workspace(\"name:picker\")"),
            "the empty workspace under it is what hides the windows: {calls:?}"
        );
        // Nothing at all when there is no monitor to take.
        assert!(open_calls(&PickerScreen::default()).is_empty());
    }

    #[test]
    fn a_transition_is_one_compositor_round_trip() {
        // Two processes could let a frame render between the calls: on open
        // the picker's special over the user's windows, on close theirs over
        // the picker's empty workspace.
        let s = screen(Some("scratchpad"), false);
        let open = chunk(&s.monitor, &open_calls(&s)).expect("one chunk");
        let back = chunk(&s.monitor, &restore(&s).calls).expect("one chunk");
        for (c, calls) in [(open, open_calls(&s)), (back, restore(&s).calls)] {
            assert!(
                c.contains(&format!("hl.get_monitor({:?})", s.monitor)),
                "the monitor is named once: {c}"
            );
            let first = c.find(&calls[0]).expect("the first call");
            let second = c.find(&calls[1]).expect("the second call");
            assert!(first < second, "in order: {c}");
            assert!(!c.contains("hyprctl"), "one eval: {c}");
        }
        assert!(chunk("", &open_calls(&s)).is_none(), "no monitor, no chunk");
    }

    #[test]
    fn a_special_workspace_that_was_shown_comes_back() {
        let r = restore(&screen(Some("scratchpad"), false));
        assert_eq!(r.calls.len(), 2);
        assert!(
            r.calls[0].contains("set_workspace(\"3\")"),
            "the workspace first, then the special over it: {:?}",
            r.calls
        );
        assert!(
            r.calls[1].contains("set_special_workspace(\"scratchpad\")"),
            "shown again, not cleared: {:?}",
            r.calls
        );
    }

    #[test]
    fn the_default_special_workspace_comes_back_too() {
        let r = restore(&screen(Some(""), false));
        assert!(
            r.calls[1].contains("set_special_workspace(\"\")"),
            "an empty name is Hyprland's default special workspace: {:?}",
            r.calls
        );
        assert!(r.calls[0].contains("set_workspace(\"3\")"));
    }

    #[test]
    fn a_monitor_without_a_special_gets_none_back() {
        let r = restore(&screen(None, false));
        assert!(r.calls[0].contains("set_workspace(\"3\")"));
        assert!(
            r.calls[1].contains("set_special_workspace(nil)"),
            "nothing to put back, so the picker's special is cleared: {:?}",
            r.calls
        );
    }

    #[test]
    fn the_bar_comes_back_only_if_it_was_revealed() {
        assert!(restore(&screen(None, false)).reveal_bar);
        assert!(
            !restore(&screen(None, true)).reveal_bar,
            "an auto-hidden bar stays hidden"
        );
    }

    #[test]
    fn a_named_workspace_is_restored_by_name() {
        let mut s = screen(None, false);
        s.workspace = "name:code".into();
        assert!(restore(&s).calls[0].contains("set_workspace(\"name:code\")"));
    }

    #[test]
    fn a_close_restores_once_because_the_state_is_taken() {
        // `AppState::leave_picker_screen` holds the screen in an `Option` and
        // takes it, so a second close of the same picker has nothing to put
        // back — whichever path gets there first (Escape, a click, IPC, a
        // replacement panel) does the restore.
        let mut held = Some(screen(Some("scratchpad"), false));
        assert!(held.take().is_some(), "the first close restores");
        assert!(held.take().is_none(), "the second has nothing left");
    }

    #[test]
    fn a_vanished_monitor_restores_nothing_but_the_bar() {
        let r = restore(&PickerScreen::default());
        assert!(r.calls.is_empty());
        assert!(
            r.reveal_bar,
            "the bar is pilo's own, whatever the output did"
        );
    }
}
