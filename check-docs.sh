#!/usr/bin/env bash
# Scenario: a doc's link leads somewhere, whatever is switched on. Documents
# every crate of the workspace on its own: as it is, with `impl` where it has
# that feature – a capability's contract names its implementations, which are
# there with `impl` alone – and with every feature. A link to nothing fails.
# The crates are read from `cargo metadata`, so a new one is checked without
# editing this script; every failing crate is told, not the first alone.
set -euo pipefail
cd "$(dirname "$0")"

export RUSTDOCFLAGS="${RUSTDOCFLAGS:-} -D rustdoc::broken_intra_doc_links"
crates=$(cargo metadata --no-deps --format-version 1 |
    jq -r '.packages[] | [.name, (.features | has("impl") | tostring)] | join(" ")')

failed=()
document() {
    echo "cargo doc $*"
    cargo doc --quiet --no-deps "$@" || failed+=("$*")
}

while read -r crate has_impl; do
    document -p "$crate"
    if [ "$has_impl" = true ]; then
        document -p "$crate" --features impl
    fi
    document -p "$crate" --all-features
done <<<"$crates"

if [ ${#failed[@]} -gt 0 ]; then
    printf 'a link leads nowhere: cargo doc %s\n' "${failed[@]}" >&2
    exit 1
fi
