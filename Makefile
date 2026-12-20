BOARD ?= rpi02w
export BOARD OS_VERSION
OS_BOARDS := $(patsubst os/configs/tarmac_%_defconfig,%,$(wildcard os/configs/tarmac_*_defconfig))
ifneq ($(filter os os-base os-carplay os-bundle,$(MAKECMDGOALS)),)
ifneq ($(words $(BOARD)),1)
$(error Specify one BOARD from $(OS_BOARDS))
endif
ifeq ($(filter $(OS_BOARDS),$(BOARD)),)
$(error Unsupported BOARD, choose from $(OS_BOARDS))
endif
endif
IMAGE    ?= tarmac-pi-build:1.98.1
OS_IMAGE ?= tarmac-os-build:2025.02.20
HOST     ?= root@172.31.0.2
DOCKER_RUN = docker run --rm --platform linux/arm64 \
	-v "$(CURDIR):/input" \
	-v tarmac-pi-build:/build \
	-v tarmac-cargo-registry:/opt/cargo/registry \
	-e CARGO_HOME=/opt/cargo \
	-e CARGO_TARGET_DIR=/build/pi/target \
	-e OPENSSL_NO_VENDOR=1 \
	$(IMAGE)

.PHONY: help prepare image build test tls os-image os os-base os-carplay os-bundle deploy backup restore logs obd-sim

help:
	@echo "Tarmac — Raspberry Pi Zero 2 W Wireless CarPlay-to-Android-Auto Bridge"
	@echo ""
	@echo "Targets:"
	@echo "  make prepare                  Initialize CatPlay submodule and apply patches/catplay.patch"
	@echo "  make image                    Build the self-contained ARM64 Docker build image"
	@echo "  make build                    Build four ARM64 app binaries and native supervisor"
	@echo "  make test                     Run Rust, C, web, MTP, and dashboard test suites"
	@echo "  make tls                      Download & verify reference Android Auto TLS certificate/key"
	@echo "  make os-image                 Build the Tarmac OS Buildroot Docker image"
	@echo "  make os                       Build SD image for BOARD=$(BOARD) ($(OS_BOARDS))"
	@echo "  make os-carplay               Add saved CarPlay identity to a private copy of the current image"
	@echo "  make os-bundle CERT=... KEY=...  Sign an OS update offline"
	@echo "  make deploy    [HOST=u@ip]    Pi OS only, local developer install over SSH"
	@echo "  make backup    [HOST=u@ip]    Back up device credentials, pairings and settings to local/os/data-backup.tar.gz"
	@echo "  make restore   [HOST=u@ip]    Restore local/os/data-backup.tar.gz onto /data and reboot"
	@echo "  make logs      [HOST=u@ip]    Fetch the latest vehicle diagnostic log to local/raspberrypi/"

prepare:
	./scripts/prepare-catplay.sh

image:
	docker build --platform linux/arm64 -t $(IMAGE) - < platforms/raspberrypi/Dockerfile

build: prepare
	$(DOCKER_RUN) sh /input/platforms/raspberrypi/build.sh

test:
	$(DOCKER_RUN) sh /input/platforms/raspberrypi/test.sh

tls:
	python3 scripts/fetch-tls.py

os-image:
	docker build -t $(OS_IMAGE) - < os/Dockerfile

os: os-base
	python3 scripts/carplay-image.py --if-configured "$(BOARD)"

# CI only needs the generic image. Never consult the builder's owner profile.
os-base:
	@mkdir -p "local/os/$(BOARD)"
	@test -z "$(BENCH_BUNDLE)" || test -f "$(BENCH_BUNDLE)" || { echo "Missing BENCH_BUNDLE" >&2; exit 1; }
	docker run --rm \
		-v "$(CURDIR):/input" \
		$(if $(BENCH_BUNDLE),-v "$(abspath $(BENCH_BUNDLE)):/bench.raucb:ro") \
		-v tarmac-br-$(BOARD):/br -e BOARD -e OS_VERSION \
		$(OS_IMAGE) sh /input/os/build.sh

os-carplay:
	python3 scripts/carplay-image.py "$(BOARD)"

os-bundle:
	@test -f "$(CERT)" && test -f "$(KEY)" || { echo "Specify CERT and KEY for offline signing" >&2; exit 1; }
	docker run --rm --network=none -e BOARD \
		-v tarmac-br-$(BOARD):/br:ro \
		-v "$(CURDIR)/os/bundle.sh:/bundle.sh:ro" \
		-v "$(CURDIR)/local/os/$(BOARD):/release" \
		-v "$(abspath $(CERT)):/signer.crt:ro" -v "$(abspath $(KEY)):/signer.key:ro" \
		$(OS_IMAGE) sh /bundle.sh

deploy:
	tar -C local/raspberrypi/update-bundle -cf - . | ssh $(HOST) 'rm -rf /tmp/carfluxoid-update && mkdir -p /tmp/carfluxoid-update && tar -xf - -C /tmp/carfluxoid-update && if [ "$$(id -u)" -eq 0 ]; then /tmp/carfluxoid-update/install-dashboard.sh; else sudo /tmp/carfluxoid-update/install-dashboard.sh; fi && rm -rf /tmp/carfluxoid-update'

backup:
	@mkdir -p local/os
	@set -eu; umask 077; tmp=$$(mktemp local/os/.backup.XXXXXXXX); \
		trap 'rm -f "$$tmp"' EXIT; \
		ssh $(HOST) 'cd /data || exit 1; set -- identity pairing bluetooth settings radio.env dropbear tls; \
			for file in tarmac/owner-code tarmac/https.pem tarmac/station.conf; do \
				if [ -f "$$file" ]; then set -- "$$@" "$$file"; fi; \
			done; tar -czf - "$$@"' > "$$tmp"; \
		tar -tzf "$$tmp" >/dev/null; mv "$$tmp" local/os/data-backup.tar.gz
	@ls -lh local/os/data-backup.tar.gz

restore:
	@test -s local/os/data-backup.tar.gz || { echo "Missing local/os/data-backup.tar.gz — run 'make backup' first" >&2; exit 1; }
	ssh $(HOST) 'set -e; tar -C /data -xzf -; sync; (sleep 1; reboot) </dev/null >/dev/null 2>&1 &' < local/os/data-backup.tar.gz

logs:
	@mkdir -p local/raspberrypi
	ssh $(HOST) 'if [ "$$(id -u)" -eq 0 ]; then cat /var/lib/carfluxoid/car-diag.prev.log; else sudo cat /var/lib/carfluxoid/car-diag.prev.log; fi' > local/raspberrypi/car-diag-last.log
	@ls -lh local/raspberrypi/car-diag-last.log

obd-sim:
	python3 scripts/obd-sim.py
