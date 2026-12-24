//! Exact MIT cssxn/UserChoiceLatestHash codec, with sparse tables.
use super::{hash_classic::mix_hash, hash_latest_tables::*};

pub(crate) fn build_canonical_input(
    assoc: &str,
    ts: &str,
    machine: &str,
    prog: &str,
    sid: &str,
) -> String {
    match machine.encode_utf16().last().unwrap_or(0) % 3 {
        0 => format!(
            "Copyright (C) Microsoft. All rights reserved {{3822B7CA-C2F4-4889-B8CC-4CE39A8FB81C}}{assoc}{ts}{machine}{prog}{sid}"
        ),
        1 => format!(
            "Copyright (C) Microsoft. All rights reserved {{D185E0A1-E265-4724-AA21-3A17B038D72E}}{ts}{assoc}{sid}{machine}{prog}"
        ),
        _ => format!(
            "{sid}{ts}Copyright (C) Microsoft. All rights reserved {{97B6BCF4-C367-4577-95BE-73BD3053A5E0}}{assoc}{machine}{prog}"
        ),
    }
}

struct Encoder {
    entries: Vec<u64>,
    seen: [u64; SEEN_QWORD_COUNT],
    last: u64,
    repeat: u32,
    total: u32,
}
impl Encoder {
    fn push(&mut self, value: u64) {
        let idx = (value % SEEN_MODULO as u64) as usize;
        self.seen[idx >> 6] |= 1 << (idx & 63);
        self.entries.push(value);
    }
    fn previous(&self, value: u64) -> Option<u64> {
        let idx = (value % SEEN_MODULO as u64) as usize;
        if self.seen[idx >> 6] & (1 << (idx & 63)) == 0 {
            return None;
        }
        self.entries
            .iter()
            .rev()
            .take(0x400)
            .position(|v| *v == value)
            .map(|i| i as u64 + 1)
    }
    fn emit(
        &mut self,
        token: u64,
        kind: usize,
        cursor: &mut usize,
        input: &[u16],
        first: bool,
        classes: &[u8],
    ) {
        if token == self.last && self.repeat < 255 {
            self.repeat += 1;
            return;
        }
        if self.repeat != 0 {
            if let Some(distance) = self.previous(self.last) {
                let rep = self.repeat - 1;
                let entry = if distance >= 0x800 {
                    self.push((token >> 17) | ((rep as u64) << 48) | REPEAT_TOKEN_A);
                    self.last
                } else {
                    (token >> 27)
                        | ((((distance as u16).wrapping_sub(1) as u32 & 0x3ff | rep << 11) as u64)
                            << 37)
                        | REPEAT_TOKEN_B
                };
                self.push(entry);
                self.last = REPEAT_SENTINEL;
                self.repeat = 0;
                *cursor -= if distance >= 0x800 {
                    LONG_REWIND_TABLE[kind]
                } else {
                    SHORT_REWIND_TABLE[kind]
                } as usize;
                return;
            }
        } else if first && *cursor < input.len() {
            if let Some(distance) = self.previous(token) {
                let next = TOKEN_REGION[class(input[*cursor], classes) + 256] as usize;
                let entry = if distance >= 0x800 {
                    token
                } else {
                    (token >> 18) | ((distance - 1) << 46) | REPEAT_TOKEN_C
                };
                self.push(entry);
                if distance < 0x800 {
                    *cursor -= SHORT_REWIND_TABLE[next + 256] as usize;
                }
                self.last = token;
                return;
            }
        }
        self.push(token);
        self.last = token;
    }
    fn flush(&mut self) {
        if self.repeat == 0 {
            return;
        }
        let entry = if self.last == REPEAT_SENTINEL {
            (self.repeat as u64) << 48 | REPEAT_TOKEN_D
        } else if let Some(d) = self.previous(self.last) {
            ((((d as u16).wrapping_sub(1) as u32 & 0x3ff | (self.repeat - 1) << 11) as u64) << 37)
                | REPEAT_TOKEN_E
        } else {
            self.push((self.repeat as u64) << 48 | REPEAT_TOKEN_D);
            self.last
        };
        self.push(entry);
        self.repeat = 0;
        self.last = REPEAT_SENTINEL;
    }
}
fn class(ch: u16, classes: &[u8]) -> usize {
    if ch >> 8 != 0 {
        classes[(ch >> 8) as usize] as usize + 8
    } else {
        classes[ch as usize] as usize
    }
}
fn token(
    input: &[u16],
    cursor: usize,
    classes: &[u8],
    bits: &[u8],
    second: bool,
) -> Option<(u64, usize, usize)> {
    let remain = input.len() - cursor;
    let mut code = TOKEN_REGION[class(input[cursor], classes) + 256] as usize;
    let mut len = TOKEN_REGION[code] as usize;
    if len > remain {
        if !second {
            return None;
        }
        code = FALLBACK_TOKEN_CODE_TABLE[remain] as usize;
        len = TOKEN_REGION[code] as usize;
    }
    loop {
        if (0..len.min(remain)).all(|i| (input[cursor + i] as u64) < (1u64 << bits[168 * code + i]))
        {
            break;
        }
        code += 1;
        len = TOKEN_REGION[code] as usize;
        if len > remain {
            break;
        }
    }
    let mut result = (code as u8 as u64) << 56;
    let mut shift = 56;
    for i in 0..len.min(remain) {
        shift -= bits[168 * code + i] as u32;
        result |= (input[cursor + i] as u64) << shift;
    }
    Some((result, code, len))
}

