// SPDX-License-Identifier: GPL-3.0-or-later
//! Bound uncontended continuation; the 2ms interrupt cadence is unchanged.
use std::time::{Duration, Instant};
pub(crate) const MAX_RESIDENCY: Duration = Duration::from_millis(16);
pub(crate) fn next_deadline(
    now: Instant,
    quantum: Duration,
    residency_end: Instant,
    absolute: Option<Instant>,
) -> Option<Instant> {
    let limit = absolute.map_or(residency_end, |deadline| deadline.min(residency_end));
    let next = (now + quantum).min(limit);
    (now < next).then_some(next)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renewal_keeps_quantum_cadence_and_stops_at_residency_limit() {
        let start = Instant::now();
        let limit = start + MAX_RESIDENCY;
        let quantum = Duration::from_millis(2);
        for ms in (2..16).step_by(2) {
            assert_eq!(
                next_deadline(start + Duration::from_millis(ms), quantum, limit, None),
                Some(start + Duration::from_millis(ms + 2))
            );
        }
        assert_eq!(next_deadline(limit, quantum, limit, None), None);
        assert_eq!(next_deadline(limit + quantum, quantum, limit, None), None);
    }
    #[test]
    fn absolute_deadline_cannot_be_extended_or_restarted() {
        let start = Instant::now();
        let absolute = start + Duration::from_millis(3);
        let limit = start + MAX_RESIDENCY;
        assert_eq!(
            next_deadline(
                start + Duration::from_millis(2),
                Duration::from_millis(2),
                limit,
                Some(absolute)
            ),
            Some(absolute)
        );
        assert_eq!(
            next_deadline(absolute, Duration::from_millis(2), limit, Some(absolute)),
            None
        );
        assert_eq!(next_deadline(start, Duration::ZERO, limit, None), None);
    }
}
