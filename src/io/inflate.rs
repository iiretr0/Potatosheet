//! DEFLATE decompression (RFC 1951), for reading the compressed parts of
//! xlsx files. Small and dependency-free; speed is secondary.

struct Bits<'a> {
    data: &'a [u8],
    /// Position in bits.
    pos: usize,
}

impl Bits<'_> {
    fn bit(&mut self) -> Result<u32, String> {
        let byte = *self.data.get(self.pos / 8).ok_or("The compressed data ends early")?;
        let b = (byte >> (self.pos % 8)) & 1;
        self.pos += 1;
        Ok(u32::from(b))
    }

    /// `n` bits, least significant first.
    fn bits(&mut self, n: u32) -> Result<u32, String> {
        let mut v = 0;
        for i in 0..n {
            v |= self.bit()? << i;
        }
        Ok(v)
    }
}

/// A canonical Huffman code: how many codes of each length, and the symbols
/// in code order.
struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Huffman, String> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            counts[l as usize] += 1;
        }
        counts[0] = 0;
        let mut offsets = [0u16; 16];
        for len in 1..15 {
            offsets[len + 1] = offsets[len] + counts[len];
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (sym, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbols[offsets[l as usize] as usize] = sym as u16;
                offsets[l as usize] += 1;
            }
        }
        Ok(Huffman { counts, symbols })
    }

    fn decode(&self, bits: &mut Bits) -> Result<u16, String> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= bits.bit()? as i32;
            let count = i32::from(self.counts[len]);
            if code - first < count {
                return Ok(self.symbols[(index + code - first) as usize]);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err("The compressed data is damaged (bad code)".into())
    }
}

const LENGTH_BASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LENGTH_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
/// Order the code-length code lengths are stored in.
const CL_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

/// Decompress raw DEFLATE data. `size_hint` reserves room for the output.
pub fn inflate(data: &[u8], size_hint: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(size_hint);
    let mut bits = Bits { data, pos: 0 };
    loop {
        let last = bits.bit()? == 1;
        match bits.bits(2)? {
            0 => {
                // Stored: byte-aligned length, its complement, then raw bytes.
                bits.pos = bits.pos.div_ceil(8) * 8;
                let at = bits.pos / 8;
                let header = data.get(at..at + 4).ok_or("The compressed data ends early")?;
                let len = u16::from_le_bytes([header[0], header[1]]);
                let nlen = u16::from_le_bytes([header[2], header[3]]);
                if len != !nlen {
                    return Err("The compressed data is damaged (stored block)".into());
                }
                let body = data.get(at + 4..at + 4 + len as usize).ok_or("The compressed data ends early")?;
                out.extend_from_slice(body);
                bits.pos = (at + 4 + len as usize) * 8;
            }
            1 => {
                let mut lengths = [0u8; 288];
                lengths[..144].fill(8);
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                lengths[280..].fill(8);
                let lit = Huffman::new(&lengths)?;
                let dist = Huffman::new(&[5u8; 30])?;
                codes(&mut bits, &mut out, &lit, &dist)?;
            }
            2 => {
                let hlit = bits.bits(5)? as usize + 257;
                let hdist = bits.bits(5)? as usize + 1;
                let hclen = bits.bits(4)? as usize + 4;
                let mut cl = [0u8; 19];
                for &i in CL_ORDER.iter().take(hclen) {
                    cl[i] = bits.bits(3)? as u8;
                }
                let cl = Huffman::new(&cl)?;
                let mut lengths = Vec::with_capacity(hlit + hdist);
                while lengths.len() < hlit + hdist {
                    let sym = cl.decode(&mut bits)?;
                    let (value, repeat) = match sym {
                        0..=15 => (sym as u8, 1),
                        16 => (*lengths.last().ok_or("The compressed data is damaged (repeat)")?, 3 + bits.bits(2)?),
                        17 => (0, 3 + bits.bits(3)?),
                        _ => (0, 11 + bits.bits(7)?),
                    };
                    for _ in 0..repeat {
                        lengths.push(value);
                    }
                }
                if lengths.len() > hlit + hdist {
                    return Err("The compressed data is damaged (lengths)".into());
                }
                let lit = Huffman::new(&lengths[..hlit])?;
                let dist = Huffman::new(&lengths[hlit..])?;
                codes(&mut bits, &mut out, &lit, &dist)?;
            }
            _ => return Err("The compressed data is damaged (block type)".into()),
        }
        if last {
            return Ok(out);
        }
    }
}

