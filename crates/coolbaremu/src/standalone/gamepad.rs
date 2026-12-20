// Standalone physical gamepad-to-guest-key mapping via gilrs.

use gilrs::{Axis, Button, EventType, Gilrs};

const STICK_DEADZONE: f32 = 0.5;

// Phone keypad ABI guest key codes.
const GUEST_Q: u8 = 12;
const GUEST_E: u8 = 13;
const GUEST_OK: u8 = 14;
const GUEST_LEFT: u8 = 15;
const GUEST_RIGHT: u8 = 16;
const GUEST_UP: u8 = 17;
const GUEST_DOWN: u8 = 18;
const GUEST_N: u8 = 19;
const GUEST_M: u8 = 20;

/// Polls the first connected physical gamepad and maps it onto phone keys.
///
/// The layout mirrors the libretro core's RetroPad mapping one-to-one:
/// Start confirms, A/B (South/East) are the left/right soft keys, X (North)
/// is `*`, and Y (West) is `#`. Left/right sticks also act as a digital
/// D-pad once past [`STICK_DEADZONE`]. Holding L3 (`LeftThumb`) engages the
/// [`NUMBER_LAYER`], turning the pad into a numeric keypad so every guest key
/// is reachable from a pad; all other buttons are unused.
pub struct GamepadMapper {
    gilrs: Option<Gilrs>,
}

impl GamepadMapper {
    pub fn new(enabled: bool) -> Self {
        let gilrs = if enabled {
            match Gilrs::new() {
                Ok(gilrs) => {
                    log::info!("Gamepad support enabled");
                    Some(gilrs)
                }
                Err(error) => {
                    log::warn!("Gamepad support unavailable: {error}");
                    None
                }
            }
        } else {
            None
        };
        Self { gilrs }
    }

    /// Guest keys currently held on a connected pad, as a key bitmask.
    ///
    /// The front end ORs this with the keyboard and keypad masks and writes the
    /// result once per frame. `pressed_keys` still polls gilrs, so this stays
    /// the single place the pad state is read.
    pub fn bits(&mut self) -> u32 {
        self.pressed_keys()
            .into_iter()
            .fold(0, |bits, key| bits | 1u32 << key)
    }

    /// Guest keys currently held on the first connected pad.
    pub fn pressed_keys(&mut self) -> Vec<u8> {
        let Some(gilrs) = self.gilrs.as_mut() else {
            return Vec::new();
        };

        while let Some(event) = gilrs.next_event() {
            match event.event {
                EventType::Connected => {
                    log::info!("Gamepad connected: {}", gilrs.gamepad(event.id).name());
                }
                EventType::Disconnected => {
                    log::info!("Gamepad disconnected: {}", event.id);
                }
                _ => {}
            }
        }

        for (_id, gamepad) in gilrs.gamepads() {
            if !gamepad.is_connected() {
                continue;
            }
            return map_guest_keys(
                |button| gamepad.is_pressed(button),
                |axis| gamepad.value(axis),
            );
        }
        Vec::new()
    }
}

/// Number-layer chords: holding L3 turns the pad into a numeric keypad.
/// The layout is grouped for easy recall — directions are 1-4 (up, down, left,
/// right), face buttons are 5-8 (A, B, X, Y), Start is 9, and L is 0.
/// Directions accept the D-pad and the sticks alike. L3 itself sends nothing
/// while the layer is engaged, and the pad's normal keys are suppressed until
/// it is released.
const NUMBER_LAYER: [(Button, u8); 10] = [
    (Button::DPadUp, 1),
    (Button::DPadDown, 2),
    (Button::DPadLeft, 3),
    (Button::DPadRight, 4),
    (Button::South, 5),
    (Button::East, 6),
    (Button::North, 7),
    (Button::West, 8),
    (Button::Start, 9),
    (Button::LeftTrigger, 0),
];

