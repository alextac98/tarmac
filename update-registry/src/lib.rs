// SPDX-License-Identifier: GPL-3.0-or-later
//! Authenticated Tarmac application releases. The device and the offline
//! packager use the same manifest format, file limits and verifier.
use openssl::{
    pkey::{Id, PKey, Public},
    sha::{Sha256, sha256},
    sign::Verifier,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

pub const BINARIES: [&str; 4] = [
    "aa-phone",
    "catplay-aa-rx",
    "tarmac-settings",
    "tarmac-dashboard",
];
pub const MANIFEST: &str = "tarmac-app.json";
pub const SIGNATURE: &str = "tarmac-app.json.sig";
const MANIFEST_LIMIT: u64 = 16 * 1024;
const FILE_LIMIT: u64 = 32 * 1024 * 1024;
const APP_LIMIT: u64 = 64 * 1024 * 1024;

type Result<T> = std::result::Result<T, String>;

/// The ID is SHA-256 of the exact signed manifest bytes, independent of
/// mutable tags or changes to the registry's annotations.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub sequence: u64,
    pub version: String,
    pub id: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    product: String,
    board: String,
    arch: String,
    base_abi: u32,
    channel: String,
    version: String,
    sequence: u64,
    files: [Binary; 4],
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binary {
    name: String,
    size: u64,
    sha256: String,
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 15) as usize] as char);
    }
    out
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Manifest {
    fn validate(&self) -> Result<()> {
        if self.schema != 1
            || self.product != "tarmac"
            || self.channel != "stable"
            || self.arch != "aarch64"
            || self.board != "rpi02w"
        {
            return Err("Release is not a stable Tarmac application for this board".into());
        }
        if self.base_abi != 1 {
            return Err("Base image update required".into());
        }
        if self.sequence == 0
            || self.version.len() > 64
            || !semver::Version::parse(&self.version)
                .is_ok_and(|v| v.pre.is_empty() && v.build.is_empty())
        {
            return Err("Invalid stable release version or sequence".into());
        }
        for (file, name) in self.files.iter().zip(BINARIES) {
            if file.name != name
                || !(1..=FILE_LIMIT).contains(&file.size)
                || !valid_hash(&file.sha256)
            {
                return Err(format!("Invalid signed metadata for {name}"));
            }
        }
        if self.size() > APP_LIMIT {
            return Err("Application exceeds local size limit".into());
        }
        Ok(())
    }

    fn size(&self) -> u64 {
        self.files.iter().map(|file| file.size).sum()
    }

    fn release(&self, bytes: &[u8]) -> Release {
        Release {
            sequence: self.sequence,
            version: self.version.clone(),
            id: hex(&sha256(bytes)),
        }
    }
}

fn regular(path: &Path, max: u64) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "Release file unavailable")?;
    let meta = file.metadata().map_err(|_| "Cannot stat release file")?;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() > max {
        return Err("Unsafe or oversized release file".into());
    }
    Ok(file)
}

fn metadata(path: &Path, cap: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    regular(path, cap)?
        .take(cap + 1)
        .read_to_end(&mut data)
        .map_err(|_| "Cannot read update metadata")?;
    if data.len() as u64 > cap {
        return Err("Oversized update metadata".into());
    }
    Ok(data)
}

fn public_key(path: &Path) -> Result<PKey<Public>> {
    let pem = metadata(path, 4096).map_err(|_| "No trusted update key in this image")?;
    PKey::public_key_from_pem(&pem)
        .ok()
        .filter(|key| key.id() == Id::ED25519)
        .ok_or_else(|| "Invalid release public key".into())
}

fn authenticated(key: &PKey<Public>, data: &[u8], signature: &[u8]) -> Result<Manifest> {
    if data.len() as u64 > MANIFEST_LIMIT
        || signature.len() != 64
        || !Verifier::new_without_digest(key)
            .and_then(|mut v| v.verify_oneshot(signature, data))
            .unwrap_or(false)
    {
        return Err("Release signature verification failed".into());
    }
    let manifest: Manifest = serde_json::from_slice(data).map_err(|_| "Invalid signed manifest")?;
    manifest.validate()?;
    Ok(manifest)
}

fn describe(dir: &Path, name: &str) -> Result<Binary> {
    let mut input = regular(&dir.join(name), FILE_LIMIT)?;
    let mut sha = Sha256::new();
    let mut buf = [0; 32 * 1024];
    let mut size = 0u64;
    loop {
        let n = input
            .read(&mut buf)
            .map_err(|_| format!("Cannot read {name}"))?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > FILE_LIMIT {
            return Err("Application file too large".into());
        }
        sha.update(&buf[..n]);
    }
    Ok(Binary {
        name: name.into(),
        size,
        sha256: hex(&sha.finish()),
    })
}

/// Generate the bytes an offline signer signs. The order is part of schema 1.
pub fn manifest(dir: &Path, version: &str, sequence: u64) -> Result<Vec<u8>> {
    let [a, b, c, d] = BINARIES.map(|name| describe(dir, name));
    let manifest = Manifest {
        schema: 1,
        product: "tarmac".into(),
        board: "rpi02w".into(),
        arch: "aarch64".into(),
        base_abi: 1,
        channel: "stable".into(),
        version: version.into(),
        sequence,
        files: [a?, b?, c?, d?],
    };
    manifest.validate()?;
    serde_json::to_vec(&manifest).map_err(|_| "Cannot encode manifest".into())
}

fn directory(dir: &Path) -> Result<fs::ReadDir> {
    if !fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
        return Err("Expected a release directory".into());
    }
    fs::read_dir(dir).map_err(|_| "Cannot inspect release directory".into())
}

/// Compare an unsigned candidate against a freshly generated manifest
/// before the offline signer opens the private key.
pub fn inspect_unsigned(dir: &Path, expected: &[u8]) -> Result<()> {
    if directory(dir)?.take(BINARIES.len() + 2).count() != BINARIES.len() + 1
        || metadata(&dir.join(MANIFEST), MANIFEST_LIMIT)? != expected
    {
        return Err("Unsigned candidate does not match the expected release".into());
    }
    Ok(())
}

/// Reauthenticate all files offline. The caller selects only the exact
/// release recorded in the journal, including its id and sequence.
pub fn verify(key: &Path, dir: &Path) -> Result<Release> {
    if directory(dir)?.take(7).count() != BINARIES.len() + 2 {
        return Err("Expected exactly six release files".into());
    }
    let data = metadata(&dir.join(MANIFEST), MANIFEST_LIMIT)?;
    let signature = metadata(&dir.join(SIGNATURE), 64)?;
    let manifest = authenticated(&public_key(key)?, &data, &signature)?;
    for file in &manifest.files {
        let actual = describe(dir, &file.name)?;
        if actual.size != file.size || actual.sha256 != file.sha256 {
            return Err(format!("Integrity check failed for {}", file.name));
        }
    }
    Ok(manifest.release(&data))
}

mod oci;
mod transport;
pub use oci::{Candidate, check, check_digest, download_os, download_os_digest};
