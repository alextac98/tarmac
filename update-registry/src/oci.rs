// SPDX-License-Identifier: GPL-3.0-or-later
use super::{
    BINARIES, BuildCode, Development, MANIFEST, MANIFEST_LIMIT, Manifest, Release, Result,
    SIGNATURE, authenticated, directory, hex, public_key,
    transport::{self, Curl, REGISTRY, Transport},
    valid_hash, verify_for,
};
use openssl::sha::sha256;
use serde::Deserialize;
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

const PACKAGE: &str = "alextac98/tarmac-app";
const DEVELOPMENT_PACKAGE: &str = "alextac98/tarmac-app-dev";
const ARTIFACT: &str = "application/vnd.tarmac.app.v1";
const RESERVE: u64 = 16 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Oci<const N: usize> {
    schema_version: u8,
    media_type: String,
    artifact_type: String,
    #[serde(bound(deserialize = "[Layer; N]: Deserialize<'de>"))]
    layers: [Layer; N],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Layer {
    media_type: String,
    digest: String,
    size: u64,
    annotations: Title,
}
#[derive(Deserialize)]
struct Title {
    #[serde(rename = "org.opencontainers.image.title")]
    name: String,
}

fn digest(data: &[u8]) -> String {
    format!("sha256:{}", hex(&sha256(data)))
}

impl<const N: usize> Oci<N> {
    fn layer(&self, name: &str) -> Result<&Layer> {
        let layer = self
            .layers
            .iter()
            .find(|l| l.annotations.name == name)
            .ok_or("Missing release layer")?;
        let media = if name == MANIFEST {
            "application/json"
        } else {
            "application/octet-stream"
        };
        if layer.media_type != media
            || !layer.digest.strip_prefix("sha256:").is_some_and(valid_hash)
        {
            return Err("Invalid release layer".into());
        }
        Ok(layer)
    }
}

/// A single checked channel snapshot. The bearer token and the network
/// transport are deliberately neither serializable nor printable.
pub struct Candidate {
    http: Box<dyn Transport>,
    token: String,
    key: PathBuf,
    package: &'static str,
    release: Release,
    manifest: Manifest,
    data: Vec<u8>,
    signature: Vec<u8>,
}

fn free_space(dir: &Path) -> Result<u64> {
    let path =
        CString::new(dir.as_os_str().as_encoded_bytes()).map_err(|_| "Invalid staging path")?;
    let mut stat = std::mem::MaybeUninit::uninit();
    // SAFETY: statvfs writes the provided struct on success. The path is
    // NUL terminated and lives for the entire call.
    let stat = unsafe {
        if libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) != 0 {
            return Err("Cannot measure free space".into());
        }
        stat.assume_init()
    };
    Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
}

fn create(dir: &Path, name: &str) -> Result<File> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(dir.join(name))
        .map_err(|_| "Cannot create staged file".into())
}

impl Candidate {
    pub fn release(&self) -> &Release {
        &self.release
    }

    /// Consumes this snapshot without resolving any tags again. The caller
    /// owns the private empty directory and discards it on any error.
    pub fn stage(self, dir: &Path) -> Result<()> {
        let available = free_space(dir)?;
        self.stage_with_budget(dir, available)
    }

