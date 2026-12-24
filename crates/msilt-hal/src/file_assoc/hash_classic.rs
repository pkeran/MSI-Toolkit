//! MIT SFTA/shell32 two-pass mixer; all arithmetic is modulo 2^32.
use super::md5_mini::{base64_encode_8, lowercase_utf16, md5};
use std::num::Wrapping as W;

pub(crate) fn mix_hash(bytes: &[u8], seed_a: [u32; 4], seed_b: [u32; 4]) -> String {
    let digest = md5(bytes);
    let m0 = W(u32::from_le_bytes(digest[0..4].try_into().unwrap()) | 1);
    let m1 = W(u32::from_le_bytes(digest[4..8].try_into().unwrap()) | 1);
    let a = seed_a.map(W);
    let b = seed_b.map(W);
    let hi = |x: W<u32>| W(x.0 >> 16);
    let (mut aa, mut sa, mut ab, mut sb) = (W(0u32), W(0u32), W(0u32), W(0u32));
    for pair in bytes.chunks_exact(8) {
        let p = W(u32::from_le_bytes(pair[..4].try_into().unwrap()));
        let q = W(u32::from_le_bytes(pair[4..].try_into().unwrap()));
        let x = aa + p;
        let t = x * (m0 + a[0]) - hi(x) * a[3];
        let s = t * a[1] + hi(t) * W(0x689b6b9f);
        let part = s * W(0xea970001) - hi(s) * W(0x3c101569);
        let w = q + part;
        let t = w * (m1 + W(0x13db0000)) - hi(w) * a[2];
        let temp = t * W(0x59c3af2d) - hi(t) * W(0x2232e0f1);
        aa = hi(temp) * W(0x35bd1ec9) + temp * W(0x1ec90001);
        sa += part + aa;
        let t = (p + ab) * m0;
        let x = t * W(0xb1110000) - hi(t) * W(0x30674eef);
        let y = x * b[2];
        let c = hi(y - hi(x) * W(0x78f7a461)) * b[0] - hi(x) * W(0x164d0000) - y * W(0x46930000);
        let d = hi(c) * W(0x257e1d83) + c * W(0x1d830000);
        let f = (q + d) * m1;
        let g = f * W(0x16f50000) - hi(f) * W(0x5d8be90b);
        let h = hi(g) * b[3];
        let j = (g * W(0x69010000) + h) * b[1];
        let k = hi(W(0) - h - g * W(0x69010000));
        let m = k * W(0x7c932b89) - j;
        ab = k * W(0xf2310000) - hi(m) * W(0x405b6097) + j * W(0x60970000);
        sb += d + ab;
    }
    let mut out = [0; 8];
    out[..4].copy_from_slice(&(aa.0 ^ ab.0).to_le_bytes());
    out[4..].copy_from_slice(&(sa.0 ^ sb.0).to_le_bytes());
    base64_encode_8(out)
}

pub(crate) fn compute_classic_hash(
    ext: &str,
    sid: &str,
    prog_id: &str,
    timestamp_hex: &str,
) -> String {
    let input = format!(
        "{ext}{sid}{prog_id}{timestamp_hex}user choice set via windows user experience {{d18b6dd5-6124-4341-9318-804003bafa0b}}"
    );
    let bytes: Vec<u8> = lowercase_utf16(&input)
        .into_iter()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    mix_hash(
        &bytes,
        [0x69fb0000, 0x79f8a395, 0x3ce8ec25, 0x10fa9605],
        [0x12ceb96d, 0x2b890000, 0x5b9f0000, 0x2c7c6901],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_ps_sfta_vectors() {
        assert_eq!(
            compute_classic_hash(
                ".msilt_unit_probe",
                "S-1-5-21-123-456-789-1001",
                "MSIToolkit.Probe",
                "01dd641e032c1500"
            ),
            "tLqH8h18dJA="
        );
        let jpg_hash = compute_classic_hash(
            ".jpg",
            "S-1-5-21-123-456-789-1001",
            "AppX43hnxtbyyps62jhe9sqpdzxn1790zetc",
            "01dd641e032c1500",
        );
        assert_eq!(jpg_hash.len(), 12);
        assert!(jpg_hash.ends_with('='));
        assert_ne!(jpg_hash, "tLqH8h18dJA=");
    }
    #[test]
    fn canonical_case_is_deterministic() {
        assert_eq!(
            compute_classic_hash(".JPG", "S-1-5-21-1", "Photos", "01DD000000000000"),
            compute_classic_hash(".jpg", "s-1-5-21-1", "photos", "01dd000000000000")
        );
    }
}
