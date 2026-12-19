// SPDX-License-Identifier: GPL-3.0-or-later
//! Fake only HTTPS. Generate fresh keys and real bytes for every layer.
use super::*;
use crate::{manifest, transport::Response, verify};
use openssl::{
    pkey::{PKey, Private},
    sign::Signer,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    os::unix::fs::symlink,
    sync::{Arc, Mutex},
};
use tempfile::TempDir;

struct Mock {
    envelope: Value,
    blobs: HashMap<String, Vec<u8>>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Transport for Mock {
    fn request(
        &self,
        url: &str,
        token: Option<&str>,
        limit: u64,
        out: &mut dyn Write,
    ) -> Result<Response> {
        self.requests.lock().unwrap().push(url.to_owned());
        let package = if self.envelope["artifactType"] == "application/vnd.tarmac.os.v1" {
            "alextac98/tarmac-os-rpi02w"
        } else if self.envelope["testPackage"] == "development" {
            DEVELOPMENT_PACKAGE
        } else {
            PACKAGE
        };
        let endpoint = format!("{REGISTRY}v2/{package}");
        if url == format!("{REGISTRY}token?service=ghcr.io&scope=repository:{package}:pull") {
            assert_eq!(token, None);
            out.write_all(br#"{"token":"example"}"#).unwrap();
            return Ok(Response::Body { digest: None });
        }
        assert_eq!(token, Some("example"));
        let (bytes, hash) = if url.starts_with(&format!("{endpoint}/manifests/")) {
            let bytes = serde_json::to_vec(&self.envelope).unwrap();
            let hash = digest(&bytes);
            (bytes, Some(hash))
        } else {
            let hash = url.strip_prefix(&format!("{endpoint}/blobs/")).unwrap();
            (self.blobs[hash].clone(), None)
        };
        assert!(bytes.len() as u64 <= limit);
        out.write_all(&bytes).unwrap();
        Ok(Response::Body { digest: hash })
    }
}

struct Signed {
    dir: TempDir,
    key: PKey<Private>,
    path: PathBuf,
}

impl Signed {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let key = PKey::generate_ed25519().unwrap();
        let path = dir.path().join("release.pub");
        fs::write(&path, key.public_key_to_pem().unwrap()).unwrap();
        for name in BINARIES {
            fs::write(dir.path().join(name), name.repeat(5000)).unwrap();
        }
        Self { dir, key, path }
    }
    fn data(&self) -> Vec<u8> {
        manifest(self.dir.path(), "1.0.2", 4).unwrap()
    }
    fn signature(&self, data: &[u8]) -> Vec<u8> {
        Signer::new_without_digest(&self.key)
            .unwrap()
            .sign_oneshot_to_vec(data)
            .unwrap()
    }
    fn mock(&self) -> Mock {
        self.mock_data(self.data())
    }
    fn mock_data(&self, data: Vec<u8>) -> Mock {
        let signature = self.signature(&data);
        let mut blobs = HashMap::new();
        let mut layers = Vec::new();
        for name in [MANIFEST, SIGNATURE].into_iter().chain(BINARIES) {
            let bytes = match name {
                MANIFEST => data.clone(),
                SIGNATURE => signature.clone(),
                _ => fs::read(self.dir.path().join(name)).unwrap(),
            };
            let hash = digest(&bytes);
            layers.push(json!({
              "mediaType": if name==MANIFEST {"application/json"} else {"application/octet-stream"},
              "size":bytes.len(),
              "digest":hash,
              "annotations":{"org.opencontainers.image.title":name}
            }));
            blobs.insert(hash, bytes);
        }
        Mock {
            envelope: json!({"schemaVersion":2,"artifactType":ARTIFACT,"mediaType":"application/vnd.oci.image.manifest.v1+json","layers":layers}),
            blobs,
            requests: Arc::default(),
        }
    }
    fn resolve(&self, mock: Mock, floor: u64) -> Result<Candidate> {
        resolve(Box::new(mock), &self.path, "stable", floor, None)
    }
}

#[test]
fn build_code_is_a_pinned_digest_and_canonical_pr_head() {
    let sha = "a1".repeat(20);
    let digest = digest(b"artifact");
    let code = format!("pr-42-{sha}@{digest}");
    assert_eq!(code.parse::<BuildCode>().unwrap().to_string(), code);
    for bad in [
        "stable".to_owned(),
        format!("pr-42-{sha}@stable"),
        format!("pr-42-abcdef@{digest}"),
        format!("pr-42-{}@{digest}", "0".repeat(40)),
        format!("pr-42-{}@{digest}", sha.to_uppercase()),
        format!("{code}/../other"),
        format!("{code}\n"),
        code.replace("pr-42", "pr-0"),
        code.replace("pr-42", "pr-042"),
        code.replace("pr-42", "pr-+42"),
        code.replace("pr-42", "pr-4294967296"),
        code.replace("sha256:", "sha1:"),
        code.replace("sha256:", "sha256:z"),
    ] {
        assert!(bad.parse::<BuildCode>().is_err(), "{bad}");
    }
}

#[test]
fn development_requires_the_exact_digest_signature_channel_pr_and_commit() {
    let signed = Signed::new();
    let dev = Development {
        pr: 42,
        commit: "ab".repeat(20),
    };
    let data = crate::development_manifest(signed.dir.path(), "0.1.0-dev", &dev).unwrap();
    assert!(signed.resolve(signed.mock_data(data.clone()), 0).is_err());
    let mock = |bytes| {
        let mut m = signed.mock_data(bytes);
        m.envelope["testPackage"] = json!("development");
        let reference = digest(&serde_json::to_vec(&m.envelope).unwrap());
        (m, reference)
    };
    let (m, reference) = mock(data.clone());
    let requests = m.requests.clone();
    let candidate = resolve(Box::new(m), &signed.path, &reference, 0, Some(&dev)).unwrap();
    let dir = TempDir::new().unwrap();
    candidate.stage(dir.path()).unwrap();
    assert!(
        requests
            .lock()
            .unwrap()
            .iter()
            .all(|url| url.contains(DEVELOPMENT_PACKAGE))
    );
    assert!(verify(&signed.path, dir.path()).is_err());
    let release = verify_for(&signed.path, dir.path(), Some(&dev)).unwrap();
    assert_eq!(release.development.as_ref(), Some(&dev));
    assert_eq!(release.sequence, 0);
    let other = Signed::new();
    for fault in [
        "digest", "key", "pr", "commit", "channel", "sequence", "stable", "board", "base_abi",
    ] {
        let mut value: Value = serde_json::from_slice(&data).unwrap();
        match fault {
            "pr" => value["development"]["pr"] = json!(41),
            "commit" => value["development"]["commit"] = json!("cc".repeat(20)),
            "channel" => value["channel"] = json!("stable"),
            "sequence" => value["sequence"] = json!(1),
            "stable" => value = serde_json::from_slice(&signed.data()).unwrap(),
            "board" => value["board"] = json!("rpi4"),
            "base_abi" => value["base_abi"] = json!(2),
            _ => {}
        }
        let (m, mut reference) = mock(serde_json::to_vec(&value).unwrap());
        let requests = m.requests.clone();
        if fault == "digest" {
            reference = digest(b"wrong");
        }
        let key = if fault == "key" {
            &other.path
        } else {
            &signed.path
        };
        assert!(
            resolve(Box::new(m), key, &reference, 0, Some(&dev)).is_err(),
            "{fault}"
        );
        assert!(requests.lock().unwrap().len() <= 4);
    }
}

#[test]
fn stage_one_snapshot_and_verify_across_boot() {
    let signed = Signed::new();
    let mock = signed.mock();
    let requests = mock.requests.clone();
    let candidate = signed.resolve(mock, 3).unwrap();
    assert_eq!(requests.lock().unwrap().len(), 4);
    let release = candidate.release().clone();
    assert_eq!(release.id, hex(&sha256(&signed.data())));
    let dir = tempfile::tempdir().unwrap();
    candidate.stage(dir.path()).unwrap();
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 8);
    assert!(
        requests[2..]
            .iter()
            .all(|url| url.contains("/blobs/sha256:"))
    );
    assert_eq!(verify(&signed.path, dir.path()).unwrap(), release);
    for name in BINARIES {
        let path = dir.path().join(name);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(
            fs::read(path).unwrap(),
            fs::read(signed.dir.path().join(name)).unwrap()
        );
    }
    fs::write(dir.path().join("install.sh"), "unexpected").unwrap();
    assert!(verify(&signed.path, dir.path()).is_err());
    fs::remove_file(dir.path().join("install.sh")).unwrap();
    let bin = dir.path().join(BINARIES[0]);
    fs::remove_file(&bin).unwrap();
    symlink(signed.dir.path().join(BINARIES[0]), &bin).unwrap();
    assert!(verify(&signed.path, dir.path()).is_err());
    fs::remove_file(&bin).unwrap();
    fs::hard_link(signed.dir.path().join(BINARIES[0]), &bin).unwrap();
    assert!(verify(&signed.path, dir.path()).is_err());
}

