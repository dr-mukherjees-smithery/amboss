#!/usr/bin/env bash
# Scenario: the random capability is the one way to the OS's generator.
# Rust reaches that generator through `getrandom`, and nothing but
# `amboss_random` depends on it – of any version, on the host, iOS and
# Android, with every feature on. `rand`'s thread generator, `OsRng`
# (`rand_core`'s `getrandom` feature) and uuid's v4 all bring a second
# dependent, and fail here.
#
# What the dependencies cannot show: a call into the OS that is no crate's
# (libc's `arc4random_buf`, a read of `/dev/urandom`), the std's `HashMap`
# seeds, and what the Swift and Kotlin draw.
set -euo pipefail
cd "$(dirname "$0")/.."

allowed=amboss_random
host=$(rustc -vV | sed -n 's/^host: //p')
versions=$(cargo metadata --format-version 1 |
    jq -r '.packages[] | select(.name == "getrandom") | .version')

failed=false
for target in "$host" aarch64-apple-ios aarch64-linux-android; do
    drawn_by=""
    for version in $versions; do
        # The first line is getrandom itself, the others depend on it.
        drawn_by+=$(cargo tree --quiet --workspace --all-features --target "$target" \
            -e normal,no-proc-macro -i "getrandom@$version" --depth 1 --prefix none |
            sed -n '2,$ s/ .*//p')$'\n'
    done
    drawn_by=$(sort -u <<<"$drawn_by" | sed '/^$/d')
    if [ "$drawn_by" = "$allowed" ]; then
        echo "$target: $allowed alone draws from the OS"
    else
        echo "$target: the OS's generator is drawn from by" $drawn_by "– only $allowed may" >&2
        failed=true
    fi
done
[ "$failed" = false ]
