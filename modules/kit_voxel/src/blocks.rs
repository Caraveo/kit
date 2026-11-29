//! Block types: what they look like and how they behave.

pub type Block = u8;

pub const AIR: Block = 0;
pub const REGOLITH: Block = 1;
pub const DUST: Block = 2;
pub const BASALT: Block = 3;
pub const ICE: Block = 4;
pub const FROST: Block = 5;
pub const IRON_ORE: Block = 6;
pub const GOLD_ORE: Block = 7;
pub const CRYSTAL: Block = 8;
pub const MOSS: Block = 9;
pub const STALK: Block = 10;
pub const GLOWCAP: Block = 11;
pub const HULL: Block = 12;
pub const HULL_DARK: Block = 13;
pub const LAMP: Block = 14;
pub const MAGMA: Block = 15;
pub const COBALT_ORE: Block = 16;
pub const COUNT: usize = 17;

pub struct BlockInfo {
    pub name: &'static str,
    /// sRGB base color.
    pub color: [f32; 3],
    /// Light the block gives off: its color is boosted so it reads as lit
    /// from every side.
    pub glow: f32,
    /// Seconds to mine with bare hands.
    pub hardness: f32,
    /// How much the color varies block to block (0..1).
    pub speckle: f32,
}

const fn info(name: &'static str, color: [f32; 3], glow: f32, hardness: f32, speckle: f32) -> BlockInfo {
    BlockInfo { name, color, glow, hardness, speckle }
}

pub const BLOCKS: [BlockInfo; COUNT] = [
    info("Vacuum", [0.0, 0.0, 0.0], 0.0, 0.0, 0.0),
    info("Regolith", [0.46, 0.43, 0.42], 0.0, 0.35, 0.10),
    info("Moon Dust", [0.70, 0.68, 0.66], 0.0, 0.20, 0.06),
    info("Basalt", [0.22, 0.21, 0.25], 0.0, 0.70, 0.08),
    info("Ice", [0.62, 0.84, 0.96], 0.0, 0.30, 0.05),
    info("Frost", [0.90, 0.95, 1.00], 0.0, 0.15, 0.03),
    info("Iron Ore", [0.62, 0.38, 0.26], 0.0, 0.90, 0.22),
    info("Gold Ore", [0.92, 0.74, 0.28], 0.0, 1.00, 0.22),
    info("Void Crystal", [0.76, 0.66, 1.00], 3.2, 0.50, 0.10),
    info("Star Moss", [0.24, 0.70, 0.62], 0.0, 0.20, 0.10),
    info("Spore Stalk", [0.50, 0.34, 0.62], 0.0, 0.30, 0.06),
    info("Glowcap", [0.40, 0.95, 0.90], 3.0, 0.15, 0.05),
    info("Hull Plate", [0.60, 0.62, 0.67], 0.0, 0.80, 0.02),
    info("Dark Hull", [0.24, 0.26, 0.31], 0.0, 0.80, 0.02),
    info("Lamp", [1.00, 0.80, 0.52], 4.0, 0.25, 0.00),
    info("Core Magma", [1.00, 0.42, 0.12], 3.5, 1.20, 0.18),
    info("Cobalt Ore", [0.26, 0.42, 0.90], 0.0, 1.00, 0.22),
];

/// What the 1–9 keys pick.
pub const HOTBAR: [Block; 9] = [REGOLITH, BASALT, ICE, HULL, HULL_DARK, LAMP, CRYSTAL, MOSS, GLOWCAP];

#[inline]
pub fn solid(b: Block) -> bool {
    b != AIR
}

pub fn info_of(b: Block) -> &'static BlockInfo {
    &BLOCKS[(b as usize).min(COUNT - 1)]
}

pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}
