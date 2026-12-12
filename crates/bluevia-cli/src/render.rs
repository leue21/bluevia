//! Output rendering. Data goes to `out`; text-mode status lines go to `status`.

use crate::args::{BLUETOOTH_BASE, Format, Target, UsageError};
use crate::commands::{
    CharacteristicReport, ErrorReport, Failure, InspectionReport, Outcome, ReadStatus, mode_name,
};
use crate::exchange::{ExchangeEvent, ExchangeSummary};
use crate::monitor::{MonitorEvent, MonitorSummary};
use crate::watch::{WatchEvent, WatchSummary};
use bluevia_core::{Advertisement, Properties, Uuid, WriteMode};
use serde_json::json;
use std::io::{self, Write};
use std::time::{SystemTime, UNIX_EPOCH};

pub const SCHEMA_VERSION: u32 = 3;

pub fn outcome(
    out: &mut impl Write,
    status: &mut impl Write,
    format: Format,
    backend: &str,
    outcome: &Outcome,
) -> io::Result<()> {
    if format == Format::Text {
        return match outcome {
            Outcome::Diagnose(report) => {
                if report.devices.is_empty() {
                    return writeln!(
                        out,
                        "No connected endpoints. Use bluevia devices and diagnose DEVICE_ID."
                    );
                }
                for device in &report.devices {
                    writeln!(
                        out,
                        "Model       {}",
                        device.model.unwrap_or("Unknown (name withheld)")
                    )?;
                    writeln!(
                        out,
                        "Transport   {:?} ({})",
                        device.transport,
                        if device.connected {
                            "connected"
                        } else {
                            "not connected"
                        }
                    )?;
                    writeln!(out, "Driver      {}", device.driver.unwrap_or("unknown"))?;
                    if !device.services.is_empty() {
                        writeln!(out, "Advertised  {}", device.services.join(", "))?;
                    }
                    if let Some(gatt) = &device.gatt {
                        writeln!(
                            out,
                            "GATT        {} services, {} characteristics",
                            gatt.service_count, gatt.characteristic_count
                        )?;
                        if gatt.readable_battery_level {
                            writeln!(out, "Candidate   Battery Service")?;
                        }
                        if gatt.opo_command && gatt.opo_response {
                            writeln!(out, "Candidate   OPO")?;
                        }
                    }
                    if let Some(available) = device.battery_reading {
                        writeln!(
                            out,
                            "OS battery  {}",
                            if available { "available" } else { "unknown" }
                        )?;
                    }
                    if device.catalog_tests.is_empty() {
                        writeln!(
                            out,
                            "Catalog     No matching tests for this platform and transport"
                        )?;
                    }
                    for test in &device.catalog_tests {
                        writeln!(
                            out,
                            "Catalog     {} (firmware {})",
                            test["status"].as_str().unwrap_or("unknown"),
                            test["firmware"].as_str().unwrap_or("unknown")
                        )?;
                        if let Some(features) = test["features"].as_object() {
                            for (name, result) in features {
                                writeln!(
                                    out,
                                    "  {name:<20} {}",
                                    result.as_str().unwrap_or("unknown")
                                )?;
                            }
                        }
                    }
                }
                Ok(())
            }
            Outcome::Devices { groups } => {
                writeln!(out, "NAME  CONN  TRANSPORT  PRIMARY_ID")?;
                for group in groups {
                    if let Some(primary) = group
                        .entries
                        .iter()
                        .find(|entry| entry.key() == group.primary_key)
                    {
                        writeln!(
                            out,
                            "{}  {}  {}  {}",
                            group.name.as_deref().unwrap_or("-"),
                            if primary.connected { "yes" } else { "no" },
                            match primary.transport {
                                bluevia_device::identity::Transport::Ble => "BLE",
                                bluevia_device::identity::Transport::Classic => "Classic",
                            },
                            primary.id
                        )?;
                    }
                }
                writeln!(
                    status,
                    "{} logical device(s) found (backend: {backend})",
                    groups.len()
                )
            }
            Outcome::Scan { devices } => scan_text(out, status, backend, devices),
            Outcome::Paired { devices } => {
                let width = devices
                    .iter()
                    .map(|d| d.address.len())
                    .max()
                    .unwrap_or(0)
                    .max("ADDRESS".len());
                if !devices.is_empty() {
                    writeln!(out, "{:<width$}  {:<4}  NAME", "ADDRESS", "CONN")?;
                }
                for device in devices {
                    let connected = if device.connected { "yes" } else { "no" };
                    writeln!(
                        out,
                        "{:<width$}  {connected:<4}  {}",
                        device.address,
                        device.name.as_deref().unwrap_or("-")
                    )?;
                }
                let plural = if devices.len() == 1 { "" } else { "s" };
                writeln!(status, "{} paired device{plural}", devices.len())
            }
            Outcome::Inspect { device, report } => inspect_text(out, backend, device, report),
            Outcome::Read {
                device,
                target,
                properties,
                value,
                cleanup_error,
            } => {
                writeln!(out, "Device          {}", device.id.0)?;
                writeln!(out, "Service         {}", short_uuid(target.service))?;
                writeln!(out, "Characteristic  {}", short_uuid(target.characteristic))?;
                writeln!(out, "Properties      {}", properties_text(*properties))?;
                writeln!(out, "Value           {}", hex(value))?;
                if let Some(error) = cleanup_error {
                    writeln!(out, "\nDisconnect error: {}", error.message)?;
                }
                Ok(())
            }
            Outcome::Write {
                device,
                target,
                mode,
                value,
                cleanup_error,
            } => {
                let plural = if value.len() == 1 { "" } else { "s" };
                writeln!(out, "Device          {}", device.id.0)?;
                writeln!(out, "Service         {}", short_uuid(target.service))?;
                writeln!(out, "Characteristic  {}", short_uuid(target.characteristic))?;
                writeln!(out, "Mode            {}", mode_name(*mode))?;
                writeln!(
                    out,
                    "Wrote           {} byte{plural}: {}",
                    value.len(),
                    hex(value)
                )?;
                if let Some(error) = cleanup_error {
                    writeln!(out, "\nDisconnect error: {}", error.message)?;
                }
                let note = match mode {
                    WriteMode::WithResponse => {
                        "acknowledged at the GATT level; read back or watch to confirm the effect"
                    }
                    WriteMode::WithoutResponse => {
                        "sent without response; the device does not acknowledge delivery"
                    }
                };
                writeln!(status, "Note: {note}")
            }
            Outcome::Gestures {
                device,
                report,
                cleanup_error,
            } => {
                writeln!(out, "Device   {}", device.id.0)?;
                gestures_text(out, &report.bindings)?;
                if let Some(error) = cleanup_error {
                    writeln!(out, "\nDisconnect error: {}", error.message)?;
                }
                Ok(())
            }
            Outcome::Anc {
                device,
                report,
                cleanup_error,
            } => {
                writeln!(out, "Device   {}", device.label())?;
                let note = match (report.requested, &report.previous, report.changed) {
                    (Some(_), Some(previous), true) => format!(" (was {})", previous.describe()),
                    (Some(_), _, false) => " (already set; not changed)".to_owned(),
                    _ => String::new(),
                };
                writeln!(out, "Noise    {}{note}", report.mode.describe())?;
                if let Some(error) = cleanup_error {
                    writeln!(out, "\nDisconnect error: {}", error.message)?;
                }
                Ok(())
            }
            Outcome::Battery {
                device,
                report,
                cleanup_error,
            } => {
                let source = match report.protocol {
                    crate::battery::Protocol::Opo => "OPO protocol (OnePlus/OPPO)",
                    crate::battery::Protocol::BatteryService => "Battery Service (180f)",
                    crate::battery::Protocol::HeadsetBattery => "macOS headset battery",
                    crate::battery::Protocol::Sony => "Sony protocol (RFCOMM)",
                };
                writeln!(out, "Device   {}", device.label())?;
                writeln!(out, "Source   {source}")?;
                for component in &report.components {
                    let label = match (component.name, component.id) {
                        (Some(name), _) => {
                            let mut chars = name.chars();
                            chars
                                .next()
                                .map(|c| c.to_uppercase().chain(chars).collect())
                                .unwrap_or_default()
                        }
                        (None, Some(id)) => format!("Part {id}"),
                        (None, None) => "Battery".to_owned(),
                    };
                    if !component.known {
                        let reason = if component.name == Some("case") {
                            " (no bud in the case)"
                        } else {
                            ""
                        };
                        writeln!(out, "{label:<8} unknown{reason}")?;
                        continue;
                    }
                    let charging = if component.charging == Some(true) {
                        " (charging)"
                    } else {
                        ""
                    };
                    writeln!(out, "{label:<8} {}%{charging}", component.percent)?;
                }
                if let Some(error) = cleanup_error {
                    writeln!(out, "\nDisconnect error: {}", error.message)?;
                }
                Ok(())
            }
        };
    }
    let value = match outcome {
        Outcome::Diagnose(report) => return writeln!(out, "{}", report.json()),
        Outcome::Devices { groups } => {
            json!({ "schema_version": SCHEMA_VERSION, "backend": backend, "groups": groups })
        }
        Outcome::Scan { devices } => {
            json!({ "schema_version": SCHEMA_VERSION, "backend": backend, "devices": devices })
        }
        Outcome::Paired { devices } => {
            json!({ "schema_version": SCHEMA_VERSION, "backend": "iobluetooth", "devices": devices })
        }
        Outcome::Inspect { device, report } => json!({
            "schema_version": SCHEMA_VERSION,
            "backend": backend,
            "device": device,
            "complete": report.complete(),
            "services": report.services,
            "inspection_error": report.inspection_error,
            "cleanup_error": report.cleanup_error,
        }),
        Outcome::Read {
            device,
            target,
            properties,
            value,
            cleanup_error,
        } => json!({
            "schema_version": SCHEMA_VERSION,
            "backend": backend,
            "device": device,
            "complete": cleanup_error.is_none(),
            "service": target.service,
            "characteristic": target.characteristic,
            "properties": properties,
            "value": value,
            "cleanup_error": cleanup_error,
        }),
        Outcome::Gestures {
            device,
            report,
            cleanup_error,
        } => json!({
            "schema_version": SCHEMA_VERSION,
            "backend": backend,
            "device": device,
            "complete": cleanup_error.is_none(),
            "protocol": "opo",
            "bindings": report
                .bindings
                .iter()
                .map(|b| {
                    json!({
                        "side": b.side,
                        "side_name": b.side_name(),
                        "context": b.context,
                        "context_name": b.context_name(),
                        "gesture": b.gesture,
                        "gesture_name": b.gesture_name(),
                        "action": b.action,
                        "action_name": b.action_name(),
                    })
                })
                .collect::<Vec<_>>(),
            "raw": report.raw,
            "cleanup_error": cleanup_error,
        }),
        Outcome::Anc {
            device,
            report,
            cleanup_error,
        } => {
            // `reported` is OPO's single mode byte; `raw` holds the reported bytes of any
            // protocol (Sony: the noise-control type and its values).
            let is_opo = report.protocol == crate::battery::Protocol::Opo;
            let byte = |r: &crate::anc::Reported| {
                if is_opo { r.raw.first().copied() } else { None }
            };
            let reported = |r: &crate::anc::Reported| json!({ "mode": r.mode.map(|m| m.name()), "reported": byte(r), "raw": r.raw });
            json!({
                "schema_version": SCHEMA_VERSION,
                "backend": backend,
                "device": device,
                "complete": cleanup_error.is_none(),
                "protocol": report.protocol.code(),
                "requested": report.requested.map(|m| m.name()),
                "previous": report.previous.as_ref().map(reported),
                "mode": report.mode.mode.map(|m| m.name()),
                "reported": byte(&report.mode),
                "raw": report.mode.raw,
                "changed": report.changed,
                "cleanup_error": cleanup_error,
            })
        }
        Outcome::Battery {
            device,
            report,
            cleanup_error,
        } => json!({
            "schema_version": SCHEMA_VERSION,
            "backend": backend,
            "device": device,
            "complete": cleanup_error.is_none(),
            "protocol": report.protocol.code(),
            "components": report
                .components
                .iter()
                .map(|c| {
                    json!({
                        "id": c.id,
                        "name": c.name,
                        "percent": c.percent,
                        "charging": c.charging,
                        "known": c.known,
                    })
                })
                .collect::<Vec<_>>(),
            "raw": report.raw,
            "cleanup_error": cleanup_error,
        }),
        Outcome::Write {
            device,
            target,
            mode,
            value,
            cleanup_error,
        } => json!({
            "schema_version": SCHEMA_VERSION,
            "backend": backend,
            "device": device,
            "complete": cleanup_error.is_none(),
            "service": target.service,
            "characteristic": target.characteristic,
            "mode": mode_name(*mode).replace('-', "_"),
            "acknowledged": *mode == WriteMode::WithResponse,
            "value": value,
            "cleanup_error": cleanup_error,
        }),
    };
    write_json(out, &value)
}

