#!/bin/sh
# Monta em <destino> um repositório apt assinado com os .deb de <origem>.
# Usa a primeira chave secreta do GNUPGHOME atual.
set -eu
from=$(realpath "$1")
mkdir -p "$2/pool" "$2/dists/stable/main/binary-amd64"
cd "$2"
cp "$from"/*.deb pool/
apt-ftparchive packages pool > dists/stable/main/binary-amd64/Packages
gzip -9kf dists/stable/main/binary-amd64/Packages
apt-ftparchive \
    -o APT::FTPArchive::Release::Origin=Requester \
    -o APT::FTPArchive::Release::Label=Requester \
    -o APT::FTPArchive::Release::Suite=stable \
    -o APT::FTPArchive::Release::Codename=stable \
    -o APT::FTPArchive::Release::Architectures=amd64 \
    -o APT::FTPArchive::Release::Components=main \
    release dists/stable > Release.tmp
mv Release.tmp dists/stable/Release
gpg --batch --yes --clearsign -o dists/stable/InRelease dists/stable/Release
gpg --batch --yes -abo dists/stable/Release.gpg dists/stable/Release
gpg --batch --yes --export -o requester.gpg