pub(crate) fn compute_latest_hash(canonical: &str) -> String {
    let input = super::md5_mini::lowercase_utf16(canonical);
    let classes = byte_class_table();
    let bits = token_bit_width_table();
    let mut e = Encoder {
        entries: vec![0],
        seen: [0; SEEN_QWORD_COUNT],
        last: REPEAT_SENTINEL,
        repeat: 0,
        total: 0,
    };
    let quota = |n: usize| {
        let r = ((2249744775u64 * n as u32 as u64) >> 32) as usize;
        (r + ((n - r) >> 1)) >> 7
    };
    let mut cursor = 0;
    let mut consumed = 0;
    while quota(input.len() - cursor) > 1 {
        let limit = quota(input.len() - cursor) - 1;
        for _ in 0..limit {
            let Some((t, k, l)) = token(&input, cursor, &classes, &bits, false) else {
                break;
            };
            consumed += l;
            cursor += l;
            e.emit(t, k, &mut cursor, &input, true, &classes);
        }
    }
    let input = &input[consumed..];
    cursor = 0;
    while cursor < input.len() {
        let (t, k, l) = token(input, cursor, &classes, &bits, true).unwrap();
        e.total += l as u32;
        cursor += l;
        e.emit(t, k, &mut cursor, input, false, &classes);
    }
    e.flush();
    e.entries[0] = e.total as u64 | (e.entries.len() as u64) << 32;
    let bytes: Vec<u8> = e
        .entries
        .iter()
        .flat_map(|v| (0..4).map(move |i| (v >> (i * 16)) as u16))
        .filter(|v| *v != 0)
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    mix_hash(&bytes, PROVIDED_SEED_A, PROVIDED_SEED_B)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upstream_vector() {
        let canonical = build_canonical_input(
            ".pdd",
            "01dcb06ea49f32a0",
            "B4DEB148-0249-44C4-A8D3-5409E822C599",
            "MSEdgePDF",
            "S-1-5-21-673349297-2269585490-1023937497-500",
        );
        assert_eq!(
            canonical.to_ascii_lowercase(),
            "copyright (c) microsoft. all rights reserved {3822b7ca-c2f4-4889-b8cc-4ce39a8fb81c}.pdd01dcb06ea49f32a0b4deb148-0249-44c4-a8d3-5409e822c599msedgepdfs-1-5-21-673349297-2269585490-1023937497-500"
        );
        assert_eq!(compute_latest_hash(&canonical), "JOBZ2dl4dKM=");
    }
    #[test]
    fn canonical_templates_cover_all_three_machine_id_branches() {
        let b0 = build_canonical_input(
            ".jpg",
            "01dd000000000000",
            "00000000-1111-2222-3333-444444444440",
            "Photos",
            "S-1-5-21-123-456-789-1001",
        );
        let b1 = build_canonical_input(
            ".jpg",
            "01dd000000000000",
            "00000000-1111-2222-3333-444444444441",
            "Photos",
            "S-1-5-21-123-456-789-1001",
        );
        let b2 = build_canonical_input(
            ".jpg",
            "01dd000000000000",
            "00000000-1111-2222-3333-444444444442",
            "Photos",
            "S-1-5-21-123-456-789-1001",
        );
        assert!(b0.contains("{3822B7CA-C2F4-4889-B8CC-4CE39A8FB81C}.jpg01dd000000000000"));
        assert!(b1.contains("{D185E0A1-E265-4724-AA21-3A17B038D72E}01dd000000000000.jpg"));
        assert!(b2.starts_with("S-1-5-21-123-456-789-100101dd000000000000Copyright"));
        assert_eq!(compute_latest_hash(&b0).len(), 12);
        assert_eq!(compute_latest_hash(&b1).len(), 12);
        assert_eq!(compute_latest_hash(&b2).len(), 12);
        assert_ne!(compute_latest_hash(&b0), compute_latest_hash(&b1));
        assert_ne!(compute_latest_hash(&b1), compute_latest_hash(&b2));
    }
}
