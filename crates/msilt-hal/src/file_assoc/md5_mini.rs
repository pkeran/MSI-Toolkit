//! RFC 1321 MD5, used only for Windows association compatibility.
pub(crate) fn lowercase_utf16(s: &str) -> Vec<u16> {
    #[link(name="user32")]
    unsafe extern "system" { fn CharLowerBuffW(buffer: *mut u16,length: u32) -> u32; }
    let mut words: Vec<u16>=s.encode_utf16().collect();
    if !words.is_empty() { unsafe { CharLowerBuffW(words.as_mut_ptr(),words.len() as u32); } }
    words
}

pub(crate) fn md5(data: &[u8]) -> [u8; 16] {
    const S: [u32; 16] = [7,12,17,22,5,9,14,20,4,11,16,23,6,10,15,21];
    const K: [u32; 64] = [
        0xd76aa478,0xe8c7b756,0x242070db,0xc1bdceee,0xf57c0faf,0x4787c62a,0xa8304613,0xfd469501,
        0x698098d8,0x8b44f7af,0xffff5bb1,0x895cd7be,0x6b901122,0xfd987193,0xa679438e,0x49b40821,
        0xf61e2562,0xc040b340,0x265e5a51,0xe9b6c7aa,0xd62f105d,0x02441453,0xd8a1e681,0xe7d3fbc8,
        0x21e1cde6,0xc33707d6,0xf4d50d87,0x455a14ed,0xa9e3e905,0xfcefa3f8,0x676f02d9,0x8d2a4c8a,
        0xfffa3942,0x8771f681,0x6d9d6122,0xfde5380c,0xa4beea44,0x4bdecfa9,0xf6bb4b60,0xbebfbc70,
        0x289b7ec6,0xeaa127fa,0xd4ef3085,0x04881d05,0xd9d4d039,0xe6db99e5,0x1fa27cf8,0xc4ac5665,
        0xf4292244,0x432aff97,0xab9423a7,0xfc93a039,0x655b59c3,0x8f0ccc92,0xffeff47d,0x85845dd1,
        0x6fa87e4f,0xfe2ce6e0,0xa3014314,0x4e0811a1,0xf7537e82,0xbd3af235,0x2ad7d2bb,0xeb86d391,
    ];
    let mut state = [0x67452301u32,0xefcdab89,0x98badcfe,0x10325476];
    let blocks = (data.len() + 9).div_ceil(64);
    for block in 0..blocks {
        let mut bytes = [0u8; 64];
        for (i, b) in bytes.iter_mut().enumerate() {
            let pos = block * 64 + i;
            if pos < data.len() { *b = data[pos]; }
            else if pos == data.len() { *b = 0x80; }
        }
        if block == blocks - 1 { bytes[56..].copy_from_slice(&(data.len() as u64 * 8).to_le_bytes()); }
        let w: [u32;16] = std::array::from_fn(|i| u32::from_le_bytes(bytes[i*4..i*4+4].try_into().unwrap()));
        let [mut a,mut b,mut c,mut d] = state;
        for i in 0..64 {
            let (f,g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5*i+1)%16),
                2 => (b ^ c ^ d, (3*i+5)%16),
                _ => (c ^ (b | !d), (7*i)%16),
            };
            let next = b.wrapping_add(a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(w[g]).rotate_left(S[(i/16)*4+i%4]));
            a=d; d=c; c=b; b=next;
        }
        for (s,v) in state.iter_mut().zip([a,b,c,d]) { *s = s.wrapping_add(v); }
    }
    let mut out = [0;16];
    for (i,w) in state.iter().enumerate() { out[i*4..i*4+4].copy_from_slice(&w.to_le_bytes()); }
    out
}

pub(crate) fn base64_encode_8(bytes: [u8;8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(12);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32)<<16 | (c.get(1).copied().unwrap_or(0) as u32)<<8 | c.get(2).copied().unwrap_or(0) as u32;
        for i in 0..4 { out.push(if i > c.len() { '=' } else { ALPHABET[((n >> (18-i*6)) & 63) as usize] as char }); }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rfc1321_vectors() {
        for (input,expected) in [
            ("","d41d8cd98f00b204e9800998ecf8427e"),("a","0cc175b9c0f1b6a831c399e269772661"),
            ("abc","900150983cd24fb0d6963f7d28e17f72"),("message digest","f96b697d7cb7938d525a2f31aaf161d0"),
            ("abcdefghijklmnopqrstuvwxyz","c3fcd3d76192e4007dfb496cca67e13b"),
            ("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789","d174ab98d277d9f5a5611c2c9f419d9f"),
            ("12345678901234567890123456789012345678901234567890123456789012345678901234567890","57edf4a22be3c955ac49da2e2107b67a"),
        ] { assert_eq!(md5(input.as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>(),expected); }
    }
    #[test]
    fn base64_padding() { assert_eq!(base64_encode_8(*b"abcdefgh"),"YWJjZGVmZ2g="); }
}
