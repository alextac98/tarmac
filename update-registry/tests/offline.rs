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
    let sign = |seq: &str| {
        let path = env::var_os("PATH").unwrap();
        let paths =
            std::iter::once(cli.parent().unwrap().to_owned()).chain(env::split_paths(&path));
        Command::new(&script)
            .current_dir(root)
            .env("PATH", env::join_paths(paths).unwrap())
            .args(["candidate", "1.2.3", seq, "test.pem"])
            .output()
            .unwrap()
    };
    let signature = root.join("candidate").join(SIGNATURE);
    assert!(!sign("7").status.success());
    assert!(!signature.exists());
    let signed = sign("8");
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
    assert!(!sign("8").status.success());

    let verify = ["verify", "test.pub", "candidate", "1.2.3", "8"];
    assert_eq!(run(&verify).stdout, signed.stderr);
    assert!(
        !run(&["verify", "test.pub", "candidate", "1.2.4", "8"])
            .status
            .success()
    );
    fs::write(root.join("candidate").join(BINARIES[3]), b"altered").unwrap();
    assert!(!run(&verify).status.success());
}
