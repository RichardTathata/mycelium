//! CRC-32C (Castagnoli), eight bytes at a time. Finds every damage of up to 32 bits in a row and misses one in four
//! billion of the rest. Not a defence against a person who edits the file.

const POLY: u32 = 0x82F6_3B78;
const TABLES: [[u32; 256]; 8] = tables();

const fn tables() -> [[u32; 256]; 8] {
    let mut t = [[0; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 1 == 1 { c >> 1 ^ POLY } else { c >> 1 };
            bit += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut k = 1;
    while k < 8 {
        let mut i = 0;
        while i < 256 {
            t[k][i] = t[k - 1][i] >> 8 ^ t[0][(t[k - 1][i] & 0xff) as usize];
            i += 1;
        }
        k += 1;
    }
    t
}

/// The checksum of `parts`, one after the other.
pub(super) fn crc32c(parts: &[&[u8]]) -> u32 {
    let mut c = !0u32;
    for part in parts {
        let (words, rest) = part.as_chunks::<8>();
        for w in words {
            let v = u64::from_le_bytes(*w) ^ u64::from(c);
            c = 0;
            for (k, b) in v.to_le_bytes().iter().enumerate() {
                c ^= TABLES[7 - k][usize::from(*b)];
            }
        }
        for b in rest {
            c = c >> 8 ^ TABLES[0][((c ^ u32::from(*b)) & 0xff) as usize];
        }
    }
    !c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_crc_32c() {
        assert_eq!(crc32c(&[b"123456789"]), 0xE306_9283, "the check value of the CRC catalogue");
        assert_eq!(crc32c(&[&[0; 32]]), 0x8A91_36AA, "RFC 3720, B.4");
        assert_eq!(crc32c(&[&[0xff; 32]]), 0x62A8_AB43, "RFC 3720, B.4");
        let long: Vec<u8> = (0..100).collect();
        for cut in 0..100 {
            assert_eq!(crc32c(&[&long[..cut], &long[cut..]]), crc32c(&[&long]), "cut at {cut}");
        }
    }
}
