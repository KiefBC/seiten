//! One sequential pass. ED2K is only an optional compatibility key.
use md4::{Digest, Md4};
use std::io::{self, Read};

const CHUNK: usize = 9_728_000;
const BUFFER: usize = 256 * 1024;

#[derive(Debug)]
pub(super) struct Digests {
    pub strong: String,
    pub red: Option<String>,
    pub blue: Option<String>,
}

#[derive(Default)]
struct Ed2k {
    part: Md4,
    fold: Md4,
    first: Option<[u8; 16]>,
    used: usize,
    chunks: u64,
}

impl Ed2k {
    fn update(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            let n = (CHUNK - self.used).min(bytes.len());
            self.part.update(&bytes[..n]);
            bytes = &bytes[n..];
            self.used += n;
            if self.used == CHUNK {
                let part = self.part.finalize_reset();
                self.first.get_or_insert(part.into());
                self.fold.update(part);
                self.chunks += 1;
                self.used = 0;
            }
        }
    }

    fn finish(mut self) -> (String, Option<String>) {
        let tail = self.part.finalize();
        if self.chunks == 0 {
            return (format!("{tail:x}"), None);
        }
        // At exact multiples red includes the empty tail. Blue omits it
        // and uses the unwrapped first digest for a single complete chunk.
        let blue = (self.used == 0).then(|| {
            if self.chunks == 1 {
                let first = md4::digest::Output::<Md4>::from(self.first.unwrap());
                format!("{first:x}")
            } else {
                format!("{:x}", self.fold.clone().finalize())
            }
        });
        self.fold.update(tail);
        (format!("{:x}", self.fold.finalize()), blue)
    }
}

pub(super) fn compute(
    mut input: impl Read,
    expected: u64,
    ed2k: bool,
    mut progress: impl FnMut(u64) -> Result<(), &'static str>,
) -> Result<Digests, &'static str> {
    let mut strong = blake3::Hasher::new();
    let mut compatibility = ed2k.then(Ed2k::default);
    let mut total = 0u64;
    let mut buffer = vec![0u8; BUFFER];
    loop {
        progress(total)?;
        let n = match input.read(&mut buffer) {
            Ok(0) if total == expected => break,
            Ok(0) => return Err("changed"),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err("read"),
        };
        total = total
            .checked_add(n as u64)
            .filter(|t| *t <= expected)
            .ok_or("changed")?;
        strong.update(&buffer[..n]);
        if let Some(ed) = &mut compatibility {
            ed.update(&buffer[..n]);
        }
    }
    let (red, blue) = compatibility.map_or((None, None), |ed| {
        let (red, blue) = ed.finish();
        (Some(red), blue)
    });
    Ok(Digests {
        strong: strong.finalize().to_hex().to_string(),
        red,
        blue,
    })
}

// Keep comparison-only algorithms out of the production reader.
#[cfg(test)]
pub(in crate::api::scanner) fn measure(
    mut file: std::fs::File,
    size: u64,
    mode: &str,
) -> (String, Option<String>, usize) {
    let mut reads = 0;
    if matches!(mode, "blake3" | "blake3_ed2k") {
        let result = compute(file, size, mode == "blake3_ed2k", |_| {
            reads += 1;
            Ok(())
        })
        .unwrap();
        return (result.strong, result.red, reads);
    }
    let mut sha = matches!(mode, "sha256" | "sha256_ed2k").then(sha2::Sha256::default);
    let mut ed = matches!(mode, "ed2k" | "sha256_ed2k").then(Ed2k::default);
    let mut buf = vec![0; BUFFER];
    let mut total = 0;
    loop {
        reads += 1;
        let n = file.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        total += n as u64;
        let chunk = std::hint::black_box(&buf[..n]);
        if let Some(hash) = &mut sha {
            hash.update(chunk);
        }
        if let Some(hash) = &mut ed {
            hash.update(chunk);
        }
    }
    assert_eq!(total, size);
    (
        sha.map(|h| format!("{:x}", h.finalize()))
            .unwrap_or_default(),
        ed.map(|h| h.finish().0),
        reads,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use md4::Digest;
    use std::io::{self, Read};

    // Published AVDump3 / RHash zero vectors, red first.
    #[test]
    fn ed2k_vectors() {
        for (bytes, red, blue) in [
            (0, "31d6cfe0d16ae931b73c59d7e0c089c0", None),
            (1, "47c61a0fa8738ba77308a8a600f88e4b", None),
            (9727999, "ac44b93fc9aff773ab0005c911f8396f", None),
            (
                9728000,
                "fc21d9af828f92a8df64beac3357425d",
                Some("d7def262a127cd79096a108e7a9fc138"),
            ),
            (9728001, "06329e9dba1373512c06386fe29e3c65", None),
            (
                19456000,
                "114b21c63a74b6ca922291a11177dd5c",
                Some("194ee9e4fa79b2ee9f8829284c466051"),
            ),
            (
                48640000,
                "3b613901daba54f6c0671793e28a1205",
                Some("117f9f644f2f568f749fbd345db9b11e"),
            ),
        ] {
            let result = compute(io::repeat(0).take(bytes), bytes, true, |_| Ok(())).unwrap();
            assert_eq!(result.red.as_deref(), Some(red));
            assert_eq!(result.blue.as_deref(), blue);
        }
    }

    struct Short<'a>(&'a [u8], u32);
    impl Read for Short<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.1 = self.1.wrapping_mul(1664525).wrapping_add(1013904223);
            if self.1 % 13 == 1 {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let n = buf.len().min(1 + self.1 as usize % 65536);
            self.0.read(&mut buf[..n])
        }
    }
    #[test]
    fn nonuniform_short_reads_match_independent_folds() {
        let bytes: Vec<u8> = (0..19_456_001u32)
            .map(|i| (i.wrapping_mul(1033) >> 8) as u8)
            .collect();
        for n in [
            9_727_999, 9_728_000, 9_728_001, 19_455_999, 19_456_000, 19_456_001,
        ] {
            let data = &bytes[..n];
            let mut reader = Short(data, 5);
            let result = compute(&mut reader, n as u64, true, |_| Ok(())).unwrap();
            assert!(reader.0.is_empty());
            assert_eq!(result.strong, blake3::hash(data).to_hex().as_str());
            let mut chunks: Vec<_> = data
                .chunks(9_728_000)
                .map(|bytes| <[u8; 16]>::from(md4::Md4::digest(bytes)))
                .collect();
            let fold = |c: &[[u8; 16]]| {
                if c.len() == 1 {
                    c[0].iter().map(|n| format!("{n:02x}")).collect::<String>()
                } else {
                    format!("{:x}", md4::Md4::digest(c.concat()))
                }
            };
            let blue = fold(&chunks);
            if n % 9_728_000 == 0 {
                chunks.push(md4::Md4::digest([]).into());
            }
            let red = fold(&chunks);
            assert_eq!(result.blue, (red != blue).then_some(blue));
            assert_eq!(result.red, Some(red));
        }
    }

    #[test]
    fn exact_eof_and_cancellation() {
        for size in [2, 4, 4_294_967_299] {
            assert_eq!(
                compute(&b"abc"[..], size, false, |_| Ok(())).unwrap_err(),
                "changed"
            );
        }
        let r = compute(&b"abc"[..], 3, false, |_| Ok(())).unwrap();
        assert_eq!(
            r.strong,
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
        );
        assert!(r.red.is_none() && r.blue.is_none());
        assert_eq!(
            compute(&b"abc"[..], 3, true, |_| Err("cancelled")).unwrap_err(),
            "cancelled"
        );
    }
}
