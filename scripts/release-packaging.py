#!/usr/bin/env python3
"""Render makepkg input and verify the single Rust package before upload."""
import argparse
import hashlib
import json
from pathlib import Path
import shlex
import subprocess
import tarfile
import tomllib

ROOT = Path(__file__).resolve().parent.parent
MAIN_DEPENDS = {"glibc", "gcc-libs", "libpipewire", "wl-clipboard"}
PANEL_DEPENDS = MAIN_DEPENDS | {
    "systemd-libs", "wayland", "fontconfig", "freetype2", "libxkbcommon",
    "libxkbcommon-x11", "libxcb", "libx11", "vulkan-icd-loader", "vulkan-driver",
}
MAIN_MAKEDEPENDS = ("cargo", "clang", "pkgconf")
MAIN_OPTDEPENDS = ("pipewire: microphone capture daemon", "wireplumber: default microphone selection")
PACKAGE_NAMES = ("deskwaifu-bin",)
TEST_PLUGINS = ("libdeskwaifu_test_plugin.so",)
VOICE_PLUGINS = (*TEST_PLUGINS, "libdeskwaifu_voice_input.so")
TERMINAL_PLUGINS = (*VOICE_PLUGINS, "libdeskwaifu_terminal.so")
PLUGINS_BY_PAYLOAD = {
    "rust-v1": TEST_PLUGINS,
    "rust-v2": VOICE_PLUGINS,
    "rust-v4": TERMINAL_PLUGINS,
    "rust-v5": TERMINAL_PLUGINS,
}
PANEL_BINARIES = {"rust-v4": "deskwaifu-terminal-panel", "rust-v5": "deskwaifu"}


def host_binary(payload):
    return "deskwaifud" if payload == "rust-v5" else "deskwaifu"


def runtime_dependencies(payload):
    return PANEL_DEPENDS if payload in PANEL_BINARIES else MAIN_DEPENDS


def bin_artifacts(payload):
    panel = PANEL_BINARIES.get(payload)
    return ("deskwaifucli", panel) if panel else ("deskwaifucli",)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def select_payload(manifest, cargo_lock=None):
    # Use declarations in the selected source, never the presence of build outputs.
    members = tomllib.loads(manifest.decode()).get("workspace", {}).get("members", [])
    if "plugins/test-plugin" not in members:
        raise ValueError("Selected source lacks the supported DeskWaifu Rust workspace")
    if "apps/deskwaifud" in members:
        if "apps/deskwaifu" not in members:
            raise ValueError("Selected source lacks the DeskWaifu panel")
        payload = "rust-v5"
    elif "apps/terminal-panel" in members:
        payload = "rust-v4"
    else:
        return "rust-v2" if "plugins/voice-input" in members else "rust-v1"
    if "crates/live2d-renderer" not in members:
        raise ValueError("Selected source lacks the supported Ayagami renderer")
    packages = tomllib.loads(cargo_lock.decode()).get("package", []) if cargo_lock else []
    if not any(package.get("name") == "live2d-renderer" and "source" not in package for package in packages):
        raise ValueError("Selected Ayagami source lacks its locked renderer")
    return payload


def prepare(directory, tag, commit):
    source = directory / "deskwaifu.tar.gz"
    inputs = {}
    with tarfile.open(source, "r|gz") as archive:
        for member in archive:
            if member.isfile() and member.name in {"deskwaifu/Cargo.toml", "deskwaifu/Cargo.lock"}:
                with archive.extractfile(member) as stream:
                    inputs.setdefault(member.name, stream.read())
                if len(inputs) == 2:
                    break
    if "deskwaifu/Cargo.toml" not in inputs:
        raise ValueError("Selected source archive lacks deskwaifu/Cargo.toml")
    payload = select_payload(inputs["deskwaifu/Cargo.toml"], inputs.get("deskwaifu/Cargo.lock"))
    template = (ROOT / "packaging/release/PKGBUILD.in").read_text()
    replacements = {
        "@SOURCE_SHA@": digest(source),
        "@DEPENDS@": shlex.join(sorted(runtime_dependencies(payload))),
        "@CARGO_LOCK_FLAG@": "--frozen" if payload in PANEL_BINARIES else "--locked",
        "@HOST@": host_binary(payload),
        "@MAKEDEPENDS@": shlex.join(MAIN_MAKEDEPENDS),
        "@OPTDEPENDS@": shlex.join(MAIN_OPTDEPENDS),
        "@BINARIES@": shlex.join(bin_artifacts(payload)),
        "@PLUGINS@": shlex.join(PLUGINS_BY_PAYLOAD[payload]),
    }
    for key, value in replacements.items():
        template = template.replace(key, value)
    # Substitute the untrusted tag last so tag text cannot become a placeholder.
    template = template.replace("@PKGVER@", shlex.quote(tag))
    (directory / "PKGBUILD").write_text(template)
    return payload