/// Readable failure lines for stderr.
pub fn failure_text(status: &mut impl Write, failure: &Failure) -> io::Result<()> {
    writeln!(status, "bluevia: {}", failure.error)?;
    if let Some(cleanup) = &failure.cleanup_error {
        writeln!(status, "bluevia: disconnect also failed: {cleanup}")?;
    }
    Ok(())
}

/// Machine-readable failure. The readable message is written to stderr separately.
pub fn failure(out: &mut impl Write, backend: &str, failure: &Failure) -> io::Result<()> {
    write_json(
        out,
        &json!({
            "schema_version": SCHEMA_VERSION,
            "backend": backend,
            "error": ErrorReport::from(&failure.error),
            "cleanup_error": failure.cleanup_error.as_ref().map(ErrorReport::from),
        }),
    )
}

pub fn usage_failure(out: &mut impl Write, format: Format, error: &UsageError) -> io::Result<()> {
    let error = json!({ "code": "usage", "message": error.message });
    match format {
        Format::Ndjson => write_line(
            out,
            &json!({
                "type": "end",
                "schema_version": SCHEMA_VERSION,
                "backend": null,
                "reason": "failed",
                "notifications": 0,
                "error": error,
                "cleanup_error": null,
            }),
        ),
        _ => write_json(
            out,
            &json!({ "schema_version": SCHEMA_VERSION, "backend": null, "error": error }),
        ),
    }
}

