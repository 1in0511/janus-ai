//! Opening PDFs that are encrypted but open without a password, as files restricted
//! only against copying, printing or changes are: the standard security handler with
//! an empty user password, in RC4 or AES as each revision of it uses them.

use sha2::{Digest, Sha256, Sha384, Sha512};

/// The bytes a password is padded with to 32 (ISO 32000-1, 7.6.3.3).
const PAD: [u8; 32] = [
    0x28, 0xbf, 0x4e, 0x5e, 0x4e, 0x75, 0x8a, 0x41, 0x64, 0x00, 0x4e, 0x56, 0xff, 0xfa, 0x01, 0x08,
    0x2e, 0x2e, 0x00, 0xb6, 0xd0, 0x68, 0x3e, 0x80, 0x2f, 0x0c, 0xa9, 0xfe, 0x64, 0x53, 0x69, 0x7a,
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Method {
    /// Streams are left as they are (the `Identity` crypt filter).
    Identity,
    Rc4,
    Aes128,
    Aes256,
}

/// What an encryption dictionary of the standard security handler says.
pub(super) struct Standard<'a> {
    pub version: u32,
    pub revision: u32,
    /// Key length in bits, for versions 2 to 4.
    pub length: usize,
    pub owner: &'a [u8],
    pub user: &'a [u8],
    pub user_key: &'a [u8],
    pub permissions: i32,
    pub encrypt_metadata: bool,
    /// The first string of the trailer's `ID`.
    pub id: &'a [u8],
    pub streams: Method,
    pub strings: Method,
}

pub(super) struct Decryptor {
    key: Vec<u8>,
    method: Method,
    strings: Method,
    /// Revision 5 and later use the file key for every object.
    per_object: bool,
}

impl Decryptor {
    /// The decryptor for a file that opens with an empty password; `None` when it
    /// needs one.
    pub(super) fn open(standard: &Standard) -> Option<Self> {
        if standard.revision >= 5 {
            let user = standard.user.get(..48)?;
            let hash = |salt: &[u8]| hash_2b(standard.revision, b"", salt, b"");
            if hash(&user[32..40]) != user[..32] {
                return None;
            }
            let intermediate = hash(&user[40..48]);
            let mut key = standard.user_key.get(..32)?.to_vec();
            let cipher = Aes::new(&intermediate);
            let mut previous = [0u8; 16];
            for block in key.as_chunks_mut::<16>().0 {
                let encrypted = *block;
                let mut plain = cipher.decrypt(encrypted);
                for (byte, before) in plain.iter_mut().zip(previous) {
                    *byte ^= before;
                }
                block.copy_from_slice(&plain);
                previous = encrypted;
            }
            return Some(Self {
                key,
                method: standard.streams,
                strings: standard.strings,
                per_object: false,
            });
        }
        let length = match standard.version {
            1 => 5,
            _ => (standard.length / 8).clamp(5, 16),
        };
        let mut input = PAD.to_vec();
        input.extend(standard.owner.get(..32)?);
        input.extend(standard.permissions.to_le_bytes());
        input.extend(standard.id);
        if standard.revision >= 4 && !standard.encrypt_metadata {
            input.extend([0xff; 4]);
        }
        let mut hash = md5(&input);
        if standard.revision >= 3 {
            for _ in 0..50 {
                hash = md5(&hash[..length]);
            }
        }
        let key = hash[..length].to_vec();
        // The user password is empty if the key it gives turns the padding into `U`.
        let matches = if standard.revision == 2 {
            Some(rc4(&key, &PAD).as_slice()) == standard.user.get(..32)
        } else {
            let mut check = md5(&[PAD.as_slice(), standard.id].concat()).to_vec();
            for round in 0..20u8 {
                let key: Vec<u8> = key.iter().map(|byte| byte ^ round).collect();
                check = rc4(&key, &check);
            }
            Some(check.as_slice()) == standard.user.get(..16)
        };
        matches.then_some(Self {
            key,
            method: standard.streams,
            strings: standard.strings,
            per_object: true,
        })
    }

    /// The bytes of stream `number` `generation`, decrypted.
    pub(super) fn stream(&self, number: u32, generation: u16, data: &[u8]) -> Vec<u8> {
        self.apply(self.method, number, generation, data)
    }