    fn stage_with_budget(self, dir: &Path, available: u64) -> Result<()> {
        if directory(dir)?.next().is_some() {
            return Err("Staging directory must be empty".into());
        }
        if self.manifest.size() + RESERVE + 64 * 1024 > available {
            return Err("Insufficient space for update".into());
        }
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|_| "Cannot secure staging directory")?;
        for (name, bytes) in [(MANIFEST, &self.data), (SIGNATURE, &self.signature)] {
            let mut file = create(dir, name)?;
            file.write_all(bytes)
                .and_then(|_| file.sync_all())
                .map_err(|_| "Cannot persist update metadata")?;
        }
        for entry in self.manifest.files {
            let mut file = create(dir, &entry.name)?;
            let url = format!(
                "{REGISTRY}v2/{}/blobs/sha256:{}",
                self.package, entry.sha256
            );
            transport::get(
                self.http.as_ref(),
                &url,
                Some(&self.token),
                entry.size,
                &mut file,
            )?;
            file.sync_all().map_err(|_| "Cannot persist download")?;
        }
        // Authenticate the actual bytes on disk, before granting execute
        // permission on any binary. No downloaded scripts or archive parser.
        if verify_for(&self.key, dir, self.release.development.as_ref())? != self.release {
            return Err("Staged release changed".into());
        }
        for name in BINARIES {
            let file = File::open(dir.join(name)).map_err(|_| "Missing staged executable")?;
            file.set_permissions(fs::Permissions::from_mode(0o755))
                .and_then(|_| file.sync_all())
                .map_err(|_| "Cannot prepare executable")?;
        }
        File::open(dir)
            .and_then(|f| f.sync_all())
            .map_err(|_| "Cannot finalize staged directory".into())
    }
}

fn read_layer(
    http: &dyn Transport,
    package: &str,
    token: &str,
    layer: &Layer,
    max: u64,
) -> Result<Vec<u8>> {
    if !(1..=max).contains(&layer.size) {
        return Err("Invalid release metadata size".into());
    }
    let mut bytes = Vec::new();
    let url = format!("{REGISTRY}v2/{package}/blobs/{}", layer.digest);
    transport::get(http, &url, Some(token), layer.size, &mut bytes)?;
    if bytes.len() as u64 != layer.size || digest(&bytes) != layer.digest {
        return Err("Corrupt release metadata".into());
    }
    Ok(bytes)
}

fn snapshot<const N: usize>(
    http: &dyn Transport,
    package: &str,
    reference: &str,
    artifact: &str,
) -> Result<(Oci<N>, String)>
where
    for<'de> [Layer; N]: Deserialize<'de>,
{
    #[derive(Deserialize)]
    struct Auth {
        token: String,
    }
    let mut response = Vec::new();
    transport::get(
        http,
        &format!("{REGISTRY}token?service=ghcr.io&scope=repository:{package}:pull"),
        None,
        16 * 1024,
        &mut response,
    )?;
    let Auth { token } =
        serde_json::from_slice(&response).map_err(|_| "Invalid registry token response")?;
    if token.is_empty()
        || token.len() > 8192
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._~+-/=".contains(&b))
    {
        return Err("Invalid anonymous registry token".into());
    }
    response.clear();
    let url = format!("{REGISTRY}v2/{package}/manifests/{reference}");
    let reported = transport::get(http, &url, Some(&token), 64 * 1024, &mut response)?;
    let actual = digest(&response);
    if reported.as_ref() != Some(&actual) || (reference != "stable" && actual != reference) {
        return Err("Registry manifest digest mismatch".into());
    }
    let oci: Oci<N> =
        serde_json::from_slice(&response).map_err(|_| "Malformed Tarmac OCI manifest")?;
    if oci.schema_version != 2
        || oci.artifact_type != artifact
        || oci.media_type != "application/vnd.oci.image.manifest.v1+json"
    {
        return Err("Unexpected OCI artifact type".into());
    }
    Ok((oci, token))
}

/// Download one immutable bundle into a private directory. The registry digest
/// detects transport errors. Only RAUC can authorize installation.
pub fn download_os(board: &str, dir: &Path) -> Result<()> {
    pull_os(&Curl::for_os(), board, "stable", dir)
}

/// Release tooling must exercise the same anonymous fetch as an owner before
/// changing the stable tag. Never resolve the candidate by a mutable tag.
pub fn download_os_digest(board: &str, reference: &str, dir: &Path) -> Result<()> {
    if !reference.strip_prefix("sha256:").is_some_and(valid_hash) {
        return Err("Expected an OCI SHA-256 digest".into());
    }
    pull_os(&Curl::for_os(), board, reference, dir)
}

