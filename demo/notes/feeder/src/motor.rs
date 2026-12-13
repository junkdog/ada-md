//! The auger's stepper motor and the lid's switch, on the board's GPIO pins.

use std::time::{Duration, Instant};

use crate::gpio::{Level, Pin};

/// Steps in one turn of the auger: a 1.8° stepper, half-stepped.
pub const STEPS_PER_TURN: u32 = 400;

/// The coil's current, in milliamps, above which a turn counts as stalled.
const STALL_MA: u16 = 900;

/// Why a turn didn't finish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// The turn took longer than its timeout: kibble wedged in the chute, or a paw.
    Jam,
    /// The coil drew more than [`STALL_MA`]: something heavy on the lid.
    Stall { ma: u16 },
}

/// The auger's motor and the lid's switch.
pub struct Motor {
    step: Pin,
    dir: Pin,
    lid: Pin,
    /// Turns finished since boot, for the day's tally.
    turns: u32,
    /// Set by [`Motor::fake`]: no pins, and every turn finishes at once.
    fake: Option<Fake>,
}

/// What a fake motor does, for the tests.
#[derive(Default)]
struct Fake {
    /// The lid reads pressed.
    paw: bool,
}

impl Motor {
    /// The motor on its step pin, its direction pin the next one up, the lid's switch on 4.
    pub fn new(pin: u8) -> Motor {
        Motor {
            step: Pin::output(pin),
            dir: Pin::output(pin + 1),
            lid: Pin::input(4),
            turns: 0,
            fake: None,
        }
    }

    /// A motor with no hardware behind it, whose turns always finish.
    pub fn fake() -> Motor {
        Motor {
            step: Pin::none(),
            dir: Pin::none(),
            lid: Pin::none(),
            turns: 0,
            fake: Some(Fake::default()),
        }
    }

    /// A fake motor with a paw on its lid.
    pub fn with_paw(mut self) -> Motor {
        if let Some(fake) = &mut self.fake {
            fake.paw = true;
        }
        self
    }

    /// One turn forward, or the fault that stopped it within `timeout`.
    pub fn turn(&mut self, timeout: Duration) -> Result<(), Fault> {
        self.dir.set(Level::High);
        self.steps(timeout)?;
        self.turns += 1;
        Ok(())
    }

    /// Back half a turn, to free a jam: what's wedged usually falls out.
    pub fn reverse(&mut self, timeout: Duration) {
        self.dir.set(Level::Low);
        let _ = self.steps(timeout / 2);
    }

    /// Whether the lid's switch reads pressed: a paw, or a cat asleep on it.
    pub fn lid_pressed(&self) -> bool {
        match &self.fake {
            Some(fake) => fake.paw,
            None => self.lid.read() == Level::Low,
        }
    }

    /// Turns finished since boot.
    pub fn turns(&self) -> u32 {
        self.turns
    }

    /// The coil's current now, in milliamps, from the driver's sense resistor.
    pub fn current_ma(&self) -> u16 {
        if self.fake.is_some() {
            return 410;
        }
        crate::adc::read(crate::adc::SENSE) * 2
    }

    /// A turn's steps, stopped by a timeout or a stall.
    fn steps(&mut self, timeout: Duration) -> Result<(), Fault> {
        if self.fake.is_some() {
            return Ok(());
        }
        let start = Instant::now();
        for _ in 0..STEPS_PER_TURN {
            if start.elapsed() > timeout {
                return Err(Fault::Jam);
            }
            let ma = self.current_ma();
            if ma > STALL_MA {
                return Err(Fault::Stall { ma });
            }
            self.step.pulse(Duration::from_micros(800));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fake_turn_counts() {
        let mut motor = Motor::fake();
        motor.turn(Duration::from_millis(800)).unwrap();
        assert_eq!(motor.turns(), 1);
    }

    #[test]
    fn a_paw_reads_as_a_pressed_lid() {
        assert!(Motor::fake().with_paw().lid_pressed());
        assert!(!Motor::fake().lid_pressed());
    }
}
