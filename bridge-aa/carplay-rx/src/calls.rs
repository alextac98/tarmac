//! Resolve steering-wheel phone controls using this CarPlay session's calls.
use catplay_csm::msg::{CallStateUpdate, CallStateUpdateStatus as Status, HoldStatusUpdate};
use catplay_hid::{MediaButton, TelephonyButton};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallState {
    Idle,
    Connecting,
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
            Some(CallState::Connecting | CallState::Active) => 1,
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
/// identifiers needed to address a hold request or remove the right call.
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
            Status::Sending | Status::Connecting => Connecting,
            Status::Active => Active,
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
        [Ringing, Unknown, Connecting, Active, Held, Disconnecting]
            .into_iter()
            .find(|state| self.current.iter().any(|(_, s)| s == state))
            .unwrap_or(Idle)
    }

    // Don't guess which call to change during call waiting or a conference.
    // A missing UUID is usable only for a single call.
    pub fn hold_request(&self, hold: bool) -> Option<HoldStatusUpdate> {
        let [(id, state)] = self.current.as_slice() else {
            return None;
        };
        let expected = if hold {
            CallState::Active
        } else {
            CallState::Held
        };
        if self.overflow || *state != expected {
            return None;
        }
        Some(HoldStatusUpdate {
            hold_status: hold,
            call_uuid: (!id.is_empty()).then(|| id.clone()),
        })
    }
}

// aa_phone.c preserves the HID indices of dedicated CALL and ENDCALL keys.
const ANSWER: u8 = 1;
const END: u8 = 3;
const SHARED: u8 = 0x80;
const CLUSTER: u8 = 0x81;
const LONG_PRESS: u8 = 0x82;
const LONG_UP: u8 = 0x83;
const OTHER_UP: u8 = 0x85;
// Local timer only. Unlike a physical release this does not imply the
// radio supports key-up events.
const TAP_TIMEOUT: u8 = 0x84;
const LONG_PRESS_TIME: Duration = Duration::from_millis(600);
const MISSING_UP: Duration = Duration::from_millis(1500);
const STALE_PRESS: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq, Eq)]
pub enum Button {
    Phone(TelephonyButton),
    SetHold(bool),
    Media(MediaButton),
    OpenPhone,
}

#[derive(Default)]
enum PhoneKey {
    #[default]
    Up,
    Pending(Instant),
    Handled(Instant),
}

#[derive(Default)]
pub struct CallButton {
    last_call_key: Option<(u8, Instant)>,
    phone_key: PhoneKey,
    saw_release: bool,
}

impl CallButton {
    // Some radios send only key-down. Until we see a release, give the
    // radio time to signal a hold, then fall back to a tap. Once we know
    // the radio sends releases, a sustained down is itself a hold.
    pub async fn wait_for_decision(&self) -> u8 {
        let PhoneKey::Pending(start) = self.phone_key else {
            return std::future::pending().await;
        };
        let (delay, key) = if self.saw_release {
            (LONG_PRESS_TIME, LONG_PRESS)
        } else {
            (MISSING_UP, TAP_TIMEOUT)
        };
        tokio::time::sleep_until((start + delay).into()).await;
        key
    }

