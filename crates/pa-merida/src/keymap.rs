//! Keymap: a table of bound keys with tier annotations.
//!
//! **Inner-circle** keys are the few important mode switches (ctrl-t,
//! ctrl-p, ctrl-shift-S, …). They are listened for from the first frame;
//! presses during loading go into a one-slot queue and are replayed when
//! the UI is ready.
//!
//! **Other** keys are every other binding. They are active only after the
//! UI is ready and are dropped during loading.
//!
//! ## Shift and the OS Ctrl/Alt swap
//!
//! gpui reports a pressed shift as `Modifiers.shift` and keeps `key`
//! lowercase (`Keystroke::parse("ctrl-shift-s")` and `"ctrl-S"` both give
//! `key="s"`, `shift=true`). Bindings therefore match on the lowercase key
//! plus the shift flag, never on an uppercase key.
//!
//! This machine swaps left Ctrl and left Alt (`ctrl:swap_lalt_lctl`). The
//! facet keys below are the SYSTEM-level ctrl-shift combination the user
//! confirmed. Pressed form: **Ctrl+Shift+<key>**. Because of the swap, the
//! physical key the user presses may arrive at the app as Alt; verify on the
//! live machine and rebind to `alt: true` here if the app sees Alt+Shift.

/// The tier a binding belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyTier {
    /// Mode-switch key: live from first frame, queued during loading.
    InnerCircle,
    /// All other bindings: active only when the UI is ready.
    Other,
}

/// One entry in the keymap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    /// Whether ctrl is held.
    pub ctrl: bool,
    /// Whether alt is held.
    pub alt: bool,
    /// Whether shift is held.
    pub shift: bool,
    /// The key string (e.g. `"t"`, `"escape"`, `"j"`). Always lowercase;
    /// shift is carried in [`Binding::shift`], not in the key case.
    pub key: &'static str,
    /// What this key does.
    pub action: Action,
    /// Tier: determines when this binding is active.
    pub tier: KeyTier,
}

/// Every user-visible action merida can dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    /// Enter tasklist full-screen mode (or return to chat if already in tasklist).
    ToggleTasklist,
    /// Open the command palette.
    TogglePalette,
    /// Return to chat mode from any overlay.
    ExitMode,
    /// Move selection down.
    MoveDown,
    /// Move selection up.
    MoveUp,
    /// Expand / collapse selected item.
    ToggleExpand,
    /// Send the composer draft.
    Send,
    /// Open or close the settings menu.
    ToggleSettings,
    /// Open or close the provider and model chooser.
    ToggleModelChooser,
    /// Open or close the session tree facet (ctrl-shift-S).
    ToggleSessionTree,
    /// Open or close the synopsis facet (ctrl-shift-Y).
    ToggleSynopsis,
    /// Cycle to the previous facet (ctrl-shift-left).
    PrevFacet,
    /// Cycle to the next facet (ctrl-shift-right).
    NextFacet,
    /// Open or close the help view (F1).
    ToggleHelp,
    /// Step the 3D graph demo's yaw by one cached orbit position.
    StepGraph3dYaw,
}

impl Action {
    /// Short description shown in the help view.
    #[must_use]
    pub fn describe(self) -> &'static str {
        match self {
            Action::ToggleTasklist => "tasklist",
            Action::TogglePalette => "command palette",
            Action::ExitMode => "back to chat",
            Action::MoveDown => "move down",
            Action::MoveUp => "move up",
            Action::ToggleExpand => "expand or collapse",
            Action::Send => "send message",
            Action::ToggleSettings => "settings menu",
            Action::ToggleModelChooser => "model chooser",
            Action::ToggleSessionTree => "session tree",
            Action::ToggleSynopsis => "synopsis",
            Action::PrevFacet => "previous facet",
            Action::NextFacet => "next facet",
            Action::ToggleHelp => "this help",
            Action::StepGraph3dYaw => "step 3d graph yaw",
        }
    }
}

/// One help line: the key as pressed, the key as the app sees it, and what it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpRow {
    pub pressed: String,
    pub app_sees: String,
    pub action: &'static str,
}

fn key_label(ctrl: bool, alt: bool, shift: bool, key: &str) -> String {
    let mut parts = Vec::new();
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    let key = if key.chars().count() == 1 {
        key.to_uppercase()
    } else {
        let mut chars = key.chars();
        chars
            .next()
            .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
    };
    parts.push(&key);
    parts.join("+")
}

