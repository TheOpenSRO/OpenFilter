"""Package fresh release builds from the CI target matrix. Requires Python 3.11+."""
import argparse
import hashlib
import subprocess
from pathlib import Path
import tomllib
from zipfile import ZIP_DEFLATED, ZipFile

ROOT = Path(__file__).resolve().parents[1]
TARGETS = {
    "linux-x64": "x86_64-unknown-linux-gnu",
    "linux-arm64": "aarch64-unknown-linux-gnu",
    "macos-x64": "x86_64-apple-darwin",
    "macos-arm64": "aarch64-apple-darwin",
    "windows-x64": "x86_64-pc-windows-gnu",
    "windows-arm64": "aarch64-pc-windows-gnullvm",
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build", action="store_true", help="build all six targets with cargo-zigbuild")
    args = parser.parse_args()
    manifest = tomllib.loads((ROOT / "Cargo.toml").read_text())
    version = "v" + manifest["workspace"]["package"]["version"]
    notes = f"docs/release_notes/{version}.md"
    files = ("LICENSE", "README.md", "openfilter.example.toml", "docs/OPERATOR_GUIDE.md",
             "docs/SECURITY.md", "docs/FEATURES.md", "docs/API.md", notes)
    out = ROOT / "target" / "dist" / version
    out.mkdir(parents=True, exist_ok=True)
    checks = []
    for platform, target in TARGETS.items():
        if args.build:
            subprocess.run(["cargo", "zigbuild", "--locked", "--release", "--target", target],
                           cwd=ROOT, check=True)
        exe = "openfilter.exe" if platform.startswith("windows") else "openfilter"
        binary = ROOT / "target" / target / "release" / exe
        name = f"openfilter-{version}-{platform}"
        package = out / (name + ".zip")
        with ZipFile(package, "w", ZIP_DEFLATED) as archive:
            archive.write(binary, f"{name}/{exe}")
            for path in files:
                archive.write(ROOT / path, f"{name}/{path}")
        checks.append(f"{hashlib.sha256(package.read_bytes()).hexdigest()}  {package.name}\n")
    (out / "SHA256SUMS").write_text("".join(checks), encoding="ascii")
    print(out)


if __name__ == "__main__":
    main()