pub fn watch_event(
    out: &mut impl Write,
    status: &mut impl Write,
    format: Format,
    backend: &str,
    event: &WatchEvent<'_>,
) -> io::Result<()> {
    match (format, event) {
        (
            Format::Ndjson,
            WatchEvent::Start {
                device,
                target,
                properties,
            },
        ) => write_line(
            out,
            &json!({
                "type": "start",
                "schema_version": SCHEMA_VERSION,
                "backend": backend,
                "device": device,
                "service": target.service,
                "characteristic": target.characteristic,
                "properties": properties,
            }),
        ),
        (
            Format::Ndjson,
            WatchEvent::Notification {
                timestamp,
                elapsed,
                value,
            },
        ) => write_line(
            out,
            &json!({
                "type": "notification",
                "timestamp": rfc3339(*timestamp),
                "elapsed_ms": elapsed.as_millis() as u64,
                "value": value,
            }),
        ),
        (_, WatchEvent::Start { device, target, .. }) => writeln!(
            status,
            "Watching {} on {}; press Ctrl-C to stop",
            target_text(*target),
            device.id.0
        ),
        (
            _,
            WatchEvent::Notification {
                timestamp,
                elapsed,
                value,
            },
        ) => {
            writeln!(
                out,
                "{}  +{:.3}s  {}",
                rfc3339(*timestamp),
                elapsed.as_secs_f64(),
                hex(value)
            )?;
            out.flush()
        }
    }
}

