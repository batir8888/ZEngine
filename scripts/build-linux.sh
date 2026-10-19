#!/usr/bin/env bash
# Builds ZEngine on Linux (x86_64).
# Usage: scripts/build-linux.sh [--debug] [--test] [--dist [<folder>]] [--no-ready-to-run] [--skip-dxc]
#   (default)            cargo build --release, then managed/, packages/, fonts/, dxc/ next to
#                        rust/target/release/zengine-editor, zengine-player, zengine (ready to run)
#   --debug              cargo build (dev profile) instead of --release
#   --test               also run cargo test --workspace
#   --dist [<folder>]    lay out a relocatable folder (default: dist/) like scripts/dist.ps1 does, without pwsh;
#                        Release uses the dist profile (fat LTO)
#   --no-ready-to-run    plain IL build of the managed layer instead of ReadyToRun
#   --skip-dxc           do not download DXC into rust/.dxc (use ZENGINE_DXC or dxc on PATH)
# Without a .NET 10 SDK on PATH it is installed into ~/.dotnet (dotnet-install.sh, no sudo).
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
        -h|--help) sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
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

# .NET 10 SDK: the one on PATH, else ~/.dotnet, else installed into ~/.dotnet with Microsoft's dotnet-install.sh
# (no sudo). The editor finds ~/.dotnet by itself; DOTNET_ROOT is only needed when an older .NET is installed
# system-wide (it is searched first).
has_sdk10() { "$1" --list-sdks 2>/dev/null | grep -q '^10\.'; }
user_dotnet="$HOME/.dotnet"
if command -v dotnet >/dev/null 2>&1 && has_sdk10 dotnet; then
    echo "=== .NET: $(command -v dotnet) (SDK $(dotnet --version))"
else
    if ! { [ -x "$user_dotnet/dotnet" ] && has_sdk10 "$user_dotnet/dotnet"; }; then
        echo "=== .NET 10 SDK not found: installing into $user_dotnet"
        install_tmp="$(mktemp -d)"
        if command -v curl >/dev/null 2>&1; then
            curl -fsSL --retry 3 -o "$install_tmp/dotnet-install.sh" https://dot.net/v1/dotnet-install.sh
        elif command -v wget >/dev/null 2>&1; then
            wget -q -O "$install_tmp/dotnet-install.sh" https://dot.net/v1/dotnet-install.sh
        else
            echo "error: curl or wget is needed to install .NET (or install dotnet-sdk-10.0 yourself)" >&2
            exit 1
        fi
        bash "$install_tmp/dotnet-install.sh" --channel 10.0 --install-dir "$user_dotnet"
        rm -rf "$install_tmp"
        has_sdk10 "$user_dotnet/dotnet" || { echo "error: .NET 10 SDK installation into $user_dotnet failed" >&2; exit 1; }
    fi
    export DOTNET_ROOT="$user_dotnet"
    export PATH="$user_dotnet:$PATH"
    echo "=== .NET: $user_dotnet/dotnet (SDK $(dotnet --version))"
    if [ -d /usr/share/dotnet ] || [ -d /usr/lib/dotnet ] || [ -d /usr/lib64/dotnet ] || [ -f /etc/dotnet/install_location ]; then
        echo "note: an older system-wide .NET exists; run the editor with DOTNET_ROOT=$user_dotnet" >&2
    fi
fi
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

# The files the editor and the player look for next to the executable: managed/ (C# scripting), packages/,
# fonts/, dxc/. Without managed/ scripts are not compiled at all.
lay_out_runtime() {
    local out="$1"
    echo "=== Managed runtime (C# 14 / .NET 10) -> $out/managed"
    rm -rf "$out/managed"
    local csproj="$root/managed/ZEngine/ZEngine.csproj"
    if [ "$ready_to_run" -eq 1 ]; then
        dotnet publish "$csproj" -c Release -r linux-x64 --self-contained false -p:PublishReadyToRun=true \
            -o "$out/managed" --nologo -v:minimal
    else
        dotnet build "$csproj" -c Release -o "$out/managed" --nologo -v:minimal
    fi
    find "$out/managed" -name '*.pdb' -delete

    echo "=== Packages, fonts, shader compiler -> $out"
    rm -rf "$out/packages"
    cp -R "$root/packages" "$out/packages"
    mkdir -p "$out/fonts"
    cp -f "$root/assets/fonts/Roboto-Medium.ttf" "$out/fonts/DefaultFont.ttf"
    if [ -d "$dxc_dir" ]; then
        rm -rf "$out/dxc"
        cp -R "$dxc_dir" "$out/dxc"
    else
        echo "warning: rust/.dxc is missing: the editor and the player will look for DXC on PATH" >&2
    fi
}

if [ -n "$dist" ]; then
    mkdir -p "$dist"
    for name in zengine-editor zengine-player zengine; do
        cp -f "$target/$name" "$dist/"
    done
    lay_out_runtime "$dist"
    cp -f "$root/README.md" "$root/LICENSE-THIRD-PARTY.md" "$dist/"
    echo ""
    echo "dist ready: $dist"
else
    lay_out_runtime "$target"
    echo ""
    echo "Built: $target/zengine-editor, $target/zengine-player, $target/zengine (with managed/, packages/, fonts/)"
fi
