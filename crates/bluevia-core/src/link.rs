//! Byte links: a transport-neutral byte stream for protocols that frame their own messages.
//!
//! Protocols such as OnePlus/OPPO's OPO run over a serial channel on some platforms and over
//! a pair of GATT characteristics on others; they reassemble frames themselves. A
//! [`ByteLink`] lets such a protocol run over either. Generic GATT work keeps using the
//! characteristic API directly.

use crate::{Characteristic, Events, Operation, Result, WriteMode};

pub trait ByteLink: Send {
    /// Sends `bytes` once. Bounding the time is the caller's job.
    fn send<'a>(&'a self, bytes: &'a [u8]) -> Operation<'a, ()>;

    /// The next chunk of received bytes, or `None` once the link is closed. Chunk
    /// boundaries carry no meaning: frames may be split across chunks or share one.
    /// Dropping the returned future loses no data.
    fn receive(&mut self) -> Operation<'_, Option<Vec<u8>>>;

    /// Releases the link. Links that release on drop return immediately.
    fn close(&mut self) -> Operation<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

/// A byte link over a write characteristic and a notify characteristic. Dropping it
/// unsubscribes; the connection itself belongs to the caller.
pub struct GattLink<'a> {
    command: &'a dyn Characteristic,
    mode: WriteMode,
    notifications: Events<'a, Vec<u8>>,
}

impl<'a> GattLink<'a> {
    /// Subscribes to `notify` before returning, so no reply to a later write can be missed.
    pub async fn open(
        command: &'a dyn Characteristic,
        mode: WriteMode,
        notify: &'a dyn Characteristic,
    ) -> Result<Self> {
        let notifications = notify.subscribe().await?;
        Ok(Self {
            command,
            mode,
            notifications,
        })
    }
}

impl ByteLink for GattLink<'_> {
    fn send<'b>(&'b self, bytes: &'b [u8]) -> Operation<'b, ()> {
        self.command.write(bytes, self.mode)
    }

    fn receive(&mut self) -> Operation<'_, Option<Vec<u8>>> {
        Box::pin(async move {
            std::future::poll_fn(|cx| self.notifications.as_mut().poll_next(cx))
                .await
                .transpose()
        })
    }
}