pub fn watch_end(
    out: &mut impl Write,
    status: &mut impl Write,
    format: Format,
    backend: &str,
    summary: &WatchSummary,
) -> io::Result<()> {
    if let Some(error) = &summary.error {
        writeln!(status, "bluevia: {error}")?;
    }
    if let Some(error) = &summary.output_error {
        writeln!(status, "bluevia: writing output failed: {error}")?;
    }
    if let Some(error) = &summary.cleanup_error {
        writeln!(status, "bluevia: disconnect failed: {error}")?;
    }
    let plural = if summary.notifications == 1 { "" } else { "s" };
    writeln!(
        status,
        "Stopped ({}) after {} notification{plural}",
        summary.reason.code(),
        summary.notifications
    )?;
    if format != Format::Ndjson || summary.output_error.is_some() {
        return Ok(());
    }
    write_line(
        out,
        &json!({
            "type": "end",
            "schema_version": SCHEMA_VERSION,
            "backend": backend,
            "reason": summary.reason.code(),
            "notifications": summary.notifications,
            "error": summary.error.as_ref().map(ErrorReport::from),
            "cleanup_error": summary.cleanup_error.as_ref().map(ErrorReport::from),
        }),
    )
}

fn connection_code(connection: &bluevia_device::state::Connection) -> &'static str {
    use bluevia_device::state::Connection;
    match connection {
        Connection::Opening => "opening",
        Connection::Open => "open",
        Connection::Closed { .. } => "closed",
    }
}

