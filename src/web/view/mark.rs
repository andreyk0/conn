//! A session's mark: a small coloured shape drawn from its id, the same on every page and for
//! as long as the session lives, so a session is told apart at a glance before its name is
//! read. Eight colours and six shapes make 48 marks; two sessions can share one, and their
//! names still tell them apart.

use maud::{Markup, html};

use crate::types::SessionId;

/// The colours, `hue-0` to `hue-7` in the stylesheet, each readable on both its themes.
const HUES: u64 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Shape {
    Circle,
    Square,
    Triangle,
    Diamond,
    Hexagon,
    Plus,
}

impl Shape {
    const COUNT: u64 = 6;

    const fn of(index: u64) -> Self {
        match index % Self::COUNT {
            0 => Self::Circle,
            1 => Self::Square,
            2 => Self::Triangle,
            3 => Self::Diamond,
            4 => Self::Hexagon,
            _ => Self::Plus,
        }
    }

    /// The shape in a 12 × 12 box.
    fn draw(self) -> Markup {
        match self {
            Self::Circle => html! { circle cx="6" cy="6" r="5" {} },
            Self::Square => html! { rect x="1.5" y="1.5" width="9" height="9" {} },
            Self::Triangle => html! { polygon points="6,1 11.5,11 0.5,11" {} },
            Self::Diamond => html! { polygon points="6,0.5 11.5,6 6,11.5 0.5,6" {} },
            Self::Hexagon => html! { polygon points="3,1 9,1 12,6 9,11 3,11 0,6" {} },
            Self::Plus => {
                html! { polygon points="4,0.5 8,0.5 8,4 11.5,4 11.5,8 8,8 8,11.5 4,11.5 4,8 0.5,8 0.5,4 4,4" {} }
            }
        }
    }
}

/// The mark of `id`.
pub(super) fn mark(id: &SessionId) -> Markup {
    let hash = fnv1a(id.as_str());
    let hue = hash % HUES;
    let shape = Shape::of(hash / HUES);
    html! {
        svg class={ "mark hue-" (hue) } viewBox="0 0 12 12" aria-hidden="true" { (shape.draw()) }
    }
}

/// FNV-1a over the id's bytes: fixed across builds and platforms, unlike the standard
/// library's hasher, so a session keeps its mark across restarts.
fn fnv1a(text: &str) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    text.bytes().fold(OFFSET, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(PRIME)
    })
}

#[cfg(test)]
mod tests {
    //! The hash against the published FNV-1a test vectors, and the spread of marks over the
    //! ids sessions really have.

    use super::*;

    /// Values from the FNV reference (draft-eastlake-fnv), 64-bit FNV-1a.
    /// Mutation, each ran red: XOR after the multiply (FNV-1); start from 0.
    #[test]
    fn the_hash_is_fnv1a() {
        assert_eq!(fnv1a(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a("a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a("foobar"), 0x8594_4171_f739_67e8);
    }

    /// A session's mark depends on its id alone, and ids that differ in one character get
    /// different marks often enough that 48 marks are in use, not a handful.
    /// Mutation, each ran red: take the shape from the same bits as the hue (`hash % 6`
    /// pairs with `hash % 8`, fewer than 48 marks); a constant hue.
    #[test]
    fn marks_spread_over_every_colour_and_shape() {
        let id = crate::testutil::session_id(7);
        assert_eq!(mark(&id).into_string(), mark(&id).into_string());
        let mut seen = std::collections::HashSet::new();
        for n in 0..=255_u8 {
            let id = crate::testutil::session_id(n);
            let hash = fnv1a(id.as_str());
            seen.insert((hash % HUES, Shape::of(hash / HUES)));
        }
        assert_eq!(seen.len(), 48);
    }
}
