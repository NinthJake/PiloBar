//! Output identity: the slot a `wl_output` global binds into, and which of two
//! slots that turn out to name the same monitor survives.
//!
//! The compositor can announce one physical output twice (a boot-time
//! re-enumeration). Both globals are bound before either `wl_output.name`
//! arrives, so [`slot_for_global`] alone cannot see the duplicate; once the
//! names are in, [`duplicate_to_drop`] settles it. Both rules are pure so the
//! identity decisions can be tested without a compositor.

/// One output slot, as the identity rules see it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Slot {
    /// The slot has a live `wl_output` binding.
    pub connected: bool,
    /// The name from `wl_output.name`; empty until that event arrives.
    pub name: String,
    /// The slot already has its layer set (its bar surface exists).
    pub layers: bool,
}

/// The slot a newly announced `wl_output` global binds into: the first empty
/// slot, so a returning output reuses its old index and no other output's
/// surface ids move, or one past the end when all slots are taken.
pub fn slot_for_global(slots: &[Slot]) -> usize {
    slots
        .iter()
        .position(|s| !s.connected)
        .unwrap_or(slots.len())
}

/// `fresh` just received its `wl_output.name`: if another connected slot
/// already carries that name, one of them must go.
///
/// The slot that already has its layers survives; when both or neither do, the
/// oldest (lowest index) survives. Returns the slot to disconnect, or `None`
/// when the name is unique.
pub fn duplicate_to_drop(slots: &[Slot], fresh: usize) -> Option<usize> {
    let fresh_slot = slots.get(fresh)?;
    if !fresh_slot.connected || fresh_slot.name.is_empty() {
        return None;
    }
    let mut same: Vec<usize> = slots
        .iter()
        .enumerate()
        .filter(|(i, s)| {
            *i != fresh && s.connected && !s.name.is_empty() && s.name == fresh_slot.name
        })
        .map(|(i, _)| i)
        .collect();
    if same.is_empty() {
        return None;
    }
    same.push(fresh);
    // A slot that is already drawing its bar wins; ties go to the oldest.
    let survivor = *same
        .iter()
        .min_by_key(|&&i| (!slots[i].layers, i))
        .expect("`same` has at least the fresh slot");
    same.retain(|&i| i != survivor);
    Some(same[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new global is bound: take the slot `AppState::on_global` would use.
    fn bind(slots: &mut Vec<Slot>) -> usize {
        let idx = slot_for_global(slots);
        let fresh = Slot {
            connected: true,
            ..Slot::default()
        };
        if idx == slots.len() {
            slots.push(fresh);
        } else {
            slots[idx] = fresh;
        }
        idx
    }

    /// `wl_registry.global_remove`: the slot empties but stays in place.
    fn unplug(slots: &mut [Slot], idx: usize) {
        slots[idx] = Slot::default();
    }

    /// `wl_output.name` arrives and the duplicate rule settles the slot.
    fn name(slots: &mut Vec<Slot>, idx: usize, name: &str) {
        slots[idx].name = name.to_string();
        while let Some(drop) = duplicate_to_drop(slots, idx) {
            unplug(slots, drop);
            if drop == idx {
                break;
            }
        }
    }

    /// `setup_surfaces` / `on_output_ready`: every connected slot gets layers.
    fn make_layers(slots: &mut [Slot]) {
        for s in slots.iter_mut().filter(|s| s.connected) {
            s.layers = true;
        }
    }

    fn connected_names(slots: &[Slot]) -> Vec<&str> {
        slots
            .iter()
            .filter(|s| s.connected)
            .map(|s| s.name.as_str())
            .collect()
    }

    /// The report: two globals from one boot re-enumeration, both named the
    /// same monitor. Only one slot may be left to draw a bar.
    #[test]
    fn a_monitor_announced_twice_leaves_one_connected_slot() {
        let mut slots = vec![Slot::default(), Slot::default()];
        let first = bind(&mut slots);
        let second = bind(&mut slots);
        assert_ne!(first, second);

        name(&mut slots, first, "DP-1");
        name(&mut slots, second, "DP-1");

        assert_eq!(connected_names(&slots), ["DP-1"]);
        make_layers(&mut slots);
        assert_eq!(slots.iter().filter(|s| s.layers).count(), 1);
    }

    /// The surviving slot is the one already serving the screen; a fresh
    /// duplicate that has not drawn anything is discarded.
    #[test]
    fn the_slot_with_layers_survives() {
        let mut slots = vec![Slot::default()];
        let first = bind(&mut slots);
        name(&mut slots, first, "DP-1");
        make_layers(&mut slots);

        let dup = bind(&mut slots);
        name(&mut slots, dup, "DP-1");

        assert!(slots[first].connected && slots[first].layers);
        assert!(!slots[dup].connected);
        assert!(slots[dup].name.is_empty());
    }

    /// A plugin + replug of an output reuses the slot it had before, and the
    /// returning output is not mistaken for a duplicate once its name is in.
    #[test]
    fn unplug_and_replug_reuse_the_slot() {
        let mut slots = vec![Slot::default()];
        let first = bind(&mut slots);
        name(&mut slots, first, "DP-1");
        make_layers(&mut slots);

        unplug(&mut slots, first);
        let again = bind(&mut slots);
        assert_eq!(again, first, "the returning output takes its old slot");
        name(&mut slots, again, "DP-1");

        assert_eq!(connected_names(&slots), ["DP-1"]);
        assert!(slots[first].connected);
    }

    /// Two screens with different names are two outputs, not a duplicate.
    #[test]
    fn distinct_names_stay_distinct() {
        let mut slots = vec![Slot::default(), Slot::default()];
        let a = bind(&mut slots);
        let b = bind(&mut slots);
        name(&mut slots, a, "DP-1");
        name(&mut slots, b, "HDMI-A-1");

        assert_eq!(connected_names(&slots), ["DP-1", "HDMI-A-1"]);
        assert!(slots[a].connected && slots[b].connected);
    }

    /// A monitor that appears after startup gets a free slot and does not
    /// disturb the one already drawing (T10 behaviour).
    #[test]
    fn a_late_output_gets_its_own_slot() {
        let mut slots = vec![Slot::default()];
        let first = bind(&mut slots);
        name(&mut slots, first, "DP-1");
        make_layers(&mut slots);

        let late = bind(&mut slots);
        name(&mut slots, late, "DP-2");

        assert!(slots[first].connected && slots[first].layers);
        assert!(slots[late].connected);
        assert_eq!(connected_names(&slots), ["DP-1", "DP-2"]);
    }

    /// Unnamed or disconnected slots never resolve a duplicate: `Name` can
    /// arrive twice or out of order.
    #[test]
    fn only_named_connected_slots_are_compared() {
        let mut slots = vec![Slot::default()];
        let first = bind(&mut slots);
        assert_eq!(duplicate_to_drop(&slots, first), None);
        name(&mut slots, first, "DP-1");
        assert_eq!(duplicate_to_drop(&slots, first), None);
    }
}