    pub fn press(
        &mut self,
        key: u8,
        phone: PhoneStatus,
        play_pause: bool,
        now: Instant,
    ) -> Option<Button> {
        use Button::{Media, OpenPhone, Phone, SetHold};
        match key {
            // End and mute releases clear HID without completing a phone tap.
            OTHER_UP => return Some(Phone(TelephonyButton::Up)),
            0 | LONG_UP | LONG_PRESS | TAP_TIMEOUT => {
                let previous = std::mem::take(&mut self.phone_key);
                if matches!(key, LONG_PRESS | TAP_TIMEOUT) {
                    // A timeout decides the tap but a late release still
                    // tells us the radio supports key-up on future presses.
                    self.phone_key = PhoneKey::Handled(now);
                } else if !matches!(previous, PhoneKey::Up) {
                    self.saw_release = true;
                }
                if let PhoneKey::Pending(start) = previous {
                    // Never reinterpret an idle press as answering a new call.
                    if !phone.idle() {
                        return None;
                    }
                    self.last_call_key = Some((SHARED, now));
                    return Some(match key {
                        LONG_PRESS | LONG_UP => OpenPhone,
                        0 if now.duration_since(start) >= LONG_PRESS_TIME => OpenPhone,
                        _ if play_pause => Media(MediaButton::PlayPause),
                        _ => Phone(TelephonyButton::HookSwitch),
                    });
                }
                if key != LONG_PRESS {
                    return (key != TAP_TIMEOUT).then_some(Phone(TelephonyButton::Up));
                }
                // Only idle presses can open Phone. A delayed long report
                // must never answer or hold a call that started meanwhile.
                if !phone.idle() {
                    return None;
                }
                if let PhoneKey::Handled(last) = previous
                    && (self.saw_release || now.duration_since(last) < MISSING_UP)
                {
                    return None;
                }
            }
            SHARED | ANSWER => {
                // Recover from a lost key-up after a quiet interval. Down-only
                // radios need a shorter gap between deliberate taps.
                let repeat_window = if self.saw_release {
                    STALE_PRESS
                } else {
                    LONG_PRESS_TIME
                };
                if let PhoneKey::Handled(last) = self.phone_key
                    && now.duration_since(last) < repeat_window
                {
                    self.phone_key = PhoneKey::Handled(now);
                    return None;
                }
                if matches!(self.phone_key, PhoneKey::Pending(_)) {
                    return None;
                }
                self.phone_key = PhoneKey::Handled(now);
            }
            // A cluster action can still be queued when the call ends.
            CLUSTER if phone.radio_state() == 0 => return None,
            CLUSTER | END => (),
            2 | 4 => return Some(Phone(key.into())),
            _ => return None,
        }
        // A radio can report the same press on InputSource and PhoneStatus.
        // Ignore echoes, but always allow a distinct press of the end key.
        if let Some((previous, last)) = self.last_call_key
            && (key != END || previous == END)
            && now.duration_since(last) < Duration::from_millis(300)
        {
            return None;
        }
        if matches!(key, SHARED | ANSWER) && phone.idle() {
            self.phone_key = PhoneKey::Pending(now);
            return None;
        }
        if matches!(self.phone_key, PhoneKey::Pending(_)) {
            self.phone_key = PhoneKey::Handled(now);
        }
        self.last_call_key = Some((key, now));
        Some(match key {
            END => Phone(TelephonyButton::Drop),
            LONG_PRESS => OpenPhone,
            // Flash can end the call. Only the dedicated end key may do that.
            _ => match phone.call {
                Some(CallState::Active) => SetHold(true),
                Some(CallState::Held) => SetHold(false),
                Some(CallState::Connecting | CallState::Disconnecting | CallState::Unknown) => {
                    return None;
                }
                _ => Phone(TelephonyButton::HookSwitch),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Button::{Media, OpenPhone, Phone, SetHold};

    fn update(id: &str, status: Status) -> CallStateUpdate {
        CallStateUpdate {
            status,
            call_uuid: Some(id.into()),
            ..Default::default()
        }
    }

    #[test]
    fn play_pause_requires_an_idle_phone_and_the_phone_key() {
        let unknown = PhoneStatus::default();
        let idle = PhoneStatus {
            call: Some(CallState::Idle),
            ..unknown
        };
        let press = |key, status, enabled| {
            let mut button = CallButton::default();
            let now = Instant::now();
            let down = button.press(key, status, enabled, now);
            if matches!(key, SHARED | ANSWER) && status.idle() {
                assert_eq!(down, None);
                button.press(0, status, enabled, now + Duration::from_millis(50))
            } else {
                down
            }
        };
        let hook = Some(Phone(TelephonyButton::HookSwitch));
        assert_eq!(press(0x80, unknown, true), hook);
        assert_eq!(press(0x80, idle, false), hook);
        assert_eq!(press(SHARED, idle.with_audio(true), true), hook);
        assert_eq!(press(SHARED, unknown.with_audio(true), false), hook);
        assert_eq!(
            press(0x80, idle.with_audio(false), true),
            Some(Media(MediaButton::PlayPause))
        );
        assert_eq!(press(0x81, idle, true), None);
        assert_eq!(press(0x81, unknown, true), None);
        assert_eq!(
            press(ANSWER, idle, true),
            Some(Media(MediaButton::PlayPause))
        );
        assert_eq!(press(ANSWER, idle, false), hook);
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

    const IDLE: PhoneStatus = PhoneStatus {
        call: None,
        in_call_mode: Some(false),
    };

    #[test]
    fn taps_wait_for_release_and_holds_open_phone_only_once() {
        let mut button = CallButton::default();
        let start = Instant::now();
        let mut press = |ms, key| button.press(key, IDLE, true, start + Duration::from_millis(ms));
        assert_eq!(press(0, SHARED), None);
        assert_eq!(press(30, SHARED), None);
        assert_eq!(press(90, 0), Some(Media(MediaButton::PlayPause)));
        assert_eq!(press(500, SHARED), None);
        assert_eq!(press(1100, LONG_PRESS), Some(OpenPhone));
        assert_eq!(press(1500, LONG_PRESS), None);
        assert_eq!(press(1600, LONG_UP), Some(Phone(TelephonyButton::Up)));
        assert_eq!(press(2000, ANSWER), None);
        assert_eq!(press(2050, LONG_UP), Some(OpenPhone));
        assert_eq!(press(2500, SHARED), None);
        assert_eq!(press(2550, 0), Some(Media(MediaButton::PlayPause)));
    }

    #[test]
    fn hold_works_without_a_long_flag_or_a_preceding_down() {
        for enabled in [true, false] {
            let mut button = CallButton::default();
            let now = Instant::now();
            assert_eq!(
                button.press(LONG_PRESS, IDLE, enabled, now),
                Some(OpenPhone)
            );
            button.press(0, IDLE, enabled, now);
            let next = now + Duration::from_secs(1);
            assert_eq!(button.press(SHARED, IDLE, enabled, next), None);
            assert_eq!(
                button.press(0, IDLE, enabled, next + LONG_PRESS_TIME),
                Some(OpenPhone)
            );
        }
    }

    #[tokio::test]
    async fn down_only_radios_still_toggle_and_releases_enable_timed_holds() {
        let mut button = CallButton::default();
        let now = Instant::now() - Duration::from_secs(5);
        assert_eq!(button.press(SHARED, IDLE, true, now - MISSING_UP), None);
        let timeout = button.wait_for_decision().await;
        assert_eq!(timeout, TAP_TIMEOUT);
        assert_eq!(
            button.press(timeout, IDLE, true, now),
            Some(Media(MediaButton::PlayPause))
        );
        let next = now + Duration::from_secs(1);
        assert_eq!(button.press(SHARED, IDLE, true, next), None);
        assert_eq!(
            button.press(TAP_TIMEOUT, IDLE, true, next + MISSING_UP),
            Some(Media(MediaButton::PlayPause))
        );
        let next = next + MISSING_UP;
        // Even a radio that releases after the tap timeout can teach us
        // to recognize the next long press while the key is still down.
        assert_eq!(
            button.press(LONG_UP, IDLE, true, next),
            Some(Phone(TelephonyButton::Up))
        );
        let next = next + Duration::from_secs(1);
        assert_eq!(button.press(SHARED, IDLE, true, next), None);
        let hold = button.wait_for_decision().await;
        assert_eq!(hold, LONG_PRESS);
        assert_eq!(
            button.press(hold, IDLE, true, next + LONG_PRESS_TIME),
            Some(OpenPhone)
        );
    }

    #[test]
    fn incoming_call_cannot_turn_an_idle_hold_into_a_call_command() {
        let now = Instant::now();
        for key in [0, LONG_PRESS, LONG_UP] {
            let mut button = CallButton::default();
            assert_eq!(button.press(SHARED, IDLE, true, now), None);
            let ringing = PhoneStatus {
                call: Some(CallState::Ringing),
                ..IDLE
            };
            assert_eq!(
                button.press(key, ringing, true, now + LONG_PRESS_TIME),
                None
            );
        }
    }

    #[test]
    fn a_long_press_after_answering_does_not_change_the_call() {
        let mut button = CallButton::default();
        let now = Instant::now();
        let ringing = PhoneStatus {
            call: Some(CallState::Ringing),
            ..IDLE
        };
        let active = PhoneStatus {
            call: Some(CallState::Active),
            ..IDLE
        };
        assert_eq!(
            button.press(SHARED, ringing, true, now),
            Some(Phone(TelephonyButton::HookSwitch))
        );
        assert_eq!(
            button.press(SHARED, active, true, now + Duration::from_millis(450)),
            None
        );
        assert_eq!(
            button.press(LONG_PRESS, active, true, now + LONG_PRESS_TIME),
            None
        );
        assert_eq!(
            button.press(LONG_UP, active, true, now + LONG_PRESS_TIME),
            Some(Phone(TelephonyButton::Up))
        );
        assert_eq!(
            button.press(SHARED, active, true, now + Duration::from_secs(1)),
            Some(SetHold(true))
        );
    }

    #[test]
    fn end_and_mute_releases_do_not_complete_or_change_phone_taps() {
        let mut button = CallButton::default();
        let now = Instant::now();
        let ring = PhoneStatus {
            call: Some(CallState::Ringing),
            ..IDLE
        };
        let active = PhoneStatus {
            call: Some(CallState::Active),
            ..IDLE
        };
        let mut press =
            |ms, key, phone| button.press(key, phone, true, now + Duration::from_millis(ms));
        assert_eq!(
            press(0, SHARED, ring),
            Some(Phone(TelephonyButton::HookSwitch))
        );
        assert_eq!(press(1000, END, active), Some(Phone(TelephonyButton::Drop)));
        assert_eq!(
            press(1100, OTHER_UP, active),
            Some(Phone(TelephonyButton::Up))
        );
        assert_eq!(press(2000, SHARED, IDLE), None);
        assert_eq!(press(2100, 4, IDLE), Some(Phone(TelephonyButton::Mute)));
        assert_eq!(
            press(2200, OTHER_UP, IDLE),
            Some(Phone(TelephonyButton::Up))
        );
        assert_eq!(
            press(3500, TAP_TIMEOUT, IDLE),
            Some(Media(MediaButton::PlayPause))
        );
        assert!(!button.saw_release);
    }

    #[test]
    fn a_lost_release_does_not_block_the_next_call() {
        let mut button = CallButton::default();
        let now = Instant::now();
        button.press(SHARED, IDLE, true, now);
        button.press(0, IDLE, true, now);
        let start = now + Duration::from_secs(1);
        assert_eq!(button.press(LONG_PRESS, IDLE, true, start), Some(OpenPhone));
        let ring = PhoneStatus {
            call: Some(CallState::Ringing),
            ..IDLE
        };
        assert_eq!(
            button.press(SHARED, ring, true, start + STALE_PRESS),
            Some(Phone(TelephonyButton::HookSwitch))
        );
    }

    #[test]
    fn down_only_radio_can_hold_with_a_second_tap_after_answering() {
        let mut button = CallButton::default();
        let now = Instant::now();
        let ring = PhoneStatus {
            call: Some(CallState::Ringing),
            ..IDLE
        };
        let active = PhoneStatus {
            call: Some(CallState::Active),
            ..IDLE
        };
        assert_eq!(
            button.press(SHARED, ring, true, now),
            Some(Phone(TelephonyButton::HookSwitch))
        );
        assert_eq!(
            button.press(SHARED, active, true, now + Duration::from_secs(1)),
            Some(SetHold(true))
        );
    }

    #[test]
    fn late_long_report_cannot_answer_after_an_idle_timeout() {
        let mut button = CallButton::default();
        let now = Instant::now();
        let ring = PhoneStatus {
            call: Some(CallState::Ringing),
            ..IDLE
        };
        assert_eq!(button.press(SHARED, IDLE, true, now), None);
        assert_eq!(
            button.press(TAP_TIMEOUT, ring, true, now + MISSING_UP),
            None
        );
        let late = now + Duration::from_secs(2);
        assert_eq!(button.press(LONG_PRESS, ring, true, late), None);
        button.press(LONG_UP, ring, true, late);
        assert!(button.saw_release);
    }

    #[test]
    fn repeats_cannot_hold_an_answered_call_until_the_key_is_released() {
        let mut button = CallButton::default();
        let now = Instant::now();
        let ring = PhoneStatus {
            call: Some(CallState::Ringing),
            ..IDLE
        };
        let active = PhoneStatus {
            call: Some(CallState::Active),
            ..IDLE
        };
        button.press(SHARED, IDLE, true, now);
        button.press(0, IDLE, true, now);
        let answer = now + Duration::from_secs(1);
        assert_eq!(
            button.press(SHARED, ring, true, answer),
            Some(Phone(TelephonyButton::HookSwitch))
        );
        let late = answer + Duration::from_secs(2);
        assert_eq!(button.press(SHARED, active, true, late), None);
        assert_eq!(
            button.press(LONG_PRESS, active, true, late + MISSING_UP),
            None
        );
        button.press(0, active, true, late + MISSING_UP);
        assert_eq!(
            button.press(SHARED, active, true, late + Duration::from_secs(2)),
            Some(SetHold(true))
        );
    }

    #[test]
    fn calls_in_transition_only_accept_the_end_key() {
        let mut calls = Calls::default();
        for status in [
            Status::Sending,
            Status::Connecting,
            Status::Disconnecting,
            Status::Unknown,
        ] {
            let mut phone = PhoneStatus {
                call: Some(calls.update(&update("a", status))),
                in_call_mode: Some(false),
            };
            for key in [SHARED, ANSWER, LONG_PRESS, CLUSTER] {
                let mut button = CallButton::default();
                let now = Instant::now();
                assert_eq!(button.press(key, phone, true, now), None);
                assert_eq!(
                    button.press(END, phone, true, now),
                    Some(Phone(TelephonyButton::Drop))
                );
            }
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
            Some(SetHold(true))
        );
        phone.call = Some(CallState::Idle);
        assert_eq!(
            button.press(0x81, phone, true, now + Duration::from_secs(2)),
            None
        );
    }

    #[test]
    fn shared_press_answers_holds_and_resumes_without_ending() {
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
        assert_eq!(report(1000, SHARED, active), Some(SetHold(true)));
        assert_eq!(report(1020, 0, active), Some(Phone(TelephonyButton::Up)));
        let held = calls.update(&update("a", Status::Held));
        assert_eq!(report(1500, SHARED, held), Some(SetHold(false)));
        assert_eq!(report(1520, 0, held), Some(Phone(TelephonyButton::Up)));
        let idle = calls.update(&update("a", Status::Disconnected));
        assert_eq!(idle, CallState::Idle);
        assert_eq!(report(2000, SHARED, idle), None);
        assert_eq!(report(2020, 0, ringing), None);
        assert_eq!(report(3000, 3, ringing), Some(Phone(TelephonyButton::Drop)));
        assert_eq!(report(4000, 1, active), Some(SetHold(true)));
        assert_eq!(report(4050, 0x80, active), None);
        assert_eq!(report(4100, 4, active), Some(Phone(TelephonyButton::Mute)));
        assert_eq!(report(4200, 5, active), None);
    }

    #[test]
    fn separate_end_key_declines_or_ends_even_just_after_a_phone_press() {
        use CallState::*;
        for (state, action) in [
            (Ringing, Phone(TelephonyButton::HookSwitch)),
            (Active, SetHold(true)),
            (Held, SetHold(false)),
        ] {
            for key in [ANSWER, SHARED] {
                let mut button = CallButton::default();
                let phone = PhoneStatus {
                    call: Some(state),
                    ..IDLE
                };
                let now = Instant::now();
                assert_eq!(button.press(key, phone, false, now).as_ref(), Some(&action));
                assert_eq!(
                    button.press(END, phone, false, now + Duration::from_millis(100)),
                    Some(Phone(TelephonyButton::Drop))
                );
                assert_eq!(
                    button.press(CLUSTER, phone, false, now + Duration::from_millis(150)),
                    None
                );
            }
        }
    }

    #[test]
    fn hold_requires_one_established_call_in_the_expected_state() {
        let mut calls = Calls::default();
        for state in [
            Status::Sending,
            Status::Connecting,
            Status::Ringing,
            Status::Disconnecting,
            Status::Unknown,
            Status::Disconnected,
        ] {
            calls.update(&update("a", state));
            assert!(calls.hold_request(true).is_none());
            assert!(calls.hold_request(false).is_none());
        }
        calls.update(&update("a", Status::Active));
        assert!(calls.hold_request(false).is_none());
        calls.update(&update("b", Status::Ringing));
        assert!(calls.hold_request(true).is_none());
        calls.update(&update("b", Status::Held));
        assert!(calls.hold_request(true).is_none());
        assert!(calls.hold_request(false).is_none());
        calls.update(&update("a", Status::Disconnected));
        assert_eq!(
            calls.hold_request(false).unwrap().call_uuid.as_deref(),
            Some("b")
        );
        calls.update(&update("b", Status::Disconnected));
        calls.update(&update("", Status::Active));
        assert!(calls.hold_request(true).unwrap().call_uuid.is_none());
    }

    #[test]
    fn incoming_takes_priority_over_active_and_held_calls() {
        let mut calls = Calls::default();
        assert_eq!(
            calls.update(&update("a", Status::Sending)),
            CallState::Connecting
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
            CallState::Connecting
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
            Some(SetHold(false))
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
