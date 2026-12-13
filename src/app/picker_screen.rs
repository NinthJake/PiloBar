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
//!
//! The takeover is also written down (`$XDG_STATE_HOME/pilo/picker.json`)
//! while it is in force: a pilo that is killed mid-picker cannot put the
//! monitor back itself, and the stateless repair at the next start only knows
//! where a monitor *may* go (its lowest numbered workspace), not the one it
//! showed. The file is the truth when it is there; the stateless rule is only
//! the fallback for a start that finds no usable file.

use std::path::PathBuf;

use crate::config;
use crate::services::compositor;

/// The picker's own name for one takeover: the fixed prefix and this
/// process's id, so it can never be a name a user gave a workspace. Only one
/// pilo can run, so the live takeover's name is unique; the state file carries
/// it across a crash, where the dead process's name is what the monitor still
/// shows.
pub fn unique_name() -> String {
    format!("{}-{}", config::PICKER_WORKSPACE, std::process::id())
}

/// What the invoking monitor showed before the picker took it over.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PickerScreen {
    /// The output the picker took.
    pub monitor: String,
    /// The picker's own workspace/special name for this takeover
    /// (`pilo-picker-<pid>`), as written down in the state file.
    pub name: String,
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
    let name = s.takeover_name();
    vec![
        format!("m:set_special_workspace({name:?})"),
        format!("m:set_workspace({:?})", format!("name:{name}")),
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
    /// The output the calls are for (they are written against `m`, the monitor
    /// [`chunk`] names).
    pub monitor: String,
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
///
/// The order is the one that cannot show the user's windows under the picker's
/// empty special longer than the switch itself: the workspace comes back under
/// the special, and the special's own state replaces it at once. Both
/// statements ride one `hyprctl eval` ([`chunk`]), so no frame renders between
/// them; T30 runs this after the fill has landed the wallpaper and the bar, so
/// the switch is the last thing the user sees.
pub fn restore(s: &PickerScreen) -> Restore {
    if s.monitor.is_empty() {
        return Restore {
            monitor: String::new(),
            calls: Vec::new(),
            reveal_bar: !s.bar_hidden,
        };
    }
    let special = match &s.special {
        Some(name) => format!("m:set_special_workspace({name:?})"),
        None => "m:set_special_workspace(nil)".to_string(),
    };
    Restore {
        monitor: s.monitor.clone(),
        calls: vec![format!("m:set_workspace({:?})", s.workspace), special],
        reveal_bar: !s.bar_hidden,
    }
}

// ------------------------------------------------------------ state file --

/// Where the takeover is written down while it is in force
/// (`$XDG_STATE_HOME/pilo/picker.json`).
fn state_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("pilo/picker.json"))
}

fn remember(s: &PickerScreen) {
    let Some(path) = state_file() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let body = serde_json::json!({
        "monitor": s.monitor,
        "name": s.takeover_name(),
        "workspace": s.workspace,
        "special": s.special,
        "bar_hidden": s.bar_hidden,
    })
    .to_string();
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, body).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

fn forget() {
    if let Some(path) = state_file() {
        let _ = std::fs::remove_file(path);
    }
}

fn remembered() -> Option<PickerScreen> {
    let path = state_file()?;
    let body = std::fs::read_to_string(path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&body).ok()?;
    let monitor = v["monitor"].as_str().unwrap_or_default();
    let workspace = v["workspace"].as_str().unwrap_or_default();
    if monitor.is_empty() || workspace.is_empty() {
        return None;
    }
    Some(PickerScreen {
        monitor: monitor.to_string(),
        // A file written before the name was unique recorded the fixed one;
        // it is still matched exactly, never by prefix.
        name: v["name"]
            .as_str()
            .filter(|n| !n.is_empty())
            .unwrap_or(config::PICKER_WORKSPACE)
            .to_string(),
        workspace: workspace.to_string(),
        special: v["special"].as_str().map(str::to_string),
        bar_hidden: v["bar_hidden"].as_bool().unwrap_or(false),
    })
}

// -------------------------------------------------------------- recovery --

