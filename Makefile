# Same behaviour from PowerShell, cmd and Git Bash.
SHELL := cmd.exe
.SHELLFLAGS := /C

APP := notchvox.exe

.DEFAULT_GOAL := dev
.PHONY: dev debug stop preview test-preview clean-preview clean

# Stops the running island (Windows locks its .exe during a build), then
# builds and runs it in this terminal, with its logs.
dev: stop
	set RUST_BACKTRACE=1&& cargo run

# Same, with the Diagnostic page open and the last recording kept.
debug: stop
	set NOTCHVOX_DEBUG=1&& set RUST_BACKTRACE=1&& cargo run

stop:
	@taskkill /F /IM $(APP) >nul 2>&1 && echo Notchvox stopped || echo Notchvox is not running

# Builds and tests beside the running island, which Windows keeps locked, in
# target\preview. That folder holds a whole second build (about 6 GB): remove it
# with `make clean-preview` once done.
preview:
	cargo build --target-dir target\preview

test-preview:
	cargo test --target-dir target\preview

clean-preview:
	@if exist target\preview (rmdir /s /q target\preview && echo target\preview removed) else (echo No target\preview to remove)

# Everything cargo built, target\debug included, which grows with every build. The
# next `make dev` builds from scratch, for a few minutes. Stops the island first.
clean: stop
	cargo clean
