// SPDX-License-Identifier: GPL-3.0-or-later
//! Maintainer CLI. Never link an offline private key into the device image.
use std::{env, fs, io::Read, path::Path, process::ExitCode};
use tarmac_registry::{BINARIES, MANIFEST, check_digest, inspect_unsigned, manifest, verify};

type Result<T> = std::result::Result<T, String>;

const USAGE: &str = "Usage:
  tarmac-release prepare FROM NEW_DIR VERSION SEQUENCE
  tarmac-release inspect DIR VERSION SEQUENCE
  tarmac-release verify PUBLIC_KEY DIR VERSION SEQUENCE
  tarmac-release pull-os BOARD OCI_DIGEST NEW_DIR
  tarmac-release pull PUBLIC_KEY OCI_DIGEST NEW_DIR
  tarmac-release compare PUBLIC_KEY STABLE_DIGEST DIR";

fn sequence(value: &str) -> Result<u64> {
    value
        .parse()
        .ok()
        .filter(|s| *s > 0)
        .ok_or_else(|| "Expected a positive release sequence".into())
}

// Call only after manifest() or verify() checked the file types and sizes.
fn check_arch(dir: &Path) -> Result<()> {
    for name in BINARIES {
        let mut header = [0u8; 20];
        fs::File::open(dir.join(name))
            .and_then(|mut f| f.read_exact(&mut header))
            .map_err(|_| format!("Cannot read ELF header of {name}"))?;
        // ELF64, little-endian, EXEC or DYN, EM_AARCH64.
        if !header.starts_with(b"\x7fELF\x02\x01\x01")
            || !matches!(header[16..18], [2, 0] | [3, 0])
            || header[18..] != [183, 0]
        {
            return Err(format!("Expected an ARM64 ELF executable for {name}"));
        }
    }
    Ok(())
}

fn release(args: &[String]) -> Result<()> {
    match args {
        [cmd, input, out, version, seq] if cmd == "prepare" => {
            let out = Path::new(out);
            let source = Path::new(input);
            let data = manifest(source, version, sequence(seq)?)?;
            check_arch(source)?;
            fs::create_dir(out).map_err(|e| format!("Cannot create new release directory: {e}"))?;
            for name in BINARIES {
                fs::copy(source.join(name), out.join(name)).map_err(|e| e.to_string())?;
            }
            fs::write(out.join(MANIFEST), data).map_err(|e| e.to_string())?;
        }
        [cmd, dir, version, seq] if cmd == "inspect" => {
            let dir = Path::new(dir);
            let expected = manifest(dir, version, sequence(seq)?)?;
            inspect_unsigned(dir, &expected)?;
            check_arch(dir)?;
        }
        [cmd, key, dir, version, seq] if cmd == "verify" => {
            let dir = Path::new(dir);
            let release = verify(Path::new(key), dir)?;
            if release.version != *version || release.sequence != sequence(seq)? {
                return Err("Signed release does not match version or sequence".into());
            }
            check_arch(dir)?;
            println!("{}", release.id);
        }
        [cmd, board, digest, out] if cmd == "pull-os" => {
            fs::create_dir(out).map_err(|e| e.to_string())?;
            tarmac_registry::download_os_digest(board, digest, Path::new(out))?;
        }
        [cmd, key, digest, out] if cmd == "pull" => {
            let candidate = check_digest(Path::new(key), digest)?;
            fs::create_dir(out).map_err(|e| e.to_string())?;
            candidate.stage(Path::new(out))?;
            println!("{}", verify(Path::new(key), Path::new(out))?.id);
        }
        [cmd, key, digest, dir] if cmd == "compare" => {
            let key = Path::new(key);
            let prior = check_digest(key, digest)?;
            let prior = prior.release();
            let next = verify(key, Path::new(dir))?;
            let version = |s: &str| semver::Version::parse(s).map_err(|e| e.to_string());
            if prior != &next
                && (prior.sequence >= next.sequence
                    || version(&prior.version)? >= version(&next.version)?)
            {
                return Err(
                    "Stable release cannot go backwards or reuse a version or sequence".into(),
                );
            }
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    match release(&env::args().skip(1).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
