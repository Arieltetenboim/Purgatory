//! Authored RIGHT. Presentation adapters choose mirroring.

/// Character facing for presentation adapters. Not a locomotion flag.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Facing {
    #[default]
    Right,
    Left,
}
