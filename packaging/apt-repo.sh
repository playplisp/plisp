#!/usr/bin/env bash
# Builds the signed apt repository from the release's .deb files.
# Usage: packaging/apt-repo.sh VERSION DEBDIR SITEDIR
# Needs the signing key already imported into gpg (APT_GPG_KEY in CI) and apt-utils.
# Result: SITEDIR/apt/{plisp.gpg,plisp.asc,dists/stable/...,pool/main/p/plisp/*.deb}
set -euo pipefail
v=$1 debs=$2 site=$3
repo="$(mkdir -p "$site/apt" && cd "$site/apt" && pwd)"
mkdir -p "$repo/pool/main/p/plisp"
for a in amd64 arm64 armhf; do
  [ -f "$debs/plisp_$a.deb" ] || continue
  cp "$debs/plisp_$a.deb" "$repo/pool/main/p/plisp/plisp_${v}_$a.deb"
done
cd "$repo"
for a in amd64 arm64 armhf; do
  d=dists/stable/main/binary-$a
  mkdir -p "$d"
  apt-ftparchive --arch "$a" packages pool > "$d/Packages"
  gzip -9kf "$d/Packages"
done
apt-ftparchive \
  -o APT::FTPArchive::Release::Origin="p'lisp" \
  -o APT::FTPArchive::Release::Label="p'lisp" \
  -o APT::FTPArchive::Release::Suite=stable \
  -o APT::FTPArchive::Release::Codename=stable \
  -o APT::FTPArchive::Release::Architectures="amd64 arm64 armhf" \
  -o APT::FTPArchive::Release::Components=main \
  release dists/stable > "$repo.Release.tmp"
mv "$repo.Release.tmp" dists/stable/Release
gpg --batch --yes --clearsign -o dists/stable/InRelease dists/stable/Release
gpg --batch --yes --armor --detach-sign -o dists/stable/Release.gpg dists/stable/Release
gpg --batch --yes --export > plisp.gpg
gpg --batch --yes --armor --export > plisp.asc
cat > index.html <<'HTML'
<!doctype html><meta charset="utf-8"><title>p'lisp apt repository</title>
<p>The p'lisp apt repository, for Debian, Ubuntu and Raspberry Pi OS (amd64, arm64, armhf). Set it up with:</p>
<pre>curl -fsSL https://playplisp.github.io/plisp/apt/plisp.gpg | sudo tee /usr/share/keyrings/plisp.gpg &gt;/dev/null
echo "deb [signed-by=/usr/share/keyrings/plisp.gpg] https://playplisp.github.io/plisp/apt stable main" | sudo tee /etc/apt/sources.list.d/plisp.list
sudo apt update &amp;&amp; sudo apt install plisp</pre>
<p>Source and docs: <a href="https://github.com/playplisp/plisp">github.com/playplisp/plisp</a></p>
HTML