#[test]
fn refuse_stale_and_wrong_key_before_payloads() {
    let signed = Signed::new();
    let mock = signed.mock();
    let requests = mock.requests.clone();
    assert!(signed.resolve(mock, 5).is_err());
    assert_eq!(requests.lock().unwrap().len(), 4);
    assert_eq!(
        signed.resolve(signed.mock(), 4).unwrap().release().sequence,
        4
    );
    assert!(Signed::new().resolve(signed.mock(), 1).is_err());
}

#[test]
fn reject_signed_incompatible_or_ambiguous_metadata() {
    let signed = Signed::new();
    let key = public_key(&signed.path).unwrap();
    let mut v: Value = serde_json::from_slice(&signed.data()).unwrap();
    for (field, bad) in [
        ("board", json!("other")),
        ("arch", json!("amd64")),
        ("sequence", json!(0)),
        ("product", json!("other")),
        ("base_abi", json!(2)),
        ("schema", json!(2)),
        ("channel", json!("nightly")),
        ("version", json!("0.4.0-beta")),
        ("version", json!("1.0.0+build")),
    ] {
        let mut changed = v.clone();
        changed[field] = bad;
        let data = serde_json::to_vec(&changed).unwrap();
        assert!(authenticated(&key, &data, &signed.signature(&data), None).is_err());
    }
    v["files"][0]["name"] = json!("../aa-phone");
    let path = serde_json::to_vec(&v).unwrap();
    let duplicate = String::from_utf8(signed.data())
        .unwrap()
        .replacen('{', "{\"sequence\":1,", 1);
    for bytes in [
        path,
        duplicate.into_bytes(),
        vec![1; MANIFEST_LIMIT as usize + 1],
    ] {
        assert!(authenticated(&key, &bytes, &signed.signature(&bytes), None).is_err());
    }
    let valid = signed.data();
    let mut altered = valid.clone();
    altered.push(b' ');
    assert!(authenticated(&key, &altered, &signed.signature(&valid), None).is_err());
    assert!(manifest(signed.dir.path(), "0.1.0-dev", 1).is_err());
}

