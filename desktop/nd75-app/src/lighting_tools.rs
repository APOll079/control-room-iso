//! Helpers for the Per key editor: quick selections and gradients.

use nd75_data::layout::{LayoutDef, PhysicalKey};
use nd75_protocol::perkey::led_slot;
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Quick {
    Letters,
    FRow,
    Numbers,
    Arrows,
    Modifiers,
}

impl Quick {
    pub const ALL: [Quick; 5] = [
        Quick::Letters,
        Quick::FRow,
        Quick::Numbers,
        Quick::Arrows,
        Quick::Modifiers,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Quick::Letters => "Letters",
            Quick::FRow => "F-row",
            Quick::Numbers => "Numbers",
            Quick::Arrows => "Arrows",
            Quick::Modifiers => "Modifiers",
        }
    }

    fn matches(self, k: &PhysicalKey) -> bool {
        let l = k.label;
        match self {
            Quick::Letters => {
                let mut c = l.chars();
                matches!((c.next(), c.next()), (Some(a), None) if a.is_alphabetic())
            }
            Quick::FRow => {
                l.len() > 1 && l.starts_with('F') && l[1..].chars().all(|c| c.is_ascii_digit())
            }
            Quick::Numbers => k.row == 1,
            Quick::Arrows => matches!(l, "\u{2191}" | "\u{2193}" | "\u{2190}" | "\u{2192}"),
            Quick::Modifiers => {
                matches!(l, "SHIFT" | "CTRL" | "ALT" | "WIN" | "FN" | "CAPS" | "TAB")
            }
        }
    }
}

/// The keys of a group that have an LED.
pub fn quick_select(layout: &LayoutDef, q: Quick) -> HashSet<usize> {
    layout
        .keys
        .iter()
        .filter(|k| led_slot(k.slot).is_some() && q.matches(k))
        .map(|k| k.slot)
        .collect()
}

pub fn all_keys(layout: &LayoutDef) -> HashSet<usize> {
    layout
        .keys
        .iter()
        .filter(|k| led_slot(k.slot).is_some())
        .map(|k| k.slot)
        .collect()
}

pub fn invert(layout: &LayoutDef, selection: &HashSet<usize>) -> HashSet<usize> {
    all_keys(layout)
        .into_iter()
        .filter(|s| !selection.contains(s))
        .collect()
}

/// Colours for the selected keys, blending from `from` to `to` across the
/// selection, left to right or top to bottom. Returns (keymap slot, colour).
pub fn gradient(
    layout: &LayoutDef,
    selection: &HashSet<usize>,
    from: [u8; 3],
    to: [u8; 3],
    horizontal: bool,
) -> Vec<(usize, [u8; 3])> {
    let pos = |k: &PhysicalKey| {
        if horizontal {
            k.col as f32 + k.width as f32 / 2.0
        } else {
            k.row as f32
        }
    };
    let keys: Vec<&PhysicalKey> = layout
        .keys
        .iter()
        .filter(|k| selection.contains(&k.slot))
        .collect();
    let lo = keys.iter().map(|k| pos(k)).fold(f32::MAX, f32::min);
    let hi = keys.iter().map(|k| pos(k)).fold(f32::MIN, f32::max);
    keys.iter()
        .map(|k| {
            let t = if hi > lo {
                (pos(k) - lo) / (hi - lo)
            } else {
                0.0
            };
            let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
            (
                k.slot,
                [
                    mix(from[0], to[0]),
                    mix(from[1], to[1]),
                    mix(from[2], to[2]),
                ],
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nd75_data::layout::{layout, Variant};

    #[test]
    fn quick_groups_have_sensible_sizes() {
        let l = layout(Variant::Iso);
        let n = |q| quick_select(&l, q).len();
        assert!(n(Quick::Letters) >= 26, "letters {}", n(Quick::Letters));
        assert_eq!(n(Quick::FRow), 12);
        assert_eq!(n(Quick::Arrows), 4);
        assert!(n(Quick::Modifiers) >= 7);
        assert!(n(Quick::Numbers) >= 12);
    }

    #[test]
    fn invert_is_the_complement() {
        let l = layout(Variant::Iso);
        let a = quick_select(&l, Quick::Letters);
        let b = invert(&l, &a);
        assert!(a.is_disjoint(&b));
        assert_eq!(a.len() + b.len(), all_keys(&l).len());
    }

    #[test]
    fn gradient_goes_from_one_end_to_the_other() {
        let l = layout(Variant::Iso);
        let sel = all_keys(&l);
        let g = gradient(&l, &sel, [255, 0, 0], [0, 0, 255], true);
        let left = l.keys.iter().min_by_key(|k| k.col).unwrap().slot;
        let right = l.keys.iter().max_by_key(|k| k.col + k.width).unwrap().slot;
        let c = |s| g.iter().find(|(k, _)| *k == s).unwrap().1;
        assert_eq!(c(left)[0], 255);
        assert!(c(right)[2] > 200);
        let one: HashSet<usize> = [left].into();
        assert_eq!(
            gradient(&l, &one, [1, 2, 3], [9, 9, 9], false),
            vec![(left, [1, 2, 3])]
        );
    }
}