fn origin_code(origin: bluevia_device::Origin) -> &'static str {
    match origin {
        bluevia_device::Origin::Reply => "reply",
        bluevia_device::Origin::Report => "report",
    }
}

/// One line per state: connection, driver, battery parts and noise mode, each value with
/// its origin.
fn state_text(state: &bluevia_device::DeviceState) -> String {
    use bluevia_device::state::Connection;
    let mut parts = vec![connection_code(&state.connection).to_owned()];
    if let Connection::Closed {
        reason: Some(reason),
    } = &state.connection
    {
        parts[0] = format!("closed ({reason})");
    }
    if let Some(driver) = state.driver {
        let mut driver = driver.to_owned();
        if let Some(model) = &state.capabilities.model {
            driver.push_str(&format!(" {model}"));
        }
        parts.push(driver);
    }
    if let Some(battery) = &state.battery {
        let levels: Vec<String> = battery
            .value
            .components
            .iter()
            .map(|c| {
                let charging = if c.charging == Some(true) { "+" } else { "" };
                let level = if c.known {
                    format!("{}%{charging}", c.percent)
                } else {
                    match state.last_known(c.id, c.name) {
                        Some(known) => format!("{}% (earlier)", known.percent),
                        None => "?".to_owned(),
                    }
                };
                match (c.name, c.id) {
                    (Some(name), _) => format!("{name} {level}"),
                    (None, Some(id)) => format!("part {id} {level}"),
                    (None, None) => level,
                }
            })
            .collect();
        parts.push(format!(
            "battery {} [{}]",
            levels.join(" "),
            origin_code(battery.origin)
        ));
    }
    if let Some(noise) = &state.noise {
        parts.push(format!(
            "noise {} [{}]",
            noise.value.describe(),
            origin_code(noise.origin)
        ));
    }
    parts.join("  ")
}

fn state_json(state: &bluevia_device::DeviceState) -> serde_json::Value {
    use bluevia_device::state::Connection;
    let reason = match &state.connection {
        Connection::Closed { reason } => reason.clone(),
        _ => None,
    };
    json!({
        "connection": connection_code(&state.connection),
        "reason": reason,
        "driver": state.driver,
        "capabilities": {
            "features": state.capabilities.features.iter().map(|f| f.code()).collect::<Vec<_>>(),
            "model": state.capabilities.model,
            "firmware": state.capabilities.firmware,
        },
        "battery": state.battery.as_ref().map(|b| json!({
            "protocol": b.value.protocol.code(),
            "components": b.value.components.iter().map(|c| json!({
                "id": c.id,
                "name": c.name,
                "percent": c.percent,
                "charging": c.charging,
                "known": c.known,
                "last_known": (!c.known).then(|| state.last_known(c.id, c.name)).flatten().map(|k| json!({
                    "percent": k.percent,
                    "at_ms": k.at.as_millis() as u64,
                })),
            })).collect::<Vec<_>>(),
            "origin": origin_code(b.origin),
            "at_ms": b.at.as_millis() as u64,
        })),
        "noise": state.noise.as_ref().map(|n| json!({
            "mode": n.value.mode.map(|m| m.name()),
            "description": n.value.describe(),
            "raw": n.value.raw,
            "origin": origin_code(n.origin),
            "at_ms": n.at.as_millis() as u64,
        })),
    })
}

