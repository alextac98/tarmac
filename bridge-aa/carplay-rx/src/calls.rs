//! Resolve a combined steering-wheel button using this CarPlay session's calls.
use catplay_csm::msg::{CallStateUpdate, CallStateUpdateStatus as Status};
use catplay_hid::{MediaButton, TelephonyButton};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallState {
    Idle,
    Active,
    Held,
    Ringing,
    Disconnecting,
    Unknown,
}

/// CarPlay can report phone ownership before iAP2 sends a detailed call
/// update. Either source can veto playback, and silence doesn't mean idle.
#[derive(Clone, Copy, Default)]
pub struct PhoneStatus {
    pub call: Option<CallState>,
    pub in_call_mode: Option<bool>,
}

impl PhoneStatus {
    /// An open telephony stream vetoes playback even if mode and status
    /// updates lag behind. It cannot distinguish ringing from an active call.
    pub fn with_audio(mut self, active: bool) -> Self {
        if active {
            self.in_call_mode = Some(true);
        }
        self
    }

    fn idle(self) -> bool {
        match self.call {
            Some(CallState::Idle) => self.in_call_mode != Some(true),
            None => self.in_call_mode == Some(false),
            _ => false,
        }
    }

    /// Android Auto PhoneStatus. Clear the radio's list when we have no
    /// actionable details. That alone never enables the playback shortcut.
    pub fn radio_state(self) -> u8 {
        match self.call {
            Some(CallState::Active) => 1,
            Some(CallState::Held) => 2,
            Some(CallState::Ringing) => 4,
            _ => 0,
        }
    }

    pub fn end_subscription(&mut self) {
        // An old idle mode must not override a call when iAP2 disappears.
        if self.call.is_some_and(|state| state != CallState::Idle) {
            self.in_call_mode = None;
        }
        self.call = None;
    }
}

/// A waiting call can ring while another is active. Keep only the opaque
/// identifiers needed to remove the right call when it disconnects.
#[derive(Default)]
pub struct Calls {
    current: Vec<(String, CallState)>,
    overflow: bool,
}

impl Calls {
    pub fn update(&mut self, update: &CallStateUpdate) -> CallState {
        use CallState::*;
        let id = update.call_uuid.as_deref().unwrap_or_default();
        // An anonymous update can only replace the anonymous call. Never
        // clear an identified active or waiting call on a missing UUID.
        self.current.retain(|(key, _)| key != id);
        let state = match update.status {
            Status::Ringing => Ringing,
            Status::Sending | Status::Connecting | Status::Active => Active,
            Status::Held => Held,
            Status::Disconnecting => Disconnecting,
            Status::Disconnected => Idle,
            Status::Unknown => Unknown,
        };
        if state != Idle {
            if self.current.len() >= 8 {
                // Once a call is unaccounted for, wait for a new session.
                self.overflow = true;
            } else {
                self.current.push((id.to_owned(), state));
            }
        }
        if self.overflow {
            return Unknown;
        }
        [Ringing, Unknown, Active, Held, Disconnecting]
            .into_iter()
            .find(|state| self.current.iter().any(|(_, s)| s == state))
            .unwrap_or(Idle)
    }
}

