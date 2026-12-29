#!/usr/bin/env bash
# workspace の version を Cargo.toml と Cargo.lock に書く。依存の version は変えない。
set -euo pipefail

VERSION="$1" perl -pi -e 's/^version = ".*"$/version = "$ENV{VERSION}"/' Cargo.toml
cargo update --workspace
