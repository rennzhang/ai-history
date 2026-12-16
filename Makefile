CARGO ?= cargo
BINARY := target/release/ai-history

.PHONY: build test lint fmt release install completions man clean

build:
	$(CARGO) build --release --locked

test:
	$(CARGO) test --locked

lint:
	$(CARGO) clippy --locked -- -D warnings

fmt:
	$(CARGO) fmt --check

release:
	bash scripts/release.sh

install: release
	bash scripts/install.sh --from-dir dist

completions: build
	mkdir -p completions
	$(BINARY) completion bash > completions/ai-history.bash
	$(BINARY) completion fish > completions/ai-history.fish
	$(BINARY) completion zsh > completions/_ai-history

man: build
	$(BINARY) man --out-dir man

clean:
	$(CARGO) clean
