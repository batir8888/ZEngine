"""Setup script of `cargo nextest run` (rust/.config/nextest.toml): builds ZEngine.dll once for the tests that start
CoreCLR and hands them its folder in ZENGINE_MANAGED_DIR. Without it every such test runs its own `dotnet build` of
managed/ZEngine into the same obj folder at the same time.

Keeps a ZENGINE_MANAGED_DIR that is already set. Without .NET it sets nothing, and the tests skip as before."""
import os
import pathlib
import subprocess
import sys

rust = pathlib.Path(__file__).resolve().parents[2] / "rust"
env_file = os.environ.get("NEXTEST_ENV")
managed = os.environ.get("ZENGINE_MANAGED_DIR") or os.environ.get("ZENGINE_PREBUILT_MANAGED_DIR")

if not managed or not (pathlib.Path(managed) / "ZEngine.dll").is_file():
    out = rust / "target" / "tmp" / "zengine-managed-nextest"
    csproj = rust.parent / "managed" / "ZEngine" / "ZEngine.csproj"
    try:
        code = subprocess.call(
            ["dotnet", "build", str(csproj), "-c", "Release", "-o", str(out), "--nologo", "-v:minimal"],
            env={**os.environ, "DOTNET_CLI_TELEMETRY_OPTOUT": "1", "DOTNET_NOLOGO": "1"},
        )
    except OSError as e:
        print(f"dotnet is not available ({e}): the C# tests skip", file=sys.stderr)
        sys.exit(0)
    if code != 0:
        print(f"dotnet build of ZEngine failed ({code})", file=sys.stderr)
        sys.exit(code)
    managed = str(out)

if env_file:
    with open(env_file, "a", encoding="utf-8") as f:
        f.write(f"ZENGINE_MANAGED_DIR={managed}\n")
