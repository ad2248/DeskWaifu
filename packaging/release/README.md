# Rust Arch release package

The release workflow builds one `deskwaifu-bin-<tag>-1-x86_64.pkg.tar.zst` from the
exact selected Git tag. The workspace and `Cargo.lock` must live at repository
root. The recipe builds with `cargo build --workspace --frozen --release` for
`rust-v4` and `rust-v5` and with `CARGO_NET_OFFLINE=true cargo build --workspace --locked
--release` for `rust-v1` and `rust-v2`. It uses an explicit target directory
and installs directly from Cargo's `target/release/` outputs. The ordinary release build first runs `cargo fetch
--locked` as the builder account against a separate extraction of the same
source archive. Fetch and makepkg share a fresh `CARGO_HOME`; only fetch receives
allowlisted proxy settings. CI instead uses the locked Cargo sources provisioned
in the runner image. Compilation runs as the builder account, never as root, and
no upload credentials reach either phase.

The trusted release tools select the payload using the selected source archive's
root workspace declarations and lockfile:

| Payload | Workspace marker | Installed components beyond the host and CLI |
| --- | --- | --- |
| `rust-v1` | `plugins/test-plugin` | `libdeskwaifu_test_plugin.so` |
| `rust-v2` | `plugins/voice-input` | v1 plus `libdeskwaifu_voice_input.so` |
| `rust-v4` | `apps/terminal-panel` and the locked `live2d-renderer` workspace crate | v2 plus native `libdeskwaifu_terminal.so` and `deskwaifu-terminal-panel` |
| `rust-v5` | `apps/deskwaifud`, `apps/deskwaifu`, and the locked `live2d-renderer` workspace crate | v2 plus native `libdeskwaifu_terminal.so` and the `deskwaifu` panel |

A source archive that declares the panel without `crates/live2d-renderer` is
rejected before a recipe is written.

For `rust-v5`, `/usr/bin/deskwaifud` links to the host at
`/usr/lib/deskwaifu/deskwaifud`. The panel is `/usr/bin/deskwaifu`. For
`rust-v1`, `rust-v2`, and `rust-v4`, the host uses `deskwaifu` at both locations.
The CLI is `/usr/bin/deskwaifucli` for every payload. The plugin loader searches
`plugins/` beside the actual host
executable, not beside the symlink or in the working directory. Installation and
verification use the same artifact list; missing outputs and unexpected files
are rejected. The package does not install model assets.

Host and plugins must be built together from the same code with the same Rust
toolchain. The plugin entry point uses Rust ABI, not a stable C ABI; there is no
version compatibility check or sandbox. Load only trusted plugins. Plugins load
at startup and unload on shutdown; hot reload is not supported.

Use `/usr/bin/deskwaifucli --help` for a service-independent installation check.
The host `deskwaifud` accepts no arguments (not even `--help`); invocation without
arguments starts the persistent host and will not exit. To exercise a plugin,
start that host and use `deskwaifucli test` in another terminal (the IPC socket is
fixed at `/tmp/deskwaifu.socket`).

The fixed `deskwaifu-rust` runner provides Cargo, the system toolchain and
makepkg. A root orchestrator archives the selected source into a scratch
directory owned by the `builder` account, then invokes fetch and makepkg as that
account with a clean environment. Upload credentials exist only in the final
workflow step. Package identity, payload and checksums are
verified before upload; different existing remote assets are never overwritten.
Tag names are passed unchanged to makepkg (Arch-incompatible versions fail rather
than silently being renamed). Builds require a supported Rust workspace. Notes-only updates do not rebuild assets.

The package records `LicenseRef-Unknown` because the workspace does not declare a license.

## Ayagami system dependencies

Build with Rust 1.97 or newer, the Arch base-devel toolchain, `clang`, and
`pkgconf`. The package declares `glibc`, `gcc-libs`, `libpipewire`,
`wl-clipboard`, `systemd-libs`, `wayland`, `fontconfig`, `freetype2`,
`libxkbcommon`, `libxkbcommon-x11`, `libxcb`, `libx11`, `vulkan-icd-loader`,
and `vulkan-driver`. Install a `vulkan-driver` provider compatible with wgpu's
Vulkan backend for native Live2D rendering. Arch `vulkan-swrast` provides Mesa
lavapipe for software rendering. Provide model files separately on the target
machine.

## AUR

Run `python3 scripts/update-aur.py <exact-tag>` after release:
it verifies public assets and their commit/checksums, upgrades split-package input
with [the AUR template](<../aur-template/PKGBUILD>), and generates `.SRCINFO`.
Declare the selected package's full runtime dependencies in the consumer recipe
or the template used for split-package input. The updater rejects missing dependencies.
Review and test the generated diff before committing the submodule and its parent
pointer. A package layout change requires a different release tag. No
workflow commits to or automatically publishes the AUR repository.

## Verification

Run `python3 -B tests/test_release_packaging.py`. The tests exercise
the fetch/build environment, and real offline Cargo builds of all four
workspace fixtures using the recipe's build/package functions. They verify the
installed host symlink, ELF plugins, CLI `--help`, and both supported panel names, and reject
missing outputs or unexpected model files.
On Arch with makepkg, bsdtar, fakeroot and Cargo, an additional nonroot integration
test creates the v5 fixture package and verifies its payload, manifest and upload
checksums. Only the Arch-specific tests are skipped when those tools are absent.
