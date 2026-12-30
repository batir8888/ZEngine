#!/usr/bin/env bash
# Builds ZEngine on Linux (x86_64).
# Usage: scripts/build-linux.sh [--debug] [--test] [--dist [<folder>]] [--no-ready-to-run] [--skip-dxc] [--players]
#   (default)            cargo build --release, then managed/, packages/, fonts/, dxc/ next to
#                        rust/target/release/zengine-editor, zengine-player, zengine (ready to run)
#   --debug              cargo build (dev profile) instead of --release
#   --test               also run cargo test --workspace
#   --dist [<folder>]    lay out a relocatable folder (default: dist/) like scripts/dist.ps1 does, without pwsh;
#                        Release builds the player with fat LTO (dist), the editor and CLI with plain release
#   --no-ready-to-run    plain IL build of the managed layer instead of ReadyToRun
#   --skip-dxc           do not download DXC into rust/.dxc (use ZENGINE_DXC or dxc on PATH)
#   --players            with --dist: also players/win-x64/ (the Windows player cross-compiled with mingw-w64, its
#                        ZEngine.dll, .NET runtime and DXC), so that the editor builds games for Windows too
#                        (scripts/players.ps1 does the same with pwsh)
# Without a .NET 11 SDK on PATH it is installed into ~/.dotnet (dotnet-install.sh, no sudo).
# System packages are listed in docs/BUILD.md (Linux section).
set -euo pipefail

DXC_VERSION="v1.9.2609"
DXC_ASSET="linux_dxc_2026_09_28.x86_x64.tar.gz"
DXC_WINDOWS_ASSET="dxc_2026_09_29.zip"

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
config=release
run_tests=0
dist=""
ready_to_run=1
fetch_dxc=1
players=0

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
        --players) players=1 ;;
        -h|--help) sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
    shift
done
if [ "$players" -eq 1 ] && [ -z "$dist" ]; then echo "error: --players needs --dist" >&2; exit 2; fi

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
    need curl "Install curl or download $DXC_ASSET into rust/.dxc by hand (see docs/BUILD.md)."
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

# .NET 11 SDK: the one on PATH, else ~/.dotnet, else installed into ~/.dotnet with Microsoft's dotnet-install.sh
# (no sudo). The editor finds ~/.dotnet by itself; DOTNET_ROOT is only needed when an older .NET is installed
# system-wide (it is searched first).
has_sdk11() { "$1" --list-sdks 2>/dev/null | grep -q '^11\.'; }
user_dotnet="$HOME/.dotnet"
if command -v dotnet >/dev/null 2>&1 && has_sdk11 dotnet; then
    echo "=== .NET: $(command -v dotnet) (SDK $(dotnet --version))"
else
    if ! { [ -x "$user_dotnet/dotnet" ] && has_sdk11 "$user_dotnet/dotnet"; }; then
        echo "=== .NET 11 SDK not found: installing into $user_dotnet"
        install_tmp="$(mktemp -d)"
        if command -v curl >/dev/null 2>&1; then
            curl -fsSL --retry 3 -o "$install_tmp/dotnet-install.sh" https://dot.net/v1/dotnet-install.sh
        elif command -v wget >/dev/null 2>&1; then
            wget -q -O "$install_tmp/dotnet-install.sh" https://dot.net/v1/dotnet-install.sh
        else
            echo "error: curl or wget is needed to install .NET (or install dotnet-sdk-11.0 yourself)" >&2
            exit 1
        fi
        bash "$install_tmp/dotnet-install.sh" --channel 11.0 --install-dir "$user_dotnet"
        rm -rf "$install_tmp"
        has_sdk11 "$user_dotnet/dotnet" || { echo "error: .NET 11 SDK installation into $user_dotnet failed" >&2; exit 1; }
    fi
    export DOTNET_ROOT="$user_dotnet"
    export PATH="$user_dotnet:$PATH"
    echo "=== .NET: $user_dotnet/dotnet (SDK $(dotnet --version))"
    if [ -d /usr/share/dotnet ] || [ -d /usr/lib/dotnet ] || [ -d /usr/lib64/dotnet ] || [ -f /etc/dotnet/install_location ]; then
        echo "note: an older system-wide .NET exists; run the editor with DOTNET_ROOT=$user_dotnet" >&2
    fi
fi
# Programs built from uncommitted release sources are marked "+dirty" (rust/build-support/exe_info.rs).
# Debug builds keep ZENGINE_BUILD_DIRTY unset so they share the dev/test Cargo cache.
if [ "$config" = release ] && command -v git >/dev/null && [ -n "$(git -C "$root" status --porcelain -- rust assets managed packages 2>/dev/null)" ]; then
    export ZENGINE_BUILD_DIRTY=1
fi
cd "$root/rust"