/// Whether a workspace (`name:…`) or special (`special:…`) entry as
/// `monitors -j` reports it is one the picker made: the exact `name` the
/// state file recorded, or — for a start with no usable file — any name with
/// the picker's prefix *and its separator*. A user workspace called exactly
/// `pilo-picker` has no separator, so it is never one of the picker's.
fn picker_made(full: &str, kind: &str, name: Option<&str>) -> bool {
    let Some(rest) = full.strip_prefix(kind) else {
        return false;
    };
    match name {
        Some(name) => rest == name,
        None => rest.starts_with(&format!("{}-", config::PICKER_WORKSPACE)),
    }
}

/// Whether these are the picker's own workspace and special: what a monitor
/// left behind by a killed pilo still shows.
fn on_picker(s: &PickerScreen, workspace: &str, special: &str) -> bool {
    picker_made(workspace, "name:", Some(&s.name))
        || picker_made(special, "special:", Some(&s.name))
}

/// What a start puts back, given what the file remembers (`None` when there
/// is no usable file) and what the monitors show now.
///
/// The file wins: it names the workspace and the special the monitor had
/// before the crash, so both come back exactly. Only without it (or with a
/// file whose monitor has since moved on) is the stateless rule used, and it
/// is deliberately narrow: a monitor showing a workspace *and* a special with
/// the picker's prefix (`pilo-picker-`) is pilo's (a crash leaves both, a
/// clean close leaves neither), so it goes back to its lowest numbered
/// workspace and the special is cleared. A workspace a user made and called
/// `pilo-picker` is theirs: pilo never makes a name without the `-<pid>`
/// suffix, so it is never matched, let alone moved.
pub fn recovery(
    recalled: Option<PickerScreen>,
    screens: &[(String, String, String)],
    first_normal: &dyn Fn(&str) -> Option<String>,
) -> Vec<Restore> {
    // The file wins, but only for a monitor that really still shows the
    // picker: a stale file from an old crash must not yank a monitor the user
    // has since moved.
    if let Some(recalled) = recalled {
        let still_taken = screens
            .iter()
            .any(|(m, ws, sp)| *m == recalled.monitor && on_picker(&recalled, ws, sp));
        if still_taken {
            return vec![restore(&recalled)];
        }
    }
    let mut out = Vec::new();
    for (monitor, workspace, special) in screens {
        let stranded_special = picker_made(special, "special:", None);
        let mut calls = Vec::new();
        if picker_made(workspace, "name:", None) && stranded_special {
            let back = first_normal(monitor).unwrap_or_else(|| "1".into());
            calls.push(format!("m:set_workspace({back:?})"));
        }
        if stranded_special {
            calls.push("m:set_special_workspace(nil)".to_string());
        }
        if calls.is_empty() {
            continue;
        }
        out.push(Restore {
            monitor: monitor.clone(),
            calls,
            // A fresh start takes the bar's state from the settings.
            reveal_bar: true,
        });
    }
    out
}

/// Put back a monitor a previous pilo left on the picker's workspace. Called
/// once at startup, before anything is drawn.
pub fn recover() {
    let Some(screens) = compositor::monitor_screens() else {
        return;
    };
    let recalled = remembered();
    let plan = recovery(
        recalled.clone(),
        &screens,
        &compositor::first_normal_workspace,
    );
    for r in plan {
        if let Some(c) = chunk(&r.monitor, &r.calls) {
            compositor::eval(c);
        }
    }
    // Dropped only after the dispatchers, and only once its monitor is here to
    // be put back: an unplugged output keeps the file for its return. A file
    // whose monitor has moved on is stale and goes.
    let back = recalled
        .as_ref()
        .is_none_or(|s| screens.iter().any(|(m, _, _)| *m == s.monitor));
    if back {
        forget();
    }
}

// -------------------------------------------------------------- takeover --

impl PickerScreen {
    /// The picker's own name for this takeover: `pilo-picker-<pid>`, built
    /// once here and carried in the state file; the name recovered from a
    /// crash is the recorded one, not this process's.
    pub fn takeover_name(&self) -> String {
        if self.name.is_empty() {
            unique_name()
        } else {
            self.name.clone()
        }
    }

