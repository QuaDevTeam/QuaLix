//! Offline match search for the public LZ4 block syntax already read by QLX.
//! Every block has its own dictionary. Positions fit in u16 (at most 16 KiB).
use crate::format::BLOCK_BYTES;

pub(crate) struct BlockSearch {
    heads: Vec<u16>,
    links: Vec<u16>,
    output: Vec<u8>,
}

impl BlockSearch {
    pub(crate) fn new() -> Self {
        Self {
            heads: vec![0; 4096],
            links: vec![0; BLOCK_BYTES],
            output: Vec::with_capacity(BLOCK_BYTES + 80),
        }
    }

    pub(crate) fn encode(&mut self, src: &[u8], depth: usize) -> &[u8] {
        self.heads.fill(0);
        for (i, window) in src.windows(4).enumerate() {
            let word = u32::from_le_bytes(window.try_into().unwrap());
            let bucket = (word.wrapping_mul(2654435761) >> 20) as usize;
            self.links[i] = std::mem::replace(&mut self.heads[bucket], (i + 1) as u16);
        }
        self.output.clear();
        let (mut at, mut literal) = (0, 0);
        while at + 12 <= src.len() {
            let (distance, length) = self.longest(src, at, depth);
            if length < 4
                || (at + 13 <= src.len() && self.longest(src, at + 1, depth).1 > length + 1)
            {
                at += 1;
                continue;
            }
            let count = at - literal;
            self.output
                .push(((count.min(15) << 4) | (length - 4).min(15)) as u8);
            extend_length(&mut self.output, count);
            self.output.extend_from_slice(&src[literal..at]);
            self.output
                .extend_from_slice(&(distance as u16).to_le_bytes());
            extend_length(&mut self.output, length - 4);
            at += length;
            literal = at;
        }
        let tail = &src[literal..];
        self.output.push((tail.len().min(15) << 4) as u8);
        extend_length(&mut self.output, tail.len());
        self.output.extend_from_slice(tail);
        &self.output
    }

    fn longest(&self, src: &[u8], at: usize, depth: usize) -> (usize, usize) {
        let limit = src.len() - 5 - at;
        let mut link = self.links[at];
        let (mut distance, mut best) = (0, 3);
        for _ in 0..depth {
            if link == 0 {
                break;
            }
            let other = usize::from(link - 1);
            link = self.links[other];
            if src[at + best] != src[other + best] || src[at..at + 4] != src[other..other + 4] {
                continue;
            }
            let mut len = 4;
            while len + 8 <= limit {
                let a = u64::from_le_bytes(src[at + len..at + len + 8].try_into().unwrap());
                let b = u64::from_le_bytes(src[other + len..other + len + 8].try_into().unwrap());
                if a != b {
                    len += (a ^ b).trailing_zeros() as usize / 8;
                    break;
                }
                len += 8;
            }
            while len < limit && src[at + len] == src[other + len] {
                len += 1;
            }
            if len > best {
                best = len;
                distance = at - other;
                if best == limit {
                    break;
                }
            }
        }
        (distance, best)
    }
}

fn extend_length(out: &mut Vec<u8>, length: usize) {
    if length >= 15 {
        let mut extra = length - 15;
        while extra >= 255 {
            out.push(255);
            extra -= 255;
        }
        out.push(extra as u8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_matches_literal_extensions_and_reused_dictionary() {
        let mut search = BlockSearch::new();
        for n in [1, 4, 11, 12, 15, 20, 270, 530, BLOCK_BYTES, 31] {
            let pattern: Vec<u8> = (0..n)
                .map(|i| ((i / 17 * 51 + i % 7) & 255) as u8)
                .collect();
            for input in [pattern, vec![151; n]] {
                let mut decoded = vec![0; n];
                let encoded = search.encode(&input, 32);
                assert_eq!(
                    lz4_flex::block::decompress_into(encoded, &mut decoded).unwrap(),
                    n
                );
                assert_eq!(decoded, input);
            }
        }
    }
}
