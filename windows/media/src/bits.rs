//! Annex-B NAL unit splitting and an RBSP bit reader (Exp-Golomb), for the parameter set and slice header
//! parsing the hardware decoder needs.

/// The NAL units of an access unit: payload slices (without start codes).
pub fn nals(au: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::with_capacity(8);
    let n = au.len();
    let mut i = 0;
    let mut start: Option<usize> = None;
    while i + 3 <= n {
        // Fast skip: a start code needs a zero at i+2 at least.
        if au[i + 2] > 1 {
            i += 3;
            continue;
        }
        if au[i] == 0 && au[i + 1] == 0 && au[i + 2] == 1 {
            if let Some(s) = start {
                let mut end = i;
                while end > s && au[end - 1] == 0 {
                    end -= 1; // 4-byte start code / trailing zero bytes
                }
                if end > s {
                    out.push(&au[s..end]);
                }
            }
            start = Some(i + 3);
            i += 3;
            continue;
        }
        i += 1;
    }
    if let Some(s) = start {
        if s < n {
            out.push(&au[s..]);
        }
    } else if !au.is_empty() {
        // No start code at all: treat the whole buffer as one NAL.
        out.push(au);
    }
    out
}

/// Remove emulation prevention bytes (00 00 03 -> 00 00) from at most `limit` bytes of a NAL.
pub fn rbsp(nal: &[u8], limit: usize) -> Vec<u8> {
    let n = nal.len().min(limit);
    let mut out = Vec::with_capacity(n);
    let mut zeros = 0;
    for &b in &nal[..n] {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        if b == 0 { zeros += 1 } else { zeros = 0 }
        out.push(b);
    }
    out
}

/// Reads bits MSB first. Reading past the end yields zeros and sets `overrun`.
pub struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    pub overrun: bool,
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self { BitReader { data, pos: 0, overrun: false } }

    pub fn pos(&self) -> usize { self.pos }

    pub fn u1(&mut self) -> bool { self.u(1) != 0 }

    pub fn u(&mut self, n: u32) -> u32 {
        let mut v = 0u32;
        for _ in 0..n {
            let byte = self.pos >> 3;
            let bit = if byte < self.data.len() {
                (self.data[byte] >> (7 - (self.pos & 7))) & 1
            } else {
                self.overrun = true;
                0
            };
            v = (v << 1) | bit as u32;
            self.pos += 1;
        }
        v
    }

    pub fn skip(&mut self, n: usize) {
        self.pos += n;
        if self.pos > self.data.len() * 8 {
            self.overrun = true;
        }
    }

    pub fn ue(&mut self) -> u32 {
        let mut zeros = 0;
        while !self.u1() {
            zeros += 1;
            if zeros > 31 || self.overrun {
                self.overrun = true;
                return 0;
            }
        }
        if zeros == 0 {
            return 0;
        }
        ((1u64 << zeros) - 1 + self.u(zeros) as u64) as u32
    }

    pub fn se(&mut self) -> i32 {
        let k = self.ue() as i64;
        if k & 1 == 1 { ((k + 1) / 2) as i32 } else { (-(k / 2)) as i32 }
    }
}

/// Ceil(Log2(n)) for n >= 1.
pub fn ceil_log2(n: u32) -> u32 {
    if n <= 1 { 0 } else { 32 - (n - 1).leading_zeros() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split() {
        let au = [0, 0, 0, 1, 0x40, 1, 0, 0, 1, 0x42, 2, 3, 0, 0, 0, 1, 0x26, 9];
        let n = nals(&au);
        assert_eq!(n, vec![&[0x40, 1][..], &[0x42, 2, 3][..], &[0x26, 9][..]]);
    }

    #[test]
    fn golomb() {
        // 1 | 010 | 011 | 00100 -> 0, 1, 2, 3
        let d = [0b1010_0110, 0b0100_0000];
        let mut r = BitReader::new(&d);
        assert_eq!((r.ue(), r.ue(), r.ue(), r.ue()), (0, 1, 2, 3));
        let d = [0b0100_1100]; // 010 -> se 1, 011 -> se -1
        let mut r = BitReader::new(&d);
        assert_eq!((r.se(), r.se()), (1, -1));
    }

    #[test]
    fn emulation() {
        assert_eq!(rbsp(&[0, 0, 3, 1, 0, 0, 3], 100), vec![0, 0, 1, 0, 0]);
        assert_eq!(ceil_log2(1), 0);
        assert_eq!(ceil_log2(5), 3);
        assert_eq!(ceil_log2(8), 3);
    }
}