    /// Capture the monitor's state as it is right now: read live from the
    /// compositor, never from a polled copy that may be a second old.
    pub fn capture(monitor: &str, bar_hidden: bool) -> Option<Self> {
        let (workspace, special) = compositor::monitor_screen(monitor)?;
        Some(Self {
            monitor: monitor.to_string(),
            name: unique_name(),
            workspace,
            special: special_arg(&special),
            bar_hidden,
        })
    }

    /// Take the monitor in one compositor round trip, and write the takeover
    /// down so a restart can undo it.
    pub fn take(&self) {
        remember(self);
        if let Some(c) = chunk(&self.monitor, &open_calls(self)) {
            compositor::eval(c);
        }
    }
}

/// The takeover the app holds while the picker owns a monitor.
///
/// Holding it in one place is what makes the restore run exactly once: every
/// close path — Escape, an outside click, `pilo close`, another panel
/// replacing the picker, the output going away — ends in
/// `AppState::leave_picker_screen`, which is a [`Takeover::release`], so
/// whichever path gets there first puts the monitor back and the others find
/// nothing left to do.
#[derive(Default)]
pub struct Takeover(Option<PickerScreen>);

impl Takeover {
    /// Take `monitor` for the picker, if the compositor can say what it shows.
    pub fn capture(&mut self, monitor: &str, bar_hidden: bool) -> bool {
        if self.0.is_some() {
            return false;
        }
        let Some(screen) = PickerScreen::capture(monitor, bar_hidden) else {
            return false;
        };
        screen.take();
        self.0 = Some(screen);
        true
    }

    /// Hold a screen without touching the compositor (the tests and the
    /// startup repair need no takeover).
    pub fn hold(&mut self, mut screen: PickerScreen) {
        if screen.name.is_empty() {
            screen.name = unique_name();
        }
        self.0 = Some(screen);
    }

    pub fn screen(&self) -> Option<&PickerScreen> {
        self.0.as_ref()
    }

    pub fn is_held(&self) -> bool {
        self.0.is_some()
    }

    /// The picker holds a monitor whose bar was auto-hidden before it opened:
    /// nothing may bring the bar back until the picker lets go.
    pub fn hides_bar(&self) -> bool {
        self.0.as_ref().is_some_and(|s| s.bar_hidden)
    }

