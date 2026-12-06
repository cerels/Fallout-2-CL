//! Gamepad navigation, for the Steam Deck and any other controller. `gilrs` reads the pad;
//! this turns its buttons into the same keys the window already understands, so there is
//! one navigation model for keyboard and pad alike: the D-pad or left stick moves focus
//! (Up/Down) and adjusts the focused control (Left/Right), A activates, B goes back or
//! closes a dialog, the bumpers switch pages and Start launches the game.

use std::time::{Duration, Instant};

use gilrs::{Axis, Button, EventType, Gilrs};

use crate::backend::log;

/// What a press on the pad means to the launcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadInput {
    Up,
    Down,
    Left,
    Right,
    Accept,
    Back,
    Launch,
    PreviousPage,
    NextPage,
}

/// How long a direction is held before it starts repeating, and how fast it repeats.
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_EVERY: Duration = Duration::from_millis(110);

/// How far the stick must tilt before it counts as a direction.
const STICK_THRESHOLD: f32 = 0.6;

pub struct Gamepad {
    gilrs: Option<Gilrs>,
    /// The direction being held and when it next repeats.
    held: Option<(PadInput, Instant)>,
    /// The direction the left stick is pointing, if any.
    stick: Option<PadInput>,
}

impl Gamepad {
    /// Start listening for pads. A failure only costs pad support, so it's logged, not fatal.
    pub fn new() -> Self {
        let gilrs = match Gilrs::new() {
            Ok(gilrs) => Some(gilrs),
            Err(e) => {
                log::warning(format_args!("gamepad support unavailable: {e}"));
                None
            }
        };
        Gamepad { gilrs, held: None, stick: None }
    }

    /// Whether any pad is plugged in right now.
    pub fn connected(&self) -> bool {
        self.gilrs.as_ref().is_some_and(|g| g.gamepads().next().is_some())
    }

    /// Everything pressed since the last call, plus repeats of a held direction.
    pub fn poll(&mut self) -> Vec<PadInput> {
        let mut inputs = Vec::new();
        let Some(gilrs) = self.gilrs.as_mut() else { return inputs };
        let now = Instant::now();
        while let Some(event) = gilrs.next_event() {
            match event.event {
                EventType::ButtonPressed(button, _) => {
                    if let Some(input) = button_input(button) {
                        inputs.push(input);
                        if is_direction(input) {
                            self.held = Some((input, now + REPEAT_DELAY));
                        }
                    }
                }
                EventType::ButtonReleased(button, _) => {
                    if self.held.is_some_and(|(held, _)| Some(held) == button_input(button)) {
                        self.held = None;
                    }
                }
                EventType::AxisChanged(axis, value, _) => {
                    let direction = stick_direction(axis, value);
                    if matches!(axis, Axis::LeftStickX | Axis::LeftStickY) && direction != self.stick {
                        if direction.is_none() && self.held.is_some_and(|(held, _)| Some(held) == self.stick) {
                            self.held = None;
                        }
                        if let Some(input) = direction {
                            inputs.push(input);
                            self.held = Some((input, now + REPEAT_DELAY));
                        }
                        self.stick = direction;
                    }
                }
                EventType::Disconnected => self.held = None,
                _ => {}
            }
        }
        if let Some((input, next)) = self.held
            && now >= next
        {
            inputs.push(input);
            self.held = Some((input, now + REPEAT_EVERY));
        }
        inputs
    }
}

fn button_input(button: Button) -> Option<PadInput> {
    Some(match button {
        Button::DPadUp => PadInput::Up,
        Button::DPadDown => PadInput::Down,
        Button::DPadLeft => PadInput::Left,
        Button::DPadRight => PadInput::Right,
        Button::South => PadInput::Accept,
        Button::East => PadInput::Back,
        Button::Start => PadInput::Launch,
        Button::LeftTrigger => PadInput::PreviousPage,
        Button::RightTrigger => PadInput::NextPage,
        _ => return None,
    })
}

fn is_direction(input: PadInput) -> bool {
    matches!(input, PadInput::Up | PadInput::Down | PadInput::Left | PadInput::Right)
}

/// The direction one stick axis points, or `None` near the middle. Up is positive on Y.
fn stick_direction(axis: Axis, value: f32) -> Option<PadInput> {
    match axis {
        Axis::LeftStickX if value > STICK_THRESHOLD => Some(PadInput::Right),
        Axis::LeftStickX if value < -STICK_THRESHOLD => Some(PadInput::Left),
        Axis::LeftStickY if value > STICK_THRESHOLD => Some(PadInput::Up),
        Axis::LeftStickY if value < -STICK_THRESHOLD => Some(PadInput::Down),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_the_face_buttons_and_dpad() {
        assert_eq!(button_input(Button::South), Some(PadInput::Accept));
        assert_eq!(button_input(Button::East), Some(PadInput::Back));
        assert_eq!(button_input(Button::DPadDown), Some(PadInput::Down));
        assert_eq!(button_input(Button::Start), Some(PadInput::Launch));
        assert_eq!(button_input(Button::RightTrigger), Some(PadInput::NextPage));
        assert_eq!(button_input(Button::Mode), None);
    }

    #[test]
    fn stick_needs_a_real_tilt() {
        assert_eq!(stick_direction(Axis::LeftStickY, 0.2), None);
        assert_eq!(stick_direction(Axis::LeftStickY, 0.9), Some(PadInput::Up));
        assert_eq!(stick_direction(Axis::LeftStickX, -0.9), Some(PadInput::Left));
        assert_eq!(stick_direction(Axis::RightStickX, 0.9), None);
    }
}