#[derive(Default)]
pub struct CallButton {
    last_call_key: Option<(u8, Instant)>,
    media_pressed: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Button {
    Phone(TelephonyButton),
    Media(MediaButton),
}

impl CallButton {
    pub fn press(
        &mut self,
        key: u8,
        phone: PhoneStatus,
        play_pause: bool,
        now: Instant,
    ) -> Option<Button> {
        use Button::{Media, Phone};
        const SHARED: u8 = 0x80;
        const CLUSTER: u8 = 0x81;
        let button = match key {
            // A call can start between the down and up events.
            0 if std::mem::take(&mut self.media_pressed) => return Some(Media(MediaButton::None)),
            SHARED if play_pause && phone.idle() => Media(MediaButton::PlayPause),
            // A cluster action can still be queued when the call ends.
            CLUSTER if phone.radio_state() == 0 => return None,
            SHARED | CLUSTER if phone.call == Some(CallState::Active) => {
                Phone(TelephonyButton::Drop)
            }
            // Preserve Hook Switch when the iPhone supplies no status.
            SHARED | CLUSTER => Phone(TelephonyButton::HookSwitch),
            1 | 3 => Phone(key.into()),
            0 | 2 | 4 => {
                self.media_pressed = false;
                return Some(Phone(key.into()));
            }
            _ => return None,
        };
        // A radio can report the same press on InputSource and PhoneStatus.
        // Don't let the second event hang up a call we just answered.
        if let Some((previous, last)) = self.last_call_key
            && (matches!(previous, SHARED | CLUSTER) || matches!(key, SHARED | CLUSTER))
            && now.duration_since(last) < Duration::from_millis(300)
        {
            return None;
        }
        self.last_call_key = Some((key, now));
        self.media_pressed = matches!(button, Media(_));
        Some(button)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Button::{Media, Phone};

    fn update(id: &str, status: Status) -> CallStateUpdate {
        CallStateUpdate {
            status,
            call_uuid: Some(id.into()),
            ..Default::default()
        }
    }

    #[test]
    fn play_pause_requires_an_idle_phone_and_the_shared_key() {
        let unknown = PhoneStatus::default();
        let idle = PhoneStatus {
            call: Some(CallState::Idle),
            ..unknown
        };
        let press = |key, status, enabled| {
            CallButton::default().press(key, status, enabled, Instant::now())
        };
        let hook = Some(Phone(TelephonyButton::HookSwitch));
        assert_eq!(press(0x80, unknown, true), hook);
        assert_eq!(press(0x80, idle, false), hook);
        assert_eq!(press(0x80, idle.with_audio(true), true), hook);
        assert_eq!(
            press(0x80, idle.with_audio(false), true),
            Some(Media(MediaButton::PlayPause))
        );
        assert_eq!(press(0x81, idle, true), None);
        assert_eq!(press(0x81, unknown, true), None);
        assert_eq!(press(1, idle, true), hook);
        assert_eq!(press(3, idle, true), Some(Phone(TelephonyButton::Drop)));
        assert_eq!(
            press(
                0x80,
                PhoneStatus {
                    in_call_mode: Some(true),
                    ..idle
                },
                true
            ),
            hook
        );
        let ringing = PhoneStatus {
            call: Some(CallState::Ringing),
            in_call_mode: Some(false),
        };
        assert_eq!(press(0x80, ringing, true), hook);
    }

    #[test]
    fn repeated_idle_presses_toggle_once_each_with_or_without_key_up() {
        let idle = PhoneStatus {
            call: None,
            in_call_mode: Some(false),
        };
        let mut button = CallButton::default();
        let start = Instant::now();
        let mut press = |ms, key| button.press(key, idle, true, start + Duration::from_millis(ms));
        assert_eq!(press(0, 0x80), Some(Media(MediaButton::PlayPause)));
        assert_eq!(press(30, 0x80), None);
        assert_eq!(press(900, 0x80), Some(Media(MediaButton::PlayPause)));
        assert_eq!(press(940, 0), Some(Media(MediaButton::None)));
    }

    #[test]
    fn uncertain_state_never_authorizes_a_toggle_or_a_drop() {
        let mut calls = Calls::default();
        for status in [Status::Disconnecting, Status::Unknown, Status::Ringing] {
            let mut phone = PhoneStatus {
                call: Some(calls.update(&update("a", status))),
                in_call_mode: Some(false),
            };
            assert_eq!(
                CallButton::default().press(0x80, phone, true, Instant::now()),
                Some(Phone(TelephonyButton::HookSwitch))
            );
            phone.end_subscription();
            assert!(!phone.idle());
            assert_eq!(phone.radio_state(), 0);
        }
        // An untracked call must not become idle when the tracked calls end.
        for id in 0..9 {
            calls.update(&update(&id.to_string(), Status::Active));
        }
        for id in 0..9 {
            assert_eq!(
                calls.update(&update(&id.to_string(), Status::Disconnected)),
                CallState::Unknown
            );
        }
    }

    #[test]
    fn cluster_press_requires_live_call_details() {
        let mut button = CallButton::default();
        let now = Instant::now();
        let mut phone = PhoneStatus {
            call: Some(CallState::Ringing),
            in_call_mode: Some(false),
        };
        assert_eq!(
            button.press(0x81, phone, true, now),
            Some(Phone(TelephonyButton::HookSwitch))
        );
        phone.call = Some(CallState::Active);
        assert_eq!(
            button.press(0x80, phone, true, now + Duration::from_millis(50)),
            None
        );
        assert_eq!(
            button.press(0x81, phone, true, now + Duration::from_secs(1)),
            Some(Phone(TelephonyButton::Drop))
        );
        phone.call = Some(CallState::Idle);
        assert_eq!(
            button.press(0x81, phone, true, now + Duration::from_secs(2)),
            None
        );
    }

    #[test]
    fn shared_press_answers_then_ends_once() {
        let mut calls = Calls::default();
        let mut button = CallButton::default();
        let start = Instant::now();
        let mut report = |ms, key, state| {
            button.press(
                key,
                PhoneStatus {
                    call: Some(state),
                    in_call_mode: None,
                },
                true,
                start + Duration::from_millis(ms),
            )
        };
        let ringing = calls.update(&update("a", Status::Ringing));
        assert_eq!(
            report(0, 0x80, ringing),
            Some(Phone(TelephonyButton::HookSwitch))
        );
        assert_eq!(report(20, 0, ringing), Some(Phone(TelephonyButton::Up)));
        let active = calls.update(&update("a", Status::Active));
        assert_eq!(report(60, 0x81, active), None);
        assert_eq!(
            report(1000, 0x80, active),
            Some(Phone(TelephonyButton::Drop))
        );
        assert_eq!(report(1020, 0, active), Some(Phone(TelephonyButton::Up)));
        let idle = calls.update(&update("a", Status::Disconnected));
        assert_eq!(idle, CallState::Idle);
        assert_eq!(
            report(2000, 0x80, idle),
            Some(Media(MediaButton::PlayPause))
        );
        assert_eq!(report(2020, 0, ringing), Some(Media(MediaButton::None)));
        assert_eq!(report(3000, 3, ringing), Some(Phone(TelephonyButton::Drop)));
        assert_eq!(
            report(4000, 1, active),
            Some(Phone(TelephonyButton::HookSwitch))
        );
        assert_eq!(report(4050, 0x80, active), None);
        assert_eq!(report(4100, 4, active), Some(Phone(TelephonyButton::Mute)));
        assert_eq!(report(4200, 5, active), None);
    }

    #[test]
    fn incoming_takes_priority_over_active_and_held_calls() {
        let mut calls = Calls::default();
        assert_eq!(
            calls.update(&update("a", Status::Sending)),
            CallState::Active
        );
        assert_eq!(
            calls.update(&update("b", Status::Ringing)),
            CallState::Ringing
        );
        assert_eq!(
            calls.update(&update("a", Status::Active)),
            CallState::Ringing
        );
        assert_eq!(calls.update(&update("a", Status::Held)), CallState::Ringing);
        assert_eq!(
            calls.update(&update("b", Status::Connecting)),
            CallState::Active
        );
        let held = calls.update(&update("b", Status::Disconnecting));
        assert_eq!(held, CallState::Held);
        assert_eq!(
            CallButton::default().press(
                0x80,
                PhoneStatus {
                    call: Some(held),
                    in_call_mode: None
                },
                true,
                Instant::now()
            ),
            Some(Phone(TelephonyButton::HookSwitch))
        );
        assert_eq!(
            calls.update(&update("", Status::Disconnected)),
            CallState::Held
        );
        assert_eq!(
            calls.update(&update("b", Status::Disconnected)),
            CallState::Held
        );
        assert_eq!(
            calls.update(&update("a", Status::Disconnected)),
            CallState::Idle
        );
    }
}
