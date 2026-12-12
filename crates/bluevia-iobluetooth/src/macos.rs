//! IOBluetooth on macOS. All IOBluetooth objects live on one worker thread, which also runs
//! a run loop; the process must also service its main run loop for native callbacks.
//! Async callers talk to the worker through commands and replies.

use crate::sync::{Answer, Inbox, Reply, reply};
use bluevia_core::classic::{ClassicAdapter, ClassicDevice, HeadsetLevels};
use bluevia_core::link::ByteLink;
use bluevia_core::{Error, ErrorKind, Operation, Result, Uuid};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSRunLoop, NSString};
use objc2_io_bluetooth::{
    IOBluetoothDevice, IOBluetoothRFCOMMChannel, IOBluetoothRFCOMMChannelDelegate,
    IOBluetoothSDPUUID,
};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long one run-loop turn may block between command checks.
const TURN: Duration = Duration::from_millis(20);
/// Bound for an SDP query issued by the worker.
const SDP_LIMIT: Duration = Duration::from_secs(20);
/// Bound for an RFCOMM channel to open (Open Sound Connect uses the same).
const OPEN_LIMIT: Duration = Duration::from_secs(12);

/// What an RFCOMM delegate collects: the open status, then data and closure.
struct DelegateState {
    inbox: Arc<Inbox>,
    opened: Mutex<Option<i32>>,
}

define_class!(
    /// Records an RFCOMM channel's open status and receives its data and closure into an
    /// [`Inbox`].
    #[unsafe(super(NSObject))]
    #[name = "BlueviaRfcommDelegate"]
    #[ivars = DelegateState]
    struct RfcommDelegate;

    unsafe impl NSObjectProtocol for RfcommDelegate {}

    unsafe impl IOBluetoothRFCOMMChannelDelegate for RfcommDelegate {
        #[unsafe(method(rfcommChannelOpenComplete:status:))]
        fn rfcomm_channel_open_complete(
            &self,
            _channel: Option<&IOBluetoothRFCOMMChannel>,
            status: i32,
        ) {
            *self.ivars().opened.lock().unwrap() = Some(status);
        }

        #[unsafe(method(rfcommChannelData:data:length:))]
        fn rfcomm_channel_data(
            &self,
            _channel: Option<&IOBluetoothRFCOMMChannel>,
            data: *mut c_void,
            length: usize,
        ) {
            if data.is_null() || length == 0 {
                return;
            }
            // SAFETY: IOBluetooth passes a buffer of `length` readable bytes that stays valid
            // for the duration of this callback; it is copied before returning.
            let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), length) };
            self.ivars().inbox.push(bytes.to_vec());
        }

        #[unsafe(method(rfcommChannelClosed:))]
        fn rfcomm_channel_closed(&self, _channel: Option<&IOBluetoothRFCOMMChannel>) {
            self.ivars().inbox.close();
        }
    }
);

impl RfcommDelegate {
    fn new(inbox: Arc<Inbox>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(DelegateState {
            inbox,
            opened: Mutex::new(None),
        });
        // SAFETY: NSObject's designated initializer, called once on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    /// Records the status of an asynchronous SDP query (`sdpQueryComplete:status:`).
    #[unsafe(super(NSObject))]
    #[name = "BlueviaSdpWaiter"]
    #[ivars = Mutex<Option<i32>>]
    struct SdpWaiter;

    unsafe impl NSObjectProtocol for SdpWaiter {}

    impl SdpWaiter {
        #[unsafe(method(sdpQueryComplete:status:))]
        fn sdp_query_complete(&self, _device: Option<&IOBluetoothDevice>, status: i32) {
            *self.ivars().lock().unwrap() = Some(status);
        }
    }
);

impl SdpWaiter {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(Mutex::new(None));
        // SAFETY: NSObject's designated initializer, called once on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

enum Command {
    Paired(Reply<Result<Vec<ClassicDevice>>>),
    HeadsetBattery(String, Reply<Result<HeadsetLevels>>),
    Cached {
        address: String,
        services: Vec<Uuid>,
        reply: Reply<Result<Vec<Uuid>>>,
    },
    Channel {
        address: String,
        service: Uuid,
        reply: Reply<Result<Option<u8>>>,
    },
    Open {
        address: String,
        service: Uuid,
        reply: Reply<Result<(u64, Arc<Inbox>)>>,
    },
    Write {
        link: u64,
        bytes: Vec<u8>,
        reply: Reply<Result<()>>,
    },
    Close {
        link: u64,
        reply: Option<Reply<Result<()>>>,
    },
}

struct OpenLink {
    channel: Retained<IOBluetoothRFCOMMChannel>,
    /// Kept alive while the channel may call it.
    _delegate: Retained<RfcommDelegate>,
    device: Retained<IOBluetoothDevice>,
    inbox: Arc<Inbox>,
    /// Whether opening created the baseband connection, which closing then ends.
    opened_connection: bool,
    mtu: usize,
}

fn worker() -> &'static Sender<Command> {
    static WORKER: OnceLock<Sender<Command>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("bluevia-iobluetooth".into())
            .spawn(move || run(receiver))
            .expect("spawning the IOBluetooth worker thread");
        sender
    })
}

