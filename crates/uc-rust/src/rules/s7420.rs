//! Collections should not be transmuted to different types
//! (`clippy::unsound_collection_transmute`).
//!
//! `transmute` between two instances of the same std collection (`Vec`, `VecDeque`,
//! `BinaryHeap`, `HashMap`, `HashSet`, `BTreeMap`, `BTreeSet`) whose element types have
//! different sizes or alignments. Both types must be readable and their layouts known
//! (primitives, pointers, arrays and tuples of those).
use crate::helpers_unsafe::{Ty, transmute};
use crate::prelude::*;

pub struct Rule;

impl Rule {
    pub fn new(_: &Params) -> Self {
        Self
    }
}

const COLLECTIONS: &[&str] = &["BTreeMap", "BTreeSet", "BinaryHeap", "HashMap", "HashSet", "Vec", "VecDeque"];

impl RustRule for Rule {
    fn interests(&self) -> &'static [&'static str] {
        &["call_expression"]
    }

    fn run(&self, node: Nd<'_>, ctx: &Ctx<'_>) {
        let Some(t) = transmute(ctx, node) else { return };
        let (Some(Ty::Named(from, from_args)), Some(Ty::Named(to, to_args))) = (t.from, t.to) else { return };
        if from != to || !COLLECTIONS.contains(&from.as_str()) {
            return;
        }
        let incompatible = from_args.iter().zip(&to_args).any(|(a, b)| match (a.layout(), b.layout()) {
            (Some(x), Some(y)) => x != y,
            _ => false,
        });
        if incompatible {
            ctx.report(node, message("S7420"));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::*;

    #[test]
    fn unsound_collection_transmute() {
        check(
            "S7420",
            r#"
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::mem::transmute;

fn f(v: Vec<u8>) -> Vec<u32> {
    unsafe {
        let _ = transmute::<Vec<u8>, Vec<u32>>(Vec::new()); // Noncompliant {{Do not transmute collections of different types; use iteration and mapping instead.}}
        let _: Vec<u32> = transmute(v.clone()); // Noncompliant
        let _ = transmute::<Vec<[u8; 4]>, Vec<u32>>(Vec::new()); // Noncompliant
        let _ = transmute::<VecDeque<u16>, VecDeque<u8>>(VecDeque::new()); // Noncompliant
        let _ = transmute::<HashMap<u8, u8>, HashMap<u8, u16>>(HashMap::new()); // Noncompliant
        let _ = transmute::<BTreeMap<u32, u8>, BTreeMap<u64, u8>>(BTreeMap::new()); // Noncompliant
        let _ = transmute::<Vec<(u8, u16)>, Vec<u32>>(Vec::new()); // Noncompliant
        let _ = transmute::<Vec<(u16, u16)>, Vec<u32>>(Vec::new()); // Noncompliant
        let _ = transmute::<Vec<u128>, Vec<[u64; 2]>>(Vec::new()); // Noncompliant
        let _ = transmute::<Vec<bool>, Vec<u16>>(Vec::new()); // Noncompliant
        let _ = transmute::<HashSet<u8>, HashSet<u32>>(HashSet::new()); // Noncompliant
        let _ = transmute::<Vec<u8>, Vec<()>>(Vec::new()); // Noncompliant
        let _ = transmute::<Vec<f64>, Vec<u32>>(Vec::new()); // Noncompliant
        let _ = transmute::<std::vec::Vec<u8>, Vec<u16>>(Vec::new()); // Noncompliant
        transmute(v) // Noncompliant
    }
}

struct Op;

fn ok<T>(v: Vec<u8>) {
    unsafe {
        let _ = transmute::<Vec<u32>, Vec<f32>>(Vec::new());
        let _ = transmute::<Vec<u8>, Vec<i8>>(Vec::new());
        let _ = transmute::<Vec<&u8>, Vec<usize>>(Vec::new());
        let _ = transmute::<Vec<&str>, Vec<(usize, usize)>>(Vec::new());
        let _ = transmute::<Vec<&str>, Vec<&[u8]>>(Vec::new());
        let _ = transmute::<Vec<char>, Vec<u32>>(Vec::new());
        let _ = transmute::<Vec<Box<u8>>, Vec<usize>>(Vec::new());
        let _ = transmute::<Vec<Vec<u8>>, Vec<Vec<u32>>>(Vec::new());
        // Unknown layouts.
        let _ = transmute::<Vec<Op>, Vec<u8>>(Vec::new());
        let _ = transmute::<Vec<T>, Vec<u8>>(Vec::new());
        // Not the same collection.
        let _ = transmute::<Option<Vec<u8>>, Option<Vec<u32>>>(None);
        let _ = transmute::<Vec<u8>, String>(Vec::new());
        let _ = transmute(v);
    }
}
"#,
        );
    }
}
