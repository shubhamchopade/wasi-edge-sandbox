.PHONY: all build build-guests test redteam bench demo clean

GUEST_TARGET := wasm32-wasip1
GUEST_OUT := target/guests

all: build-guests build

build-guests:
	@mkdir -p $(GUEST_OUT)
	@echo "==> Compiling Rust WASI guests ($(GUEST_TARGET))..."
	@for g in echo-agent fs-worker redteam-abuser; do \
		echo "  -> Building $$g"; \
		cargo build --manifest-path guests/$$g/Cargo.toml --target $(GUEST_TARGET) --release --quiet; \
		cp guests/$$g/target/$(GUEST_TARGET)/release/$$g.wasm $(GUEST_OUT)/$$g.wasm; \
	done
	@ls -lh $(GUEST_OUT)/*.wasm

build:
	cargo build --workspace --release

test: build-guests
	cargo test --workspace -- --nocapture

redteam: build-guests
	cargo test --package edge-pool --test integration_redteam -- --nocapture

bench: build-guests build
	./target/release/wasi-sandbox bench \
		--wasm $(GUEST_OUT)/echo-agent.wasm \
		--cold-iters 10 \
		--warm-iters 200 \
		--burst-concurrency 100

demo: build-guests build
	@./scripts/demo.sh

clean:
	cargo clean
	rm -rf guests/*/target $(GUEST_OUT)