    /// A string of object `number` `generation`, decrypted.
    pub(super) fn string(&self, number: u32, generation: u16, data: &[u8]) -> Vec<u8> {
        self.apply(self.strings, number, generation, data)
    }

    fn apply(&self, method: Method, number: u32, generation: u16, data: &[u8]) -> Vec<u8> {
        let key = if self.per_object {
            let mut input = self.key.clone();
            input.extend(&number.to_le_bytes()[..3]);
            input.extend(generation.to_le_bytes());
            if method == Method::Aes128 {
                input.extend(b"sAlT");
            }
            md5(&input)[..(self.key.len() + 5).min(16)].to_vec()
        } else {
            self.key.clone()
        };
        match method {
            Method::Identity => data.to_vec(),
            Method::Rc4 => rc4(&key, data),
            Method::Aes128 | Method::Aes256 => aes_cbc(&key, data),
        }
    }
}

/// The hash of a password for revisions 5 and 6 (ISO 32000-2, algorithm 2.B).
fn hash_2b(revision: u32, password: &[u8], salt: &[u8], user: &[u8]) -> [u8; 32] {
    let mut k: Vec<u8> = Sha256::digest([password, salt, user].concat()).to_vec();
    if revision == 5 {
        return k.try_into().expect("32 bytes");
    }
    let mut round = 0u32;
    loop {
        let block = [password, &k, user].concat().repeat(64);
        let cipher = Aes::new(&k[..16]);
        let mut previous: [u8; 16] = k[16..32].try_into().expect("16 bytes");
        let mut encrypted = Vec::with_capacity(block.len());
        for chunk in block.as_chunks::<16>().0 {
            let mut input = *chunk;
            for (byte, before) in input.iter_mut().zip(previous) {
                *byte ^= before;
            }
            previous = cipher.encrypt(input);
            encrypted.extend(previous);
        }
        let sum: u32 = encrypted[..16].iter().map(|&byte| u32::from(byte)).sum();
        k = match sum % 3 {
            0 => Sha256::digest(&encrypted).to_vec(),
            1 => Sha384::digest(&encrypted).to_vec(),
            _ => Sha512::digest(&encrypted).to_vec(),
        };
        round += 1;
        let last = u32::from(*encrypted.last().expect("not empty"));
        if round >= 64 && last + 32 <= round {
            break;
        }
    }
    k[..32].try_into().expect("32 bytes")
}

/// AES in CBC mode with the IV in the first block and PKCS #7 padding, as PDF
/// streams are.
fn aes_cbc(key: &[u8], data: &[u8]) -> Vec<u8> {
    // A key too short for AES-128, as a damaged or crafted dictionary can give, decrypts
    // nothing.
    let Some((iv, rest)) = data.split_first_chunk::<16>().filter(|_| key.len() >= 16) else {
        return Vec::new();
    };
    let cipher = Aes::new(key);
    let mut previous = *iv;
    let mut out = Vec::with_capacity(rest.len());
    for chunk in rest.as_chunks::<16>().0 {
        let block = *chunk;
        let plain = cipher.decrypt(block);
        out.extend(
            plain
                .iter()
                .zip(previous)
                .map(|(byte, before)| byte ^ before),
        );
        previous = block;
    }
    let padding = usize::from(out.last().copied().unwrap_or(0));
    if (1..=16).contains(&padding) && padding <= out.len() {
        out.truncate(out.len() - padding);
    }
    out
}

fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut state: [u8; 256] = std::array::from_fn(|index| index as u8);
    let mut j = 0u8;
    for i in 0..256 {
        j = j.wrapping_add(state[i]).wrapping_add(key[i % key.len()]);
        state.swap(i, usize::from(j));
    }
    let (mut i, mut j) = (0u8, 0u8);
    data.iter()
        .map(|byte| {
            i = i.wrapping_add(1);
            j = j.wrapping_add(state[usize::from(i)]);
            state.swap(usize::from(i), usize::from(j));
            let index = state[usize::from(i)].wrapping_add(state[usize::from(j)]);
            byte ^ state[usize::from(index)]
        })
        .collect()
}

