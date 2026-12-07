//! Streaming checksum verification (MD5 / SHA-1 / SHA-256).
//!
//! Verification runs after all chunks finish: the completed file is read
//! back in 1 MiB blocks and hashed without loading it into memory.

use std::io;
use std::path::Path;

use md5::Md5;
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest, Sha256};

/// Supported hash algorithms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HashAlgorithm {
    Md5,
    Sha1,
    Sha256,
}

impl HashAlgorithm {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "md5" => Some(Self::Md5),
            "sha1" | "sha-1" => Some(Self::Sha1),
            "sha256" | "sha-256" => Some(Self::Sha256),
            _ => None,
        }
    }

    pub fn canonical_name(&self) -> &'static str {
        match self {
            Self::Md5 => "md5",
            Self::Sha1 => "sha1",
            Self::Sha256 => "sha256",
        }
    }

    fn hex_digest_of_file(self, path: &Path) -> io::Result<String> {
        fn hash_with<D: Digest>(path: &Path) -> io::Result<String> {
            let mut file = std::fs::File::open(path)?;
            let mut hasher = D::new();
            let mut buf = vec![0u8; 1024 * 1024];
            loop {
                let n = std::io::Read::read(&mut file, &mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            Ok(hex::encode(hasher.finalize()))
        }
        match self {
            Self::Md5 => hash_with::<Md5>(path),
            Self::Sha1 => hash_with::<Sha1>(path),
            Self::Sha256 => hash_with::<Sha256>(path),
        }
    }
}

/// A checksum requirement: algorithm + expected hex digest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChecksumSpec {
    pub algorithm: HashAlgorithm,
    /// Lowercase hex digest, with or without spaces.
    pub expected: String,
}

impl ChecksumSpec {
    pub fn new(algorithm: HashAlgorithm, expected: impl Into<String>) -> Self {
        Self {
            algorithm,
            expected: expected.into().trim().to_ascii_lowercase(),
        }
    }

    /// Parse a spec of the form `sha256:<hex>`, `md5=<hex>` or bare `<hex>`
    /// (defaults to SHA-256 when bare).
    pub fn parse(spec: &str) -> Option<Self> {
        let spec = spec.trim();
        let (algo_name, digest) = match spec.split_once([':', '=']) {
            Some((a, d)) => (a.trim(), d.trim()),
            None => ("sha256", spec),
        };
        if digest.is_empty() {
            return None;
        }
        let algorithm = HashAlgorithm::from_name(algo_name)?;
        Some(Self::new(algorithm, digest))
    }

    pub fn algorithm_name(&self) -> &'static str {
        self.algorithm.canonical_name()
    }

    /// Hash `path` and compare with the expected digest.
    pub fn verify_file(&self, path: &Path) -> io::Result<std::result::Result<(), String>> {
        let actual = self.algorithm.hex_digest_of_file(path)?;
        let actual_compact = actual.replace(' ', "");
        let expected_compact = self.expected.replace(' ', "");
        if actual_compact == expected_compact {
            Ok(Ok(()))
        } else {
            Ok(Err(actual))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_temp(content: &[u8]) -> std::path::PathBuf {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(content).unwrap();
        let (mut file, path) = f.keep().unwrap();
        file.flush().unwrap();
        drop(file);
        path
    }

    #[test]
    fn known_digests() {
        // Standard public test vectors.
        let p = write_temp(b"abc");
        let c = ChecksumSpec::new(
            HashAlgorithm::Md5,
            "900150983cd24fb0d6963f7d28e17f72",
        );
        assert!(c.verify_file(&p).unwrap().is_ok());

        let c = ChecksumSpec::new(
            HashAlgorithm::Sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        );
        assert!(c.verify_file(&p).unwrap().is_ok());

        // empty content
        let p = write_temp(b"");
        let c = ChecksumSpec::new(HashAlgorithm::Sha1, "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert!(c.verify_file(&p).unwrap().is_ok());
    }

    #[test]
    fn parse_specs() {
        let c = ChecksumSpec::parse("sha256:ABC123").unwrap();
        assert_eq!(c.algorithm, HashAlgorithm::Sha256);
        assert_eq!(c.expected, "abc123");

        let c = ChecksumSpec::parse("md5=d41d8cd98f00b204e9800998ecf8427e").unwrap();
        assert_eq!(c.algorithm, HashAlgorithm::Md5);

        // bare digest -> sha256 default
        let c = ChecksumSpec::parse("d41d8cd98f00b204e9800998ecf8427e").unwrap();
        assert_eq!(c.algorithm, HashAlgorithm::Sha256);

        assert!(ChecksumSpec::parse("crc32:x").is_none());
        assert!(ChecksumSpec::parse("").is_none());
    }

    #[test]
    fn mismatch_reports_actual() {
        let p = write_temp(b"blitzdl");
        let c = ChecksumSpec::new(HashAlgorithm::Sha256, "deadbeef");
        match c.verify_file(&p).unwrap() {
            Ok(()) => panic!("should mismatch"),
            Err(actual) => assert_eq!(actual.len(), 64),
        }
    }
}
