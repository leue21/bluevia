//! IOBluetooth on macOS. All IOBluetooth objects live on one worker thread, which also runs
//! a run loop; the process must also service its main run loop for native callbacks.
//! Async callers talk to the worker through commands and replies.
//!
//! The worker never waits for one device while another needs it: service queries and
//! channel opens are [`Task`]s that advance when a callback arrives, side by side for
//! different devices and in order for the same one. Between commands and callbacks the
//! thread sleeps.

use crate::sync::{Answer, Inbox, Lanes, Overflow, Reply, reply};
use bluevia_core::classic::{ClassicAdapter, ClassicDevice, HeadsetLevels};
use bluevia_core::link::ByteLink;
use bluevia_core::{Error, ErrorKind, Operation, Result, Uuid};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_core_foundation::{
    CFRetained, CFRunLoop, CFRunLoopSource, CFRunLoopSourceContext, kCFRunLoopDefaultMode,
};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSRunLoop, NSString};
use objc2_io_bluetooth::{
    IOBluetoothDevice, IOBluetoothRFCOMMChannel, IOBluetoothRFCOMMChannelDelegate,
    IOBluetoothSDPServiceRecord, IOBluetoothSDPUUID,
};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long one main run-loop turn may block between checks of a CLI task.
const TURN: Duration = Duration::from_millis(20);
/// How long the worker sleeps without commands, callbacks or deadlines.
const IDLE: Duration = Duration::from_secs(60);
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
            worker().wake();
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
            worker().wake();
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
        reply: Reply<Result<RfcommLink>>,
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
    delegate: Retained<RfcommDelegate>,
    device: Retained<IOBluetoothDevice>,
    inbox: Arc<Inbox>,
    /// Whether opening created the baseband connection, which closing then ends.
    opened_connection: bool,
    mtu: usize,
}

/// The worker thread's command queue and the means to wake its run loop.
struct Worker {
    commands: Sender<Command>,
    alarm: Alarm,
}

impl Worker {
    fn post(&self, command: Command) -> Result<()> {
        self.commands.send(command).map_err(|_| stopped())?;
        self.wake();
        Ok(())
    }

    /// Ends the worker's current or next sleep. Callable from any thread; a wake-up sent
    /// while the worker is busy is kept until it sleeps.
    fn wake(&self) {
        self.alarm.source.signal();
        self.alarm.run_loop.wake_up();
    }
}

struct Alarm {
    run_loop: CFRetained<CFRunLoop>,
    source: CFRetained<CFRunLoopSource>,
}

// SAFETY: run loops and run-loop sources are reference-counted atomically, and other
// threads only call CFRunLoopSourceSignal and CFRunLoopWakeUp, which are thread-safe.
unsafe impl Send for Alarm {}
// SAFETY: as above; `Alarm` offers no other access to its fields.
unsafe impl Sync for Alarm {}

impl Alarm {
    /// An alarm for the current thread's run loop.
    fn install() -> Self {
        unsafe extern "C-unwind" fn perform(_: *mut c_void) {}
        let mut context = CFRunLoopSourceContext {
            version: 0,
            info: std::ptr::null_mut(),
            retain: None,
            release: None,
            copyDescription: None,
            equal: None,
            hash: None,
            schedule: None,
            cancel: None,
            perform: Some(perform),
        };
        // SAFETY: `context` is a valid version 0 context for the call, which copies it;
        // its only callback ignores its argument.
        let source = unsafe { CFRunLoopSource::new(None, 0, &mut context) }
            .expect("creating the worker's run-loop source");
        let run_loop = CFRunLoop::current().expect("every thread has a run loop");
        // SAFETY: reading an immutable framework constant.
        run_loop.add_source(Some(&source), unsafe { kCFRunLoopDefaultMode });
        Self { run_loop, source }
    }
}

fn worker() -> &'static Worker {
    static WORKER: OnceLock<Worker> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (commands, receiver) = mpsc::channel();
        let (ready, alarm) = mpsc::channel();
        std::thread::Builder::new()
            .name("bluevia-iobluetooth".into())
            .spawn(move || {
                let _ = ready.send(Alarm::install());
                run(receiver);
            })
            .expect("spawning the IOBluetooth worker thread");
        let alarm = alarm.recv().expect("the IOBluetooth worker starts");
        Worker { commands, alarm }
    })
}

