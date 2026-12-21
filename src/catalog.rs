//! Pinned Lichess standard catalog shared with v1.1. No live directory scraping.
use clap::ValueEnum;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::OnceLock;

const RAW: &str = include_str!("../data/standard.tsv");
const CATALOG_SHA256: &str = "b5ebbbaaf0477778a5502b33f1f77f2d4d634e16236cfa356f7983e86f17d1b6";
pub const TOTAL_FILES: usize = 3022;

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash, Default, ValueEnum)]
pub enum Generation {
    #[default]
    #[value(name = "345")]
    Small,
    #[value(name = "6")]
    Six,
    #[value(name = "7")]
    Seven,
    All,
}

impl Generation {
    pub const ALL: [Self; 4] = [Self::Small, Self::Six, Self::Seven, Self::All];
    pub fn folder(self) -> &'static str {
        match self {
            Self::Small => "345",
            Self::Six => "6",
            Self::Seven => "7",
            Self::All => "all",
        }
    }

    pub fn display(self) -> &'static str {
        match self {
            Self::Small => "3–5 pieces",
            Self::Six => "6 pieces",
            Self::Seven => "7 pieces",
            Self::All => "All pieces",
        }
    }
}

impl fmt::Display for Generation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display())
    }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash, Default, ValueEnum)]
pub enum Kind {
    Wdl,
    Dtz,
    #[default]
    Both,
}

impl Kind {
    pub const ALL: [Self; 3] = [Self::Both, Self::Wdl, Self::Dtz];

    pub fn label(self) -> &'static str {
        match self {
            Self::Wdl => "WDL",
            Self::Dtz => "DTZ",
            Self::Both => "Both",
        }
    }

    pub fn magic(self) -> [u8; 4] {
        match self {
            Self::Wdl => [0x71, 0xe8, 0x23, 0x5d],
            Self::Dtz => [0xd7, 0x66, 0x0c, 0xa5],
            Self::Both => unreachable!("a table is always a single type"),
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq, Default, ValueEnum)]
pub enum Mirror {
    #[default]
    Lichess,
    Sesse,
}

impl Mirror {
    pub const ALL: [Self; 2] = [Self::Lichess, Self::Sesse];

    pub fn label(self) -> &'static str {
        match self {
            Self::Lichess => "Lichess · HTTPS",
            Self::Sesse => "Sesse · HTTP",
        }
    }
}

impl fmt::Display for Mirror {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone)]
pub struct Table {
    pub name: &'static str,
    pub material: &'static str,
    pub lichess_path: &'static str,
    pub generation: Generation,
    pub kind: Kind,
    pub size: u64,
    pub digest: [u8; 32],
}

impl Table {
    pub fn folder(&self) -> String {
        format!("Syzygy{}{}", self.generation.folder(), self.kind)
    }

    pub fn url(&self, mirror: Mirror) -> String {
        match mirror {
            Mirror::Lichess => {
                format!(
                    "https://tablebase.lichess.ovh/tables/standard/{}",
                    self.lichess_path
                )
            }
            Mirror::Sesse => {
                let folder = if self.generation == Generation::Small {
                    "3-4-5".to_owned()
                } else {
                    format!("{}-{}", self.generation.folder(), self.kind)
                };
                format!("http://tablebase.sesse.net/syzygy/{folder}/{}", self.name)
            }
        }
    }

    pub fn checksum(&self) -> String {
        self.digest.iter().map(|b| format!("{b:02x}")).collect()
    }
}

#[derive(thiserror::Error, Debug)]
#[error(
    "The built-in standard catalog is missing, invalid, or incomplete. Restore the release binary."
)]
pub struct CatalogError;

