//! Sheet and workbook protection, with password hashes compatible with
//! Excel: SHA-512 with a salt and spin count (what Excel 2013+ writes), and
//! the old 16-bit hash older files use.
//!
//! As in Excel, protection guards against accidental changes. It is not
//! encryption: the cells are still readable in the file.

use std::time::{SystemTime, UNIX_EPOCH};

/// How a password is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasswordHash {
    /// The old Excel hash (`password="CBEB"`).
    Legacy(u16),
    /// `algorithmName`, salt, hash and spin count. Only SHA-512 can be
    /// checked; others are kept so saving does not lose them.
    Salted { algorithm: String, salt: Vec<u8>, hash: Vec<u8>, spin: u32 },
}

pub const SPIN_COUNT: u32 = 100_000;

impl PasswordHash {
    /// Hash a new password (SHA-512, random salt).
    pub fn new(password: &str) -> PasswordHash {
        Self::with_salt(password, random_salt().to_vec(), SPIN_COUNT)
    }

    pub fn with_salt(password: &str, salt: Vec<u8>, spin: u32) -> PasswordHash {
        let hash = salted_hash(password, &salt, spin).to_vec();
        PasswordHash::Salted { algorithm: "SHA-512".into(), salt, hash, spin }
    }

    /// Does `password` match? `Err` when the hash uses an algorithm that
    /// cannot be checked here.
    pub fn verify(&self, password: &str) -> Result<bool, String> {
        match self {
            PasswordHash::Legacy(h) => Ok(legacy_hash(password) == *h),
            PasswordHash::Salted { algorithm, salt, hash, spin } => {
                if !algorithm.eq_ignore_ascii_case("SHA-512") {
                    return Err(format!("This password uses {}, which PotatoSheet cannot check", algorithm));
                }
                Ok(salted_hash(password, salt, *spin).as_slice() == hash.as_slice())
            }
        }
    }
}

/// What users may still do on a protected sheet. Selecting cells and
/// editing unlocked cells are always allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Allow {
    pub sort: bool,
    pub auto_filter: bool,
    /// Conditional formatting.
    pub format_cells: bool,
    /// Hiding and showing rows.
    pub format_rows: bool,
    /// Notes.
    pub edit_objects: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SheetProtection {
    pub password: Option<PasswordHash>,
    pub allow: Allow,
}

/// Workbook structure protection: no adding, deleting, renaming, moving,
/// hiding or showing sheets.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkbookProtection {
    pub password: Option<PasswordHash>,
}

/// Check a password against an optional hash (no hash: anything goes).
pub fn check_password(hash: &Option<PasswordHash>, password: &str) -> Result<(), String> {
    match hash {
        None => Ok(()),
        Some(h) if h.verify(password)? => Ok(()),
        Some(_) => Err("The password is not correct".into()),
    }
}

/// Excel's 16-bit password hash from before 2013.
pub fn legacy_hash(password: &str) -> u16 {
    let mut hash: u32 = 0;
    let chars: Vec<u32> = password.chars().map(|c| c as u32 & 0xFFFF).collect();
    for (i, &c) in chars.iter().enumerate() {
        let shifted = u64::from(c) << (i + 1);
        let value = (shifted & 0x7FFF) as u32;
        let rotated = (shifted >> 15) as u32;
        hash ^= value | rotated;
    }
    hash ^= chars.len() as u32;
    hash ^= 0xCE4B;
    hash as u16
}

/// `H0 = SHA512(salt + UTF-16LE password)`, then `Hn = SHA512(Hn-1 + n)`
/// `spin` times (ECMA-376 / MS-OFFCRYPTO).
pub fn salted_hash(password: &str, salt: &[u8], spin: u32) -> [u8; 64] {
    let mut data = salt.to_vec();
    for unit in password.encode_utf16() {
        data.extend_from_slice(&unit.to_le_bytes());
    }
    let mut h = sha512(&data);
    let mut buf = [0u8; 68];
    for i in 0..spin {
        buf[..64].copy_from_slice(&h);
        buf[64..].copy_from_slice(&i.to_le_bytes());
        h = sha512(&buf);
    }
    h
}

