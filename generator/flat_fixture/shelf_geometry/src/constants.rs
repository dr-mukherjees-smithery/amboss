//! What every shell of the fixture needs before it pulls anything – the
//! shelf's colours, its margin, the name of its format –: the value of the
//! function marked `#[amboss::shell_start]`, handed with the open's answer.

/// A colour of the shelf's palette: fixed-size fields only, so a palette is
/// one block of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swatch {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

/// The fixture's constants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfConstants {
    pub palette: Vec<Swatch>,
    pub margin: u32,
    pub format: String,
}

/// The fixture's constants: three colours, a margin of 12 and the format
/// `A5`.
#[amboss::shell_start]
pub fn constants() -> ShelfConstants {
    ShelfConstants {
        palette: vec![
            Swatch {
                red: 200,
                green: 40,
                blue: 40,
            },
            Swatch {
                red: 40,
                green: 160,
                blue: 60,
            },
            Swatch {
                red: 30,
                green: 60,
                blue: 220,
            },
        ],
        margin: 12,
        format: "A5".to_string(),
    }
}