pub fn parse(raw: &'static str) -> Result<Vec<Table>, CatalogError> {
    if format!("{:x}", Sha256::digest(raw.as_bytes())) != CATALOG_SHA256 {
        return Err(CatalogError);
    }
    let mut seen = BTreeMap::new();
    let mut counts = [[0; 2]; 3];
    for line in raw.lines().filter(|l| !l.starts_with('#')) {
        let mut cols = line.split('\t');
        let lichess_path = cols.next().ok_or(CatalogError)?;
        let size: u64 = cols
            .next()
            .ok_or(CatalogError)?
            .parse()
            .map_err(|_| CatalogError)?;
        let hash = cols.next().ok_or(CatalogError)?;
        if cols.next().is_some()
            || !hash.is_ascii()
            || hash.len() != 64
            || size < 16
            || size % 64 != 16
        {
            return Err(CatalogError);
        }
        let name = lichess_path.rsplit('/').next().ok_or(CatalogError)?;
        let (material, ext) = name.split_once('.').ok_or(CatalogError)?;
        let (left, right) = material.split_once('v').ok_or(CatalogError)?;
        let legal = |side: &str| {
            side.strip_prefix('K')
                .is_some_and(|s| s.bytes().all(|b| b"QRBNP".contains(&b)))
        };
        if !legal(left) || !legal(right) {
            return Err(CatalogError);
        }
        let (generation, group_index) = match left.len() + right.len() {
            3..=5 => (Generation::Small, 0),
            6 => (Generation::Six, 1),
            7 => (Generation::Seven, 2),
            _ => return Err(CatalogError),
        };
        let (kind, type_index) = match ext {
            "rtbw" => (Kind::Wdl, 0),
            "rtbz" => (Kind::Dtz, 1),
            _ => return Err(CatalogError),
        };
        let correct_dir = match generation {
            Generation::Seven => {
                let pieces = left.len().max(right.len());
                let pawns = if material.contains('P') {
                    "ful"
                } else {
                    "less"
                };
                format!("7/{pieces}v{}_pawn{pawns}/{name}", 7 - pieces)
            }
            Generation::Small => format!("3-4-5-{}/{name}", kind.label().to_lowercase()),
            Generation::Six => format!("6-{}/{name}", kind.label().to_lowercase()),
            Generation::All => unreachable!(),
        };
        if lichess_path != correct_dir {
            return Err(CatalogError);
        }
        let mut digest = [0; 32];
        for (i, dest) in digest.iter_mut().enumerate() {
            *dest = u8::from_str_radix(&hash[i * 2..i * 2 + 2], 16).map_err(|_| CatalogError)?;
        }
        let t = Table {
            name,
            material,
            lichess_path,
            generation,
            kind,
            size,
            digest,
        };
        if seen.insert(name, t).is_some() {
            return Err(CatalogError);
        }
        counts[group_index][type_index] += 1;
    }
    if counts != [[145, 145], [365, 365], [1001, 1001]] || seen.len() != TOTAL_FILES {
        return Err(CatalogError);
    }
    if seen.values().any(|t| {
        let other = if t.kind == Kind::Wdl { "rtbz" } else { "rtbw" };
        !seen.contains_key(format!("{}.{other}", t.material).as_str())
    }) {
        return Err(CatalogError);
    }
    Ok(seen.into_values().collect())
}

pub fn bundled() -> Result<&'static [Table], &'static CatalogError> {
    static DATA: OnceLock<Result<Vec<Table>, CatalogError>> = OnceLock::new();
    DATA.get_or_init(|| parse(RAW)).as_deref()
}

pub fn selected(
    source: &[Table],
    generation: Generation,
    kind: Kind,
    material: Option<&str>,
) -> Vec<Table> {
    source
        .iter()
        .filter(|t| {
            (generation == Generation::All || t.generation == generation)
                && (kind == Kind::Both || t.kind == kind)
                && material.is_none_or(|m| t.material.eq_ignore_ascii_case(m.trim()))
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_counts_sizes_and_order() {
        let rows = bundled().unwrap();
        assert_eq!(rows.len(), 3022);
        assert!(rows.windows(2).all(|p| p[0].name < p[1].name));
        assert_eq!(rows.iter().map(|e| e.size).sum::<u64>(), 18_550_113_699_360);
        for (group, count) in [
            (Generation::Small, 145),
            (Generation::Six, 365),
            (Generation::Seven, 1001),
        ] {
            for kind in [Kind::Wdl, Kind::Dtz] {
                assert_eq!(selected(rows, group, kind, None).len(), count);
            }
        }
    }

    #[test]
    fn trusted_size_paths_and_hash() {
        let rows = selected(
            bundled().unwrap(),
            Generation::All,
            Kind::Both,
            Some("kqvk"),
        );
        assert_eq!(rows.iter().map(|e| e.size).sum::<u64>(), 5664);
        assert_eq!(
            rows[0].url(Mirror::Lichess),
            "https://tablebase.lichess.ovh/tables/standard/3-4-5-wdl/KQvK.rtbw"
        );
        assert_eq!(
            rows[1].url(Mirror::Sesse),
            "http://tablebase.sesse.net/syzygy/3-4-5/KQvK.rtbz"
        );
        assert_eq!(
            rows[0].checksum(),
            "517667dff787162dbb1ed9d5d6484d30ee854e686ee0675c08d99ecf045d2d50"
        );
        assert!(parse(&RAW[..RAW.len() - 1]).is_err());
    }
}
