# Patched bluer 0.16.1

Vendored copy of [bluer](https://github.com/bluez/bluer) 0.16.1 as published on
crates.io (BSD-2-Clause, see `LICENSE`, taken from the upstream repository
because the published crate does not include it). The workspace uses it through
`[patch.crates-io]` in the root `Cargo.toml`.

Why: Bluest 0.6.9, bluevia's BLE backend, requires bluer 0.16 on Linux, and
bluer 0.16.1 does not compile with Rust 1.100.1. Twelve calls whose D-Bus reply
is discarded (`proxy.method_call(..).await?;`, `self.call_method(..).await?;`)
no longer infer the reply type `()`; Rust now infers `!`, which does not
implement `dbus::arg::ReadAll` (rust-lang/rust#148922).

Change: each of those twelve statements starts with `let () = `, the form
bluer 0.17.4 uses. Nothing else differs from the published crate except that
its `Cargo.lock` is removed.

- `src/adapter.rs`: `SetDiscoveryFilter`, `StartDiscovery`, `RemoveDevice`
- `src/adv.rs`: `RegisterAdvertisement`
- `src/agent.rs`: `RegisterAgent`, `RequestDefaultAgent`
- `src/gatt/local.rs`: `RegisterApplication` (twice)
- `src/gatt/remote.rs`: `WriteValue` (characteristic and descriptor), `StartNotify`
- `src/monitor.rs`: `RegisterMonitor`

Remove this directory and the patch entry once Bluest depends on bluer 0.17 or
later.
