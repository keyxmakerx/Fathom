# Cooldown exceptions for the Passbolt helper's lockfile

`scripts/gate-passbolt-helper.sh` runs `scripts/crate-cooldown.sh` against this helper's own `Cargo.lock`
and reads its exceptions from this file. The rules are the server's, in
`deps/decisions/00-COOLDOWN-EXCEPTIONS.md`, and are not repeated here: a row names a crate and a
version, it expires, and it must be removed as soon as the version clears the seven-day window on
its own (the gate fails until it is).

<!-- cooldown:exceptions -->

| crate | version | expires | why the young release is the safer one |
|---|---|---|---|

<!-- cooldown:end -->
