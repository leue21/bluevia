# Device compatibility

Generated from [device records](../devices). [Report a device](../CONTRIBUTING.md).

Yes = works, No = tested and failed, — = not tested. Unknown firmware is listed as unknown.
Results apply to the listed platform and tested setup. Shared audio and volume are BlueBud features.

| Device | Platform | Link | Firmware | Driver | Battery | Charging | ANC | Transparency | Volume | Shared audio | Evidence |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| OPPO Enco Air4 | macos | classic | unknown | opo | Yes | — | Yes | Yes | Yes | Yes | [hardware-tested](../README.md) |
| Soundcore Life Q30 | macos | classic | unknown | soundcore | Yes | — | Yes | Yes | — | — | [hardware-tested](../docs/protocols.md) |
| OnePlus Nord Buds 4 | macos | ble | unknown | opo | Yes | Yes | Yes | Yes | — | — | [hardware-tested](../docs/protocols.md) |
| Sony WH-1000XM5 | macos | classic | 2.5.1 | sony | Yes | — | Yes | Yes | — | — | [hardware-tested](https://github.com/leue21/bluevia/issues/1) |
| X08 | macos | classic | unknown | headset | Yes | — | — | — | Yes | Yes | [hardware-tested](../CHANGELOG.md) |

## Experimental read-only profiles

These models have [OPO battery and noise-status support](protocols.md#experimental-opo-profiles) from version 0.5.0. Hardware verification is pending. No ANC or EQ changes are enabled.

- OnePlus Buds 3
- OnePlus Buds Pro 2
- OnePlus Buds Pro 2R
- OnePlus Buds Pro 3
- OnePlus Nord Buds 2
- OnePlus Nord Buds 3
- OnePlus Nord Buds 3 Pro
- OPPO Enco Air3 Pro
- OPPO Enco Air4 Pro
- OPPO Enco X2

These [Soundcore profiles](protocols.md#experimental-soundcore-profiles) add experimental noise status. Battery results above apply independently.

- Soundcore Life Q20
- Soundcore Life Q20+
- Soundcore Life Q20+ SE
- Soundcore Life Q35
- Soundcore Life Tune
- Soundcore Life Tune XR
- Soundcore Life Tune Pro