fn run(commands: Receiver<Command>) {
    let mut links = Links::default();
    let mut tasks: Lanes<Task> = Lanes::default();
    loop {
        // IOBluetooth returns autoreleased objects; without a pool per turn this thread
        // would keep every one of them until the process ends.
        let running = autoreleasepool(|_| {
            loop {
                match commands.try_recv() {
                    Ok(command) => handle(command, &mut links, &mut tasks),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return false,
                }
            }
            let now = Instant::now();
            tasks.advance(|task| task.advance(&mut links, now));
            let sleep = tasks
                .iter()
                .filter_map(Task::deadline)
                .min()
                .map_or(IDLE, |at| at.saturating_duration_since(Instant::now()));
            // Returns early after any callback or `Worker::wake`.
            // SAFETY: reading an immutable framework constant.
            let mode = unsafe { kCFRunLoopDefaultMode };
            CFRunLoop::run_in_mode(mode, sleep.as_secs_f64(), true);
            true
        });
        if !running {
            return;
        }
    }
}

/// The open RFCOMM channels by ID.
#[derive(Default)]
struct Links {
    open: HashMap<u64, OpenLink>,
    last_id: u64,
}

impl Links {
    fn add(&mut self, link: OpenLink) -> RfcommLink {
        self.last_id += 1;
        let inbox = link.inbox.clone();
        self.open.insert(self.last_id, link);
        RfcommLink {
            id: self.last_id,
            inbox,
            closed: false,
        }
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
        autoreleasepool(|_| turn(TURN));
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

fn handle(command: Command, links: &mut Links, tasks: &mut Lanes<Task>) {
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
        } => tasks.push(
            address.clone(),
            Task::new(address, service, Goal::Channel(reply)),
        ),
        Command::Open {
            address,
            service,
            reply,
        } => tasks.push(
            address.clone(),
            Task::new(address, service, Goal::Open(reply)),
        ),
        Command::Write { link, bytes, reply } => reply.send(match links.open.get(&link) {
            Some(open) => write(open, &bytes),
            None => Err(closed()),
        }),
        Command::Close { link, reply } => {
            let result = links.open.remove(&link).map_or(Ok(()), close);
            if let Some(reply) = reply {
                reply.send(result);
            }
        }
    }
}

/// An operation that waits for the device: a service lookup or a channel open.
struct Task {
    address: String,
    service: Uuid,
    goal: Goal,
    stage: Stage,
}

enum Goal {
    Channel(Reply<Result<Option<u8>>>),
    Open(Reply<Result<RfcommLink>>),
}

enum Stage {
    Queued,
    /// An SDP query is running.
    Querying {
        target: Target,
        waiter: Retained<SdpWaiter>,
        deadline: Instant,
    },
    /// The RFCOMM channel is opening.
    Opening {
        target: Target,
        opening: Opening,
        deadline: Instant,
    },
}

struct Target {
    device: Retained<IOBluetoothDevice>,
    /// Whether the baseband connection existed before this task.
    was_connected: bool,
}

struct Opening {
    channel: Retained<IOBluetoothRFCOMMChannel>,
    channel_id: u8,
    delegate: Retained<RfcommDelegate>,
    inbox: Arc<Inbox>,
}

impl Task {
    fn new(address: String, service: Uuid, goal: Goal) -> Self {
        Self {
            address,
            service,
            goal,
            stage: Stage::Queued,
        }
    }

    fn deadline(&self) -> Option<Instant> {
        match self.stage {
            Stage::Queued => None,
            Stage::Querying { deadline, .. } | Stage::Opening { deadline, .. } => Some(deadline),
        }
    }

    /// Whether the caller stopped waiting, such as after its own timeout.
    fn abandoned(&self) -> bool {
        match &self.goal {
            Goal::Channel(reply) => reply.abandoned(),
            Goal::Open(reply) => reply.abandoned(),
        }
    }

    fn fail(self, error: Error) {
        match self.goal {
            Goal::Channel(reply) => reply.send(Err(error)),
            Goal::Open(reply) => reply.send(Err(error)),
        }
    }