def metadata(text):
    result = {}
    for line in text.splitlines():
        if " = " in line:
            key, value = line.split(" = ", 1)
            result.setdefault(key, []).append(value)
    return result


def verify_unversioned_dependencies(dependencies):
    if any(dep.startswith("deskwaifu") and any(operator in dep for operator in "<>=")
           for dep in dependencies):
        raise ValueError("DeskWaifu dependencies must use package names without a version constraint")


def verify_content(name, info, files, version, payload):
    verify_unversioned_dependencies(info.get("depend", []))
    if (name not in PACKAGE_NAMES or info.get("pkgname") != [name] or
            info.get("pkgver") != [version + "-1"] or info.get("arch") != ["x86_64"]):
        raise ValueError(f"Wrong package identity/version/architecture: {name}")
    if set(info.get("depend", [])) != runtime_dependencies(payload):
        raise ValueError("Unexpected Rust runtime dependencies")
    host = host_binary(payload)
    required = {f"usr/bin/{host}", f"usr/lib/deskwaifu/{host}"}
    required.update(f"usr/bin/{binary}" for binary in bin_artifacts(payload))
    required.update(f"usr/lib/deskwaifu/plugins/{plugin}" for plugin in PLUGINS_BY_PAYLOAD[payload])
    allowed = required | {".PKGINFO", ".BUILDINFO", ".MTREE", "usr/", "usr/bin/",
                          "usr/lib/", "usr/lib/deskwaifu/", "usr/lib/deskwaifu/plugins/"}
    files = {path.removeprefix("./") for path in files}
    if not files <= allowed:
        raise ValueError(f"Unexpected package files: {sorted(files - allowed)}")
    if not required <= files:
        raise ValueError(f"Missing package files: {sorted(required - files)}")


def verify(directory, tag, commit, payload):
    packages = sorted(directory.glob("*.pkg.tar.zst"))
    expected = {f"deskwaifu-bin-{tag}-1-x86_64.pkg.tar.zst": "deskwaifu-bin"}
    if {path.name for path in packages} != expected.keys():
        raise ValueError("Unexpected or missing versioned x86_64 packages")
    for path in packages:
        info = metadata(subprocess.check_output(["bsdtar", "-xOf", str(path), ".PKGINFO"], text=True))
        files = subprocess.check_output(["bsdtar", "-tf", str(path)], text=True).splitlines()
        verify_content(expected[path.name], info, files, tag, payload)
    manifest = directory / "release-metadata.json"
    manifest.write_text(json.dumps({"tag": tag, "commit": commit, "pkgver": tag, "pkgrel": 1},
                                   sort_keys=True, indent=2) + "\n")
    assets = sorted([*packages, manifest])
    (directory / "SHA256SUMS").write_text("".join(f"{digest(path)}  {path.name}\n" for path in assets))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("prepare", "verify"))
    parser.add_argument("directory", type=Path)
    parser.add_argument("tag")
    parser.add_argument("commit")
    parser.add_argument("--payload", choices=PLUGINS_BY_PAYLOAD)
    args = parser.parse_args()
    if args.command == "prepare" and args.payload is None:
        print(prepare(args.directory, args.tag, args.commit))
    elif args.command == "verify" and args.payload is not None:
        verify(args.directory, args.tag, args.commit, args.payload)
    else:
        parser.error("--payload is required for verify and not accepted by prepare")