pub fn monitor_event(
    out: &mut impl Write,
    status: &mut impl Write,
    format: Format,
    backend: &str,
    event: &MonitorEvent<'_>,
) -> io::Result<()> {
    match (format, event) {
        (Format::Ndjson, MonitorEvent::Start { device }) => write_line(
            out,
            &json!({
                "type": "start",
                "schema_version": SCHEMA_VERSION,
                "backend": backend,
                "device": device,
            }),
        ),
        (Format::Ndjson, MonitorEvent::State { elapsed, state }) => {
            let mut value = state_json(state);
            value["type"] = json!("state");
            value["elapsed_ms"] = json!(elapsed.as_millis() as u64);
            write_line(out, &value)
        }
        (Format::Ndjson, MonitorEvent::Note { elapsed, message }) => write_line(
            out,
            &json!({
                "type": "note",
                "elapsed_ms": elapsed.as_millis() as u64,
                "message": message,
            }),
        ),
        (_, MonitorEvent::Start { device }) => {
            writeln!(status, "Monitoring {device}; press Ctrl-C to stop")
        }
        (_, MonitorEvent::State { elapsed, state }) => {
            writeln!(out, "+{:.3}s  {}", elapsed.as_secs_f64(), state_text(state))?;
            out.flush()
        }
        (_, MonitorEvent::Note { elapsed, message }) => {
            writeln!(status, "+{:.3}s  note: {message}", elapsed.as_secs_f64())
        }
    }
}

pub fn monitor_end(
    out: &mut impl Write,
    status: &mut impl Write,
    format: Format,
    backend: &str,
    summary: &MonitorSummary,
) -> io::Result<()> {
    if let Some(error) = &summary.error {
        writeln!(status, "bluevia: {error}")?;
    }
    if let Some(error) = &summary.output_error {
        writeln!(status, "bluevia: writing output failed: {error}")?;
    }
    if let Some(error) = &summary.cleanup_error {
        writeln!(status, "bluevia: closing failed: {error}")?;
    }
    writeln!(status, "Stopped ({})", summary.reason.code())?;
    if format != Format::Ndjson || summary.output_error.is_some() {
        return Ok(());
    }
    write_line(
        out,
        &json!({
            "type": "end",
            "schema_version": SCHEMA_VERSION,
            "backend": backend,
            "reason": summary.reason.code(),
            "error": summary.error.as_ref().map(ErrorReport::from),
            "cleanup_error": summary.cleanup_error,
        }),
    )
}

pub fn exchange_event(
    out: &mut impl Write,
    status: &mut impl Write,
    format: Format,
    backend: &str,
    event: &ExchangeEvent<'_>,
) -> io::Result<()> {
    let ndjson = format == Format::Ndjson;
    match event {
        ExchangeEvent::Start {
            device,
            subscriptions,
        } => {
            if ndjson {
                let subscriptions: Vec<_> = subscriptions
                    .iter()
                    .map(|(target, properties)| {
                        json!({
                            "service": target.service,
                            "characteristic": target.characteristic,
                            "properties": properties,
                        })
                    })
                    .collect();
                return write_line(
                    out,
                    &json!({
                        "type": "start",
                        "kind": "exchange",
                        "schema_version": SCHEMA_VERSION,
                        "backend": backend,
                        "device": device,
                        "subscriptions": subscriptions,
                    }),
                );
            }
            let names: Vec<_> = subscriptions.iter().map(|(t, _)| target_text(*t)).collect();
            writeln!(
                status,
                "Exchange with {}; subscribed to {}; press Ctrl-C to stop",
                device.id.0,
                if names.is_empty() {
                    "nothing".to_owned()
                } else {
                    names.join(", ")
                }
            )
        }
        ExchangeEvent::Write {
            timestamp,
            elapsed,
            target,
            mode,
            value,
        } => {
            if ndjson {
                return write_line(
                    out,
                    &json!({
                        "type": "write",
                        "timestamp": rfc3339(*timestamp),
                        "elapsed_ms": elapsed.as_millis() as u64,
                        "service": target.service,
                        "characteristic": target.characteristic,
                        "mode": mode_name(*mode).replace('-', "_"),
                        "value": value,
                    }),
                );
            }
            writeln!(
                out,
                "{}  +{:.3}s  > {}  {}",
                rfc3339(*timestamp),
                elapsed.as_secs_f64(),
                target_text(*target),
                hex(value)
            )?;
            out.flush()
        }
        ExchangeEvent::Notification {
            timestamp,
            elapsed,
            target,
            value,
        } => {
            if ndjson {
                return write_line(
                    out,
                    &json!({
                        "type": "notification",
                        "timestamp": rfc3339(*timestamp),
                        "elapsed_ms": elapsed.as_millis() as u64,
                        "service": target.service,
                        "characteristic": target.characteristic,
                        "value": value,
                    }),
                );
            }
            writeln!(
                out,
                "{}  +{:.3}s  < {}  {}",
                rfc3339(*timestamp),
                elapsed.as_secs_f64(),
                target_text(*target),
                hex(value)
            )?;
            out.flush()
        }
    }
}

