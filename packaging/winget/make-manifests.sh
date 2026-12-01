#!/usr/bin/env bash
# Writes the winget manifests (version, installer, defaultLocale) for one release.
# Usage: packaging/winget/make-manifests.sh VERSION ZIP_SHA256 OUTDIR
set -euo pipefail
v=$1 sha=$2 out=$3
id=playplisp.plisp
mkdir -p "$out"
cat > "$out/$id.yaml" <<YAML
PackageIdentifier: $id
PackageVersion: "$v"
DefaultLocale: en-US
ManifestType: version
ManifestVersion: 1.6.0
YAML
cat > "$out/$id.installer.yaml" <<YAML
PackageIdentifier: $id
PackageVersion: "$v"
InstallerType: zip
NestedInstallerType: portable
NestedInstallerFiles:
  - RelativeFilePath: plisp-windows-x64\\plisp.exe
    PortableCommandAlias: plisp
Installers:
  - Architecture: x64
    InstallerUrl: https://github.com/playplisp/plisp/releases/download/v$v/plisp-windows-x64.zip
    InstallerSha256: $sha
ManifestType: installer
ManifestVersion: 1.6.0
YAML
cat > "$out/$id.locale.en-US.yaml" <<YAML
PackageIdentifier: $id
PackageVersion: "$v"
PackageLocale: en-US
Publisher: p'lisp
PublisherUrl: https://playplisp.com
PackageName: p'lisp
PackageUrl: https://github.com/playplisp/plisp
License: MIT OR Apache-2.0
LicenseUrl: https://github.com/playplisp/plisp/blob/main/LICENSE-MIT
ShortDescription: Clojure for a pocket calculator - a REPL, scripts and the calculator simulator.
Moniker: plisp
Tags:
  - clojure
  - lisp
  - repl
ReleaseNotesUrl: https://github.com/playplisp/plisp/releases/tag/v$v
ManifestType: defaultLocale
ManifestVersion: 1.6.0
YAML
