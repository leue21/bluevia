CARGO ?= cargo

.PHONY: check build test fmt bindings compatibility
check:
	python3 scripts/compatibility.py --check
	python3 -m unittest discover -s scripts/tests
	$(CARGO) fmt --all -- --check
	$(CARGO) clippy --workspace --all-targets --locked -- -D warnings
	$(CARGO) build --workspace --locked
	$(CARGO) test --workspace --locked
	$(CARGO) test -p bluevia-cli --no-default-features --locked

build:
	$(CARGO) build --workspace --locked

test:
	$(CARGO) test --workspace --locked

fmt:
	$(CARGO) fmt --all

# Swift bindings for bluevia-ffi (generated, not committed).
SWIFT_OUT ?= target/bindings/swift
DYLIB_EXT := $(if $(filter Darwin,$(shell uname)),dylib,so)
bindings:
	$(CARGO) build -p bluevia-ffi --locked
	$(CARGO) run -p bluevia-ffi --bin uniffi-bindgen --locked -- generate \
		--library target/debug/libbluevia_ffi.$(DYLIB_EXT) --language swift --out-dir $(SWIFT_OUT)

compatibility:
	python3 scripts/compatibility.py

.PHONY: site
site:
	python3 scripts/compatibility.py --check
	python3 scripts/build_site.py
