#!/usr/bin/env bash
# Scenario: a capability's types compile without its implementation, and
# `AppId` is there with no feature on. Checks the facade with no feature,
# with `impl` alone, with each feature alone and with `impl`, and with all
# of them; then every capability crate on its own, with and without `impl`.
# The features and crates are read from `cargo metadata`, so a new
# capability is checked without editing this script.
set -euo pipefail
cd "$(dirname "$0")/.."

metadata=$(cargo metadata --no-deps --format-version 1)
features=$(jq -r '.packages[] | select(.name == "amboss_capabilities")
    | .features | keys[] | select(. != "default" and . != "impl")' <<<"$metadata")
crates=$(jq -r '.packages[] | select(.name != "amboss_capabilities")
    | select(.manifest_path | test("/capabilities/.+/Cargo.toml$"))
    | [.name, (.features | has("impl") | tostring)] | join(" ")' <<<"$metadata")

check() {
    echo "cargo check $*"
    cargo check --quiet "$@"
}

check -p amboss_capabilities --no-default-features
echo "cargo test -p amboss_capabilities --no-default-features --lib"
cargo test --quiet -p amboss_capabilities --no-default-features --lib
check -p amboss_capabilities --no-default-features --features impl
for feature in $features; do
    check -p amboss_capabilities --no-default-features --features "$feature"
    check -p amboss_capabilities --no-default-features --features "$feature,impl"
done
check -p amboss_capabilities --all-features

while read -r crate has_impl; do
    check -p "$crate"
    if [ "$has_impl" = true ]; then
        check -p "$crate" --features impl
    fi
done <<<"$crates"