fn md5(data: &[u8]) -> [u8; 16] {
    const SHIFTS: [u32; 16] = [7, 12, 17, 22, 5, 9, 14, 20, 4, 11, 16, 23, 6, 10, 15, 21];
    let constants: [u32; 64] =
        std::array::from_fn(|i| ((i as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32);
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend(((data.len() as u64).wrapping_mul(8)).to_le_bytes());
    let mut state = [0x6745_2301u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    for chunk in message.as_chunks::<64>().0 {
        let words: [u32; 16] = std::array::from_fn(|i| {
            u32::from_le_bytes(chunk[4 * i..4 * i + 4].try_into().expect("4 bytes"))
        });
        let [mut a, mut b, mut c, mut d] = state;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f
                .wrapping_add(a)
                .wrapping_add(constants[i])
                .wrapping_add(words[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(SHIFTS[i / 16 * 4 + i % 4]));
        }
        for (value, add) in state.iter_mut().zip([a, b, c, d]) {
            *value = value.wrapping_add(add);
        }
    }
    let mut out = [0u8; 16];
    for (bytes, value) in out.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *bytes = value.to_le_bytes();
    }
    out
}

/// Multiplication in AES's field.
const fn multiply(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0;
    while b != 0 {
        if b & 1 != 0 {
            product ^= a;
        }
        let high = a & 0x80;
        a <<= 1;
        if high != 0 {
            a ^= 0x1b;
        }
        b >>= 1;
    }
    product
}

/// The S-box, built from powers of 3 as FIPS 197 defines it.
const SBOX: [u8; 256] = {
    let mut table = [0u8; 256];
    table[0] = 0x63;
    let (mut p, mut q) = (1u8, 1u8);
    loop {
        // p times 3, q divided by 3.
        p ^= (p << 1) ^ if p & 0x80 != 0 { 0x1b } else { 0 };
        q ^= q << 1;
        q ^= q << 2;
        q ^= q << 4;
        if q & 0x80 != 0 {
            q ^= 0x09;
        }
        let x = q ^ q.rotate_left(1) ^ q.rotate_left(2) ^ q.rotate_left(3) ^ q.rotate_left(4);
        table[p as usize] = x ^ 0x63;
        if p == 1 {
            break;
        }
    }
    table
};

/// Products by the factors the cipher's column mixing uses, looked up rather than
/// worked out for each byte.
const fn products(factor: u8) -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut index = 0;
    while index < 256 {
        table[index] = multiply(index as u8, factor);
        index += 1;
    }
    table
}

const TIMES_2: [u8; 256] = products(2);
const TIMES_3: [u8; 256] = products(3);
const TIMES_9: [u8; 256] = products(9);
const TIMES_11: [u8; 256] = products(11);
const TIMES_13: [u8; 256] = products(13);
const TIMES_14: [u8; 256] = products(14);

const INVERSE_SBOX: [u8; 256] = {
    let mut table = [0u8; 256];
    let mut index = 0;
    while index < 256 {
        table[SBOX[index] as usize] = index as u8;
        index += 1;
    }
    table
};

struct Aes {
    /// Round keys, a block each, in the order the cipher uses them.
    keys: Vec<[u8; 16]>,
}

impl Aes {
    /// AES-128 or AES-256 by the key's length.
    fn new(key: &[u8]) -> Self {
        let words = if key.len() >= 32 { 8 } else { 4 };
        let rounds = words + 6;
        let mut schedule: Vec<[u8; 4]> = key[..4 * words].as_chunks::<4>().0.to_vec();
        let mut constant = 1u8;
        for index in words..4 * (rounds + 1) {
            let mut word = schedule[index - 1];
            if index % words == 0 {
                word.rotate_left(1);
                word = word.map(|byte| SBOX[usize::from(byte)]);
                word[0] ^= constant;
                constant = multiply(constant, 2);
            } else if words > 6 && index % words == 4 {
                word = word.map(|byte| SBOX[usize::from(byte)]);
            }
            let earlier = schedule[index - words];
            schedule.push(std::array::from_fn(|i| earlier[i] ^ word[i]));
        }
        let keys = schedule
            .as_chunks::<4>()
            .0
            .iter()
            .map(|block| std::array::from_fn(|i| block[i / 4][i % 4]))
            .collect();
        Self { keys }
    }

    fn encrypt(&self, mut block: [u8; 16]) -> [u8; 16] {
        let last = self.keys.len() - 1;
        add(&mut block, &self.keys[0]);
        for (round, key) in self.keys.iter().enumerate().skip(1) {
            block = block.map(|byte| SBOX[usize::from(byte)]);
            // Row r moves r places left; the block is column by column.
            block = std::array::from_fn(|i| block[(i + 4 * (i % 4)) % 16]);
            if round != last {
                for column in block.as_chunks_mut::<4>().0 {
                    let [a, b, c, d] = [column[0], column[1], column[2], column[3]];
                    let [i, j, k, l] = [a, b, c, d].map(usize::from);
                    column[0] = TIMES_2[i] ^ TIMES_3[j] ^ c ^ d;
                    column[1] = a ^ TIMES_2[j] ^ TIMES_3[k] ^ d;
                    column[2] = a ^ b ^ TIMES_2[k] ^ TIMES_3[l];
                    column[3] = TIMES_3[i] ^ b ^ c ^ TIMES_2[l];
                }
            }
            add(&mut block, key);
        }
        block
    }

    fn decrypt(&self, mut block: [u8; 16]) -> [u8; 16] {
        let last = self.keys.len() - 1;
        add(&mut block, &self.keys[last]);
        for round in (0..last).rev() {
            block = std::array::from_fn(|i| block[(i + 12 * (i % 4)) % 16]);
            block = block.map(|byte| INVERSE_SBOX[usize::from(byte)]);
            add(&mut block, &self.keys[round]);
            if round != 0 {
                for column in block.as_chunks_mut::<4>().0 {
                    let [a, b, c, d] =
                        [column[0], column[1], column[2], column[3]].map(usize::from);
                    column[0] = TIMES_14[a] ^ TIMES_11[b] ^ TIMES_13[c] ^ TIMES_9[d];
                    column[1] = TIMES_9[a] ^ TIMES_14[b] ^ TIMES_11[c] ^ TIMES_13[d];
                    column[2] = TIMES_13[a] ^ TIMES_9[b] ^ TIMES_14[c] ^ TIMES_11[d];
                    column[3] = TIMES_11[a] ^ TIMES_13[b] ^ TIMES_9[c] ^ TIMES_14[d];
                }
            }
        }
        block
    }
}

fn add(block: &mut [u8; 16], key: &[u8; 16]) {
    for (byte, key) in block.iter_mut().zip(key) {
        *byte ^= key;
    }
}

#[cfg(test)]
mod tests {
    use super::{Aes, md5, rc4};

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn md5_rc4_and_aes_match_their_published_examples() {
        assert_eq!(md5(b"").to_vec(), hex("d41d8cd98f00b204e9800998ecf8427e"));
        assert_eq!(
            md5(b"abc").to_vec(),
            hex("900150983cd24fb0d6963f7d28e17f72")
        );
        let long =
            b"12345678901234567890123456789012345678901234567890123456789012345678901234567890";
        assert_eq!(md5(long).to_vec(), hex("57edf4a22be3c955ac49da2e2107b67a"));
        assert_eq!(rc4(b"Key", b"Plaintext"), hex("bbf316e8d940af0ad3"));
        assert_eq!(rc4(b"Wiki", b"pedia"), hex("1021bf0420"));
        // FIPS 197, appendix C.
        let plain: [u8; 16] = hex("00112233445566778899aabbccddeeff").try_into().unwrap();
        for (key, cipher) in [
            (
                "000102030405060708090a0b0c0d0e0f",
                "69c4e0d86a7b0430d8cdb78070b4c55a",
            ),
            (
                "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
                "8ea2b7ca516745bfeafc49904b496089",
            ),
        ] {
            let aes = Aes::new(&hex(key));
            assert_eq!(aes.encrypt(plain).to_vec(), hex(cipher));
            assert_eq!(aes.decrypt(hex(cipher).try_into().unwrap()), plain);
        }
    }

    #[test]
    fn a_key_too_short_for_aes_decrypts_nothing_instead_of_panicking() {
        let data = [7u8; 48];
        assert!(super::aes_cbc(&[1; 10], &data).is_empty());
        assert_eq!(super::aes_cbc(&[1; 16], &data).len() % 16, 0);
    }
}