fn pull_os(http: &dyn Transport, board: &str, reference: &str, dir: &Path) -> Result<()> {
    if board.is_empty()
        || board.len() > 32
        || !board
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err("Invalid board identifier".into());
    }
    let package = format!("alextac98/tarmac-os-{board}");
    let (oci, token) = snapshot::<1>(http, &package, reference, "application/vnd.tarmac.os.v1")?;
    let layer = oci.layer("os.raucb")?;
    if !(1..=132 * 1024 * 1024).contains(&layer.size) || free_space(dir)? < layer.size + RESERVE {
        return Err("Invalid OS bundle size or insufficient space.".into());
    }
    let url = format!("{REGISTRY}v2/{package}/blobs/{}", layer.digest);
    let mut file = create(dir, "os.raucb")?;
    transport::get(http, &url, Some(&token), layer.size, &mut file)?;
    file.sync_all().map_err(|_| "Cannot persist OS download.")?;
    drop(file);
    let mut file = File::open(dir.join("os.raucb")).map_err(|_| "Missing OS download.")?;
    let mut hash = openssl::hash::Hasher::new(openssl::hash::MessageDigest::sha256())
        .map_err(|_| "SHA256 unavailable.")?;
    let size = std::io::copy(&mut file, &mut hash).map_err(|_| "Cannot read OS download.")?;
    if size != layer.size
        || format!("sha256:{}", hex(&hash.finish().map_err(|_| "Hash error.")?)) != layer.digest
    {
        return Err("Corrupt OS download.".into());
    }
    Ok(())
}

fn resolve(
    http: Box<dyn Transport>,
    key: &Path,
    reference: &str,
    floor: u64,
    expected: Option<&Development>,
) -> Result<Candidate> {
    let package = if expected.is_some() {
        DEVELOPMENT_PACKAGE
    } else {
        PACKAGE
    };
    let trusted = public_key(key)?;
    let (oci, token) = snapshot::<6>(http.as_ref(), package, reference, ARTIFACT)?;
    let data = read_layer(
        http.as_ref(),
        package,
        &token,
        oci.layer(MANIFEST)?,
        MANIFEST_LIMIT,
    )?;
    let signature = read_layer(http.as_ref(), package, &token, oci.layer(SIGNATURE)?, 64)?;
    let manifest = authenticated(&trusted, &data, &signature, expected)?;
    if manifest.sequence < floor {
        return Err("Release is older than the committed sequence".into());
    }
    // Exactly six distinct required names account for every layer. Only
    // signed fixed-name payload digests are used for subsequent downloads.
    for file in &manifest.files {
        let layer = oci.layer(&file.name)?;
        if layer.size != file.size || layer.digest != format!("sha256:{}", file.sha256) {
            return Err("Unsigned change to a release layer".into());
        }
    }
    Ok(Candidate {
        http,
        token,
        key: key.into(),
        package,
        release: manifest.release(&data),
        manifest,
        data,
        signature,
    })
}

/// Equality allows the supervisor to distinguish an unchanged release from
/// a sequence collision. Only a strictly newer release may enter a trial.
pub fn check(key: &Path, floor: u64) -> Result<Candidate> {
    resolve(Box::new(Curl::new()), key, "stable", floor, None)
}

/// Verify a version-pinned, anonymous GHCR pull before promoting it to stable.
pub fn check_digest(key: &Path, reference: &str) -> Result<Candidate> {
    if !reference.strip_prefix("sha256:").is_some_and(valid_hash) {
        return Err("Expected an OCI SHA-256 digest".into());
    }
    resolve(Box::new(Curl::new()), key, reference, 0, None)
}

/// Only a strictly parsed build code can select the separate development package.
pub fn check_development(key: &Path, code: &BuildCode) -> Result<Candidate> {
    resolve(
        Box::new(Curl::new()),
        key,
        &code.digest,
        0,
        Some(&code.source),
    )
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
