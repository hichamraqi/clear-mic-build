//! Explicit cyclic traversal over enabled, visible controls in UI order.
//! No Windows state or I/O, shared verbatim by preview and intended bootstrap.
pub fn next_id(
    order: &[i32],
    enabled: &[bool],
    current: Option<i32>,
    reverse: bool,
) -> Option<i32> {
    if order.len() != enabled.len() || order.is_empty() {
        return None;
    }
    let start = current.and_then(|id| order.iter().position(|&x| x == id));
    for step in 1..=order.len() {
        let index = match start {
            Some(i) => {
                if reverse {
                    (i + order.len() - step) % order.len()
                } else {
                    (i + step) % order.len()
                }
            }
            None => {
                if reverse {
                    order.len() - step
                } else {
                    step - 1
                }
            }
        };
        if enabled[index] {
            return Some(order[index]);
        }
    }
    None
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn forward_wraps_last_to_first() {
        assert_eq!(
            next_id(&[1, 2, 3], &[true, true, true], Some(3), false),
            Some(1)
        );
    }
    #[test]
    fn reverse_wraps_first_to_last() {
        assert_eq!(
            next_id(&[1, 2, 3], &[true, true, true], Some(1), true),
            Some(3)
        );
    }
    #[test]
    fn reverse_moves_one_element() {
        assert_eq!(
            next_id(&[1, 2, 3], &[true, true, true], Some(3), true),
            Some(2)
        );
    }
    #[test]
    fn disabled_skipped_both_directions() {
        let e = &[true, false, true];
        assert_eq!(next_id(&[1, 2, 3], e, Some(1), false), Some(3));
        assert_eq!(next_id(&[1, 2, 3], e, Some(3), true), Some(1));
    }
    #[test]
    fn none_enabled_no_target() {
        assert_eq!(next_id(&[1, 2], &[false, false], Some(1), false), None);
    }
    #[test]
    fn absent_focus_uses_edge() {
        assert_eq!(
            next_id(&[1, 2, 3], &[true, true, true], None, false),
            Some(1)
        );
        assert_eq!(
            next_id(&[1, 2, 3], &[true, true, true], None, true),
            Some(3)
        );
    }
    #[test]
    fn one_control_self_wraps() {
        assert_eq!(next_id(&[1], &[true], Some(1), true), Some(1));
    }
    #[test]
    fn preview_cycle_is_reversible() {
        let o = &[101, 104, 105, 107, 108, 109, 102, 103, 106, 110];
        let e = &[
            true, false, false, true, true, true, false, false, false, true,
        ];
        for &id in &[101, 107, 108, 109, 110] {
            let next = next_id(o, e, Some(id), false);
            assert_eq!(next_id(o, e, next, true), Some(id));
        }
    }
    #[test]
    fn malformed_or_empty_rejected() {
        assert_eq!(next_id(&[], &[], None, false), None);
        assert_eq!(next_id(&[1], &[], None, true), None);
    }
}