    /// Give the monitor back: `run` gets the dispatchers (one compositor
    /// round trip) and the takeover is forgotten only after them, so a pilo
    /// killed inside that window still finds it written down. The second
    /// caller finds nothing.
    pub fn release(&mut self, run: impl FnOnce(&Restore)) -> Option<Restore> {
        let screen = self.0.take()?;
        let restore = restore(&screen);
        run(&restore);
        forget();
        Some(restore)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(special: Option<&str>, bar_hidden: bool) -> PickerScreen {
        PickerScreen {
            monitor: "DP-1".into(),
            name: unique_name(),
            workspace: "3".into(),
            special: special.map(str::to_string),
            bar_hidden,
        }
    }

    fn taken(special: Option<&str>, bar_hidden: bool) -> Takeover {
        let mut t = Takeover::default();
        t.hold(screen(special, bar_hidden));
        t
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
        let s = screen(None, false);
        let name = s.takeover_name();
        assert!(
            name.starts_with("pilo-picker-"),
            "the name carries the pid, so no user workspace is called it: {name}"
        );
        let calls = open_calls(&s);
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(
            calls[0].contains(&format!("set_special_workspace({name:?})")),
            "the picker's own special workspace is what monitors -j shows: {calls:?}"
        );
        assert!(
            calls[1].contains(&format!("set_workspace({:?})", format!("name:{name}"))),
            "the empty workspace under it is what hides the windows: {calls:?}"
        );
        // Nothing at all when there is no monitor to take.
        assert!(open_calls(&PickerScreen::default()).is_empty());
    }

    #[test]
    fn the_picker_workspace_is_named_so_it_is_never_a_users() {
        // `picker` was a name a user could have a workspace or a special
        // called; every pilo start would have moved or cleared it.
        assert_eq!(config::PICKER_WORKSPACE, "pilo-picker");
        let first = |_: &str| Some("3".to_string());
        assert!(
            recovery(
                None,
                &[("DP-1".into(), "name:picker".into(), String::new())],
                &first
            )
            .is_empty(),
            "a workspace the user called picker is theirs"
        );
        // Even the prefix on its own is the user's to use: pilo's names carry
        // the `-<pid>` separator, so an empty named `pilo-picker` was never
        // one of its takeovers (a crash leaves the workspace *and* its special).
        assert!(
            recovery(
                None,
                &[("DP-1".into(), "name:pilo-picker".into(), String::new())],
                &first
            )
            .is_empty(),
            "and so is a workspace the user called exactly pilo-picker"
        );
        assert!(
            recovery(
                None,
                &[(
                    "DP-1".into(),
                    "name:pilo-picker".into(),
                    "special:pilo-picker".into()
                )],
                &first
            )
            .is_empty(),
            "a special called exactly pilo-picker is not the picker's either"
        );
        // What a crash does leave is the workspace and the special with the
        // separator, and that monitor is put back.
        let plan = recovery(
            None,
            &[(
                "DP-1".into(),
                "name:pilo-picker-4242".into(),
                "special:pilo-picker-4242".into(),
            )],
            &first,
        );
        assert_eq!(plan.len(), 1, "{plan:?}");
        assert!(
            plan[0].calls[0].contains("set_workspace(\"3\")"),
            "the picker's own workspace is moved back: {:?}",
            plan[0].calls
        );
        assert!(
            plan[0].calls[1].contains("set_special_workspace(nil)"),
            "and its special cleared: {:?}",
            plan[0].calls
        );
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
        assert_eq!(r.monitor, "DP-1", "the calls are for that monitor");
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
        assert!(!taken(None, false).hides_bar());
        assert!(taken(None, true).hides_bar(), "nothing may reveal it");
    }

    #[test]
    fn a_named_workspace_is_restored_by_name() {
        let mut s = screen(None, false);
        s.workspace = "name:code".into();
        assert!(restore(&s).calls[0].contains("set_workspace(\"name:code\")"));
    }

    #[test]
    fn a_close_restores_once_whichever_path_gets_there_first() {
        // Every close path — Escape, an outside click, `pilo close`, another
        // panel replacing the picker, the fade's last step — ends in
        // `AppState::leave_picker_screen`, which is this release. The state is
        // taken, so the second path has nothing to put back.
        let mut t = taken(Some("scratchpad"), false);
        let mut ran = Vec::new();
        let first = t.release(|r| ran.extend(r.calls.clone()));
        assert!(first.is_some(), "the first close restores");
        assert_eq!(ran.len(), 2, "the workspace and the special: {ran:?}");
        assert!(
            t.release(|r| ran.extend(r.calls.clone())).is_none(),
            "the second close has nothing left"
        );
        assert_eq!(ran.len(), 2, "and runs nothing again");
        assert!(!t.is_held());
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

    #[test]
    fn recover_restores_the_takeover_the_file_remembered() {
        // What the monitor showed before the crash, not where a stateless
        // repair would guess.
        let recalled = PickerScreen {
            monitor: "DP-1".into(),
            name: "pilo-picker-4242".into(),
            workspace: "name:code".into(),
            special: Some("scratchpad".into()),
            bar_hidden: true,
        };
        let screens = vec![(
            "DP-1".to_string(),
            "name:pilo-picker-4242".to_string(),
            "special:pilo-picker-4242".to_string(),
        )];
        let first = |_: &str| Some("1".to_string());
        let plan = recovery(Some(recalled.clone()), &screens, &first);
        assert_eq!(plan.len(), 1, "{plan:?}");
        assert_eq!(plan[0].monitor, "DP-1");
        assert!(
            plan[0].calls[0].contains("set_workspace(\"name:code\")"),
            "the saved workspace comes back, not the lowest number: {:?}",
            plan[0].calls
        );
        assert!(
            plan[0].calls[1].contains("set_special_workspace(\"scratchpad\")"),
            "and the special exactly as it was: {:?}",
            plan[0].calls
        );
        // The file names the takeover it wrote down, not this process's: a
        // monitor still on another name is not the one that crashed.
        let screens = vec![(
            "DP-1".to_string(),
            "name:pilo-picker-7777".to_string(),
            "special:pilo-picker-7777".to_string(),
        )];
        let plan = recovery(Some(recalled), &screens, &|_| Some("2".to_string()));
        assert_eq!(plan.len(), 1, "{plan:?}");
        assert!(
            plan[0].calls[0].contains("set_workspace(\"2\")"),
            "a monitor showing another takeover's name falls to the stateless rule: {:?}",
            plan[0].calls
        );
    }

    #[test]
    fn recover_without_a_file_uses_the_lowest_numbered_workspace() {
        let screens = vec![(
            "DP-1".to_string(),
            "name:pilo-picker-4242".to_string(),
            "special:pilo-picker-4242".to_string(),
        )];
        let first = |m: &str| (m == "DP-1").then(|| "7".to_string());
        let plan = recovery(None, &screens, &first);
        assert_eq!(plan.len(), 1, "{plan:?}");
        assert!(
            plan[0].calls[0].contains("set_workspace(\"7\")"),
            "the monitor's own lowest workspace: {:?}",
            plan[0].calls
        );
        assert!(
            plan[0].calls[1].contains("set_special_workspace(nil)"),
            "and the stranded special cleared: {:?}",
            plan[0].calls
        );
        // With nothing to go back to, workspace 1 rather than nothing.
        let plan = recovery(None, &screens, &|_| None);
        assert!(
            plan[0].calls[0].contains("set_workspace(\"1\")"),
            "{plan:?}"
        );
    }

    #[test]
    fn recover_clears_a_stranded_special_alone() {
        let screens = vec![(
            "DP-1".to_string(),
            "2".to_string(),
            "special:pilo-picker-4242".to_string(),
        )];
        let asked = std::cell::Cell::new(false);
        let plan = recovery(None, &screens, &|_| {
            asked.set(true);
            Some("1".to_string())
        });
        assert_eq!(plan.len(), 1);
        assert_eq!(
            plan[0].calls,
            vec!["m:set_special_workspace(nil)".to_string()],
            "the workspace was already the user's"
        );
        assert!(
            !asked.get(),
            "no workspace lookup for a monitor that needs none"
        );
    }

    #[test]
    fn recover_ignores_a_stale_file() {
        let recalled = screen(None, false);
        let screens = vec![("DP-1".to_string(), "2".to_string(), String::new())];
        let plan = recovery(Some(recalled), &screens, &|_| Some("2".to_string()));
        assert!(plan.is_empty(), "{plan:?}");
    }

    #[test]
    fn recover_leaves_a_normal_monitor_alone() {
        let screens = vec![
            ("DP-1".to_string(), "2".to_string(), String::new()),
            ("DP-2".to_string(), "1".to_string(), String::new()),
        ];
        assert!(recovery(None, &screens, &|_| None).is_empty());
    }

    /// A round trip through the real file path, with `XDG_STATE_HOME` pointed
    /// at a throwaway directory so the user's state is never touched.
    #[test]
    fn the_takeover_is_written_down_and_forgotten() {
        static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("pilo-picker-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp state dir");
        let old = std::env::var_os("XDG_STATE_HOME");
        std::env::set_var("XDG_STATE_HOME", &dir);

        let s = screen(Some("scratchpad"), true);
        assert_eq!(remembered(), None, "nothing written yet");
        remember(&s);
        assert_eq!(remembered(), Some(s.clone()), "the whole takeover goes in");
        assert!(
            dir.join("pilo/picker.json").is_file(),
            "at $XDG_STATE_HOME/pilo/picker.json"
        );
        let body = std::fs::read_to_string(dir.join("pilo/picker.json")).expect("the state file");
        assert!(
            body.contains(&format!("\"name\":{:?}", s.takeover_name())),
            "the name this takeover made is written down for the next start: {body}"
        );
        forget();
        assert_eq!(remembered(), None, "and is gone after the dispatchers");

        match old {
            Some(v) => std::env::set_var("XDG_STATE_HOME", v),
            None => std::env::remove_var("XDG_STATE_HOME"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
