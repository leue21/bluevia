# Contributing to Bluevia

A hardware report is enough to contribute. Check the [compatibility table](docs/compatibility.md)
and [existing issues](https://github.com/leue21/bluevia/issues) for your model first.
Add a comment if you can reproduce an existing report, especially on another firmware version.

## Choose a GitHub form

- [Report compatibility](https://github.com/leue21/bluevia/issues/new?template=compatibility.yml) for working or partially working devices.
- [Request device support](https://github.com/leue21/bluevia/issues/new?template=device-support.yml) for a missing device or capability.
- [Report incorrect detection](https://github.com/leue21/bluevia/issues/new?template=detection.yml) for a wrong model or driver.
- [Share protocol findings](https://github.com/leue21/bluevia/issues/new?template=protocol.yml) for reproducible technical observations.
- [Report a regression](https://github.com/leue21/bluevia/issues/new?template=regression.yml) when an earlier version worked.

Include the public model, firmware if known, OS and Bluevia version. Mark each
feature **Works**, **Doesn’t work** if you tried it and it failed, or **Not tested**
if unsure. For Shared Audio, name both models and check that both play, then
confirm that stopping sharing restores single-device playback.

## Optional local report

In BlueBud, choose **Report Compatibility…** for a device, record your observations
and select **Preview Report**. You can export JSON or copy the reviewed text into
the form. The GitHub link opens a blank form.

With the CLI, use the endpoint ID from the first command locally.

```sh
bluevia devices
bluevia diagnose '<endpoint-id>' --export bluevia-report.json
```

Review the file before posting. Leave out private names, Bluetooth addresses,
serial numbers, raw logs and packet captures. Reports stay local until you
share them. See [diagnostics](docs/cli.md#diagnostics) for optional BLE inspection.
Mock and replay results are useful for software tests only.

## Add a device record

1. Update the matching file or copy [the Sony record](devices/sony/wh-1000xm5.json)
   to `devices/<manufacturer>/<model>.json`. Use public product names only.
2. Add a test per platform, transport and firmware combination. Use `null`
   for unknown firmware and `not_tested` for every untested feature.
   Follow the [schema](devices/schema.json). Use `community-reported` and
   link the public Bluevia issue as evidence.
3. Run `make compatibility` and `make check`. Include the generated matrix,
   index and any schema changes in the pull request. Edit the schema definition
   in `scripts/compatibility.py` when adding fields.
4. Link the supporting issue. If results conflict, document the difference
   there and request a retest before replacing a previous result.

Maintainers can label issues `needs-hardware-testing` and mark independently
confirmed reports `community-verified`. The issue label records corroboration.
Reserve the catalog status `hardware-tested` for direct maintainer tests.
A catalog entry documents evidence and does not enable a driver.

For code changes, see [development](docs/development.md).
