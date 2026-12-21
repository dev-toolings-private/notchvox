Before changing how the window opens, resizes, maximizes or blurs the desktop behind it, read [how its blur survives Windows' maximize animation](docs/window-blur.md).
While Notchvox runs, `cargo build` cannot replace `target\debug\notchvox.exe`: build and test with `make preview` and `make test-preview`, then remove that second build with `make clean-preview` before ending the work.