/// The help rows, generated from [`BINDINGS`]. The OS swaps left Ctrl and
/// left Alt, so the pressed form swaps the two modifiers of the app form.
#[must_use]
pub fn help_rows() -> Vec<HelpRow> {
    BINDINGS
        .iter()
        .map(|b| HelpRow {
            pressed: key_label(b.alt, b.ctrl, b.shift, b.key),
            app_sees: key_label(b.ctrl, b.alt, b.shift, b.key),
            action: b.action.describe(),
        })
        .collect()
}

/// The full binding table.  Every inner-circle key MUST appear before any
/// other key with the same (ctrl, alt, shift, key) signature so `lookup`
/// picks the inner-circle entry.
pub const BINDINGS: &[Binding] = &[
    // ── inner circle ──────────────────────────────────────────────────────
    Binding {
        ctrl: true,
        alt: false,
        shift: false,
        key: "t",
        action: Action::ToggleTasklist,
        tier: KeyTier::InnerCircle,
    },
    Binding {
        ctrl: true,
        alt: false,
        shift: false,
        key: "p",
        action: Action::TogglePalette,
        tier: KeyTier::InnerCircle,
    },
    Binding {
        ctrl: false,
        alt: true,
        shift: false,
        key: "m",
        action: Action::ToggleModelChooser,
        tier: KeyTier::InnerCircle,
    },
    // Facet keys (user confirmed 2026-12-24): ctrl-shift is the SYSTEM-level
    // modifier for the session tree / synopsis / facet cycling. Pressed form
    // Ctrl+Shift+<key>; see module docs for the OS Ctrl/Alt swap caveat.
    Binding {
        ctrl: true,
        alt: false,
        shift: true,
        key: "s",
        action: Action::ToggleSessionTree,
        tier: KeyTier::InnerCircle,
    },
    Binding {
        ctrl: true,
        alt: false,
        shift: true,
        key: "y",
        action: Action::ToggleSynopsis,
        tier: KeyTier::InnerCircle,
    },
    Binding {
        ctrl: true,
        alt: false,
        shift: true,
        key: "left",
        action: Action::PrevFacet,
        tier: KeyTier::InnerCircle,
    },
    Binding {
        ctrl: true,
        alt: false,
        shift: true,
        key: "right",
        action: Action::NextFacet,
        tier: KeyTier::InnerCircle,
    },
    Binding {
        ctrl: false,
        alt: false,
        shift: false,
        key: "f1",
        action: Action::ToggleHelp,
        tier: KeyTier::InnerCircle,
    },
    // ── other ─────────────────────────────────────────────────────────────
    Binding {
        ctrl: false,
        alt: false,
        shift: false,
        key: "escape",
        action: Action::ExitMode,
        tier: KeyTier::Other,
    },
    Binding {
        ctrl: false,
        alt: false,
        shift: false,
        key: "j",
        action: Action::MoveDown,
        tier: KeyTier::Other,
    },
    Binding {
        ctrl: false,
        alt: false,
        shift: false,
        key: "down",
        action: Action::MoveDown,
        tier: KeyTier::Other,
    },
    Binding {
        ctrl: false,
        alt: false,
        shift: false,
        key: "k",
        action: Action::MoveUp,
        tier: KeyTier::Other,
    },
    Binding {
        ctrl: false,
        alt: false,
        shift: false,
        key: "up",
        action: Action::MoveUp,
        tier: KeyTier::Other,
    },
    Binding {
        ctrl: false,
        alt: false,
        shift: false,
        key: "enter",
        action: Action::ToggleExpand,
        tier: KeyTier::Other,
    },
    // ── gap-5: settings menu (ctrl-,) ─────────────────────────────────────
    // Not in the KEYBINDINGS-REQS.md keymap v1; ctrl-comma is the standard
    // settings shortcut (VSCode, Chrome) and does not clash with any tier.
    Binding {
        ctrl: true,
        alt: false,
        shift: false,
        key: ",",
        action: Action::ToggleSettings,
        tier: KeyTier::Other,
    },
    // Provisional 3D yaw. Pressed: Ctrl+Alt+R. App sees: Alt+Ctrl+R;
    // the OS swaps both modifiers, so the chord itself is unchanged.
    #[cfg(feature = "bevy-3d")]
    Binding {
        ctrl: true,
        alt: true,
        shift: false,
        key: "r",
        action: Action::StepGraph3dYaw,
        tier: KeyTier::Other,
    },
];

/// What the app receives when the user presses a binding with LEFT Ctrl and
/// Alt: this machine's OS swaps the two (`ctrl:swap_lalt_lctl`). The swap is
/// its own inverse.
#[must_use]
pub fn swap_ctrl_alt(ctrl: bool, alt: bool) -> (bool, bool) {
    (alt, ctrl)
}

