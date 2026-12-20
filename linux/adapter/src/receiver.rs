// SPDX-License-Identifier: GPL-3.0-or-later
use crate::backend::{INTERIOR, POWERED, SELECTED, State};

#[derive(Default)]
pub struct Vehicle {
    selected: bool,
}

impl Vehicle {
    pub fn apply(&mut self, state: &mut State, seated: bool, ours: bool, powered: bool) {
        state.flags &= !(INTERIOR | POWERED);
        if seated {
            self.selected = ours;
            state.flags |= INTERIOR;
            if ours && powered {
                state.flags |= POWERED;
            }
        }
        // Keep the stopped receiver's identity while on foot so the desktop
        // worker can acknowledge its pause even if it misses the exit tick.
        // Personal receivers are applied afterwards and can explicitly power on.
        if self.selected {
            state.flags |= SELECTED;
        }
    }
}

// A prompt belongs to the nearby table, independently of the portable tuner.
// Keep the last setting when the UI disappears. The entity is an identity only.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct TableRadio {
    entity: usize,
    percent: Option<u32>,
}

impl TableRadio {
    pub fn has_prompt(self) -> bool {
        self.percent.is_some()
    }

    pub fn level(
        &mut self,
        entity: usize,
        metres: f32,
        now: u64,
        hints: crate::metadata::Hints,
    ) -> f32 {
        if self.entity != entity {
            self.entity = entity;
            self.percent = None;
        }
        if metres <= 4.5
            && hints.station == 1
            && hints.volume_at != 0
            && now.abs_diff(hints.volume_at) <= 500
            && matches!(hints.volume, 30 | 60 | 100)
        {
            self.percent = Some(hints.volume);
        }
        self.percent.unwrap_or(60) as f32 / 100.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::VALID;

    #[test]
    fn table_volume_survives_hidden_prompt_and_ignores_stale_or_other_stations() {
        let mut table = TableRadio::default();
        let mut hints = crate::metadata::Hints {
            station: 1,
            volume: 30,
            volume_at: 1000,
            ..Default::default()
        };
        assert_eq!(table.level(1, 1., 1100, hints), 0.3);
        assert_eq!(table.level(1, 6., 2000, Default::default()), 0.3);
        hints.volume = 100;
        assert_eq!(table.level(1, 1., 2000, hints), 0.3);
        hints.volume_at = 2000;
        hints.station = 2;
        assert_eq!(table.level(1, 1., 2000, hints), 0.3);
        hints.station = 1;
        assert_eq!(table.level(1, 1., 2000, hints), 1.0);
        assert_eq!(table.level(2, 8., 2100, hints), 0.6);
    }

    #[test]
    fn leaving_a_vehicle_stops_its_receiver_until_reentry() {
        let mut vehicle = Vehicle::default();
        let cases = [
            (true, true, true, SELECTED | POWERED | INTERIOR),
            // The previous receiver may still report enabled after the player exits.
            (false, true, true, SELECTED),
            (false, false, false, SELECTED),
            (true, true, true, SELECTED | POWERED | INTERIOR),
            (true, true, false, SELECTED | INTERIOR),
            // Entering a different station must not inherit our stopped receiver.
            (true, false, true, INTERIOR),
            (false, false, false, 0),
        ];
        for (seated, ours, powered, expected) in cases {
            let mut state = State {
                flags: VALID,
                ..State::default()
            };
            vehicle.apply(&mut state, seated, ours, powered);
            assert_eq!(state.flags, VALID | expected);
        }
    }
}
