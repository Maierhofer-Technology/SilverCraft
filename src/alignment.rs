//! Bounded forward registration for a full-frame 35 mm color negative.
//! A transport receipt never substitutes for another optical observation.
use crate::registration::Gate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    SkipLeader,
    Forward(u8),
    Save,
}

pub(super) struct Alignment {
    leader_steps: u8,
    corrections: u8,
    traveled: u16,
    previous: Option<(usize, u8)>,
}

impl Alignment {
    pub fn new(start_of_strip: bool) -> Self {
        Self {
            leader_steps: if start_of_strip { 2 } else { 0 },
            corrections: 0,
            traveled: 0,
            previous: None,
        }
    }

    pub fn observe(&mut self, gate: Gate) -> Result<Action, &'static str> {
        let movement = |x: usize| {
            let Some((before, steps)) = self.previous else {
                return Ok(None);
            };
            let px = before.saturating_sub(x);
            let per_step = px as f64 / f64::from(steps);
            if !(3.0..=8.0).contains(&per_step) {
                return Err(
                    "The frame edge did not move as expected. Check film clearance and registration.",
                );
            }
            Ok(Some(per_step))
        };
        match gate {
            Gate::ClearBase if self.leader_steps > 0 && self.previous.is_none() => {
                self.leader_steps -= 1;
                Ok(Action::SkipLeader)
            }
            Gate::Framed { left, right } => {
                // A visible trailing edge can locate a near-zero leading edge.
                if left.is_none() && right.is_none() {
                    return Err("Neither frame edge is visible.");
                }
                movement(left.unwrap_or(0))?;
                Ok(Action::Save)
            }
            Gate::Start(x) => {
                let rate = movement(x)?;
                if self.corrections == 4 {
                    return Err(
                        "Fine positioning reached its correction limit. Inspect the film gate.",
                    );
                }
                // Begin with an eight-step direction check for a distant edge.
                // Keep a small margin. Backlash makes step counts approximate.
                let pitch = rate.unwrap_or(6.0).clamp(5.15, 6.25);
                let limit = if rate.is_none() { 8 } else { 100 };
                let steps = ((x.saturating_sub(7) as f64 / pitch).floor() as u16).clamp(1, limit);
                if self.traveled + steps > 240 || x > 1250 {
                    return Err(
                        "The frame edge lies outside the remaining fine positioning range.",
                    );
                }
                self.traveled += steps;
                self.corrections += 1;
                self.previous = Some((x, steps as u8));
                Ok(Action::Forward(steps as u8))
            }
            Gate::ClearBase => {
                Err("Clear film beyond the leader search limit. Check the first exposure.")
            }
            Gate::Uncertain => {
                Err("Could not verify full-frame coverage. Inspect the gate before continuing.")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn variable_leader_lengths_then_measured_forward_registration() {
        for skip in 0..=2 {
            let mut a = Alignment::new(true);
            for _ in 0..skip {
                assert_eq!(a.observe(Gate::ClearBase), Ok(Action::SkipLeader));
            }
            let mut x = 838;
            for _ in 0..4 {
                let Ok(Action::Forward(steps)) = a.observe(Gate::Start(x)) else {
                    panic!()
                };
                x -= if x == 838 {
                    48
                } else {
                    (f64::from(steps) * 5.21).round() as usize
                };
                if x <= 18 {
                    break;
                }
            }
            assert!(x <= 18);
            assert_eq!(
                a.observe(Gate::Framed {
                    left: Some(x),
                    right: None
                }),
                Ok(Action::Save)
            );
        }
    }
    #[test]
    fn no_repeated_movement_on_unverified_or_inconsistent_optics() {
        let mut a = Alignment::new(true);
        assert!(a.observe(Gate::ClearBase).is_ok());
        assert!(a.observe(Gate::ClearBase).is_ok());
        assert!(a.observe(Gate::ClearBase).is_err());
        assert!(Alignment::new(false).observe(Gate::ClearBase).is_err());
        assert!(Alignment::new(true).observe(Gate::Start(1440)).is_err());
        for after in [
            Gate::Start(840),
            Gate::Start(838),
            Gate::Start(320),
            Gate::ClearBase,
            Gate::Uncertain,
            Gate::Framed {
                left: None,
                right: Some(1770),
            },
        ] {
            let mut a = Alignment::new(true);
            assert_eq!(a.observe(Gate::Start(838)), Ok(Action::Forward(8)));
            assert!(a.observe(after).is_err());
        }
    }
}
