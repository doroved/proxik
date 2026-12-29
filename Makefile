.PHONY: build build-small build-linux build-linux-small check lint clean

OUT ?= ./proxik
LINUX_OUT ?= ./proxik-linux

build:
	blood build --release --opt 3 --lto full -o $(OUT)

build-small:
	blood build --release --opt z --lto full -o $(OUT)

# Cross-compile static Linux x86_64 musl binary from macOS (requires `brew install FiloSottile/musl-cross/musl-cross`)
build-linux:
	@$(MAKE) _build-linux OPT=3 OUT_FILE=$(LINUX_OUT)

build-linux-small:
	@$(MAKE) _build-linux OPT=z OUT_FILE=$(LINUX_OUT)

_build-linux:
	@set -e; \
	SYSROOT=$$(x86_64-linux-musl-gcc -print-sysroot); \
	GCC_DIR=$$(dirname "$$(x86_64-linux-musl-gcc -print-libgcc-file-name)"); \
	TMP=$$(mktemp -d); \
	trap 'rm -rf "$$TMP"' EXIT; \
	mkdir -p "$$TMP/sysroot/usr/lib"; \
	ln -s "$$SYSROOT/lib" "$$TMP/sysroot/usr/lib/x86_64-linux-musl"; \
	printf '#!/bin/sh\nexec clang --target=x86_64-unknown-linux-musl --sysroot="%s" -B"%s" -B"%s/lib" -L"%s" -L"%s/lib" -fuse-ld=lld -static "$$@"\n' \
		"$$SYSROOT" "$$GCC_DIR" "$$SYSROOT" "$$GCC_DIR" "$$SYSROOT" > "$$TMP/x86_64-unknown-linux-musl-clang"; \
	chmod +x "$$TMP/x86_64-unknown-linux-musl-clang"; \
	BLOOD_MUSL_SYSROOT="$$TMP/sysroot" BLOOD_CC="$$TMP/x86_64-unknown-linux-musl-clang" \
		blood build --release --opt $(OPT) --lto full --target x86_64-unknown-linux-musl -o $(OUT_FILE)

check:
	blood check

lint:
	blood lint

clean:
	rm -f $(OUT) $(LINUX_OUT)