if [ -n "$dist" ]; then
    echo "=== Rust: zengine-editor, zengine-player, zengine ($config, dist)"
    if [ "$config" = release ]; then
        # As in dist.ps1: the shipped player with fat LTO, the editor and the command line with plain release, at once
        # (separate target folders and locks).
        cargo build -p zengine-player --profile dist &
        player_build=$!
        cargo build -p zengine-editor -p zengine-cli --release
        wait "$player_build"
        target="$root/rust/target/release"
        player_target="$root/rust/target/dist"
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
    echo "=== Managed runtime (C# 15 / .NET 11) -> $out/managed"
    rm -rf "$out/managed"
    local csproj="$root/managed/ZEngine/ZEngine.csproj"
    if [ "$ready_to_run" -eq 1 ]; then
        dotnet publish "$csproj" -c Release -r linux-x64 --self-contained false -p:PublishReadyToRun=true \
            -o "$out/managed" --nologo -v:minimal
    else
        dotnet build "$csproj" -c Release -o "$out/managed" --nologo -v:minimal
    fi
    # The NativeAOT flavor (no Roslyn) builds into its own obj folder, so it does not disturb the regular restore.
    dotnet build "$csproj" -c Release -p:ZEngineAot=true -p:BaseIntermediateOutputPath=obj/aot/ \
        -o "$out/managed/aot" --nologo -v:minimal
    find "$out/managed" -name '*.pdb' -delete

    echo "=== Packages, fonts, shader compiler -> $out"
    rm -rf "$out/packages"
    cp -R "$root/packages" "$out/packages"
    mkdir -p "$out/fonts"
    cp -f "$root/assets/fonts/Roboto-Medium.ttf" "$out/fonts/DefaultFont.ttf"
    # The editor UI font (Inter) with its bold face and licence.
    cp -f "$root/assets/fonts/Inter-Regular.ttf" "$root/assets/fonts/Inter-SemiBold.ttf" "$root/assets/fonts/Inter-OFL.txt" "$out/fonts/"
    if [ -d "$dxc_dir" ]; then
        rm -rf "$out/dxc"
        cp -R "$dxc_dir" "$out/dxc"
    else
        echo "warning: rust/.dxc is missing: the editor and the player will look for DXC on PATH" >&2
    fi
}

# players/win-x64: the Windows player (x86_64-pc-windows-gnu, mingw-w64), ZEngine.dll for its games (plain IL: the
# ReadyToRun one of managed/ loads on Linux only), the .NET runtime of the same version as this machine's
# (Microsoft.NETCore.App.Runtime.win-x64 from NuGet, laid out like an installation) and DXC.
lay_out_windows_player() {
    local out="$1"
    need x86_64-w64-mingw32-gcc "Install mingw-w64 (Debian/Ubuntu: mingw-w64, Fedora: mingw64-gcc)."
    need unzip "Install unzip."
    echo "=== Player for win-x64 -> $out"
    rustup target add x86_64-pc-windows-gnu
    local profile_args=() profile_dir=debug
    if [ "$config" = release ]; then profile_args=(--profile dist); profile_dir=dist; fi
    cargo build -p zengine-player --target x86_64-pc-windows-gnu "${profile_args[@]}"
    mkdir -p "$out"
    cp -f "$root/rust/target/x86_64-pc-windows-gnu/$profile_dir/zengine-player.exe" "$out/"

    echo "=== Managed runtime for win-x64 -> $out/managed"
    rm -rf "$out/managed"
    dotnet build "$root/managed/ZEngine/ZEngine.csproj" -c Release -o "$out/managed" --nologo -v:minimal
    find "$out/managed" \( -name '*.pdb' -o -name 'Microsoft.CodeAnalysis*.dll' \) -delete

    local version
    version="$(dotnet --list-runtimes | sed -n 's/^Microsoft\.NETCore\.App \(11\.[0-9]*\.[0-9]*\) .*/\1/p' | sort -V | tail -1)"
    [ -n "$version" ] || { echo "error: no .NET 11 runtime installed (dotnet --list-runtimes)" >&2; exit 1; }
    echo "=== .NET runtime $version for win-x64"
    local tmp id="microsoft.netcore.app.runtime.win-x64"
    tmp="$(mktemp -d)"
    curl -fL --retry 3 -o "$tmp/runtime.zip" "https://api.nuget.org/v3-flatcontainer/$id/$version/$id.$version.nupkg"
    unzip -q "$tmp/runtime.zip" -d "$tmp/pkg"
    rm -rf "$out/dotnet"
    local fxr="$out/dotnet/host/fxr/$version" fw="$out/dotnet/shared/Microsoft.NETCore.App/$version"
    mkdir -p "$fxr" "$fw"
    cp "$tmp/pkg/runtimes/win-x64/lib/net11.0/"* "$tmp/pkg/runtimes/win-x64/native/"* "$fw/"
    mv "$fw/hostfxr.dll" "$fxr/"
    cp "$tmp/pkg/LICENSE.TXT" "$out/dotnet/LICENSE.txt"
    cp "$tmp/pkg/THIRD-PARTY-NOTICES.TXT" "$out/dotnet/ThirdPartyNotices.txt"

    echo "=== DXC $DXC_VERSION for win-x64"
    curl -fL --retry 3 -o "$tmp/dxc.zip" \
        "https://github.com/microsoft/DirectXShaderCompiler/releases/download/$DXC_VERSION/$DXC_WINDOWS_ASSET"
    rm -rf "$out/dxc"
    mkdir -p "$out/dxc"
    unzip -q "$tmp/dxc.zip" -d "$out/dxc"
    rm -rf "$tmp"
}

if [ -n "$dist" ]; then
    mkdir -p "$dist"
    for name in zengine-editor zengine; do
        cp -f "$target/$name" "$dist/"
    done
    cp -f "${player_target:-$target}/zengine-player" "$dist/"
    lay_out_runtime "$dist"
    cp -f "$root/README.md" "$root/LICENSE" "$root/LICENSE-THIRD-PARTY.md" "$dist/"
    if [ "$players" -eq 1 ]; then lay_out_windows_player "$dist/players/win-x64"; fi
    echo ""
    echo "dist ready: $dist"
else
    lay_out_runtime "$target"
    echo ""
    echo "Built: $target/zengine-editor, $target/zengine-player, $target/zengine (with managed/, packages/, fonts/)"
fi