fn random_salt() -> [u8; 16] {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let mut seed = Vec::new();
    seed.extend_from_slice(&nanos.to_le_bytes());
    seed.extend_from_slice(&std::process::id().to_le_bytes());
    seed.extend_from_slice(&COUNTER.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    seed.extend_from_slice(&(&seed as *const _ as usize).to_le_bytes());
    let h = sha512(&seed);
    let mut salt = [0u8; 16];
    salt.copy_from_slice(&h[..16]);
    salt
}

// ------------------------------------------------------------------- SHA-512

const K: [u64; 80] = [
    0x428a2f98d728ae22, 0x7137449123ef65cd, 0xb5c0fbcfec4d3b2f, 0xe9b5dba58189dbbc, 0x3956c25bf348b538, 0x59f111f1b605d019,
    0x923f82a4af194f9b, 0xab1c5ed5da6d8118, 0xd807aa98a3030242, 0x12835b0145706fbe, 0x243185be4ee4b28c, 0x550c7dc3d5ffb4e2,
    0x72be5d74f27b896f, 0x80deb1fe3b1696b1, 0x9bdc06a725c71235, 0xc19bf174cf692694, 0xe49b69c19ef14ad2, 0xefbe4786384f25e3,
    0x0fc19dc68b8cd5b5, 0x240ca1cc77ac9c65, 0x2de92c6f592b0275, 0x4a7484aa6ea6e483, 0x5cb0a9dcbd41fbd4, 0x76f988da831153b5,
    0x983e5152ee66dfab, 0xa831c66d2db43210, 0xb00327c898fb213f, 0xbf597fc7beef0ee4, 0xc6e00bf33da88fc2, 0xd5a79147930aa725,
    0x06ca6351e003826f, 0x142929670a0e6e70, 0x27b70a8546d22ffc, 0x2e1b21385c26c926, 0x4d2c6dfc5ac42aed, 0x53380d139d95b3df,
    0x650a73548baf63de, 0x766a0abb3c77b2a8, 0x81c2c92e47edaee6, 0x92722c851482353b, 0xa2bfe8a14cf10364, 0xa81a664bbc423001,
    0xc24b8b70d0f89791, 0xc76c51a30654be30, 0xd192e819d6ef5218, 0xd69906245565a910, 0xf40e35855771202a, 0x106aa07032bbd1b8,
    0x19a4c116b8d2d0c8, 0x1e376c085141ab53, 0x2748774cdf8eeb99, 0x34b0bcb5e19b48a8, 0x391c0cb3c5c95a63, 0x4ed8aa4ae3418acb,
    0x5b9cca4f7763e373, 0x682e6ff3d6b2b8a3, 0x748f82ee5defb2fc, 0x78a5636f43172f60, 0x84c87814a1f0ab72, 0x8cc702081a6439ec,
    0x90befffa23631e28, 0xa4506cebde82bde9, 0xbef9a3f7b2c67915, 0xc67178f2e372532b, 0xca273eceea26619c, 0xd186b8c721c0c207,
    0xeada7dd6cde0eb1e, 0xf57d4f7fee6ed178, 0x06f067aa72176fba, 0x0a637dc5a2c898a6, 0x113f9804bef90dae, 0x1b710b35131c471b,
    0x28db77f523047d84, 0x32caab7b40c72493, 0x3c9ebe0a15c9bebc, 0x431d67c49c100d4c, 0x4cc5d4becb3e42b6, 0x597f299cfc657e2a,
    0x5fcb6fab3ad6faec, 0x6c44198c4a475817,
];

pub fn sha512(data: &[u8]) -> [u8; 64] {
    let mut h: [u64; 8] = [
        0x6a09e667f3bcc908, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1, 0x510e527fade682d1, 0x9b05688c2b3e6c1f,
        0x1f83d9abfb41bd6b, 0x5be0cd19137e2179,
    ];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 128 != 112 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u128) * 8).to_be_bytes());
    let mut w = [0u64; 80];
    for block in msg.as_chunks::<128>().0 {
        for (i, word) in block.as_chunks::<8>().0.iter().enumerate() {
            w[i] = u64::from_be_bytes(*word);
        }
        for i in 16..80 {
            let s0 = w[i - 15].rotate_right(1) ^ w[i - 15].rotate_right(8) ^ (w[i - 15] >> 7);
            let s1 = w[i - 2].rotate_right(19) ^ w[i - 2].rotate_right(61) ^ (w[i - 2] >> 6);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..80 {
            let s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 64];
    for (i, x) in h.iter().enumerate() {
        out[i * 8..i * 8 + 8].copy_from_slice(&x.to_be_bytes());
    }
    out
}

// -------------------------------------------------------------------- base64

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0;
    for c in text.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = B64.iter().position(|&b| b == c)? as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{:02x}", x)).collect()
    }

    #[test]
    fn sha512_matches_reference() {
        assert_eq!(
            hex(&sha512(b"abc")),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
        // Spans two blocks.
        assert_eq!(&hex(&sha512(&[b'a'; 200]))[..32], "4b11459c33f52a22ee8236782714c150");
    }

    #[test]
    fn excel_password_hashes() {
        // Reference values from Python's hashlib with the same construction.
        let salt: Vec<u8> = (0..16).collect();
        assert_eq!(base64_encode(&salt), "AAECAwQFBgcICQoLDA0ODw==");
        let h = salted_hash("secret", &salt, 1000);
        assert_eq!(base64_encode(&h), "beRsOEW5hgnfGpC0r+gdvIpkWH0Z1MMQdzvbTFscKwUs/P8cgikVLIjRJliVxPNFIY8IKWPw9fTenrNFQcPUYQ==");
        assert_eq!(base64_decode(&base64_encode(&h)).unwrap(), h.to_vec());
        let p = PasswordHash::with_salt("secret", salt, 1000);
        assert_eq!(p.verify("secret"), Ok(true));
        assert_eq!(p.verify("Secret"), Ok(false));
        assert_eq!(legacy_hash("test"), 0xCBEB);
        assert_eq!(legacy_hash("secret"), 0xDAA7);
        assert_eq!(legacy_hash(""), 0xCE4B);
        assert_eq!(PasswordHash::Legacy(0xCBEB).verify("test"), Ok(true));
        let other = PasswordHash::Salted { algorithm: "SHA-1".into(), salt: vec![], hash: vec![], spin: 1 };
        assert!(other.verify("x").is_err());
        assert!(check_password(&None, "anything").is_ok());
        // Two new hashes of one password differ (random salt) but both verify.
        let (a, b) = (PasswordHash::with_salt("pw", random_salt().to_vec(), 10), PasswordHash::with_salt("pw", random_salt().to_vec(), 10));
        assert_ne!(a, b);
        assert_eq!(a.verify("pw"), Ok(true));
    }
}
