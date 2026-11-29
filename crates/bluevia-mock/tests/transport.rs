use bluevia_core::*;
use bluevia_mock::*;
use futures_util::StreamExt;

#[tokio::test]
async fn dropping_scan_releases_adapter_and_filters_match_any_service() {
    let adapter = MockAdapter::demo();
    let filter = ScanFilter::default();
    let mut scan = adapter.scan(&filter).await.unwrap();
    let device = scan.next().await.unwrap().unwrap().advertisement;
    assert!(adapter.is_scanning());
    assert_eq!(
        adapter.scan(&filter).await.err().unwrap().kind,
        ErrorKind::Busy
    );
    drop(scan);
    assert!(!adapter.is_scanning());
    let filter = ScanFilter {
        services: vec![Uuid::nil()],
    };
    assert!(adapter.scan(&filter).await.unwrap().next().await.is_none());
    let filter = ScanFilter {
        services: vec![Uuid::nil(), device.services[0]],
    };
    assert_eq!(
        adapter
            .scan(&filter)
            .await
            .unwrap()
            .next()
            .await
            .unwrap()
            .unwrap()
            .advertisement,
        device
    );
}

#[tokio::test]
async fn read_notifications_and_idempotent_disconnect() {
    let adapter = MockAdapter::demo();
    let device = discover(&adapter).await;
    let mut connection = device.device.connect().await.unwrap();
    {
        let services = connection.services().await.unwrap();
        let battery = &services[0].characteristics[0];
        assert_eq!(battery.read().await.unwrap(), vec![85]);
        assert_eq!(
            battery
                .write(&[7], WriteMode::WithResponse)
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Unsupported
        );
        let mut notifications = battery.subscribe().await.unwrap();
        assert_eq!(notifications.next().await.unwrap().unwrap(), vec![84]);
        assert_eq!(notifications.next().await.unwrap().unwrap(), vec![83]);
        assert!(notifications.next().await.is_none());
    }
    connection.disconnect().await.unwrap();
    connection.disconnect().await.unwrap();
    assert_eq!(
        connection.services().await.err().unwrap().kind,
        ErrorKind::Disconnected
    );
}

#[tokio::test]
async fn repeated_uuids_keep_distinct_values_and_write_modes() {
    let demo = MockAdapter::demo();
    let filter = ScanFilter::default();
    let advertisement = demo
        .scan(&filter)
        .await
        .unwrap()
        .next()
        .await
        .unwrap()
        .unwrap()
        .advertisement;
    let uuid = Uuid::nil();
    let first = MockCharacteristic::new(
        uuid,
        Properties {
            read: true,
            write: true,
            ..Properties::default()
        },
        vec![1],
    );
    let second = MockCharacteristic::new(
        uuid,
        Properties {
            read: true,
            write_without_response: true,
            ..Properties::default()
        },
        vec![2],
    );
    let adapter = MockAdapter::new(vec![MockDevice {
        advertisement: advertisement.clone(),
        services: vec![
            MockService {
                uuid,
                characteristics: vec![first, second],
            },
            MockService {
                uuid,
                characteristics: vec![],
            },
        ],
    }]);
    let device = discover(&adapter).await;
    let connection = device.device.connect().await.unwrap();
    let services = connection.services().await.unwrap();
    assert_eq!(services.len(), 2);
    let a = &services[0].characteristics[0];
    let b = &services[0].characteristics[1];
    assert_eq!(a.read().await.unwrap(), vec![1]);
    assert_eq!(b.read().await.unwrap(), vec![2]);
    assert_eq!(
        a.write(&[8], WriteMode::WithoutResponse)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported
    );
    assert_eq!(
        b.write(&[8], WriteMode::WithResponse)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported
    );
    a.write(&[3], WriteMode::WithResponse).await.unwrap();
    b.write(&[4], WriteMode::WithoutResponse).await.unwrap();
    assert_eq!(a.read().await.unwrap(), vec![3]);
    assert_eq!(b.read().await.unwrap(), vec![4]);
    assert_eq!(
        a.subscribe().await.err().unwrap().kind,
        ErrorKind::Unsupported
    );
}

async fn discover(adapter: &MockAdapter) -> DiscoveredDevice {
    adapter
        .scan(&ScanFilter::default())
        .await
        .unwrap()
        .next()
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn duplicate_sessions_across_discoveries_are_busy_until_disconnect() {
    let adapter = MockAdapter::demo();
    let first = discover(&adapter).await;
    let second = discover(&adapter).await;
    let mut connection = first.device.connect().await.unwrap();
    assert_eq!(
        second.device.connect().await.err().unwrap().kind,
        ErrorKind::Busy
    );
    connection.disconnect().await.unwrap();
    let mut next = second.device.connect().await.unwrap();
    next.disconnect().await.unwrap();
}

#[tokio::test]
async fn subscription_ownership_survives_rediscovery_of_services() {
    let adapter = MockAdapter::demo();
    let device = discover(&adapter).await;
    let mut connection = device.device.connect().await.unwrap();
    {
        let first = connection.services().await.unwrap();
        let second = connection.services().await.unwrap();
        let mut active = first[0].characteristics[0].subscribe().await.unwrap();
        assert_eq!(
            second[0].characteristics[0]
                .subscribe()
                .await
                .err()
                .unwrap()
                .kind,
            ErrorKind::Busy
        );
        assert_eq!(active.next().await.unwrap().unwrap(), vec![84]);
        drop(active);
        let mut replacement = second[0].characteristics[0].subscribe().await.unwrap();
        assert_eq!(replacement.next().await.unwrap().unwrap(), vec![84]);
    }
    connection.disconnect().await.unwrap();
}

#[tokio::test]
async fn unread_values_and_custom_notification_sources() {
    let uuid = Uuid::from_u128(1);
    let props = Properties {
        read: true,
        write: true,
        notify: true,
        ..Properties::default()
    };
    let mut characteristic = MockCharacteristic::unread(uuid, props);
    characteristic.notification_source = Some(std::sync::Arc::new(|| {
        Box::pin(futures_util::stream::iter([
            Ok(vec![1u8]),
            Err(Error::new(ErrorKind::Disconnected, "scripted")),
        ])) as Events<'static, Vec<u8>>
    }));
    assert_eq!(
        characteristic.read().await.unwrap_err().kind,
        ErrorKind::NotFound
    );
    characteristic.set_value(vec![9]);
    assert_eq!(characteristic.read().await.unwrap(), vec![9]);
    {
        let mut events = characteristic.subscribe().await.unwrap();
        assert_eq!(
            characteristic.subscribe().await.err().unwrap().kind,
            ErrorKind::Busy
        );
        assert_eq!(events.next().await.unwrap().unwrap(), vec![1]);
        assert_eq!(
            events.next().await.unwrap().unwrap_err().kind,
            ErrorKind::Disconnected
        );
    }
    // Dropping the custom stream releases the subscription lease.
    assert!(characteristic.subscribe().await.is_ok());
}