/// Look up an action for a key event, as the app sees it or with ctrl and alt swapped
/// (left-hand presses on this keyboard). Returns `None` when the key is not bound.
#[must_use]
pub fn lookup(ctrl: bool, alt: bool, shift: bool, key: &str) -> Option<&'static Binding> {
    let find = |ctrl: bool, alt: bool| {
        BINDINGS
            .iter()
            .find(|b| b.ctrl == ctrl && b.alt == alt && b.shift == shift && b.key == key)
    };
    find(ctrl, alt).or_else(|| {
        let (swapped_ctrl, swapped_alt) = swap_ctrl_alt(ctrl, alt);
        find(swapped_ctrl, swapped_alt)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_t_is_inner_circle() {
        let b = lookup(true, false, false, "t").expect("ctrl-t must be bound");
        assert_eq!(b.action, Action::ToggleTasklist);
        assert_eq!(b.tier, KeyTier::InnerCircle);
    }

    #[test]
    fn alt_m_opens_the_model_chooser_from_the_first_frame() {
        let b = lookup(false, true, false, "m").expect("alt-m must be bound");
        assert_eq!(b.action, Action::ToggleModelChooser);
        assert_eq!(b.tier, KeyTier::InnerCircle);
    }

    #[test]
    fn ctrl_shift_s_is_the_session_tree_inner_circle() {
        let b = lookup(true, false, true, "s").expect("ctrl-shift-s must be bound");
        assert_eq!(b.action, Action::ToggleSessionTree);
        assert_eq!(b.tier, KeyTier::InnerCircle);
    }

    #[test]
    fn ctrl_shift_y_is_the_synopsis_inner_circle() {
        let b = lookup(true, false, true, "y").expect("ctrl-shift-y must be bound");
        assert_eq!(b.action, Action::ToggleSynopsis);
        assert_eq!(b.tier, KeyTier::InnerCircle);
    }

    #[test]
    fn facet_cycling_keys_are_inner_circle() {
        assert_eq!(
            lookup(true, false, true, "left")
                .expect("ctrl-shift-left")
                .action,
            Action::PrevFacet
        );
        assert_eq!(
            lookup(true, false, true, "right")
                .expect("ctrl-shift-right")
                .action,
            Action::NextFacet
        );
    }

    #[test]
    fn escape_is_other() {
        let b = lookup(false, false, false, "escape").expect("escape must be bound");
        assert_eq!(b.action, Action::ExitMode);
        assert_eq!(b.tier, KeyTier::Other);
    }

    #[test]
    fn unbound_key_returns_none() {
        assert!(lookup(false, false, false, "z").is_none());
    }

    #[test]
    fn shift_changes_the_binding() {
        // ctrl-s without shift is unbound; with shift it is the session tree.
        assert!(lookup(true, false, false, "s").is_none());
        assert!(lookup(true, false, true, "s").is_some());
    }

    #[test]
    fn all_inner_circle_keys_are_unique() {
        let inner: Vec<_> = BINDINGS
            .iter()
            .filter(|b| b.tier == KeyTier::InnerCircle)
            .collect();
        for (i, a) in inner.iter().enumerate() {
            for b in inner.iter().skip(i + 1) {
                assert!(
                    !(a.ctrl == b.ctrl && a.alt == b.alt && a.shift == b.shift && a.key == b.key),
                    "duplicate inner-circle binding for ctrl={} alt={} shift={} key={}",
                    a.ctrl,
                    a.alt,
                    a.shift,
                    a.key
                );
            }
        }
    }

    #[test]
    fn swap_ctrl_alt_exchanges_the_two_modifiers() {
        assert_eq!(
            [(false, false), (true, false), (false, true), (true, true)]
                .map(|(ctrl, alt)| swap_ctrl_alt(ctrl, alt)),
            [(false, false), (false, true), (true, false), (true, true)]
        );
    }

    #[test]
    fn no_binding_is_the_ctrl_alt_swap_of_another() {
        for (i, a) in BINDINGS.iter().enumerate() {
            for (j, b) in BINDINGS.iter().enumerate() {
                let (ctrl, alt) = swap_ctrl_alt(a.ctrl, a.alt);
                let swapped_twin =
                    b.ctrl == ctrl && b.alt == alt && b.shift == a.shift && b.key == a.key;
                assert!(
                    i == j || !swapped_twin,
                    "{} and {} differ only by the ctrl/alt swap",
                    a.key,
                    b.key
                );
            }
        }
    }
}
