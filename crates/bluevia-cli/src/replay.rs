//! Offline replay: turns saved bluevia output into mock devices. Nothing is sent anywhere.
//!
//! Accepted inputs, all `schema_version` 3:
//! - `inspect --format json` reports: device, GATT inventory and any read values;
//! - `read --format json` results: one characteristic value;
//! - `watch --format ndjson` captures: notifications with their recorded timing.
//!
//! Files are combined per device ID regardless of order: inventories first, then read
//! values, then notification captures. Characteristics a capture mentions but no
//! inventory lists are added.

use crate::render::{SCHEMA_VERSION, short_uuid};
use bluevia_core::*;
use bluevia_mock::{MockAdapter, MockCharacteristic, MockDevice, MockService, NotificationSource};
use futures_util::{StreamExt, stream};
use serde::Deserialize;
use serde_json::Value;
use std::{path::PathBuf, sync::Arc, time::Duration};

pub fn load(paths: &[PathBuf]) -> Result<MockAdapter> {
    let mut parsed = Recording::default();
    for path in paths {
        let text = std::fs::read_to_string(path).map_err(|error| {
            Error::new(
                ErrorKind::InvalidInput,
                format!("cannot read replay file {}", path.display()),
            )
            .with_source(error)
        })?;
        parse_into(&mut parsed, &text).map_err(|error| {
            Error::new(
                error.kind,
                format!("replay file {}: {}", path.display(), error.context),
            )
        })?;
    }
    Ok(MockAdapter::new(parsed.into_devices()?))
}

/// Everything parsed from all files, before it is merged into devices.
#[derive(Default)]
pub struct Recording {
    inventories: Vec<Inventory>,
    values: Vec<RecordedValue>,
    captures: Vec<Capture>,
}

#[derive(Deserialize)]
struct Inventory {
    device: Advertisement,
    services: Vec<RecordedService>,
}

#[derive(Deserialize)]
struct RecordedService {
    uuid: Uuid,
    characteristics: Vec<RecordedCharacteristic>,
}

#[derive(Deserialize)]
struct RecordedCharacteristic {
    uuid: Uuid,
    properties: Properties,
    value: Option<Vec<u8>>,
}

#[derive(Deserialize)]
struct RecordedValue {
    device: Advertisement,
    service: Uuid,
    characteristic: Uuid,
    properties: Properties,
    value: Vec<u8>,
}

#[derive(Deserialize)]
struct CaptureStart {
    device: Advertisement,
    service: Uuid,
    characteristic: Uuid,
    properties: Properties,
}

#[derive(Deserialize)]
struct CaptureNotification {
    elapsed_ms: u64,
    value: Vec<u8>,
}

#[derive(Deserialize)]
struct CaptureEnd {
    reason: String,
    error: Option<RecordedError>,
}

#[derive(Deserialize)]
struct RecordedError {
    code: String,
    message: String,
}

struct Capture {
    start: CaptureStart,
    notifications: Vec<(Duration, Vec<u8>)>,
    tail: Tail,
}

