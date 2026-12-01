//! Device-family identity hints and supported control transports. These are not unit IDs.
use crate::identity::{Endpoint, Transport};

pub fn is_alias(ble: &Endpoint, classic: &Endpoint) -> bool {
    if ble.transport != Transport::Ble
        || classic.transport != Transport::Classic
        || !classic.supported
    {
        return false;
    }
    let Some(name) = classic.name.as_deref() else {
        return false;
    };
    match classic.driver.as_deref() {
        Some("sony") if name.starts_with("WH-") || name.starts_with("WF-") => {
            ble.name.as_deref() == Some(&format!("LE_{name}"))
        }
        Some("opo")
            if bluevia_opo::NoiseProfile::for_name(Some(name))
                != bluevia_opo::NoiseProfile::Unknown =>
        {
            ble.name.as_deref() == Some(name)
        }
        _ => false,
    }
}

pub fn preferred_endpoint(entries: &[Endpoint]) -> Option<&Endpoint> {
    entries.iter().find(|entry| {
        entry.transport == Transport::Classic
            && (entry.driver.as_deref() == Some("sony")
                || (entry.driver.as_deref() == Some("opo")
                    && bluevia_opo::NoiseProfile::for_name(entry.name.as_deref())
                        == bluevia_opo::NoiseProfile::EncoAir4))
    })
}