pub fn exchange_end(
    out: &mut impl Write,
    status: &mut impl Write,
    format: Format,
    backend: &str,
    summary: &ExchangeSummary,
) -> io::Result<()> {
    if let Some(error) = &summary.error {
        writeln!(status, "bluevia: {error}")?;
    }
    if let Some(error) = &summary.output_error {
        writeln!(status, "bluevia: writing output failed: {error}")?;
    }
    if let Some(error) = &summary.cleanup_error {
        writeln!(status, "bluevia: disconnect failed: {error}")?;
    }
    writeln!(
        status,
        "Stopped ({}) after {} write(s) and {} notification(s)",
        summary.reason.code(),
        summary.writes,
        summary.notifications
    )?;
    if format != Format::Ndjson || summary.output_error.is_some() {
        return Ok(());
    }
    write_line(
        out,
        &json!({
            "type": "end",
            "kind": "exchange",
            "schema_version": SCHEMA_VERSION,
            "backend": backend,
            "reason": summary.reason.code(),
            "writes": summary.writes,
            "notifications": summary.notifications,
            "error": summary.error.as_ref().map(ErrorReport::from),
            "cleanup_error": summary.cleanup_error.as_ref().map(ErrorReport::from),
        }),
    )
}

/// Gesture table: one block per context, one row per gesture, a column per side.
fn gestures_text(
    out: &mut impl Write,
    bindings: &[bluevia_device::feature::GestureBinding],
) -> io::Result<()> {
    use std::fmt::Write as _;
    let sorted_unique = |values: Vec<u8>| {
        let mut values = values;
        values.sort_unstable();
        values.dedup();
        values
    };
    let sides = sorted_unique(bindings.iter().map(|b| b.side).collect());
    for context in sorted_unique(bindings.iter().map(|b| b.context).collect()) {
        let in_context: Vec<_> = bindings.iter().filter(|b| b.context == context).collect();
        let context_name = in_context[0]
            .context_name()
            .map_or_else(|| format!("context {context:#04x}"), str::to_owned);
        writeln!(out, "\n{}", capitalize(&context_name))?;
        let mut header = format!("  {:<24}", "Gesture");
        for side in &sides {
            let name = in_context
                .iter()
                .find(|b| b.side == *side)
                .and_then(|b| b.side_name())
                .map_or_else(|| format!("side {side:#04x}"), capitalize);
            let _ = write!(header, "{name:<34}");
        }
        writeln!(out, "{}", header.trim_end())?;
        for gesture in sorted_unique(in_context.iter().map(|b| b.gesture).collect()) {
            let label = in_context
                .iter()
                .find(|b| b.gesture == gesture)
                .and_then(|b| b.gesture_name())
                .map_or_else(|| format!("gesture {gesture:#04x}"), str::to_owned);
            let mut row = format!("  {label:<24}");
            for side in &sides {
                let action = in_context
                    .iter()
                    .find(|b| b.gesture == gesture && b.side == *side)
                    .map_or_else(
                        || "-".to_owned(),
                        |b| {
                            b.action_name()
                                .map_or_else(|| format!("action {:#04x}", b.action), str::to_owned)
                        },
                    );
                let _ = write!(row, "{action:<34}");
            }
            writeln!(out, "{}", row.trim_end())?;
        }
    }
    Ok(())
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn write_json(out: &mut impl Write, value: &serde_json::Value) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, value)?;
    writeln!(out)
}

/// One compact JSON value per line, flushed so consumers see events as they happen.
fn write_line(out: &mut impl Write, value: &serde_json::Value) -> io::Result<()> {
    serde_json::to_writer(&mut *out, value)?;
    writeln!(out)?;
    out.flush()
}

fn target_text(target: Target) -> String {
    format!(
        "{}/{}",
        short_uuid(target.service),
        short_uuid(target.characteristic)
    )
}