/// What the replayed stream does after its last notification.
#[derive(Clone, Debug, PartialEq)]
pub enum Tail {
    /// The device ended the stream.
    End,
    /// The stream failed with this error.
    Fail(ErrorKind, String),
    /// Recording stopped locally (Ctrl-C, --duration, cut-off file): stay open.
    Open,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

fn check_schema(value: &Value) -> Result<()> {
    match value.get("schema_version").and_then(Value::as_u64) {
        Some(version) if version == u64::from(SCHEMA_VERSION) => Ok(()),
        Some(version) => Err(invalid(format!(
            "unsupported schema_version {version}; expected {SCHEMA_VERSION}"
        ))),
        None => Err(invalid("missing schema_version")),
    }
}

fn decode<T: serde::de::DeserializeOwned>(value: Value, what: &str) -> Result<T> {
    serde_json::from_value(value).map_err(|error| invalid(format!("invalid {what}: {error}")))
}

/// Parses one file's text: a single JSON report, or NDJSON watch events.
pub fn parse_into(recording: &mut Recording, text: &str) -> Result<()> {
    match serde_json::from_str::<Value>(text) {
        Ok(value) if value.get("type").is_none() => parse_report(recording, value),
        _ => parse_events(recording, text),
    }
}

fn parse_report(recording: &mut Recording, value: Value) -> Result<()> {
    check_schema(&value)?;
    if value.get("devices").is_some() {
        return Err(invalid(
            "scan output has no GATT data; replay inspect --format json output instead",
        ));
    }
    if value.get("device").is_none() {
        let message = if value.get("error").is_some_and(|e| !e.is_null()) {
            "this is a failure report and contains no device data"
        } else {
            "expected inspect or read JSON output"
        };
        return Err(invalid(message));
    }
    if value.get("mode").is_some() {
        return Err(invalid(
            "write results record what was sent, not device state, and cannot be replayed",
        ));
    }
    if value.get("services").is_some() {
        recording.inventories.push(decode(value, "inspect report")?);
    } else if value.get("characteristic").is_some() {
        recording.values.push(decode(value, "read result")?);
    } else {
        return Err(invalid("expected inspect or read JSON output"));
    }
    Ok(())
}

fn parse_events(recording: &mut Recording, text: &str) -> Result<()> {
    let mut current: Option<Capture> = None;
    for (index, line) in text.lines().enumerate() {
        let line_number = index + 1;
        let at_line = |error: Error| invalid(format!("line {line_number}: {}", error.context));
        if line.trim().is_empty() {
            continue;
        }
        let event: Value = serde_json::from_str(line)
            .map_err(|error| invalid(format!("line {line_number}: not JSON: {error}")))?;
        match event.get("type").and_then(Value::as_str) {
            Some("start") => {
                check_schema(&event).map_err(at_line)?;
                if event.get("kind").and_then(Value::as_str) == Some("exchange") {
                    return Err(invalid(format!(
                        "line {line_number}: exchange captures cannot be replayed yet"
                    )));
                }
                if let Some(open) = current.take() {
                    recording.captures.push(open);
                }
                current = Some(Capture {
                    start: decode(event, "start event").map_err(at_line)?,
                    notifications: Vec::new(),
                    tail: Tail::Open,
                });
            }
            Some("notification") => {
                let capture = current.as_mut().ok_or_else(|| {
                    invalid(format!(
                        "line {line_number}: notification before a start event"
                    ))
                })?;
                let notification: CaptureNotification =
                    decode(event, "notification event").map_err(at_line)?;
                capture.notifications.push((
                    Duration::from_millis(notification.elapsed_ms),
                    notification.value,
                ));
            }
            Some("end") => {
                let end: CaptureEnd = decode(event, "end event").map_err(at_line)?;
                // An end without a start is a failure before subscribing: no data to replay.
                if let Some(mut capture) = current.take() {
                    capture.tail = tail_for(end);
                    recording.captures.push(capture);
                }
            }
            Some(other) => {
                return Err(invalid(format!(
                    "line {line_number}: unknown event type {other}"
                )));
            }
            None => {
                return Err(invalid(format!(
                    "line {line_number}: expected watch --format ndjson events"
                )));
            }
        }
    }
    if let Some(open) = current {
        recording.captures.push(open);
    }
    Ok(())
}

fn tail_for(end: CaptureEnd) -> Tail {
    match (end.reason.as_str(), end.error) {
        ("stream_ended", _) => Tail::End,
        ("failed", Some(error)) => Tail::Fail(
            ErrorKind::from_code(&error.code).unwrap_or(ErrorKind::Backend),
            error.message,
        ),
        // Interrupted, duration, or a local output failure: the device kept the stream open.
        _ => Tail::Open,
    }
}

impl Recording {
    pub fn into_devices(self) -> Result<Vec<MockDevice>> {
        let mut devices: Vec<MockDevice> = Vec::new();
        for inventory in self.inventories {
            let id = inventory.device.id.clone();
            let device = device_entry(&mut devices, inventory.device);
            if !device.services.is_empty() {
                return Err(invalid(format!(
                    "more than one inspect report for device {}",
                    id.0
                )));
            }
            device.services = inventory
                .services
                .into_iter()
                .map(|service| MockService {
                    uuid: service.uuid,
                    characteristics: service
                        .characteristics
                        .into_iter()
                        .map(|c| match c.value {
                            Some(value) => MockCharacteristic::new(c.uuid, c.properties, value),
                            None => MockCharacteristic::unread(c.uuid, c.properties),
                        })
                        .collect(),
                })
                .collect();
        }
        for recorded in self.values {
            let device = device_entry(&mut devices, recorded.device);
            slot(
                device,
                recorded.service,
                recorded.characteristic,
                recorded.properties,
            )?
            .set_value(recorded.value);
        }
        for capture in self.captures {
            let start = capture.start;
            let device = device_entry(&mut devices, start.device);
            let characteristic = slot(
                device,
                start.service,
                start.characteristic,
                start.properties,
            )?;
            if characteristic.notification_source.is_some() {
                return Err(invalid(format!(
                    "more than one watch capture for characteristic {}",
                    short_uuid(start.characteristic)
                )));
            }
            characteristic.notification_source = Some(paced(capture.notifications, capture.tail));
        }
        if devices.is_empty() {
            return Err(invalid("no devices recorded"));
        }
        Ok(devices)
    }
}

fn device_entry(devices: &mut Vec<MockDevice>, advertisement: Advertisement) -> &mut MockDevice {
    let index = match devices
        .iter()
        .position(|d| d.advertisement.id == advertisement.id)
    {
        Some(index) => index,
        None => {
            devices.push(MockDevice {
                advertisement,
                services: Vec::new(),
            });
            devices.len() - 1
        }
    };
    &mut devices[index]
}

/// The unique characteristic for this pair, added (with `properties`) if not yet known.
fn slot(
    device: &mut MockDevice,
    service: Uuid,
    characteristic: Uuid,
    properties: Properties,
) -> Result<&mut MockCharacteristic> {
    let names = || format!("{}/{}", short_uuid(service), short_uuid(characteristic));
    let found: Vec<(usize, usize)> = device
        .services
        .iter()
        .enumerate()
        .filter(|(_, s)| s.uuid == service)
        .flat_map(|(si, s)| {
            s.characteristics
                .iter()
                .enumerate()
                .filter(|(_, c)| c.uuid == characteristic)
                .map(move |(ci, _)| (si, ci))
        })
        .collect();
    let (si, ci) = match found.as_slice() {
        [single] => *single,
        [] => {
            let instances: Vec<usize> = device
                .services
                .iter()
                .enumerate()
                .filter(|(_, s)| s.uuid == service)
                .map(|(i, _)| i)
                .collect();
            let si = match instances.as_slice() {
                [] => {
                    device.services.push(MockService {
                        uuid: service,
                        characteristics: Vec::new(),
                    });
                    device.services.len() - 1
                }
                [single] => *single,
                _ => {
                    return Err(Error::new(
                        ErrorKind::Ambiguous,
                        format!("cannot place {}: the service is repeated", names()),
                    ));
                }
            };
            let characteristics = &mut device.services[si].characteristics;
            characteristics.push(MockCharacteristic::unread(characteristic, properties));
            (si, characteristics.len() - 1)
        }
        _ => {
            return Err(Error::new(
                ErrorKind::Ambiguous,
                format!("{} matches more than one recorded characteristic", names()),
            ));
        }
    };
    Ok(&mut device.services[si].characteristics[ci])
}

/// Replays each value at its recorded offset from the moment of subscribing.
pub fn paced(notifications: Vec<(Duration, Vec<u8>)>, tail: Tail) -> NotificationSource {
    Arc::new(move || {
        let start = tokio::time::Instant::now();
        let values = stream::iter(notifications.clone()).then(move |(at, value)| async move {
            tokio::time::sleep_until(start + at).await;
            Ok(value)
        });
        let tail = match tail.clone() {
            Tail::End => stream::empty().boxed(),
            Tail::Fail(kind, message) => stream::once(async move {
                Err(Error::new(
                    kind,
                    format!("replayed from capture: {message}"),
                ))
            })
            .boxed(),
            Tail::Open => stream::pending().boxed(),
        };
        values.chain(tail).boxed()
    })
}
