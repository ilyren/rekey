//! Decides what a real key press does while a script with hotkeys or remaps runs.

use crate::script::{Key, Script, is_modifier};
use std::collections::{HashMap, HashSet};

#[derive(Debug, PartialEq)]
pub enum Reaction {
    Pass,
    Block,
    /// Block it and send this key instead.
    Send(Key),
    /// Block it and run this hotkey.
    Run(usize),
}

pub struct Triggers {
    remaps: HashMap<Key, Key>,
    /// Keys, and whether other modifiers may be held.
    hotkeys: Vec<(Vec<Key>, bool)>,
    // shortcut: goes stale if a key is released on the lock screen, fixed by tapping that key again
    held: HashSet<Key>,
    blocked: HashSet<Key>,
}

impl Triggers {
    pub fn new(script: &Script) -> Self {
        Triggers {
            remaps: script.remaps.iter().copied().collect(),
            hotkeys: script.hotkeys.iter().map(|h| (h.keys.clone(), h.any_modifiers)).collect(),
            held: HashSet::new(),
            blocked: HashSet::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.remaps.is_empty() && self.hotkeys.is_empty()
    }

    pub fn use_mouse(&self) -> bool {
        self.remaps.keys().chain(self.hotkeys.iter().flat_map(|h| &h.0)).any(|&key| key <= 6)
    }

    pub fn key_event(&mut self, key: Key, down: bool) -> Reaction {
        let was_held = if down { !self.held.insert(key) } else { self.held.remove(&key) };
        if let Some(&to) = self.remaps.get(&key) {
            // An "up" whose "down" came before the script started belongs to the original key.
            return if down || was_held { Reaction::Send(to) } else { Reaction::Pass };
        }
        if !down {
            return if self.blocked.remove(&key) { Reaction::Block } else { Reaction::Pass };
        }
        if was_held {
            return if self.blocked.contains(&key) { Reaction::Block } else { Reaction::Pass };
        }
        match self.find_hotkey(key) {
            Some(i) => {
                self.blocked.insert(key);
                Reaction::Run(i)
            }
            None => Reaction::Pass,
        }
    }

    /// Extra modifiers only match with a *, so `on x` leaves Ctrl+X alone. The most exact hotkey wins.
    fn find_hotkey(&self, key: Key) -> Option<usize> {
        let held: HashSet<Key> = self.held.iter().map(|k| *self.remaps.get(k).unwrap_or(k)).collect();
        let matches = |(keys, any_modifiers): &(Vec<Key>, bool)| {
            keys.last() == Some(&key)
                && keys.iter().all(|k| held.contains(k))
                && (*any_modifiers || held.iter().all(|k| !is_modifier(*k) || keys.contains(k)))
        };
        (0..self.hotkeys.len()).filter(|&i| matches(&self.hotkeys[i])).max_by_key(|&i| {
            let (keys, any_modifiers) = &self.hotkeys[i];
            (keys.len(), !any_modifiers)
        })
    }

    /// Remapped keys that are still held, to release when the script stops.
    pub fn held_remaps(&self) -> Vec<Key> {
        self.held.iter().filter_map(|key| self.remaps.get(key).copied()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::Reaction::*;
    use super::*;
    use crate::script::parse;

    const CTRL: Key = 0xA2;
    const CAPS: Key = 0x14;
    const X: Key = 0x58;

    fn triggers(text: &str) -> Triggers {
        Triggers::new(&parse(text).unwrap())
    }

    #[test]
    fn a_hotkey_runs_once_and_blocks_its_key() {
        let mut t = triggers("on x\nend");
        assert_eq!(t.key_event(X, true), Run(0));
        assert_eq!(t.key_event(X, true), Block);
        assert_eq!(t.key_event(X, false), Block);
        assert_eq!(t.key_event(X, true), Run(0));
        assert_eq!(t.key_event(0x59, true), Pass);
    }

    #[test]
    fn modifiers_have_to_match_exactly() {
        let mut t = triggers("on x\nend\non ctrl+x\nend");
        assert_eq!(t.key_event(CTRL, true), Pass);
        assert_eq!(t.key_event(X, true), Run(1));
        t.key_event(X, false);
        t.key_event(0xA0, true);
        assert_eq!(t.key_event(X, true), Pass);
        assert_eq!(t.key_event(X, false), Pass);
    }

    #[test]
    fn a_star_allows_other_modifiers() {
        let mut t = triggers("on x\nend\non *x\nend\non *ctrl+x\nend");
        let mut press_x = |t: &mut Triggers| {
            let reaction = t.key_event(X, true);
            t.key_event(X, false);
            reaction
        };
        assert_eq!(press_x(&mut t), Run(0));
        t.key_event(0xA0, true);
        assert_eq!(press_x(&mut t), Run(1));
        t.key_event(CTRL, true);
        assert_eq!(press_x(&mut t), Run(2));
    }

    #[test]
    fn remaps_replace_a_key_and_work_in_hotkeys() {
        let mut t = triggers("remap capslock ctrl\non ctrl+x\nend");
        assert_eq!(t.key_event(CAPS, false), Pass);
        assert_eq!(t.key_event(CAPS, true), Send(CTRL));
        assert_eq!(t.held_remaps(), [CTRL]);
        assert_eq!(t.key_event(X, true), Run(0));
        assert_eq!(t.key_event(CAPS, false), Send(CTRL));
        assert!(t.held_remaps().is_empty());
    }

    #[test]
    fn hooks_are_only_needed_for_what_the_script_uses() {
        // Script, whether it has no triggers, and whether one of them is a mouse button.
        for (text, empty, mouse) in [
            ("type a", true, false),
            ("on x\nend", false, false),
            ("remap a b", false, false),
            ("on ctrl+mouse5\nend", false, true),
            ("remap mouseleft a", false, true),
        ] {
            let t = triggers(text);
            assert_eq!((t.is_empty(), t.use_mouse()), (empty, mouse), "{text}");
        }
    }
}