/// Literal and length/distance codes up to the end-of-block symbol.
fn codes(bits: &mut Bits, out: &mut Vec<u8>, lit: &Huffman, dist: &Huffman) -> Result<(), String> {
    loop {
        let sym = lit.decode(bits)? as usize;
        match sym {
            0..=255 => out.push(sym as u8),
            256 => return Ok(()),
            _ => {
                let i = sym - 257;
                if i >= 29 {
                    return Err("The compressed data is damaged (length)".into());
                }
                let len = LENGTH_BASE[i] as usize + bits.bits(u32::from(LENGTH_EXTRA[i]))? as usize;
                let d = dist.decode(bits)? as usize;
                if d >= 30 {
                    return Err("The compressed data is damaged (distance)".into());
                }
                let back = DIST_BASE[d] as usize + bits.bits(u32::from(DIST_EXTRA[d]))? as usize;
                if back > out.len() {
                    return Err("The compressed data is damaged (distance too far)".into());
                }
                let start = out.len() - back;
                // Copies may overlap what they produce, so go byte by byte.
                for k in 0..len {
                    out.push(out[start + k]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn fixed_and_stored_blocks() {
        // zlib, Z_FIXED strategy.
        assert_eq!(inflate(&unhex("cb48cdc9c957c840905c00"), 0).unwrap(), b"hello hello hello\n");
        // A stored block.
        assert_eq!(inflate(&[0x01, 0x03, 0x00, 0xFC, 0xFF, b'a', b'b', b'c'], 0).unwrap(), b"abc");
        assert!(inflate(&[0x01, 0x03, 0x00, 0x00, 0x00, b'a'], 0).is_err());
        assert!(inflate(&[], 0).is_err());
    }

    #[test]
    fn dynamic_blocks() {
        // zlib level 9 of the text below.
        let packed: String = [
        "85995b6e1d371044b712780361f14d401190b5780101fce16c3fb6d873ab02a85a1f02f4d198e1e5e1a3ebccdb8f7ffe",
        "fde3c75fdff0edfdedfbef7ffefefddfcf77bcfdf9f3fdedcfefbffe7e55bcbf45597d95d58fb2fe79597b95b58fb2f3",
        "79597f95f5fbd2f979dd78d58d8fba3a3eaf9bafbaf951d7ccf3d6ab6edd5f61c6b75f75fba36e9a9f7b5e75e7a36e9b",
        "d943e12c973b425328382e8f6a5e0d12412059a6925070a9ac6a2ac905178c2b24185c32cdfd72a2c16533dd33090797",
        "ce31b4413cb87c9a9b4e02c225b48a59df24542f2198715622aa17d1306fafb2692ea263d66525a27a117583bd1251bd",
        "888edbb164542fa3eec64946f5323aeeed64542fa3e1e6938cea65b44d2111d58b681aec8d88da4554cd8a6f44d42ea2",
        "6ddede88a85d44c39d6c72b45d44d52c904644ed22dae6986944d42ea2696036226a71c4b95922a27611c13d93885a20",
        "32cbb391510b46a6b29351bf8cba99f94e46fd326a663e3b19f5cb08ee9964d42f23374cb980621799bdd189a85f44db",
        "4c7c27a27e112d77fb1151bf88967b2611f58b68b97112513f69e520a251d2b70f221a487fd120a251d3591a44345a3a",
        "f3838c46cf600ee91246ba3e06118d99aeb9414463a5eb7810d1d8e9de1844344ebadf2611cd92eee1494413e9b93089",
        "68d6f4ac9944345b7a7e4d229a3d3d132719cd919eb3537ab9999edd938ce64aef83494673a777cc24a379b26b6b11d1",
        "2ae94db8886821bd5d1711ad9aded88b88564bbb804544aba79dc522a235d26e6511d19a6907b4a4e15e6957b58868ed",
        "b4535b44b44edafd6d32da25ed2837196da45dea26a35dd3ce7793d16e5933bd8968f7b43fdf44b447daf36f22da33cd",
        "119b88f6caa2c99650b4d3b4b349689f3c3f91d02969223b24749066bc4342a7a6a9f190d069690e3d44747a166c0f09",
        "9d9105e543406766c1fb90cfb97cccbe38e47376fa4449ad271b238ac6d692fd6e1409ae05e964a248742d39221409af",
        "a5a5e05124be969e2e271449b065a48b1445326c995f047d49b125dd4f281263cbcec37e91205b4e1ef75536846db081",
        "ff7fbe0169e457e180fce8832a87700e36f6ab7408eb6083bf7a87473c589322d4423db82b05ea1e905f5450fb10fa61",
        "d83108b61010ee528518088482e8d6fd08b69010ae0140555194b715100f811011c78e41b8858a702d10c4452064c476",
        "a5822d6c846bd6203a02356f012142028f91b063106c21255cbb0ab11278b4845b3ae225f088097740899940cb1b7634",
        "357c2d8d01103b81d013b0cf156c21285c6481180a84a298b656b8b53c5e412c054253343bbfc22d44858b8210538150",
        "156eb8a22a10aec2855688ac40cfa3304457207c850bd8e8aa667b1adb21ce02212d961daf607bb485ad156c5f880b88",
        "b9c0a32eec6f136c212fec9c89bd40e80bcb42fc05426038c422303072c904511808876157a4480c84c5b02b7da8541f",
        "f90e129381501976678acbc0c89520c4662074863d49c4672084863da1c4682094863df9c46920a4863d51c56a60e602",
        "17e235f0880dc742cc061eb5e16e16711b08b9616faca99f43667a118adec0cc653b4470200c87bdb74571201c87ed07",
        "c472203487ed33c473204487ed5fc47460e59f4620ae03213b6cbf25b603a13b6c1f27be03213c6c7f28c603a13c6cdf",
        "b9f43bd6171fb2c47a20b487ff3c26dc1ef1e15888f940a80ff758511f08f761d382c80fec2f3e3a8afec0e33fdc7210",
        "038250206e764581201c88cd6222411016c4663cd120d8f9c7616cfdfeb8f34c2a2e0421436cd6151b82d02136438b0f",
        "410811375c112238e9d77b8811c1a3445ca9300b27e2768f48118415b14f1564e145ec58855898113b0302ec71237662",
        "f593f1e7c0fe03",
        ]
        .concat();
        let expected: String = (1..200).map(|i| format!("<row r=\"{0}\"><c r=\"A{0}\"><v>{1}</v></c></row>", i, i * i % 97)).collect();
        assert_eq!(String::from_utf8(inflate(&unhex(&packed), 0).unwrap()).unwrap(), expected);
    }
}
