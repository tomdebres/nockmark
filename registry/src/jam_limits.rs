//! Size limits on a jammed noun, checked on its raw bytes before nockchain's
//! `cue` and noun decoder see them.
//!
//! A jam is a compact encoding with back-references: a part written once can be
//! used any number of times, at any depth. `cue` keeps that sharing, but the
//! decoder behind it writes every use out in full and recurses into some parts,
//! with no limit of its own or with one meant for a node. So the size of an
//! upload says nothing about what decoding it costs. [`measure`] works that cost
//! out from the encoding alone. It counts the data that is there: a decoder that
//! pads it to a length the sender declares needs a limit of its own as well, as
//! in [`crate::aipow_peak::decode_artifact`].
//!
//! It walks the encoded parts once, in order, with no recursion. A
//! back-reference adds the already-known size of its target, so nothing is ever
//! expanded. It keeps one small entry per encoded part and one per open level of
//! nesting, both held under the same [`JamLimits`].

/// What a jam may cost to decode. A jam at a limit passes; one over it does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JamLimits {
    /// Cells between the root and the deepest part, back-references followed. A
    /// list nests one level per item.
    pub depth: u32,
    /// Atoms and cells, counted each time they are used.
    pub nodes: u64,
    /// Bytes of atom data, counted each time it is used, in whole 8-byte words
    /// and at least one word per atom.
    pub bytes: u64,
}

/// What a jam costs to decode, in the units of [`JamLimits`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JamSize {
    pub depth: u32,
    pub nodes: u64,
    pub bytes: u64,
}

/// An encoded part: where it starts, and its size once it has been read. A
/// back-reference never gets one: `cue` takes no reference to a reference.
struct Part {
    bit: usize,
    size: Option<JamSize>,
}

/// Work out what decoding `jam` would cost, or say which limit it breaks.
///
/// Reads the encoding exactly as `cue` does, so a jam `cue` would refuse is
/// refused here too, and bits after the root are ignored by both.
pub fn measure(jam: &[u8], limits: &JamLimits) -> Result<JamSize, String> {
    let mut bits = Bits { jam, at: 0 };
    // In the order they are read, so sorted by `bit`: back-references are
    // looked up by binary search.
    let mut parts: Vec<Part> = Vec::new();
    // Cells still being read: their index in `parts`, and their head once read.
    let mut open: Vec<(usize, Option<JamSize>)> = Vec::new();

    loop {
        // Every encoded part is used at least once, so this bounds `parts`.
        if parts.len() as u64 >= limits.nodes {
            return Err(too_many_nodes(limits));
        }
        let index = parts.len();
        parts.push(Part { bit: bits.at, size: None });

        // 0 = atom, 01 = cell, 11 = back-reference.
        let mut done = if !bits.take()? {
            let size = atom(&mut bits)?;
            parts[index].size = Some(size);
            size
        } else if !bits.take()? {
            if open.len() as u64 >= u64::from(limits.depth) {
                return Err(too_deep(limits));
            }
            open.push((index, None));
            continue;
        } else {
            let target = bits.back_reference()?;
            parts
                .binary_search_by_key(&target, |p| p.bit)
                .ok()
                .and_then(|i| parts[i].size)
                .ok_or("jam has a bad back-reference")?
        };
        check(&done, limits)?;

        // `done` is the head or the tail of the innermost open cell. A tail
        // finishes that cell, which may finish the one around it, and so on.
        loop {
            let Some((cell, head)) = open.last_mut() else {
                return Ok(done);
            };
            let Some(head) = *head else {
                *head = Some(done);
                break;
            };
            // No overflow: head and tail are each within the limits.
            done = JamSize {
                depth: 1 + head.depth.max(done.depth),
                nodes: 1 + head.nodes + done.nodes,
                bytes: head.bytes + done.bytes,
            };
            check(&done, limits)?;
            parts[*cell].size = Some(done);
            open.pop();
        }
    }
}

/// Read an atom after its tag bit. `cue` allocates whole words, one for zero.
fn atom(bits: &mut Bits) -> Result<JamSize, String> {
    let len = bits.length()?;
    bits.skip(len)?;
    Ok(JamSize {
        depth: 0,
        nodes: 1,
        bytes: len.div_ceil(64).max(1) as u64 * 8,
    })
}