/// RFC 3339 UTC with millisecond precision, e.g. `2026-11-29T08:15:30.125Z`.
pub fn rfc3339(time: SystemTime) -> String {
    let since_epoch = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = since_epoch.as_secs();
    let (hour, minute, second) = (seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = (seconds / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{:03}Z",
        since_epoch.subsec_millis()
    )
}

fn scan_text(
    out: &mut impl Write,
    status: &mut impl Write,
    backend: &str,
    devices: &[Advertisement],
) -> io::Result<()> {
    if !devices.is_empty() {
        let width = devices
            .iter()
            .map(|d| d.id.0.len())
            .max()
            .unwrap_or(0)
            .max("ID".len());
        writeln!(out, "{:<width$}  {:>4}  {:<4}  NAME", "ID", "RSSI", "CONN")?;
        for device in devices {
            let rssi = device.rssi.map_or("-".into(), |rssi| rssi.to_string());
            let connectable = match (device.system_connected, device.connectable) {
                (true, _) => "held",
                (false, true) => "yes",
                (false, false) => "no",
            };
            write!(
                out,
                "{:<width$}  {rssi:>4}  {connectable:<4}  {}",
                device.id.0,
                device.name.as_deref().unwrap_or("-"),
            )?;
            if !device.services.is_empty() {
                let services: Vec<_> = device.services.iter().map(|u| short_uuid(*u)).collect();
                write!(out, "  [services: {}]", services.join(", "))?;
            }
            writeln!(out)?;
        }
    }
    let plural = if devices.len() == 1 { "" } else { "s" };
    writeln!(
        status,
        "{} device{plural} found (backend: {backend})",
        devices.len()
    )
}

fn inspect_text(
    out: &mut impl Write,
    backend: &str,
    device: &Advertisement,
    report: &InspectionReport,
) -> io::Result<()> {
    writeln!(out, "Device   {}", device.id.0)?;
    writeln!(out, "Name     {}", device.name.as_deref().unwrap_or("-"))?;
    writeln!(out, "Backend  {backend}")?;
    for service in &report.services {
        writeln!(out, "\nService {}", short_uuid(service.uuid))?;
        if service.characteristics.is_empty() {
            writeln!(out, "  (no characteristics)")?;
        }
        for characteristic in &service.characteristics {
            characteristic_text(out, characteristic)?;
        }
    }
    if let Some(error) = &report.inspection_error {
        writeln!(out, "\nInspection error: {}", error.message)?;
    }
    if let Some(error) = &report.cleanup_error {
        writeln!(out, "\nDisconnect error: {}", error.message)?;
    }
    Ok(())
}

fn characteristic_text(out: &mut impl Write, c: &CharacteristicReport) -> io::Result<()> {
    write!(
        out,
        "  {}  [{}]",
        short_uuid(c.uuid),
        properties_text(c.properties)
    )?;
    match (&c.read_status, &c.value, &c.error) {
        (ReadStatus::Success, Some(value), _) => write!(out, "  value: {}", hex(value))?,
        (ReadStatus::Failed, _, Some(error)) => write!(out, "  read failed: {}", error.message)?,
        (ReadStatus::NotAttempted, _, _) => write!(out, "  not read")?,
        _ => (),
    }
    writeln!(out)
}

pub fn properties_text(properties: Properties) -> String {
    let names = [
        (properties.read, "read"),
        (properties.write, "write"),
        (properties.write_without_response, "write-without-response"),
        (properties.notify, "notify"),
        (properties.indicate, "indicate"),
    ];
    let set: Vec<_> = names
        .iter()
        .filter(|(set, _)| *set)
        .map(|(_, name)| *name)
        .collect();
    if set.is_empty() {
        "none".into()
    } else {
        set.join(", ")
    }
}

pub fn hex(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "(empty)".into();
    }
    let parts: Vec<_> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    parts.join(" ")
}

/// Shortens UUIDs built on the Bluetooth Base UUID to their 16- or 32-bit form.
pub fn short_uuid(uuid: Uuid) -> String {
    let value = uuid.as_u128();
    if value & ((1 << 96) - 1) != BLUETOOTH_BASE {
        return uuid.to_string();
    }
    let short = (value >> 96) as u32;
    if short <= 0xffff {
        format!("{short:04x}")
    } else {
        format!("{short:08x}")
    }
}