#[test]
fn refuse_tampered_descriptors_and_untrusted_endpoints() {
    let signed = Signed::new();
    for (pointer, value) in [
        ("/layers/0/size", json!(MANIFEST_LIMIT + 1)),
        ("/layers/1/digest", json!("sha256:./oops")),
        ("/layers/2/size", json!(1)),
        ("/layers/3/digest", json!(digest(b"other"))),
        (
            "/layers/2/annotations/org.opencontainers.image.title",
            json!(SIGNATURE),
        ),
        ("/artifactType", json!("wrong")),
    ] {
        let mut mock = signed.mock();
        *mock.envelope.pointer_mut(pointer).unwrap() = value;
        assert!(signed.resolve(mock, 0).is_err());
    }
    assert!(check_digest(&signed.path, "../other").is_err());
}

#[test]
fn refuse_disk_exhaustion_or_nonempty_staging() {
    let signed = Signed::new();
    let dir = tempfile::tempdir().unwrap();
    let candidate = signed.resolve(signed.mock(), 1).unwrap();
    assert!(candidate.stage_with_budget(dir.path(), RESERVE).is_err());
    assert!(directory(dir.path()).unwrap().next().is_none());
    fs::write(dir.path().join("identity"), "keep").unwrap();
    assert!(
        signed
            .resolve(signed.mock(), 1)
            .unwrap()
            .stage(dir.path())
            .is_err()
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("identity")).unwrap(),
        "keep"
    );
}

