#!/bin/sh
# Run the full Tarmac verification suite inside the ARM64 build container.
set -eu

host=/build/pi/mbedtls
out=/input/local/raspberrypi
export CARGO_TARGET_DIR=/build/pi/target
export OPENSSL_NO_VENDOR=1
export RUST_FONTCONFIG_DLOPEN=1

echo "=== Rust unit tests ==="
cargo test --locked --manifest-path /input/bridge-aa/carplay-rx/Cargo.toml
for pkg in dashboard-ui supervisor update-registry; do
 cargo test --locked --manifest-path "/input/$pkg/Cargo.toml"
done

echo "=== C protocol & unit tests ==="
cd /input/bridge-aa
for t in parser video_config calibration audio_flow microphone car_controls sensors mtp aoa reader_eof; do
 echo "--- C test: $t ---"
 cc -O2 -DSYS_io_pgetevents_time64=SYS_io_pgetevents \
  -Isrc -Ikernel -I"$host/include" "tests/$t.c" \
  "$host/library/libmbedtls.a" "$host/library/libmbedx509.a" "$host/library/libmbedcrypto.a" \
  -lpthread -o "/tmp/test_$t"
 "/tmp/test_$t"
done

echo "=== Runtime HTTP, MTP and Android Auto TLS tests ==="
AA_WEB_TEST_COMMAND="$out/tarmac-settings" AA_OEM_INFO_TEST_COMMAND="$out/catplay-aa-rx --oem-info" python3 /input/bridge-aa/tests/test_web.py
AA_MTP_TEST_COMMAND="$out/aa-phone" python3 /input/bridge-aa/tests/test_mtp_runtime.py
AA_PHONE_TEST_COMMAND="$out/aa-phone" python3 /input/bridge-aa/tests/test_aa_tls.py

echo "=== Python dashboard & syntax checks ==="
cd /input
python3 -m unittest discover -s tests -v
python3 -m py_compile platforms/raspberrypi/dashboard/dashboard.py tooling/waiting_iphone_config.py scripts/fetch-tls.py scripts/encode-waiting-screens.py
for script in scripts/*.sh platforms/raspberrypi/*.sh; do
 case "$(head -n 1 "$script")" in
  *bash) bash -n "$script" ;;
  *) sh -n "$script" ;;
 esac
done

echo "=== ALL TESTS PASSED ==="
