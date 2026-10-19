#!/usr/bin/env bash
# Builds ZEngine on Linux (x86_64).
# Usage: scripts/build-linux.sh [--debug] [--test] [--dist [<folder>]] [--no-ready-to-run] [--skip-dxc]
#   (default)            cargo build --release: rust/target/release/zengine-editor, zengine-player, zengine
#   --debug              cargo build (dev profile) instead of --release
#   --test               also run cargo test --workspace
#   --dist [<folder>]    lay out a relocatable folder (default: dist/) like scripts/dist.ps1 does, without pwsh;
#                        Release uses the dist profile (fat LTO)
#   --no-ready-to-run    dist: plain IL build of the managed layer instead of ReadyToRun
#   --skip-dxc           do not download DXC into rust/.dxc (use ZENGINE_DXC or dxc on PATH)
# System packages are listed in README.md (Linux section).
set -euo pipefail

DXC_VERSION="v1.9.2609"
DXC_ASSET="linux_dxc_2026_09_28.x86_x64.tar.gz"

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
config=release
run_tests=0
dist=""
ready_to_run=1
fetch_dxc=1

while [ $# -gt 0 ]; do
    case "$1" in
        --debug) config=debug ;;
        --test) run_tests=1 ;;
        --dist)
            dist="$root/dist"
            if [ $# -gt 1 ] && [ "${2#--}" = "$2" ]; then dist="$(mkdir -p "$2" && cd "$2" && pwd)"; shift; fi
            ;;
        --no-ready-to-run) ready_to_run=0 ;;
        --skip-dxc) fetch_dxc=0 ;;
        -h|--help) sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
    shift
done

need() {
    command -v "$1" >/dev/null 2>&1 || { echo "error: '$1' not found. $2" >&2; exit 1; }
}

echo "=== Checking tools"
need cargo "Install Rust via https://rustup.rs (the toolchain from rust/rust-toolchain.toml is picked up automatically)."
need cc "Install a C compiler (Debian/Ubuntu: build-essential, Fedora: gcc)."
need pkg-config "Install pkg-config (Debian/Ubuntu: pkg-config, Fedora: pkgconf-pkg-config)."
for lib in alsa libudev; do
    pkg-config --exists "$lib" || {
        echo "error: $lib development headers are missing (Debian/Ubuntu: libasound2-dev libudev-dev," \
             "Fedora: alsa-lib-devel systemd-devel)." >&2
        exit 1
    }
done
command -v dotnet >/dev/null 2>&1 || echo "warning: dotnet not found: C# scripting tests and --dist need the .NET 10 SDK" >&2

dxc_dir="$root/rust/.dxc"
if [ -x "$dxc_dir/bin/dxc" ]; then
    echo "=== DXC: $dxc_dir/bin/dxc"
elif [ -n "${ZENGINE_DXC:-}" ] || [ "$fetch_dxc" -eq 0 ]; then
    echo "=== DXC: using ${ZENGINE_DXC:-dxc from PATH}"
else
    echo "=== DXC $DXC_VERSION -> $dxc_dir"
    need curl "Install curl or download $DXC_ASSET into rust/.dxc by hand (see README.md)."
    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT
    curl -fL --retry 3 -o "$tmp/$DXC_ASSET" \
        "https://github.com/microsoft/DirectXShaderCompiler/releases/download/$DXC_VERSION/$DXC_ASSET"
    mkdir -p "$dxc_dir"
    tar -xzf "$tmp/$DXC_ASSET" -C "$dxc_dir"
    [ -x "$dxc_dir/bin/dxc" ] || { echo "error: $dxc_dir/bin/dxc is missing after unpacking" >&2; exit 1; }
fi

export DOTNET_CLI_TELEMETRY_OPTOUT=1
export DOTNET_NOLOGO=1
cd "$root/rust"

if [ -n "$dist" ]; then
    echo "=== Rust: zengine-editor, zengine-player, zengine ($config, dist)"
    if [ "$config" = release ]; then
        cargo build -p zengine-editor -p zengine-player -p zengine-cli --profile dist
        target="$root/rust/target/dist"
    else
        cargo build -p zengine-editor -p zengine-player -p zengine-cli
        target="$root/rust/target/debug"
    fi
else
    echo "=== Rust: workspace ($config)"
    if [ "$config" = release ]; then cargo build --release; else cargo build; fi
    target="$root/rust/target/$config"
fi

if [ "$run_tests" -eq 1 ]; then
    echo "=== Tests"
    if [ "$config" = release ]; then cargo test --workspace --release; else cargo test --workspace; fi
fi

if [ -n "$dist" ]; then
    need dotnet "Install the .NET 10 SDK (dotnet-sdk-10.0 or dotnet-install.sh from Microsoft)."
    mkdir -p "$dist"
    for name in zengine-editor zengine-player zengine; do
        cp -f "$target/$name" "$dist/"
    done

    echo "=== Managed runtime (C# 14 / .NET 10)"
    rm -rf "$dist/managed"
    csproj="$root/managed/ZEngine/ZEngine.csproj"
    if [ "$ready_to_run" -eq 1 ]; then
        dotnet publish "$csproj" -c Release -r linux-x64 --self-contained false -p:PublishReadyToRun=true \
            -o "$dist/managed" --nologo -v:minimal
    else
        dotnet build "$csproj" -c Release -o "$dist/managed" --nologo -v:minimal
    fi
    find "$dist/managed" -name '*.pdb' -delete

    echo "=== Packages, fonts, shader compiler, docs"
    rm -rf "$dist/packages"
    cp -R "$root/packages" "$dist/packages"
    mkdir -p "$dist/fonts"
    cp -f "$root/assets/fonts/Roboto-Medium.ttf" "$dist/fonts/DefaultFont.ttf"
    if [ -d "$dxc_dir" ]; then
        rm -rf "$dist/dxc"
        cp -R "$dxc_dir" "$dist/dxc"
    else
        echo "warning: rust/.dxc is missing: the editor and the player will look for DXC on PATH" >&2
    fi
    cp -f "$root/README.md" "$root/LICENSE-THIRD-PARTY.md" "$dist/"
    echo ""
    echo "dist ready: $dist"
else
    echo ""
    echo "Built: $target/zengine-editor, $target/zengine-player, $target/zengine"
    echo "Run from here: build the managed layer with --dist, or set ZENGINE_MANAGED_DIR (see README.md)."
fi