/// A part over a limit puts the whole jam over it, so this can stop early.
fn check(size: &JamSize, limits: &JamLimits) -> Result<(), String> {
    if size.depth > limits.depth {
        return Err(too_deep(limits));
    }
    if size.nodes > limits.nodes {
        return Err(too_many_nodes(limits));
    }
    if size.bytes > limits.bytes {
        return Err(format!("jam expands to more than {} bytes", limits.bytes));
    }
    Ok(())
}

fn too_deep(limits: &JamLimits) -> String {
    format!("jam nests more than {} deep", limits.depth)
}

fn too_many_nodes(limits: &JamLimits) -> String {
    format!("jam expands to more than {} nodes", limits.nodes)
}

const TRUNCATED: &str = "jam is truncated";

/// A cursor over the jam, least significant bit of each byte first.
struct Bits<'a> {
    jam: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn take(&mut self) -> Result<bool, String> {
        let byte = self.jam.get(self.at / 8).ok_or(TRUNCATED)?;
        let bit = byte >> (self.at % 8) & 1 == 1;
        self.at += 1;
        Ok(bit)
    }

    fn skip(&mut self, len: usize) -> Result<(), String> {
        self.at = self
            .at
            .checked_add(len)
            .filter(|end| *end <= self.jam.len() * 8)
            .ok_or(TRUNCATED)?;
        Ok(())
    }

    /// `len` bits as a number, `len` at most 64.
    fn number(&mut self, len: usize) -> Result<usize, String> {
        let mut n = 0;
        for i in 0..len {
            n |= usize::from(self.take()?) << i;
        }
        Ok(n)
    }

    /// The length prefix of an atom or a back-reference: z zeros and a one,
    /// then the z-bit length without its top bit. No zeros is length 0.
    fn length(&mut self) -> Result<usize, String> {
        let mut zeros = 0;
        while !self.take()? {
            zeros += 1;
            if zeros > 64 {
                return Err("jam has an oversized length".into());
            }
        }
        if zeros == 0 {
            return Ok(0);
        }
        Ok(self.number(zeros - 1)? | 1 << (zeros - 1))
    }

    fn back_reference(&mut self) -> Result<usize, String> {
        let len = self.length()?;
        if len > 64 {
            return Err("jam has an oversized back-reference".into());
        }
        self.number(len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nockapp::noun::slab::NounSlab;
    use nockapp::NounAllocator;
    use nockvm::noun::{Noun, D, T};

    const WIDE: JamLimits = JamLimits { depth: 64, nodes: 100_000, bytes: 1_000_000 };

    fn jam(build: impl FnOnce(&mut NounSlab) -> Noun) -> Vec<u8> {
        let mut slab: NounSlab = NounSlab::new();
        let root = build(&mut slab);
        slab.set_root(root);
        slab.jam().to_vec()
    }

    /// `[0 0]`, then `levels - 1` times `[x x]` of the one before: 2^levels
    /// atoms, in a few bytes.
    fn doubled(levels: u32) -> Vec<u8> {
        jam(|s| (0..levels).fold(D(0), |x, _| T(s, &[x, x])))
    }

    /// The same three numbers from nockchain's own `cue`, by visiting every use
    /// of every part. `None` if `cue` refuses the jam.
    fn cued(jam: &[u8]) -> Option<JamSize> {
        let mut slab: NounSlab = NounSlab::new();
        let root = slab.cue_into(jam.to_vec().into()).ok()?;
        let space = slab.noun_space();
        let mut size = JamSize { depth: 0, nodes: 0, bytes: 0 };
        let mut todo = vec![(root, 0)];
        while let Some((noun, depth)) = todo.pop() {
            size.depth = size.depth.max(depth);
            size.nodes += 1;
            let noun = noun.in_space(&space);
            if let Ok(cell) = noun.as_cell() {
                todo.push((cell.head().noun(), depth + 1));
                todo.push((cell.tail().noun(), depth + 1));
            } else {
                let bits = noun.as_atom().unwrap().bit_size();
                size.bytes += bits.div_ceil(64).max(1) as u64 * 8;
            }
        }
        Some(size)
    }

    #[test]
    fn counts_every_use_of_a_shared_part() {
        // 2^10 atoms, 2^10 - 1 cells.
        let size = measure(&doubled(10), &WIDE).unwrap();
        assert_eq!(size, JamSize { depth: 10, nodes: 2047, bytes: 8192 });
        assert_eq!(cued(&doubled(10)), Some(size));
    }

    #[test]
    fn a_jam_at_a_limit_passes_and_one_over_it_does_not() {
        let jam = doubled(10);
        let at = JamLimits { depth: 10, nodes: 2047, bytes: 8192 };
        assert!(measure(&jam, &at).is_ok());
        for (limits, reason) in [
            (JamLimits { depth: 9, ..at }, "jam nests more than 9 deep"),
            (JamLimits { nodes: 2046, ..at }, "jam expands to more than 2046 nodes"),
            (JamLimits { bytes: 8191, ..at }, "jam expands to more than 8191 bytes"),
        ] {
            assert_eq!(measure(&jam, &limits), Err(reason.to_string()));
        }
    }

    /// Without sharing, the limits apply while reading, before anything is
    /// known about the size of the whole.
    #[test]
    fn limits_apply_to_parts_written_out_in_full() {
        let list = jam(|s| (1..=100).fold(D(0), |tail, n| T(s, &[D(n), tail])));
        let size = measure(&list, &JamLimits { depth: 100, ..WIDE }).unwrap();
        assert_eq!(size, JamSize { depth: 100, nodes: 201, bytes: 808 });
        assert!(measure(&list, &JamLimits { depth: 99, ..WIDE }).is_err());
        assert!(measure(&list, &JamLimits { depth: 100, nodes: 200, ..WIDE }).is_err());
    }

    #[test]
    fn refuses_what_is_not_a_jam() {
        // A back-reference to the cell it sits in, which `cue` refuses too: the
        // bits 01 11 1, a cell whose head is a reference to bit 0.
        assert_eq!(measure(&[0b11101], &WIDE), Err("jam has a bad back-reference".into()));
        assert_eq!(cued(&[0b11101]), None);
        // A back-reference to a back-reference.
        let twice = [225, 55, 57, 194];
        assert_eq!(measure(&twice, &WIDE), Err("jam has a bad back-reference".into()));
        assert_eq!(cued(&twice), None);
        for jam in [&[][..], &[0], &[0; 100], &[0xff; 100]] {
            assert!(measure(jam, &WIDE).is_err(), "{jam:?}");
            assert_eq!(cued(jam), None, "{jam:?}");
        }
    }

    /// `measure` protects `cue` only if both read the same thing, so compare
    /// them on small jams with bits flipped. (Atoms with leading zeros are why
    /// `bytes` may only be at least what `cue` keeps: it allocates, then trims.)
    #[test]
    fn agrees_with_cue_on_damaged_jams() {
        let honest = jam(|s| {
            let digest = T(s, &[D(u64::MAX >> 1), D(77), D(0), D(5)]);
            let path = (0..6).fold(D(0), |tail, n| T(s, &[digest, D(n), tail]));
            T(s, &[D(5), path, digest, path])
        });
        assert_eq!(measure(&honest, &WIDE).ok(), cued(&honest));

        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize
        };
        let (mut read, mut refused) = (0, 0);
        for _ in 0..20_000 {
            let mut jam = honest.clone();
            for _ in 0..1 + random() % 4 {
                let bit = random() % (jam.len() * 8);
                jam[bit / 8] ^= 1 << (bit % 8);
            }
            match measure(&jam, &WIDE) {
                Ok(size) => {
                    let cue = cued(&jam).unwrap_or_else(|| panic!("cue refuses {jam:?}"));
                    assert_eq!((size.depth, size.nodes), (cue.depth, cue.nodes), "{jam:?}");
                    assert!(size.bytes >= cue.bytes, "{jam:?}");
                    read += 1;
                }
                // Over a limit is not `cue`'s business; the rest must be.
                Err(e) if e.contains("more than") => {}
                Err(e) => {
                    assert_eq!(cued(&jam), None, "{e}: {jam:?}");
                    refused += 1;
                }
            }
        }
        assert!(read > 1000 && refused > 1000, "{read} read, {refused} refused");
    }
}
