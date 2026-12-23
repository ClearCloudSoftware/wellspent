#!/bin/sh
# Makes target/Wellspent-<version>.dmg, for Apple silicon and Intel.
# Needs both targets: rustup target add aarch64-apple-darwin x86_64-apple-darwin
set -eu
cd "$(dirname "$0")"
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)

# Otherwise the program contains the path of your home folder.
export RUSTFLAGS="--remap-path-prefix=$HOME=~"
cargo build --release --locked --target aarch64-apple-darwin --target x86_64-apple-darwin
lipo -create -output target/wellspent target/*-apple-darwin/release/wellspent

rm -rf target/dmg
mkdir target/dmg
target/wellspent install-app target/dmg
ln -s /Applications target/dmg/Applications
cp assets/dmg.DS_Store target/dmg/.DS_Store # The size of the window, and where its two icons are.
hdiutil create -quiet -ov -volname Wellspent -fs HFS+ -srcfolder target/dmg -format UDZO "target/Wellspent-$version.dmg"
rm -rf target/dmg # macOS would list the app in it as a second Wellspent.
echo "target/Wellspent-$version.dmg"