#[test]
fn failed_download_never_makes_a_file_executable() {
    let signed = Signed::new();
    for truncate in [true, false] {
        let mut mock = signed.mock();
        let hash = mock.envelope["layers"][5]["digest"].as_str().unwrap();
        let corrupt = mock.blobs.get_mut(hash).unwrap();
        if truncate {
            corrupt.pop();
        } else {
            corrupt[0] ^= 1;
        }
        let dir = tempfile::tempdir().unwrap();
        assert!(signed.resolve(mock, 1).unwrap().stage(dir.path()).is_err());
        for entry in directory(dir.path()).unwrap() {
            assert_eq!(
                entry.unwrap().metadata().unwrap().permissions().mode() & 0o111,
                0
            );
        }
    }
}

#[test]
fn os_pull_pins_one_digest_and_rejects_wrong_or_corrupt_layers() {
    for fault in ["", "corrupt", "title", "extra", "size", "board"] {
        let dir = TempDir::new().unwrap();
        let data = b"example signed bundle";
        let hash = digest(data);
        let layer = json!({"mediaType":"application/octet-stream","digest":hash,"size":data.len(),"annotations":{"org.opencontainers.image.title":"os.raucb"}});
        let mut mock = Mock {
            envelope: json!({"schemaVersion":2,"mediaType":"application/vnd.oci.image.manifest.v1+json","artifactType":"application/vnd.tarmac.os.v1","layers":[layer]}),
            blobs: HashMap::from([(hash.clone(), data.to_vec())]),
            requests: Arc::default(),
        };
        match fault {
            "corrupt" => mock.blobs.get_mut(&hash).unwrap()[0] ^= 1,
            "title" => {
                mock.envelope["layers"][0]["annotations"]["org.opencontainers.image.title"] =
                    "../escape".into()
            }
            "extra" => mock.envelope["layers"] = json!([layer, layer]),
            "size" => mock.envelope["layers"][0]["size"] = (140 * 1024 * 1024).into(),
            _ => (),
        }
        let board = if fault == "board" {
            "../unsafe"
        } else {
            "rpi02w"
        };
        assert_eq!(
            pull_os(&mock, board, "stable", dir.path()).is_ok(),
            fault.is_empty(),
            "{fault}"
        );
        if fault.is_empty() {
            assert_eq!(fs::read(dir.path().join("os.raucb")).unwrap(), data);
            assert_eq!(mock.requests.lock().unwrap().len(), 3);
            let pinned = digest(&serde_json::to_vec(&mock.envelope).unwrap());
            let fresh = TempDir::new().unwrap();
            assert!(download_os_digest(board, "stable", fresh.path()).is_err());
            assert!(pull_os(&mock, board, &hash, fresh.path()).is_err());
            pull_os(&mock, board, &pinned, fresh.path()).unwrap();
            assert_eq!(fs::read(fresh.path().join("os.raucb")).unwrap(), data);
        }
    }
}