fn run(commands: Receiver<Command>) {
    let mut links: HashMap<u64, OpenLink> = HashMap::new();
    let mut next_id = 1u64;
    loop {
        loop {
            match commands.try_recv() {
                Ok(command) => handle(command, &mut links, &mut next_id),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        turn(TURN);
    }
}

/// Runs a CLI task while the process's main thread services native callbacks.
///
/// Call this from the process's main thread. GUI applications already run a main loop.
pub fn with_main_run_loop<T: Send + 'static>(task: impl FnOnce() -> T + Send + 'static) -> T {
    assert!(
        objc2::MainThreadMarker::new().is_some(),
        "a native main loop requires the main thread"
    );
    let task = std::thread::Builder::new()
        .name("bluevia-cli".into())
        .spawn(task)
        .expect("spawning the CLI task");
    while !task.is_finished() {
        turn(TURN);
    }
    task.join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// Runs the current thread's run loop once, for at most `limit`.
fn turn(limit: Duration) {
    let run_loop = NSRunLoop::currentRunLoop();
    let until = NSDate::dateWithTimeIntervalSinceNow(limit.as_secs_f64());
    // SAFETY: reading an immutable framework constant.
    let mode = unsafe { NSDefaultRunLoopMode };
    if !run_loop.runMode_beforeDate(mode, &until) {
        // No sources attached: the run loop returns at once, so do not spin.
        std::thread::sleep(limit);
    }
}

fn handle(command: Command, links: &mut HashMap<u64, OpenLink>, next_id: &mut u64) {
    match command {
        Command::Paired(reply) => reply.send(paired()),
        Command::HeadsetBattery(address, reply) => {
            reply.send(device(&address).and_then(|device| headset_battery(&device)))
        }
        Command::Cached {
            address,
            services,
            reply,
        } => reply.send(device(&address).and_then(|d| cached(&d, &services))),
        Command::Channel {
            address,
            service,
            reply,
        } => reply.send(device(&address).and_then(|d| channel_id(&d, service))),
        Command::Open {
            address,
            service,
            reply,
        } => reply.send(open(&address, service).map(|link| {
            let id = *next_id;
            *next_id += 1;
            let inbox = link.inbox.clone();
            links.insert(id, link);
            (id, inbox)
        })),
        Command::Write { link, bytes, reply } => reply.send(match links.get(&link) {
            Some(open) => write(open, &bytes),
            None => Err(closed()),
        }),
        Command::Close { link, reply } => {
            let result = links.remove(&link).map_or(Ok(()), close);
            if let Some(reply) = reply {
                reply.send(result);
            }
        }
    }
}

fn io_error(operation: &str, status: i32) -> Error {
    Error::new(
        ErrorKind::Backend,
        format!("{operation} failed with IOReturn {status:#010x}"),
    )
}

fn closed() -> Error {
    Error::new(ErrorKind::Disconnected, "RFCOMM channel is closed")
}

fn paired() -> Result<Vec<ClassicDevice>> {
    // SAFETY: class method without arguments; returns nil or an array of devices.
    let Some(array) = (unsafe { IOBluetoothDevice::pairedDevices() }) else {
        return Ok(Vec::new());
    };
    let mut devices = Vec::new();
    for object in array.iter() {
        let Ok(device) = object.downcast::<IOBluetoothDevice>() else {
            continue;
        };
        // SAFETY: plain getters on a valid device object, on the worker thread.
        let (address, name, connected) =
            unsafe { (device.addressString(), device.name(), device.isConnected()) };
        let Some(address) = address else { continue };
        let name = name.to_string();
        devices.push(ClassicDevice {
            address: address.to_string(),
            name: (!name.is_empty()).then_some(name),
            connected,
        });
    }
    Ok(devices)
}

fn device(address: &str) -> Result<Retained<IOBluetoothDevice>> {
    let address = NSString::from_str(address);
    // SAFETY: a valid NSString; IOBluetooth returns nil for a malformed address.
    unsafe { IOBluetoothDevice::deviceWithAddressString(Some(&address)) }.ok_or_else(|| {
        Error::new(
            ErrorKind::InvalidInput,
            "not a Bluetooth address (expected e.g. 00-00-5e-00-53-01)",
        )
    })
}

fn headset_battery(device: &IOBluetoothDevice) -> Result<HeadsetLevels> {
    // SAFETY: a plain getter on a retained device on the IOBluetooth thread.
    if !unsafe { device.isConnected() } {
        return Err(Error::new(ErrorKind::Disconnected, "headset disconnected"));
    }
    // These getters are undocumented. Check presence and ABI individually.
    macro_rules! level {
        ($getter:ident) => {{
            if device
                .class()
                .verify_sel::<(), u8>(objc2::sel!($getter))
                .is_ok()
            {
                // SAFETY: verified a no-argument unsigned byte getter on this class above.
                let percent: u8 = unsafe { msg_send![device, $getter] };
                // macOS also uses zero for an unset field.
                (1..=100).contains(&percent).then_some(percent)
            } else {
                None
            }
        }};
    }
    Ok(HeadsetLevels {
        single: level!(batteryPercentSingle).or_else(|| level!(batteryPercentCombined)),
        left: level!(batteryPercentLeft),
        right: level!(batteryPercentRight),
        case: level!(batteryPercentCase),
    })
}

fn sdp_uuid(service: Uuid) -> Result<Retained<IOBluetoothSDPUUID>> {
    let bytes = service.as_bytes();
    // SAFETY: `bytes` points to 16 readable bytes for the duration of the call, and the
    // length passed matches; IOBluetooth copies them.
    unsafe { IOBluetoothSDPUUID::uuidWithBytes_length(bytes.as_ptr().cast(), 16) }
        .ok_or_else(|| Error::new(ErrorKind::Backend, "could not create an SDP UUID"))
}

/// The services among `services` that the cached SDP records list. No query.
fn cached(device: &IOBluetoothDevice, services: &[Uuid]) -> Result<Vec<Uuid>> {
    let mut found = Vec::new();
    for service in services {
        let uuid = sdp_uuid(*service)?;
        // SAFETY: a valid SDP UUID; reads the cached records only and returns nil when none
        // matches.
        if unsafe { device.getServiceRecordForUUID(Some(&uuid)) }.is_some() {
            found.push(*service);
        }
    }
    Ok(found)
}

/// The RFCOMM channel of `service`, from the cached SDP records or, if absent there, from a
/// fresh SDP query.
fn channel_id(device: &IOBluetoothDevice, service: Uuid) -> Result<Option<u8>> {
    let uuid = sdp_uuid(service)?;
    // SAFETY: a valid SDP UUID; returns nil when no cached record matches.
    let mut record = unsafe { device.getServiceRecordForUUID(Some(&uuid)) };
    if record.is_none() {
        query_sdp(device)?;
        // SAFETY: as above, after the query refreshed the cached records.
        record = unsafe { device.getServiceRecordForUUID(Some(&uuid)) };
    }
    let Some(record) = record else {
        return Ok(None);
    };
    let mut channel = 0u8;
    // SAFETY: `channel` is a valid, writable channel-ID location for the call.
    let status = unsafe { record.getRFCOMMChannelID(&mut channel) };
    Ok((status == 0).then_some(channel))
}

fn query_sdp(device: &IOBluetoothDevice) -> Result<()> {
    let waiter = SdpWaiter::new();
    let target: &AnyObject = &waiter;
    // SAFETY: `waiter` implements `sdpQueryComplete:status:` and stays alive until the
    // completion arrives or the wait below gives up.
    let status = unsafe { device.performSDPQuery(Some(target)) };
    if status != 0 {
        return Err(io_error("SDP query", status));
    }
    let deadline = Instant::now() + SDP_LIMIT;
    while waiter.ivars().lock().unwrap().is_none() {
        if Instant::now() >= deadline {
            return Err(Error::new(ErrorKind::Timeout, "SDP query did not complete"));
        }
        turn(TURN);
    }
    match *waiter.ivars().lock().unwrap() {
        Some(0) | None => Ok(()),
        Some(status) => Err(io_error("SDP query", status)),
    }
}

fn open(address: &str, service: Uuid) -> Result<OpenLink> {
    let device = device(address)?;
    // SAFETY: plain getter on a valid device object.
    let was_connected = unsafe { device.isConnected() };
    let result = open_on(&device, service, was_connected);
    if result.is_err() {
        end_connection_if_ours(&device, was_connected);
    }
    result
}

fn open_on(
    device: &Retained<IOBluetoothDevice>,
    service: Uuid,
    was_connected: bool,
) -> Result<OpenLink> {
    // A cached record can outlive the remote serial service's connection state. Apple
    // recommends a fresh SDP query before opening; Enco Air4 opens after this refresh.
    query_sdp(device)?;
    let Some(channel_id) = channel_id(device, service)? else {
        return Err(Error::new(
            ErrorKind::NotFound,
            format!("the device offers no RFCOMM channel for service {service}"),
        ));
    };
    let inbox = Arc::new(Inbox::default());
    let delegate = RfcommDelegate::new(inbox.clone());
    let delegate_object: &AnyObject = &delegate;
    let mut channel: Option<Retained<IOBluetoothRFCOMMChannel>> = None;
    // The asynchronous open: on current macOS the synchronous one fails with kIOReturnError
    // even on channels that open asynchronously (observed on a WH-1000XM5).
    // SAFETY: `channel` is a valid out-location; `delegate` implements the RFCOMM delegate
    // protocol and is kept alive in the returned link, or until the channel is closed below.
    let status = unsafe {
        device.openRFCOMMChannelAsync_withChannelID_delegate(
            Some(&mut channel),
            channel_id,
            Some(delegate_object),
        )
    };
    let Some(channel) = channel.filter(|_| status == 0) else {
        return Err(io_error("starting to open the RFCOMM channel", status));
    };
    let deadline = Instant::now() + OPEN_LIMIT;
    let opened = loop {
        if let Some(status) = *delegate.ivars().opened.lock().unwrap() {
            break Ok(status);
        }
        if Instant::now() >= deadline {
            break Err(());
        }
        turn(TURN);
    };
    match opened {
        Ok(0) => {}
        failed => {
            // SAFETY: closing the channel object this call created, on the worker thread.
            unsafe { channel.closeChannel() };
            return Err(match failed {
                Ok(status) => io_error(&format!("opening RFCOMM channel {channel_id}"), status),
                Err(()) => Error::new(
                    ErrorKind::Timeout,
                    format!(
                        "RFCOMM channel {channel_id} did not open within {}s",
                        OPEN_LIMIT.as_secs()
                    ),
                ),
            });
        }
    }
    // SAFETY: plain getter on the open channel.
    let mtu = usize::from(unsafe { channel.getMTU() }).max(1);
    Ok(OpenLink {
        channel,
        _delegate: delegate,
        device: device.clone(),
        inbox,
        opened_connection: !was_connected,
        mtu,
    })
}

fn write(link: &OpenLink, bytes: &[u8]) -> Result<()> {
    for chunk in bytes.chunks(link.mtu.min(usize::from(u16::MAX))) {
        let mut buffer = chunk.to_vec();
        let length = u16::try_from(buffer.len()).expect("chunks are at most u16::MAX bytes");
        // SAFETY: `buffer` holds `length` bytes and outlives the synchronous write.
        let status = unsafe {
            link.channel
                .writeSync_length(buffer.as_mut_ptr().cast(), length)
        };
        if status != 0 {
            return Err(io_error("RFCOMM write", status));
        }
    }
    Ok(())
}

fn close(link: OpenLink) -> Result<()> {
    // SAFETY: closing an open channel object owned by this thread.
    let status = unsafe { link.channel.closeChannel() };
    link.inbox.close();
    end_connection_if_ours(&link.device, !link.opened_connection);
    if status == 0 {
        Ok(())
    } else {
        Err(io_error("closing the RFCOMM channel", status))
    }
}

/// Ends the baseband connection only if it did not exist before bluevia opened it.
fn end_connection_if_ours(device: &IOBluetoothDevice, was_connected: bool) {
    // SAFETY: plain calls on a valid device object.
    unsafe {
        if !was_connected && device.isConnected() {
            device.closeConnection();
        }
    }
}

fn stopped() -> Error {
    Error::new(ErrorKind::Backend, "the IOBluetooth worker stopped")
}

async fn ask<T>(make: impl FnOnce(Reply<Result<T>>) -> Command) -> Result<T> {
    let (sender, answer): (_, Answer<Result<T>>) = reply();
    worker().send(make(sender)).map_err(|_| stopped())?;
    answer.receive().await.unwrap_or_else(|| Err(stopped()))
}

/// Classic Bluetooth through IOBluetooth.
#[derive(Debug, Default)]
pub struct IoBluetoothAdapter;

impl ClassicAdapter for IoBluetoothAdapter {
    fn paired(&self) -> Operation<'_, Vec<ClassicDevice>> {
        Box::pin(ask(Command::Paired))
    }

    fn headset_battery<'a>(&'a self, address: &'a str) -> Operation<'a, Option<u8>> {
        Box::pin(async move { Ok(self.headset_levels(address).await?.summary()) })
    }

    fn headset_levels<'a>(&'a self, address: &'a str) -> Operation<'a, HeadsetLevels> {
        let address = address.to_owned();
        Box::pin(ask(move |reply| Command::HeadsetBattery(address, reply)))
    }

    fn cached_services<'a>(
        &'a self,
        address: &'a str,
        services: &'a [Uuid],
    ) -> Operation<'a, Vec<Uuid>> {
        let (address, services) = (address.to_owned(), services.to_vec());
        Box::pin(ask(move |reply| Command::Cached {
            address,
            services,
            reply,
        }))
    }

    fn rfcomm_channel<'a>(&'a self, address: &'a str, service: Uuid) -> Operation<'a, Option<u8>> {
        let address = address.to_owned();
        Box::pin(ask(move |reply| Command::Channel {
            address,
            service,
            reply,
        }))
    }

    fn open_rfcomm<'a>(
        &'a self,
        address: &'a str,
        service: Uuid,
    ) -> Operation<'a, Box<dyn ByteLink>> {
        let address = address.to_owned();
        Box::pin(async move {
            let (id, inbox) = ask(move |reply| Command::Open {
                address,
                service,
                reply,
            })
            .await?;
            Ok(Box::new(RfcommLink {
                id,
                inbox,
                closed: false,
            }) as Box<dyn ByteLink>)
        })
    }
}

/// An open RFCOMM channel. Dropping it without `close` asks the worker to close it.
struct RfcommLink {
    id: u64,
    inbox: Arc<Inbox>,
    closed: bool,
}

impl ByteLink for RfcommLink {
    fn send<'a>(&'a self, bytes: &'a [u8]) -> Operation<'a, ()> {
        let (link, bytes) = (self.id, bytes.to_vec());
        Box::pin(ask(move |reply| Command::Write { link, bytes, reply }))
    }

    fn receive(&mut self) -> Operation<'_, Option<Vec<u8>>> {
        Box::pin(async move { Ok(self.inbox.next().await) })
    }

    fn close(&mut self) -> Operation<'_, ()> {
        self.closed = true;
        let link = self.id;
        Box::pin(ask(move |reply| Command::Close {
            link,
            reply: Some(reply),
        }))
    }
}

impl Drop for RfcommLink {
    fn drop(&mut self) {
        if !self.closed {
            let _ = worker().send(Command::Close {
                link: self.id,
                reply: None,
            });
        }
    }
}
