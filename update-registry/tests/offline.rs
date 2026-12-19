// SPDX-License-Identifier: GPL-3.0-or-later
//! Exercise the same CLI, signing script and OpenSSL interface as a maintainer.
use openssl::pkey::PKey;
use std::{env, fs, path::Path, process::Command};
use tarmac_registry::{BINARIES, SIGNATURE};

#[test]
fn prepare_sign_and_recheck_an_arm_release() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cli = Path::new(env!("CARGO_BIN_EXE_tarmac-release"));
    let run = |args: &[&str]| {
        Command::new(cli)
            .current_dir(root)
            .args(args)
            .output()
            .unwrap()
    };
    let mut header = [0u8; 20];
    header[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    header[16] = 3;
    header[18] = 183;
    for name in BINARIES {
        fs::write(root.join(name), header).unwrap();
    }
    let prepare = ["prepare", ".", "candidate", "1.2.3", "8"];
    header[18] = 62; // x86-64
    fs::write(root.join(BINARIES[0]), header).unwrap();
    assert!(!run(&prepare).status.success());
    header[18] = 183;
    fs::write(root.join(BINARIES[0]), header).unwrap();
    assert!(run(&prepare).status.success());
    assert!(!run(&prepare).status.success());

    let key = PKey::generate_ed25519().unwrap();
    fs::write(
        root.join("test.pem"),
        key.private_key_to_pem_pkcs8().unwrap(),
    )
    .unwrap();
    fs::write(root.join("test.pub"), key.public_key_to_pem().unwrap()).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/sign-release.sh");
    let path = env::var_os("PATH").unwrap();
    let paths = std::iter::once(cli.parent().unwrap().to_owned()).chain(env::split_paths(&path));
    let path = env::join_paths(paths).unwrap();
    let sign = |args: &[&str]| {
        Command::new(&script)
            .current_dir(root)
            .env("PATH", &path)
            .args(args)
            .arg("test.pem")
            .output()
            .unwrap()
    };
    let signature = root.join("candidate").join(SIGNATURE);
    assert!(!sign(&["candidate", "1.2.3", "7"]).status.success());
    assert!(!signature.exists());
    let signed = sign(&["candidate", "1.2.3", "8"]);
    assert!(
        signed.status.success(),
        "{}",
        String::from_utf8_lossy(&signed.stderr)
    );
    let raw = fs::read(signature).unwrap();
    assert_eq!(raw.len(), 64);
    assert_eq!(
        signed.stdout,
        format!("{}\n", openssl::base64::encode_block(&raw)).as_bytes()
    );
    assert!(!sign(&["candidate", "1.2.3", "8"]).status.success());

    let verify = ["verify", "test.pub", "candidate", "1.2.3", "8"];
    assert_eq!(run(&verify).stdout, signed.stderr);
    assert!(
        !run(&["verify", "test.pub", "candidate", "1.2.4", "8"])
            .status
            .success()
    );
    fs::write(root.join("candidate").join(BINARIES[3]), b"altered").unwrap();
    assert!(!run(&verify).status.success());

    let head = format!("pr-42-{}", "ab".repeat(20));
    let other = format!("pr-42-{}", "cd".repeat(20));
    assert!(
        run(&["prepare-dev", ".", "dev", "1.2.3", &head])
            .status
            .success()
    );
    assert!(!sign(&["dev", "1.2.3", "8"]).status.success());
    assert!(
        !sign(&["--development", "dev", "1.2.3", &other])
            .status
            .success()
    );
    let signed = sign(&["--development", "dev", "1.2.3", &head]);
    assert!(signed.status.success());
    let check = run(&["verify-dev", "test.pub", "dev", "1.2.3", &head]);
    assert!(check.status.success());
    assert_eq!(check.stdout, signed.stderr);
    assert!(
        !run(&["verify", "test.pub", "dev", "1.2.3", "8"])
            .status
            .success()
    );
    assert!(
        !run(&["verify-dev", "test.pub", "dev", "1.2.3", &other])
            .status
            .success()
    );

    // ORAS is optional for host tests. Exercise layout creation and readback
    // with no registry access when the release tool is installed.
    if Command::new("oras").arg("version").output().is_ok() {
        let packaged = Command::new(script.with_file_name("package-development.sh"))
            .current_dir(root)
            .env("PATH", &path)
            .args(["test.pub", "dev", "1.2.3", &head, "output"])
            .output()
            .unwrap();
        assert!(
            packaged.status.success(),
            "{}",
            String::from_utf8_lossy(&packaged.stderr)
        );
        let code = String::from_utf8(packaged.stdout).unwrap();
        let _: tarmac_registry::BuildCode = code.trim().parse().unwrap();
        let bytes = fs::read(root.join("output/oci.json")).unwrap();
        let hash: String = openssl::sha::sha256(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(code, format!("{head}@sha256:{hash}\n"));
    }
}