    /// Goes as far as possible without waiting; `None` once the caller was answered.
    fn advance(mut self, links: &mut Links, now: Instant) -> Option<Self> {
        match std::mem::replace(&mut self.stage, Stage::Queued) {
            Stage::Queued => self.start(now),
            Stage::Querying {
                target,
                waiter,
                deadline,
            } => {
                let status = *waiter.ivars().lock().unwrap();
                match status {
                    None if now < deadline => {
                        self.stage = Stage::Querying {
                            target,
                            waiter,
                            deadline,
                        };
                        Some(self)
                    }
                    None => {
                        // The query may still complete later and call its target.
                        std::mem::forget(waiter);
                        let error = Error::new(ErrorKind::Timeout, "SDP query did not complete");
                        self.fail_open(&target, error)
                    }
                    Some(0) => self.queried(target, now),
                    Some(status) => self.fail_open(&target, io_error("SDP query", status)),
                }
            }
            Stage::Opening {
                target,
                opening,
                deadline,
            } => {
                let status = *opening.delegate.ivars().opened.lock().unwrap();
                match status {
                    None if now < deadline => {
                        self.stage = Stage::Opening {
                            target,
                            opening,
                            deadline,
                        };
                        Some(self)
                    }
                    Some(0) => {
                        self.opened(target, opening, links);
                        None
                    }
                    failed => {
                        close_channel(&opening.channel, opening.delegate);
                        let id = opening.channel_id;
                        let error = match failed {
                            Some(status) => {
                                io_error(&format!("opening RFCOMM channel {id}"), status)
                            }
                            None => Error::new(
                                ErrorKind::Timeout,
                                format!(
                                    "RFCOMM channel {id} did not open within {}s",
                                    OPEN_LIMIT.as_secs()
                                ),
                            ),
                        };
                        self.fail_open(&target, error)
                    }
                }
            }
        }
    }

    fn start(mut self, now: Instant) -> Option<Self> {
        if self.abandoned() {
            return None;
        }
        let device = match device(&self.address) {
            Ok(device) => device,
            Err(error) => {
                self.fail(error);
                return None;
            }
        };
        if let Goal::Channel(_) = self.goal {
            match cached_channel(&device, self.service) {
                Ok(None) => {}
                Ok(Some(channel)) => {
                    self.answer_channel(Ok(channel));
                    return None;
                }
                Err(error) => {
                    self.fail(error);
                    return None;
                }
            }
        }
        // For an open: a cached record can outlive the remote serial service's connection
        // state. Apple recommends a fresh SDP query before opening; Enco Air4 opens after
        // this refresh.
        // SAFETY: plain getter on a valid device object.
        let was_connected = unsafe { device.isConnected() };
        let target = Target {
            device,
            was_connected,
        };
        match start_query(&target.device) {
            Ok(waiter) => {
                self.stage = Stage::Querying {
                    target,
                    waiter,
                    deadline: now + SDP_LIMIT,
                };
                Some(self)
            }
            Err(error) => self.fail_open(&target, error),
        }
    }

    /// The fresh service records arrived.
    fn queried(mut self, target: Target, now: Instant) -> Option<Self> {
        let found = cached_channel(&target.device, self.service);
        if let Goal::Channel(_) = self.goal {
            self.answer_channel(found.map(Option::flatten));
            return None;
        }
        if self.abandoned() {
            end_connection_if_ours(&target.device, target.was_connected);
            return None;
        }
        let opening = match found.map(Option::flatten) {
            Ok(Some(channel_id)) => start_open(&target.device, channel_id),
            Ok(None) => Err(Error::new(
                ErrorKind::NotFound,
                format!(
                    "the device offers no RFCOMM channel for service {}",
                    self.service
                ),
            )),
            Err(error) => Err(error),
        };
        match opening {
            Ok(opening) => {
                self.stage = Stage::Opening {
                    target,
                    opening,
                    deadline: now + OPEN_LIMIT,
                };
                Some(self)
            }
            Err(error) => self.fail_open(&target, error),
        }
    }

    fn opened(self, target: Target, opening: Opening, links: &mut Links) {
        // SAFETY: plain getter on the open channel.
        let mtu = usize::from(unsafe { opening.channel.getMTU() }).max(1);
        let link = OpenLink {
            channel: opening.channel,
            delegate: opening.delegate,
            device: target.device,
            inbox: opening.inbox,
            opened_connection: !target.was_connected,
            mtu,
        };
        let abandoned = self.abandoned();
        match self.goal {
            // Nobody would ever close it.
            _ if abandoned => {
                let _ = close(link);
            }
            Goal::Open(reply) => reply.send(Ok(links.add(link))),
            Goal::Channel(_) => unreachable!("a lookup never opens a channel"),
        }
    }

    fn answer_channel(self, channel: Result<Option<u8>>) {
        if let Goal::Channel(reply) = self.goal {
            reply.send(channel);
        }
    }

