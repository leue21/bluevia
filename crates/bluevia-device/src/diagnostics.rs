//! Public diagnostics are constructed from an allowlist, never a redacted discovery dump.
use crate::identity::{Endpoint, Transport};
use bluevia_core::Uuid;
use serde::Serialize;
use serde_json::Value;
use std::sync::OnceLock;

#[derive(Debug, Serialize)]
pub struct Diagnostic {
    pub manufacturer: Option<&'static str>,
    pub model: Option<&'static str>,
    pub transport: Transport,
    pub connected: bool,
    pub driver: Option<&'static str>,
    pub gatt: Option<GattSummary>,
    pub services: Vec<&'static str>,
    /// A catalog match is a hint, not verification of this unit or firmware.
    pub catalog_tests: Vec<&'static Value>,
    pub battery_reading: Option<bool>,
    pub volume_control: Option<bool>,
}

/// No custom UUIDs or raw values are included, even for unknown services.
#[derive(Debug, Default, Serialize)]
pub struct GattSummary {
    pub service_count: usize,
    pub characteristic_count: usize,
    pub readable_battery_level: bool,
    pub opo_command: bool,
    pub opo_response: bool,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub report_version: u8,
    pub bluevia_version: &'static str,
    pub platform: &'static str,
    pub source: ReportSource,
    pub devices: Vec<Diagnostic>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportSource {
    Native,
    Mock,
    Replay,
}

impl Report {
    pub fn new(source: ReportSource, devices: Vec<Diagnostic>) -> Self {
        Self {
            report_version: 1,
            bluevia_version: env!("CARGO_PKG_VERSION"),
            platform: std::env::consts::OS,
            source,
            devices,
        }
    }

    pub fn json(&self) -> String {
        serde_json::to_string_pretty(self).expect("diagnostics contain only JSON-compatible fields")
    }
}

fn catalog() -> &'static Value {
    static CATALOG: OnceLock<Value> = OnceLock::new();
    CATALOG.get_or_init(|| {
        serde_json::from_str(include_str!("../../../devices/index.json"))
            .expect("invalid generated device catalog")
    })
}

impl Diagnostic {
    pub fn new(endpoint: &Endpoint, services: &[Uuid]) -> Self {
        let record = endpoint
            .name
            .as_deref()
            .and_then(|name| catalog().get(name.trim().to_ascii_lowercase()))
            .unwrap_or(&Value::Null);
        let transport = match endpoint.transport {
            Transport::Ble => "ble",
            Transport::Classic => "classic",
        };
        let catalog_tests = record["tests"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|test| {
                test["platform"] == std::env::consts::OS && test["transport"] == transport
            })
            .collect();
        let mut known = Vec::new();
        if services.contains(&crate::drivers::battery_service::SERVICE) {
            known.push("battery_service");
        }
        if services.contains(&Uuid::from_u128(bluevia_opo::SERVICE)) {
            known.push("opo");
        }
        let driver = ["sony", "opo", "headset", "battery_service"]
            .into_iter()
            .find(|name| endpoint.driver.as_deref() == Some(*name));
        Self {
            manufacturer: record["manufacturer"].as_str(),
            model: record["model"].as_str(),
            transport: endpoint.transport,
            connected: endpoint.connected,
            driver,
            gatt: None,
            services: known,
            catalog_tests,
            battery_reading: None,
            volume_control: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(name: &str) -> Endpoint {
        Endpoint {
            id: "AA-BB-CC-DD-EE-FF".into(),
            name: Some(name.into()),
            transport: Transport::Classic,
            connected: true,
            supported: true,
            driver: Some("secret-driver".into()),
            rssi: Some(-41),
        }
    }

    #[test]
    fn exports_only_reviewed_metadata() {
        let device = endpoint("Alex's WH-1000XM5 serial ABC123");
        let report = Report::new(
            ReportSource::Native,
            vec![Diagnostic::new(&device, &[Uuid::from_u128(42)])],
        );
        let json = report.json();
        for private in [
            "Alex",
            "WH-1000XM5",
            "ABC123",
            "AA-BB",
            "secret-driver",
            "-41",
            "002a",
        ] {
            assert!(!json.contains(private));
        }
        assert!(report.devices[0].catalog_tests.is_empty());
    }

    #[test]
    fn exact_model_lookup_does_not_assign_a_driver_or_infer_a_reading() {
        let device = Diagnostic::new(&endpoint("sony wh-1000xm5"), &[]);
        assert_eq!(device.model, Some("WH-1000XM5"));
        assert_eq!(device.driver, None);
        assert_eq!(device.battery_reading, None);
        assert_eq!(device.catalog_tests.is_empty(), !cfg!(target_os = "macos"));
    }
}
