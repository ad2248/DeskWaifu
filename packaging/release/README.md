# Rust Arch release package

The release workflow builds one `deskwaifu-bin-<tag>-1-x86_64.pkg.tar.zst` from the
exact selected Git tag. The workspace and `Cargo.lock` must live at repository
root. The recipe builds with `cargo build --workspace --frozen --release`
for `rust-v4` and with `CARGO_NET_OFFLINE=true cargo build --workspace --locked
--release` for `rust-v1` through `rust-v3`. It uses an explicit target directory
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
| `rust-v3` | `apps/terminal-panel` without `crates/live2d-renderer` | v2 plus native `libdeskwaifu_terminal.so` and `deskwaifu-terminal-panel` |
| `rust-v4` | `apps/terminal-panel` and `crates/live2d-renderer`, with `live2d-renderer` in `Cargo.lock` | native terminal plugin and panel, same paths as v3 |

The host is installed at `/usr/lib/deskwaifu/deskwaifu`, with a symlink at
`/usr/bin/deskwaifu`. The independent CLI and, for v3 and v4, the panel are installed
in `/usr/bin/`. The plugin loader searches `plugins/` beside the actual host
executable, not beside the symlink or in the working directory. Installation and
verification use the same artifact list; missing outputs and unexpected files
are rejected. The package does not install model assets or separate SDK files.

Host and plugins must be built together from the same code with the same Rust
toolchain. The plugin entry point uses Rust ABI, not a stable C ABI; there is no
version compatibility check or sandbox. Load only trusted plugins. Plugins load
at startup and unload on shutdown; hot reload is not supported.

Use `/usr/bin/deskwaifucli --help` for a service-independent installation check.
The host `deskwaifu` accepts no arguments (not even `--help`); invocation without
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

## `rust-v4` system dependencies

Build with Rust 1.97 or newer, the Arch base-devel toolchain, `clang`, and
`pkgconf`. The package declares `glibc`, `gcc-libs`, `libpipewire`,
`wl-clipboard`, `systemd-libs`, `wayland`, `fontconfig`, `freetype2`,
`libxkbcommon`, `libxkbcommon-x11`, `libxcb`, `libx11`, `vulkan-icd-loader`,
and `vulkan-driver`. Install a `vulkan-driver` provider compatible with wgpu's
Vulkan backend for native Live2D rendering. Arch `vulkan-swrast` provides Mesa
lavapipe for software rendering. Provide model files separately on the target
machine.

## `rust-v3` archive inputs

Build `rust-v3` in an environment with CMake and the Cubism Native SDK 5-r.5
and GLEW sources. Pass `CUBISM_SDK_DIR` and `CUBISM_GLEW_DIR` as absolute paths
to directories readable by `builder`. Only `rust-v3` receives these inputs and
only during makepkg. `rust-v3` declares the `rust-v4` runtime dependencies with
`libglvnd` in place of `vulkan-driver`, which it lists as optional for the panel.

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
installed host symlink, ELF plugins, CLI `--help`, and the v3/v4 panel binary, and reject
missing outputs or unexpected SDK and model files.
On Arch with makepkg, bsdtar, fakeroot and Cargo, an additional nonroot integration
test creates the v4 fixture package and verifies its payload, manifest and upload
checksums. Only the Arch-specific tests are skipped when those tools are absent.
