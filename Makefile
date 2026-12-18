# Same behaviour from PowerShell, cmd and Git Bash.
SHELL := cmd.exe
.SHELLFLAGS := /C

APP := murmure.exe

.DEFAULT_GOAL := dev
.PHONY: dev debug stop

# Stops the running island (Windows locks its .exe during a build), then
# builds and runs it in this terminal, with its logs.
dev: stop
	set RUST_BACKTRACE=1&& cargo run

# Same, with the Diagnostic page open and the last recording kept.
debug: stop
	set MURMURE_DEBUG=1&& set RUST_BACKTRACE=1&& cargo run

stop:
	@taskkill /F /IM $(APP) >nul 2>&1 && echo Murmure stopped || echo Murmure is not running