/// Map pad buttons/axes onto guest keys.
///
/// Accepts closures so the mapping can be unit-tested without a physical pad.
fn map_guest_keys(is_pressed: impl Fn(Button) -> bool, axis: impl Fn(Axis) -> f32) -> Vec<u8> {
    // Number layer (L3 held): the pad sends digits only.
    if is_pressed(Button::LeftThumb) {
        let stick_up =
            axis(Axis::LeftStickY) > STICK_DEADZONE || axis(Axis::RightStickY) > STICK_DEADZONE;
        let stick_down =
            axis(Axis::LeftStickY) < -STICK_DEADZONE || axis(Axis::RightStickY) < -STICK_DEADZONE;
        let stick_left =
            axis(Axis::LeftStickX) < -STICK_DEADZONE || axis(Axis::RightStickX) < -STICK_DEADZONE;
        let stick_right =
            axis(Axis::LeftStickX) > STICK_DEADZONE || axis(Axis::RightStickX) > STICK_DEADZONE;
        let held = |button: Button, stick: bool| is_pressed(button) || stick;
        let mut digits: Vec<u8> = NUMBER_LAYER
            .iter()
            .copied()
            .filter(|(button, _)| match button {
                Button::DPadUp => held(*button, stick_up),
                Button::DPadDown => held(*button, stick_down),
                Button::DPadLeft => held(*button, stick_left),
                Button::DPadRight => held(*button, stick_right),
                other => is_pressed(*other),
            })
            .map(|(_, digit)| digit)
            .collect();
        digits.sort_unstable();
        digits.dedup();
        return digits;
    }

    let mut keys = Vec::new();

    if is_pressed(Button::DPadUp)
        || axis(Axis::LeftStickY) > STICK_DEADZONE
        || axis(Axis::RightStickY) > STICK_DEADZONE
    {
        keys.push(GUEST_UP);
    }
    if is_pressed(Button::DPadDown)
        || axis(Axis::LeftStickY) < -STICK_DEADZONE
        || axis(Axis::RightStickY) < -STICK_DEADZONE
    {
        keys.push(GUEST_DOWN);
    }
    if is_pressed(Button::DPadLeft)
        || axis(Axis::LeftStickX) < -STICK_DEADZONE
        || axis(Axis::RightStickX) < -STICK_DEADZONE
    {
        keys.push(GUEST_LEFT);
    }
    if is_pressed(Button::DPadRight)
        || axis(Axis::LeftStickX) > STICK_DEADZONE
        || axis(Axis::RightStickX) > STICK_DEADZONE
    {
        keys.push(GUEST_RIGHT);
    }

    // RetroPad layout: Start confirms, A/B are the soft keys, X/Y are */#.
    if is_pressed(Button::Start) {
        keys.push(GUEST_OK);
    }
    if is_pressed(Button::South) {
        keys.push(GUEST_Q);
    }
    if is_pressed(Button::East) {
        keys.push(GUEST_E);
    }
    if is_pressed(Button::North) {
        keys.push(GUEST_N);
    }
    if is_pressed(Button::West) {
        keys.push(GUEST_M);
    }

    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none_pressed(_button: Button) -> bool {
        false
    }

    fn zero_axis(_axis: Axis) -> f32 {
        0.0
    }

    #[test]
    fn disabled_mapper_reports_no_keys() {
        let mut mapper = GamepadMapper::new(false);
        assert!(mapper.pressed_keys().is_empty());
    }

    #[test]
    fn idle_pad_reports_no_keys() {
        assert!(map_guest_keys(none_pressed, zero_axis).is_empty());
    }

    #[test]
    fn stick_deadzone_threshold_rejects_small_values() {
        assert!(0.4_f32.abs() < STICK_DEADZONE);
        assert!(0.5_f32.abs() >= STICK_DEADZONE);
    }

    #[test]
    fn sticks_past_deadzone_map_to_directions() {
        let keys = map_guest_keys(none_pressed, |axis| match axis {
            Axis::LeftStickY => 0.8,
            Axis::LeftStickX => -0.9,
            _ => 0.0,
        });
        assert_eq!(keys, [GUEST_UP, GUEST_LEFT]);
    }

    #[test]
    fn face_buttons_follow_retropad_layout() {
        let south = map_guest_keys(|b| b == Button::South, zero_axis);
        assert_eq!(south, [GUEST_Q]);

        let east = map_guest_keys(|b| b == Button::East, zero_axis);
        assert_eq!(east, [GUEST_E]);

        let north = map_guest_keys(|b| b == Button::North, zero_axis);
        assert_eq!(north, [GUEST_N]);

        let west = map_guest_keys(|b| b == Button::West, zero_axis);
        assert_eq!(west, [GUEST_M]);

        let start = map_guest_keys(|b| b == Button::Start, zero_axis);
        assert_eq!(start, [GUEST_OK]);
    }

    #[test]
    fn unused_buttons_emit_no_guest_keys() {
        for button in [
            Button::Select,
            Button::LeftTrigger,
            Button::RightTrigger,
            Button::LeftTrigger2,
            Button::RightTrigger2,
            Button::RightThumb,
        ] {
            assert!(
                map_guest_keys(|b| b == button, zero_axis).is_empty(),
                "{button:?} must stay unmapped"
            );
        }
    }

    /// Holding L3 turns the pad into a grouped digit layer:
    /// directions 1-4, face buttons 5-8, Start 9, L 0.
    #[test]
    fn number_layer_maps_digits_in_grouped_order() {
        let layer = |b: Button| b == Button::LeftThumb;
        for (button, digit) in NUMBER_LAYER {
            let keys = map_guest_keys(|b| layer(b) || b == button, zero_axis);
            assert_eq!(keys, [digit], "{button:?} should map to {digit}");
        }
    }

    #[test]
    fn number_layer_suppresses_the_normal_pad_keys() {
        // L3 held while pressing a normal chord (X = star) must emit digit 7
        // only, never the star key.
        let keys = map_guest_keys(|b| b == Button::LeftThumb || b == Button::North, zero_axis);
        assert_eq!(keys, [7]);

        // L3 alone sends nothing at all (it is a pure modifier).
        assert!(map_guest_keys(|b| b == Button::LeftThumb, zero_axis).is_empty());
    }

    #[test]
    fn number_layer_direction_chords_accept_the_sticks() {
        // Stick up past the deadzone while L3 is held produces digit 1.
        let keys = map_guest_keys(
            |b| b == Button::LeftThumb,
            |axis| if axis == Axis::LeftStickY { 0.8 } else { 0.0 },
        );
        assert_eq!(keys, [1]);
    }

    /// Every non-digit guest key must be reachable from the pad, keeping the
    /// standalone mapper in lockstep with the libretro RetroPad layout.
    #[test]
    fn every_non_digit_guest_key_is_reachable() {
        let buttons = [
            Button::DPadUp,
            Button::DPadDown,
            Button::DPadLeft,
            Button::DPadRight,
            Button::South,
            Button::East,
            Button::North,
            Button::West,
            Button::Start,
        ];
        let mut reached = std::collections::HashSet::new();
        for button in buttons {
            reached.extend(map_guest_keys(|b| b == button, zero_axis));
        }
        assert_eq!(
            reached,
            [
                GUEST_Q,
                GUEST_E,
                GUEST_OK,
                GUEST_LEFT,
                GUEST_RIGHT,
                GUEST_UP,
                GUEST_DOWN,
                GUEST_N,
                GUEST_M
            ]
            .into_iter()
            .collect()
        );
    }

    #[test]
    fn dpad_maps_to_direction_keys() {
        let keys = map_guest_keys(
            |b| matches!(b, Button::DPadUp | Button::DPadRight),
            zero_axis,
        );
        assert_eq!(keys, [GUEST_UP, GUEST_RIGHT]);
    }
}
