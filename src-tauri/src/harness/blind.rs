//! Anonymise the run outputs for blind selection.
//!
//! Outputs with the same change collapse into one candidate, so the selector never compares a
//! change with itself. The groups get letters in a random order; the mapping stays in the run
//! record, which the selector cannot read.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Letter {
    pub id: char,
    /// Run labels that produced this output, in the order given.
    pub labels: Vec<String>,
}

/// Group `(label, output)` pairs by identical output and shuffle the groups with `seed`.
pub(crate) fn pool(outputs: &[(String, Vec<u8>)], seed: u64) -> Vec<Letter> {
    let mut groups: Vec<(&[u8], Vec<String>)> = Vec::new();
    for (label, output) in outputs {
        match groups.iter_mut().find(|(o, _)| *o == output.as_slice()) {
            Some((_, labels)) => labels.push(label.clone()),
            None => groups.push((output, vec![label.clone()])),
        }
    }
    // Fisher–Yates with xorshift64*. The seed comes from the OS random source.
    let mut state = seed | 1;
    let mut next = || {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };
    for i in (1..groups.len()).rev() {
        let j = (next() % (i as u64 + 1)) as usize;
        groups.swap(i, j);
    }
    groups
        .into_iter()
        .zip('A'..='Z')
        .map(|((_, labels), id)| Letter { id, labels })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outputs(items: &[(&str, &str)]) -> Vec<(String, Vec<u8>)> {
        items
            .iter()
            .map(|(l, o)| (l.to_string(), o.as_bytes().to_vec()))
            .collect()
    }

    #[test]
    fn identical_outputs_share_a_letter_and_every_label_is_kept() {
        let pool = pool(
            &outputs(&[("base", "x"), ("inv", "y"), ("dom", "x"), ("final", "z")]),
            7,
        );
        assert_eq!(pool.len(), 3);
        assert_eq!(pool.iter().map(|l| l.id).collect::<String>(), "ABC");
        let shared = pool.iter().find(|l| l.labels.len() == 2).unwrap();
        assert_eq!(shared.labels, ["base", "dom"]);
        let mut all: Vec<_> = pool.iter().flat_map(|l| l.labels.clone()).collect();
        all.sort();
        assert_eq!(all, ["base", "dom", "final", "inv"]);
    }

    #[test]
    fn the_order_depends_on_the_seed() {
        let items = outputs(&[("base", "1"), ("inv", "2"), ("dom", "3"), ("final", "4")]);
        let firsts: std::collections::BTreeSet<_> = (0..64)
            .map(|seed| pool(&items, seed * 0x9E37_79B9)[0].labels[0].clone())
            .collect();
        assert!(firsts.len() > 1, "the base output must not always be A");
    }
}
