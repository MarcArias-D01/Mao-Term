# Mao-Term

A modern terminal for Windows and Linux, written in Rust and rendered on the GPU.

- ⚡ Fast and light: on-demand rendering, 0% CPU when idle.
- ✨ Autocomplete as you type.
- 🗂️ Tabs, split panes and a sidebar with a file tree.
- 📄 Built-in document viewer.
- 🤖 Panel showing the AI agent sessions running on your machine.
- 📊 System performance monitor.

> Status: **early development**. See [`docs/roadmap.md`](docs/roadmap.md).

## Install

Download the package for your system from [Releases](https://github.com/MarcArias-D01/Mao-Term/releases):

- **Windows:** `mao-term_<version>_x64-setup.exe`. Per-user install, no admin needed. The installers are not code-signed yet, so SmartScreen may warn: *More info → Run anyway*.
- **Debian / Ubuntu:** `sudo apt install ./mao-term_<version>_amd64.deb`
- **Any Linux distro:** `chmod +x mao-term_<version>_x86_64.AppImage`, then run it.

`SHA256SUMS` lists the checksums of every package.

## Documentation

Start at [`docs/README.md`](docs/README.md). If you are a coding agent, read [`AGENTS.md`](AGENTS.md).

## Development

Requirements: recent stable Rust (`rustup update stable`).

```sh
cargo run -p mao-app
```
