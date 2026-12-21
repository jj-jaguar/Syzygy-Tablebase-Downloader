use crate::catalog::{Generation, Kind, Table};

/// Product filter: a filename substring, not a path or remote URL.
pub fn matches(t: &Table, generation: Generation, kind: Kind, query: &str) -> bool {
    (generation == Generation::All || generation == t.generation)
        && (kind == Kind::Both || kind == t.kind)
        && (query.trim().is_empty()
            || t.name
                .to_ascii_lowercase()
                .contains(&query.trim().to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_generation_kind_and_case_insensitive_search() {
        let rows = crate::catalog::bundled().unwrap();
        assert_eq!(
            rows.iter()
                .filter(|t| matches(t, Generation::Small, Kind::Dtz, " kqvk.rtbz "))
                .count(),
            1
        );
    }
}