    /// Fails the task; a failed open leaves no connection of its own behind.
    fn fail_open(self, target: &Target, error: Error) -> Option<Self> {
        if let Goal::Open(_) = self.goal {
            end_connection_if_ours(&target.device, target.was_connected);
        }
        self.fail(error);
        None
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

fn service_record(
    device: &IOBluetoothDevice,
    service: Uuid,
) -> Result<Option<Retained<IOBluetoothSDPServiceRecord>>> {
    let uuid = sdp_uuid(service)?;
    if service != bluevia_core::classic::SERIAL_PORT {
        // SAFETY: the retained UUID is valid for this cached lookup.
        return Ok(unsafe { device.getServiceRecordForUUID(Some(&uuid)) });
    }
    // macOS also matches SPP in a vendor record's profile descriptors (Q30 OTA1).
    // Require the serial service class itself, regardless of channel numbering.
    // SAFETY: cached service array read on the Bluetooth worker thread.
    let Some(records) = (unsafe { device.services() }) else {
        return Ok(None);
    };
    for object in records.iter() {
        let Ok(record) = object.downcast::<IOBluetoothSDPServiceRecord>() else {
            continue;
        };
        // SAFETY: read ServiceClassIDList on a checked record and compare retained UUIDs.
        let matches = unsafe {
            record
                .getAttributeDataElement(0x0001)
                .and_then(|element| element.getUUIDValue())
                .is_some_and(|class| class.isEqualToUUID(Some(&uuid)))
        };
        if matches {
            return Ok(Some(record));
        }
    }
    Ok(None)
}

/// The services among `services` that the cached SDP records list. No query.
fn cached(device: &IOBluetoothDevice, services: &[Uuid]) -> Result<Vec<Uuid>> {
    let mut found = Vec::new();
    for service in services {
        if service_record(device, *service)?.is_some() {
            found.push(*service);
        }
    }
    Ok(found)
}

/// The RFCOMM channel of `service` in the cached SDP records: `None` without a record,
/// `Some(None)` for a record without a channel. No query.
fn cached_channel(device: &IOBluetoothDevice, service: Uuid) -> Result<Option<Option<u8>>> {
    let Some(record) = service_record(device, service)? else {
        return Ok(None);
    };
    let mut channel = 0u8;
    // SAFETY: `channel` is a valid, writable channel-ID location for the call.
    let status = unsafe { record.getRFCOMMChannelID(&mut channel) };
    Ok(Some((status == 0).then_some(channel)))
}

/// Starts an SDP query; the returned waiter must outlive it.
fn start_query(device: &IOBluetoothDevice) -> Result<Retained<SdpWaiter>> {
    let waiter = SdpWaiter::new();
    let target: &AnyObject = &waiter;
    // SAFETY: `waiter` implements `sdpQueryComplete:status:`; the task keeps it alive until
    // the completion arrives and leaks it if that never happens.
    let status = unsafe { device.performSDPQuery(Some(target)) };
    if status != 0 {
        return Err(io_error("SDP query", status));
    }
    Ok(waiter)
}

fn start_open(device: &IOBluetoothDevice, channel_id: u8) -> Result<Opening> {
    let inbox = Arc::new(Inbox::default());
    let delegate = RfcommDelegate::new(inbox.clone());
    let delegate_object: &AnyObject = &delegate;
    let mut channel: Option<Retained<IOBluetoothRFCOMMChannel>> = None;
    // The asynchronous open: on current macOS the synchronous one fails with kIOReturnError
    // even on channels that open asynchronously (observed on a WH-1000XM5).
    // SAFETY: `channel` is a valid out-location; `delegate` implements the RFCOMM delegate
    // protocol and is kept alive with the channel until that is closed.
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
    Ok(Opening {
        channel,
        channel_id,
        delegate,
        inbox,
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

/// Closes the channel. Channels do not retain their delegate and may still call it
/// afterwards, from another thread, so the small delegate object is never freed.
fn close_channel(channel: &IOBluetoothRFCOMMChannel, delegate: Retained<RfcommDelegate>) -> i32 {
    // SAFETY: closing a channel object owned by this thread.
    let status = unsafe { channel.closeChannel() };
    std::mem::forget(delegate);
    status
}

fn close(link: OpenLink) -> Result<()> {
    let status = close_channel(&link.channel, link.delegate);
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
    worker().post(make(sender))?;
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
            let link = ask(move |reply| Command::Open {
                address,
                service,
                reply,
            })
            .await?;
            Ok(Box::new(link) as Box<dyn ByteLink>)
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
        Box::pin(async move {
            self.inbox.next().await.map_err(|Overflow| {
                Error::new(
                    ErrorKind::Backend,
                    "the device sent more data than bluevia can read",
                )
            })
        })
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
            let _ = worker().post(Command::Close {
                link: self.id,
                reply: None,
            });
        }
    }
}
